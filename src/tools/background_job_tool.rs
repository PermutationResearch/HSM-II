//! Model-facing background jobs (bead `hsm-runtime-parity-sagent-5pxt.2`).
//!
//! The `background_job` tool lets the model start a registered tool without
//! waiting on it, defer it, list its jobs, foreground one, or cancel one. A
//! job is detached tool work keyed by the run's session id and `bg-<job id>`
//! (see `crate::company_os::detached_work`): the inner tool's result lands
//! through the run's inbox as `[detached result call_id=bg-…]` before the
//! next model call, exactly like an operator-detached call.
//!
//! Authority boundaries, deliberately:
//! - Company, run, session, and the requesting principal are constructor-owned
//!   scope, never read from model arguments.
//! - The inner tool is resolved through the same governed registry the model
//!   sees (`ToolRegistry::get` applies model-tool permission), then checked
//!   against the run's sealed guardrail policy and charged one tool call from
//!   the run budget — a denied tool cannot be reached by wrapping it.
//! - `background_job` cannot start itself, and one run holds at most
//!   `MAX_ACTIVE_JOBS_PER_RUN` active jobs.
//! - The inner tool runs outside the registry lock so other tool calls of the
//!   run are not queued behind it. It re-enters the run's Company gateway and
//!   principal scope so budget, attribution, and tenancy hold in the spawned
//!   task.
//! - Every transition is a `company_os_background_jobs` row change with a
//!   governance receipt; a cancelled or restarted job is never re-run.

use std::sync::{Arc, Weak};

use async_trait::async_trait;
use chrono::{Duration as ChronoDuration, Utc};
use hsm_agent_transport::{DetachedWork, DetachedWorkHost, MemoryDetachHost};
use serde_json::{json, Value};
use sqlx::PgPool;
use uuid::Uuid;

use crate::company_os::background_jobs::{
    self, call_id_for, BackgroundJobError, NewBackgroundJob, MAX_ACTIVE_JOBS_PER_RUN,
    MAX_DELAY_SECS,
};
use crate::tools::{Tool, ToolOutput, ToolRegistry};

pub const BACKGROUND_JOB_TOOL_NAME: &str = "background_job";
const DEFAULT_FOREGROUND_WAIT_SECS: u64 = 20;
const MAX_FOREGROUND_WAIT_SECS: u64 = 60;
const LIST_LIMIT: i64 = 50;

/// Execution scope minted by the host after run admission.
#[derive(Clone, Debug)]
pub struct BackgroundJobScope {
    pub company_id: Uuid,
    pub run_id: Uuid,
    pub task_id: Option<Uuid>,
    pub session_id: String,
    /// Principal attributed on receipts; constructor-owned.
    pub requested_by: String,
    /// Verified principal carried into the inner tool's task-local scope.
    pub principal: Option<crate::harness::PrincipalRef>,
}

/// Sealed-policy check for the inner tool, supplied by the host.
pub type InnerToolPolicy = Arc<dyn Fn(&str) -> Result<(), String> + Send + Sync>;

pub struct BackgroundJobTool {
    pool: PgPool,
    /// Weak: the registry owns this tool, so a strong reference would cycle.
    registry: Weak<tokio::sync::Mutex<ToolRegistry>>,
    scope: BackgroundJobScope,
    inner_policy: InnerToolPolicy,
    host: MemoryDetachHost,
}

impl BackgroundJobTool {
    pub fn new(
        pool: PgPool,
        registry: Weak<tokio::sync::Mutex<ToolRegistry>>,
        scope: BackgroundJobScope,
        inner_policy: InnerToolPolicy,
        host: MemoryDetachHost,
    ) -> Self {
        Self {
            pool,
            registry,
            scope,
            inner_policy,
            host,
        }
    }

    async fn start(&self, params: &Value) -> ToolOutput {
        let tool_name = match params.get("tool").and_then(Value::as_str).map(str::trim) {
            Some(name) if !name.is_empty() && name.len() <= 256 => name.to_owned(),
            _ => return ToolOutput::error("`tool` is required: the registered tool to run"),
        };
        if tool_name == BACKGROUND_JOB_TOOL_NAME {
            return ToolOutput::error("background_job cannot start itself");
        }
        let arguments = params
            .get("arguments")
            .cloned()
            .unwrap_or_else(|| json!({}));
        if !arguments.is_object() {
            return ToolOutput::error("`arguments` must be a JSON object");
        }
        let delay_secs = match params.get("delay_secs") {
            None | Some(Value::Null) => 0,
            Some(value) => match value.as_i64() {
                Some(delay) if (0..=MAX_DELAY_SECS).contains(&delay) => delay,
                _ => {
                    return ToolOutput::error(format!(
                        "`delay_secs` must be an integer between 0 and {MAX_DELAY_SECS}"
                    ))
                }
            },
        };

        // Resolve through the governed registry the model sees; a tool that
        // is not model-visible here is not reachable by wrapping it either.
        let Some(registry) = self.registry.upgrade() else {
            return ToolOutput::error("the run's tool registry is no longer live");
        };
        let inner = {
            let registry = registry.lock().await;
            registry.get(&tool_name)
        };
        let Some(inner) = inner else {
            return ToolOutput::error(format!(
                "tool `{tool_name}` is not model-visible in this run"
            ));
        };
        if let Err(reason) = (self.inner_policy)(&tool_name) {
            return ToolOutput::error(format!(
                "sealed run policy refuses background execution of `{tool_name}`: {reason}"
            ));
        }
        let job_key = Uuid::new_v4();
        if let Err(error) = crate::company_os::model_gateway::charge_active_run_budget(
            company_os_core::guardrail_contract::BudgetDimension::ToolCalls,
            1,
            format!("background-job:{job_key}"),
            BACKGROUND_JOB_TOOL_NAME,
        )
        .await
        {
            return ToolOutput::error(format!(
                "sealed run tool budget refused the background call: {error}"
            ));
        }

        let deliver_at = Utc::now() + ChronoDuration::seconds(delay_secs);
        let row = match background_jobs::create(
            &self.pool,
            NewBackgroundJob {
                company_id: self.scope.company_id,
                run_id: self.scope.run_id,
                task_id: self.scope.task_id,
                session_id: self.scope.session_id.clone(),
                tool_name: tool_name.clone(),
                arguments: arguments.clone(),
                requested_by: self.scope.requested_by.clone(),
                deliver_at,
            },
        )
        .await
        {
            Ok(row) => row,
            Err(BackgroundJobError::TooManyActiveJobs { active, limit }) => {
                return ToolOutput::error(format!(
                    "this run already holds {active} active background jobs (limit {limit}); \
                     foreground or cancel one first"
                ));
            }
            Err(error) => return ToolOutput::error(error.to_string()),
        };

        // Spawn outside the registry lock. Re-enter the Company gateway and
        // principal scope: task-locals do not follow `tokio::spawn`.
        let gateway = crate::company_os::model_gateway::peek_active();
        let principal = self.scope.principal.clone();
        let pool = self.pool.clone();
        let company_id = self.scope.company_id;
        let job_id = row.id;
        let actor = self.scope.requested_by.clone();
        let spawned_tool = tool_name.clone();
        let handle = tokio::spawn(async move {
            if delay_secs > 0 {
                tokio::time::sleep(std::time::Duration::from_secs(delay_secs as u64)).await;
                match background_jobs::transition(
                    &pool, company_id, job_id, "running", None, None, &actor,
                )
                .await
                {
                    Ok(Some(_)) => {}
                    // Cancelled while scheduled: never run it.
                    Ok(None) => {
                        return hsm_agent_tools::ToolExecution::error(
                            "background job was cancelled before it started",
                        )
                    }
                    Err(error) => {
                        return hsm_agent_tools::ToolExecution::error(format!(
                            "background job could not be marked running: {error}"
                        ))
                    }
                }
            }
            let run_inner = crate::tools::company_os_tools::with_company_tool_principal(
                principal,
                inner.execute(arguments),
            );
            let output = match gateway {
                Some(gateway) => {
                    crate::company_os::model_gateway::with_company_llm_scope(gateway, run_inner)
                        .await
                }
                None => run_inner.await,
            };
            let (state, error_code) = if output.success {
                ("landed", None)
            } else {
                ("failed", Some("tool_failed"))
            };
            let recorded = background_jobs::transition(
                &pool,
                company_id,
                job_id,
                state,
                serde_json::to_value(&output).ok(),
                error_code,
                &actor,
            )
            .await;
            match recorded {
                Ok(Some(_)) => {}
                Ok(None) => {
                    return hsm_agent_tools::ToolExecution::error(
                        "background job was cancelled before its result landed",
                    )
                }
                Err(error) => {
                    return hsm_agent_tools::ToolExecution::error(format!(
                        "background job result could not be recorded: {error}"
                    ))
                }
            }
            if output.success {
                hsm_agent_tools::ToolExecution::text(output.result)
            } else {
                let error = output
                    .error
                    .unwrap_or_else(|| "tool reported failure without an error message".into());
                if output.result.trim().is_empty() {
                    hsm_agent_tools::ToolExecution::error(error)
                } else {
                    hsm_agent_tools::ToolExecution::error(format!(
                        "{error}\n\nDetails: {}",
                        output.result
                    ))
                }
            }
        });
        self.host.accept(DetachedWork {
            session_id: self.scope.session_id.clone(),
            turn: 0,
            call_id: row.call_id.clone(),
            tool_name: spawned_tool,
            reason: format!("background_job by {}", self.scope.requested_by),
            handle,
        });
        let mut view = row.model_view();
        view["note"] = json!(format!(
            "The result will arrive later as a user message tagged [detached result call_id={}]. \
             Continue with other work; use background_job foreground to wait on it.",
            row.call_id
        ));
        ToolOutput::success(view.to_string()).with_metadata(json!({
            "job_id": row.id,
            "call_id": row.call_id,
            "state": row.state,
        }))
    }

    async fn list(&self) -> ToolOutput {
        let rows = match background_jobs::list_for_run(
            &self.pool,
            self.scope.company_id,
            self.scope.run_id,
            LIST_LIMIT,
        )
        .await
        {
            Ok(rows) => rows,
            Err(error) => return ToolOutput::error(error.to_string()),
        };
        let live: Vec<String> = self
            .host
            .running_calls(&self.scope.session_id)
            .into_iter()
            .map(|call| call.call_id)
            .collect();
        let jobs: Vec<Value> = rows
            .iter()
            .map(|row| {
                let mut view = row.model_view();
                view["live"] = json!(live.iter().any(|call| call == &row.call_id));
                view
            })
            .collect();
        ToolOutput::success(
            json!({
                "run_id": self.scope.run_id,
                "active_limit": MAX_ACTIVE_JOBS_PER_RUN,
                "jobs": jobs,
            })
            .to_string(),
        )
    }

    fn job_id_param(params: &Value) -> Result<Uuid, ToolOutput> {
        params
            .get("job_id")
            .and_then(Value::as_str)
            .and_then(|raw| Uuid::parse_str(raw.trim()).ok())
            .ok_or_else(|| ToolOutput::error("`job_id` must be the UUID returned by start"))
    }

    async fn foreground(&self, params: &Value) -> ToolOutput {
        let job_id = match Self::job_id_param(params) {
            Ok(id) => id,
            Err(output) => return output,
        };
        let wait_secs = params
            .get("timeout_secs")
            .and_then(Value::as_u64)
            .unwrap_or(DEFAULT_FOREGROUND_WAIT_SECS)
            .clamp(1, MAX_FOREGROUND_WAIT_SECS);
        let call_id = call_id_for(job_id);
        let row = match background_jobs::get_for_run(
            &self.pool,
            self.scope.company_id,
            self.scope.run_id,
            job_id,
        )
        .await
        {
            Ok(Some(row)) => row,
            Ok(None) => return ToolOutput::error("no such background job in this run"),
            Err(error) => return ToolOutput::error(error.to_string()),
        };
        if !self.host.knows(&self.scope.session_id, &call_id) {
            // Terminal, or lost with the host: report the durable state.
            let mut view = row.model_view();
            view["live"] = json!(false);
            return ToolOutput::success(view.to_string());
        }
        // Hold the next model call until it lands, and wait here (bounded)
        // so a short job answers in the same turn.
        let _ = self.host.request_undetach(&self.scope.session_id, &call_id);
        let landed = tokio::time::timeout(
            std::time::Duration::from_secs(wait_secs),
            self.host.await_landed(&self.scope.session_id, &call_id),
        )
        .await
        .is_ok();
        let row = match background_jobs::get_for_run(
            &self.pool,
            self.scope.company_id,
            self.scope.run_id,
            job_id,
        )
        .await
        {
            Ok(Some(row)) => row,
            Ok(None) => return ToolOutput::error("no such background job in this run"),
            Err(error) => return ToolOutput::error(error.to_string()),
        };
        let mut view = row.model_view();
        view["landed"] = json!(landed);
        view["note"] = json!(if landed {
            "The result is delivered as a [detached result] message before your next reply."
        } else {
            "Still running; the next model call waits for it. Call foreground again to keep waiting."
        });
        ToolOutput::success(view.to_string())
    }

    async fn cancel(&self, params: &Value) -> ToolOutput {
        let job_id = match Self::job_id_param(params) {
            Ok(id) => id,
            Err(output) => return output,
        };
        let call_id = call_id_for(job_id);
        let aborted = self.host.cancel_call(&self.scope.session_id, &call_id);
        let row = match background_jobs::transition(
            &self.pool,
            self.scope.company_id,
            job_id,
            "cancelled",
            None,
            Some("cancelled_by_model"),
            &self.scope.requested_by,
        )
        .await
        {
            Ok(Some(row)) => row,
            Ok(None) => {
                return match background_jobs::get_for_run(
                    &self.pool,
                    self.scope.company_id,
                    self.scope.run_id,
                    job_id,
                )
                .await
                {
                    Ok(Some(row)) => ToolOutput::error(format!(
                        "background job is already {}; nothing to cancel",
                        row.state
                    )),
                    Ok(None) => ToolOutput::error("no such background job in this run"),
                    Err(error) => ToolOutput::error(error.to_string()),
                };
            }
            Err(error) => return ToolOutput::error(error.to_string()),
        };
        if row.run_id != self.scope.run_id {
            return ToolOutput::error("no such background job in this run");
        }
        let mut view = row.model_view();
        view["aborted_live_work"] = json!(aborted);
        ToolOutput::success(view.to_string())
    }
}

#[async_trait]
impl Tool for BackgroundJobTool {
    fn name(&self) -> &str {
        BACKGROUND_JOB_TOOL_NAME
    }

    fn description(&self) -> &str {
        "Run a registered tool in the background of this run, optionally after a delay, and manage \
         those jobs. Actions: start (tool, arguments, optional delay_secs), list, foreground (job_id, \
         optional timeout_secs), cancel (job_id). A job's result arrives later as a user message \
         tagged [detached result call_id=bg-<job_id>]; it is never returned by start."
    }

    fn parameters_schema(&self) -> Value {
        json!({
            "type": "object",
            "properties": {
                "action": {
                    "type": "string",
                    "enum": ["start", "list", "foreground", "cancel"],
                    "description": "What to do. `start` with delay_secs > 0 schedules the job."
                },
                "tool": {"type": "string", "description": "start: registered tool name to run"},
                "arguments": {"type": "object", "description": "start: arguments for that tool"},
                "delay_secs": {
                    "type": "integer",
                    "minimum": 0,
                    "maximum": MAX_DELAY_SECS,
                    "description": "start: run after this many seconds (default 0)"
                },
                "job_id": {"type": "string", "description": "foreground/cancel: job id from start"},
                "timeout_secs": {
                    "type": "integer",
                    "minimum": 1,
                    "maximum": MAX_FOREGROUND_WAIT_SECS,
                    "description": "foreground: how long to wait in this call (default 20)"
                }
            },
            "required": ["action"]
        })
    }

    async fn execute(&self, params: Value) -> ToolOutput {
        match params.get("action").and_then(Value::as_str) {
            Some("start") => self.start(&params).await,
            Some("list") => self.list().await,
            Some("foreground") => self.foreground(&params).await,
            Some("cancel") => self.cancel(&params).await,
            _ => ToolOutput::error("`action` must be one of start, list, foreground, cancel"),
        }
    }
}

/// Registers the tool into a run's registry. The registry must already be
/// shared, because the tool keeps a weak handle to resolve inner tools.
pub async fn register_for_run(
    registry: &Arc<tokio::sync::Mutex<ToolRegistry>>,
    pool: PgPool,
    scope: BackgroundJobScope,
    inner_policy: InnerToolPolicy,
) {
    let tool = BackgroundJobTool::new(
        pool,
        Arc::downgrade(registry),
        scope,
        inner_policy,
        crate::company_os::detached_work::host(),
    );
    registry.lock().await.register(Arc::new(tool));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn schema_pins_the_action_vocabulary_and_bounds() {
        let tool = BackgroundJobTool {
            pool: PgPool::connect_lazy("postgres://localhost/unused").unwrap(),
            registry: Weak::new(),
            scope: BackgroundJobScope {
                company_id: Uuid::nil(),
                run_id: Uuid::nil(),
                task_id: None,
                session_id: "s".into(),
                requested_by: "agent".into(),
                principal: None,
            },
            inner_policy: Arc::new(|_| Ok(())),
            host: MemoryDetachHost::new(),
        };
        let schema = tool.parameters_schema();
        assert_eq!(
            schema["properties"]["action"]["enum"],
            json!(["start", "list", "foreground", "cancel"])
        );
        assert_eq!(schema["properties"]["delay_secs"]["maximum"], json!(MAX_DELAY_SECS));
        assert_eq!(tool.name(), BACKGROUND_JOB_TOOL_NAME);
    }

    #[tokio::test]
    async fn start_refuses_self_and_a_dead_registry_before_any_record() {
        let tool = BackgroundJobTool {
            pool: PgPool::connect_lazy("postgres://localhost/unused").unwrap(),
            registry: Weak::new(),
            scope: BackgroundJobScope {
                company_id: Uuid::nil(),
                run_id: Uuid::nil(),
                task_id: None,
                session_id: "s".into(),
                requested_by: "agent".into(),
                principal: None,
            },
            inner_policy: Arc::new(|_| Ok(())),
            host: MemoryDetachHost::new(),
        };
        let recursive = tool
            .execute(json!({"action": "start", "tool": "background_job"}))
            .await;
        assert!(!recursive.success);
        assert!(recursive.error.unwrap().contains("cannot start itself"));

        let dead = tool
            .execute(json!({"action": "start", "tool": "read", "arguments": {}}))
            .await;
        assert!(!dead.success);
        assert!(dead.error.unwrap().contains("no longer live"));

        let bad_delay = tool
            .execute(json!({"action": "start", "tool": "read", "delay_secs": -1}))
            .await;
        assert!(!bad_delay.success);
        assert!(bad_delay.error.unwrap().contains("delay_secs"));
    }
}
