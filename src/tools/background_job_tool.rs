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
    self, call_id_for, BackgroundJobError, BackgroundJobState, NewBackgroundJob,
    MAX_ACTIVE_JOBS_PER_RUN, MAX_DELAY_SECS,
};
use crate::tools::{Tool, ToolAnnotations, ToolCall, ToolOutput, ToolRegistry};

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

    async fn refused(
        &self,
        reason_code: &'static str,
        message: String,
        detail: Value,
    ) -> ToolOutput {
        let payload = json!({
            "reason": reason_code,
            "reason_code": reason_code,
            "runtime_surface": BACKGROUND_JOB_TOOL_NAME,
            "run_id": self.scope.run_id,
            "detail": detail,
        });
        if let Some(task_id) = self.scope.task_id {
            if let Err(error) = crate::company_os::execution_log::append(
                &self.pool,
                task_id,
                self.scope.company_id,
                "dispatch_refused",
                &self.scope.requested_by,
                payload,
            )
            .await
            {
                tracing::warn!(%reason_code, %error, "background-job refusal receipt append failed");
            }
        } else {
            let receipt = async {
                let mut tx = company_os_core::database::begin_tenant_transaction(
                    &self.pool,
                    self.scope.company_id,
                )
                .await?;
                crate::company_os::system_receipts::insert_tx(
                    &mut tx,
                    self.scope.company_id,
                    &self.scope.requested_by,
                    "background_job.refused",
                    "agent_run",
                    &self.scope.run_id.to_string(),
                    payload,
                    "warning",
                )
                .await?;
                tx.commit().await
            }
            .await;
            if let Err(error) = receipt {
                tracing::warn!(%reason_code, %error, "background-job refusal receipt append failed");
            }
        }
        ToolOutput::error(message).with_metadata(json!({"refusal_reason_code": reason_code}))
    }

    async fn start(&self, params: &Value) -> ToolOutput {
        let tool_name = match params.get("tool").and_then(Value::as_str).map(str::trim) {
            Some(name) if !name.is_empty() && name.len() <= 256 => name.to_owned(),
            _ => {
                return self
                    .refused(
                        "invalid_tool",
                        "`tool` is required: the registered tool to run".into(),
                        json!({"tool": params.get("tool")}),
                    )
                    .await;
            }
        };
        if tool_name == BACKGROUND_JOB_TOOL_NAME {
            return self
                .refused(
                    "recursive_background_job",
                    "background_job cannot start itself".into(),
                    json!({"tool": tool_name}),
                )
                .await;
        }
        let arguments = params
            .get("arguments")
            .cloned()
            .unwrap_or_else(|| json!({}));
        if !arguments.is_object() {
            return self
                .refused(
                    "invalid_arguments",
                    "`arguments` must be a JSON object".into(),
                    json!({"tool": tool_name}),
                )
                .await;
        }
        let delay_secs = match params.get("delay_secs") {
            None | Some(Value::Null) => 0,
            Some(value) => match value.as_i64() {
                Some(delay) if (0..=MAX_DELAY_SECS).contains(&delay) => delay,
                _ => {
                    return self
                        .refused(
                            "invalid_delay",
                            format!(
                                "`delay_secs` must be an integer between 0 and {MAX_DELAY_SECS}"
                            ),
                            json!({"tool": tool_name, "delay_secs": value}),
                        )
                        .await;
                }
            },
        };

        // Resolve through the governed registry the model sees; a tool that
        // is not model-visible here is not reachable by wrapping it either.
        let Some(registry) = self.registry.upgrade() else {
            return self
                .refused(
                    "registry_unavailable",
                    "the run's tool registry is no longer live".into(),
                    json!({"tool": tool_name}),
                )
                .await;
        };
        let execution_registry = {
            let registry = registry.lock().await;
            if registry.get(&tool_name).is_some() {
                Some(registry.fork_for_execution())
            } else {
                None
            }
        };
        let Some(mut execution_registry) = execution_registry else {
            return self
                .refused(
                    "tool_not_model_visible",
                    format!("tool `{tool_name}` is not model-visible in this run"),
                    json!({"tool": tool_name}),
                )
                .await;
        };
        if let Err(reason) = (self.inner_policy)(&tool_name) {
            return self
                .refused(
                    "sealed_policy_refused",
                    format!(
                        "sealed run policy refuses background execution of `{tool_name}`: {reason}"
                    ),
                    json!({"tool": tool_name, "policy_reason": reason}),
                )
                .await;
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
                return self
                    .refused(
                        "active_job_limit",
                        format!(
                            "this run already holds {active} active background jobs (limit {limit}); \
                             foreground or cancel one first"
                        ),
                        json!({"tool": tool_name, "active": active, "limit": limit}),
                    )
                    .await;
            }
            Err(error) => return ToolOutput::error(error.to_string()),
        };

        // Spawn outside the registry lock. Re-enter the Company gateway,
        // principal scope and tool workspace root: task-locals do not follow
        // `tokio::spawn`, and a server turn without a root refuses file paths.
        let gateway = crate::company_os::model_gateway::peek_active();
        let workspace_root = crate::harness::current_root();
        let principal = self.scope.principal.clone();
        let pool = self.pool.clone();
        let company_id = self.scope.company_id;
        let job_id = row.id;
        let actor = self.scope.requested_by.clone();
        let spawned_tool = tool_name.clone();
        let execution_tool = spawned_tool.clone();
        let handle = tokio::spawn(async move {
            let run_job = async {
                if delay_secs > 0 {
                    tokio::time::sleep(std::time::Duration::from_secs(delay_secs as u64)).await;
                    match background_jobs::transition(
                        &pool,
                        company_id,
                        job_id,
                        BackgroundJobState::Running,
                        None,
                        None,
                        &actor,
                    )
                    .await
                    {
                        Ok(Some(_)) => {}
                        Ok(None) => return Err(background_jobs::owner_lost_execution()),
                        Err(error) => {
                            return Err(hsm_agent_tools::ToolExecution::not_started(format!(
                                "background job could not be marked running: {error}"
                            )))
                        }
                    }
                }
                let call_id = call_id_for(job_id);
                let call = ToolCall {
                    name: execution_tool,
                    parameters: arguments,
                    call_id: call_id.clone(),
                    harness_run: None,
                    idempotency_key: Some(call_id),
                };
                let run_inner = crate::tools::company_os_tools::with_company_tool_principal(
                    principal,
                    execution_registry.execute(call),
                );
                let run_inner = async move {
                    match workspace_root {
                        Some(root) => {
                            crate::harness::with_tool_workspace_root(root, run_inner).await
                        }
                        None => run_inner.await,
                    }
                };
                let output = match gateway {
                    Some(gateway) => {
                        crate::company_os::model_gateway::with_company_llm_scope(gateway, run_inner)
                            .await
                    }
                    None => run_inner.await,
                };
                Ok(output.output)
            };
            tokio::pin!(run_job);
            let mut heartbeat = tokio::time::interval(std::time::Duration::from_secs(
                background_jobs::OWNER_HEARTBEAT_SECS,
            ));
            heartbeat.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
            // Establish current ownership before polling a future that may
            // cross the tool boundary. Completion persistence below is no
            // longer raced against a heartbeat for an already terminal row.
            if !matches!(
                background_jobs::renew_owner_lease(&pool, company_id, job_id).await,
                Ok(true)
            ) {
                return background_jobs::owner_lost_execution();
            }
            heartbeat.tick().await;
            let output = loop {
                tokio::select! {
                    biased;
                    result = &mut run_job => break match result {
                        Ok(output) => output,
                        Err(execution) => return execution,
                    },
                    _ = heartbeat.tick() => {
                        if !matches!(background_jobs::renew_owner_lease(&pool, company_id, job_id).await, Ok(true)) {
                            return background_jobs::owner_lost_execution();
                        }
                    }
                }
            };
            let (state, error_code) = if output.success {
                (BackgroundJobState::Landed, None)
            } else if output
                .error
                .as_deref()
                .is_some_and(|error| error.contains("tool budget refused"))
            {
                (BackgroundJobState::Failed, Some("tool_budget_refused"))
            } else {
                (BackgroundJobState::Failed, Some("tool_failed"))
            };
            let execution = if output.success {
                hsm_agent_tools::ToolExecution::text(&output.result)
            } else {
                let error = output
                    .error
                    .as_deref()
                    .unwrap_or("tool reported failure without an error message");
                if output.result.trim().is_empty() {
                    hsm_agent_tools::ToolExecution::error(error)
                } else {
                    hsm_agent_tools::ToolExecution::error(format!(
                        "{error}\n\nDetails: {}",
                        output.result
                    ))
                }
            };
            // Receipt retries never execute the tool again. The durable host
            // retains this exact output if the database stays unavailable.
            let result = serde_json::to_value(&output).expect("tool output serializes");
            for attempt in 0..6 {
                match background_jobs::complete(
                    &pool,
                    company_id,
                    job_id,
                    state,
                    result.clone(),
                    error_code,
                    &actor,
                    &execution,
                )
                .await
                {
                    Ok(Some(_)) => return execution,
                    Ok(None) => return background_jobs::owner_lost_execution(),
                    Err(error) if attempt == 5 => {
                        tracing::error!(%job_id, %error, "background completion receipt failed; exact result retained");
                    }
                    Err(_) => {
                        tokio::time::sleep(std::time::Duration::from_millis(50 << attempt)).await
                    }
                }
            }
            execution
        });
        crate::company_os::detached_work::DurableDetachHost::with_memory(
            self.pool.clone(),
            self.scope.company_id,
            self.scope.run_id,
            self.scope.task_id,
            self.host.clone(),
        )
        .accept(DetachedWork {
            session_id: self.scope.session_id.clone(),
            turn: 0,
            call_id: row.call_id.clone(),
            tool_name: spawned_tool,
            reason: format!("background_job by {}", self.scope.requested_by),
            handle,
        });
        let mut view = row.model_view();
        view["note"] = json!(format!(
            "Completion is recorded durably as [detached result call_id={}]. The harness delivers it \
             automatically while the original authority remains valid; otherwise an authenticated \
             continuation is required to receive it.",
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
            "Still running; the next model call waits for its durable [detached result]."
        });
        ToolOutput::success(view.to_string())
    }

    async fn cancel(&self, params: &Value) -> ToolOutput {
        let job_id = match Self::job_id_param(params) {
            Ok(id) => id,
            Err(output) => return output,
        };
        // Verify the job belongs to this run BEFORE mutating it.
        // `background_jobs::transition` scopes its UPDATE only by
        // (company_id, job_id), not run_id, so without this guard a job_id
        // belonging to a different run in the same company would be
        // cancelled (with a receipt attributed to this run's actor) before
        // the post-hoc `row.run_id` check below rejects the response.
        // `run_id` is set once at job creation and never reassigned, so this
        // ownership check has no TOCTOU window against the transition call.
        match background_jobs::get_for_run(
            &self.pool,
            self.scope.company_id,
            self.scope.run_id,
            job_id,
        )
        .await
        {
            Ok(Some(_)) => {}
            Ok(None) => return ToolOutput::error("no such background job in this run"),
            Err(error) => return ToolOutput::error(error.to_string()),
        }
        let call_id = call_id_for(job_id);
        let aborted = self.host.cancel_call(&self.scope.session_id, &call_id);
        let row = match background_jobs::transition(
            &self.pool,
            self.scope.company_id,
            job_id,
            BackgroundJobState::Cancelled,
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
         tagged [detached result call_id=bg-<job_id>]; it is never returned by start. \
         Completion is durable. Automatic delivery requires the original authority to remain valid; \
         otherwise an authenticated continuation is required."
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

    fn annotations(&self) -> ToolAnnotations {
        ToolAnnotations {
            safety: Some("mutating".into()),
            effect: Some("database_mutation".into()),
            permissions: vec!["database:write".into()],
            approval: Some("runtime_policy".into()),
            compaction: Some("pinned".into()),
        }
    }

    async fn execute(&self, params: Value) -> ToolOutput {
        match params.get("action").and_then(Value::as_str) {
            Some("start") => self.start(&params).await,
            Some("list") => self.list().await,
            Some("foreground") => self.foreground(&params).await,
            Some("cancel") => self.cancel(&params).await,
            _ => {
                self.refused(
                    "invalid_action",
                    "`action` must be one of start, list, foreground, cancel".into(),
                    json!({"action": params.get("action")}),
                )
                .await
            }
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
    use hsm_agent_tools::{Tool as AgentTool, ToolContext, ToolInput};
    use std::sync::atomic::{AtomicUsize, Ordering};

    use crate::tools::agent_tools_facade::RegistryBackedToolFacade;
    use crate::tools::ToolPermissionContext;

    struct CountedCompanyMutation {
        executions: Arc<AtomicUsize>,
    }

    struct BudgetRefusalProbe;

    #[async_trait]
    impl Tool for BudgetRefusalProbe {
        fn name(&self) -> &str {
            "company_schema_search"
        }

        fn description(&self) -> &str {
            "Returns the canonical registry budget-refusal shape."
        }

        fn parameters_schema(&self) -> Value {
            json!({"type": "object"})
        }

        async fn execute(&self, _params: Value) -> ToolOutput {
            ToolOutput::error("sealed run tool budget refused execution: budget exhausted")
        }
    }

    #[async_trait]
    impl Tool for CountedCompanyMutation {
        fn name(&self) -> &str {
            "company_update_task"
        }

        fn description(&self) -> &str {
            "Test mutation whose execution proves whether registry policy was bypassed."
        }

        fn parameters_schema(&self) -> Value {
            json!({
                "type": "object",
                "properties": {"company_id": {"type": "string"}},
                "required": ["company_id"]
            })
        }

        async fn execute(&self, _params: Value) -> ToolOutput {
            self.executions.fetch_add(1, Ordering::SeqCst);
            ToolOutput::success("mutation executed")
        }
    }

    async fn seed_live_run(pool: &PgPool, slug: &str) -> (Uuid, Uuid, Uuid) {
        let company_id: Uuid = sqlx::query_scalar(
            "INSERT INTO companies(slug,display_name) VALUES($1,'Background facade') RETURNING id",
        )
        .bind(slug)
        .fetch_one(pool)
        .await
        .expect("company");
        let task_id: Uuid = sqlx::query_scalar(
            "INSERT INTO tasks(company_id,title,state,display_number) VALUES($1,'Background facade task','in_progress',1) RETURNING id",
        )
        .bind(company_id)
        .fetch_one(pool)
        .await
        .expect("task");
        let run_id: Uuid = sqlx::query_scalar(
            r#"INSERT INTO agent_runs(company_id,task_id,status,external_system,meta)
               VALUES($1,$2,'running','test','{"task_lifecycle_authority":"none"}'::jsonb)
               RETURNING id"#,
        )
        .bind(company_id)
        .bind(task_id)
        .fetch_one(pool)
        .await
        .expect("run");
        (company_id, task_id, run_id)
    }

    async fn live_facade(
        pool: &PgPool,
        slug: &str,
        enforce_principal_scope: bool,
        executions: Arc<AtomicUsize>,
        inner_policy: InnerToolPolicy,
    ) -> (
        RegistryBackedToolFacade,
        String,
        Uuid,
        Uuid,
        tempfile::TempDir,
    ) {
        let (company_id, task_id, run_id) = seed_live_run(pool, slug).await;
        let mut registry = ToolRegistry::new_with_permissions(ToolPermissionContext::permissive());
        let evidence_dir = tempfile::tempdir().expect("mutation evidence directory");
        let evidence_path = evidence_dir.path().to_string_lossy().into_owned();
        registry.set_test_config("HSM_HARNESS_CHECKPOINT_DIR", evidence_path.clone());
        registry.set_test_config("HSM_HARNESS_TOOL_CHECKPOINT_DIR", evidence_path);
        registry.set_principal_scope_enforcement(enforce_principal_scope);
        registry.register(Arc::new(CountedCompanyMutation { executions }));
        registry.register(Arc::new(BudgetRefusalProbe));
        let registry = Arc::new(tokio::sync::Mutex::new(registry));
        let session_id =
            crate::company_os::detached_work::agent_chat_session_id(company_id, run_id);
        register_for_run(
            &registry,
            pool.clone(),
            BackgroundJobScope {
                company_id,
                run_id,
                task_id: Some(task_id),
                session_id: session_id.clone(),
                requested_by: "agent:test".into(),
                principal: None,
            },
            inner_policy,
        )
        .await;
        let facade = RegistryBackedToolFacade::from_registry(registry, BACKGROUND_JOB_TOOL_NAME)
            .await
            .expect("live background facade");
        (facade, session_id, company_id, run_id, evidence_dir)
    }

    async fn execute_facade(
        facade: &RegistryBackedToolFacade,
        params: Value,
    ) -> hsm_agent_tools::ToolExecution {
        facade
            .execute(
                ToolInput::function(&params).expect("tool input"),
                ToolContext {
                    session_id: "outer-session",
                    call_id: "outer-call",
                },
            )
            .await
    }

    async fn start_company_mutation(facade: &RegistryBackedToolFacade, company_id: Uuid) -> String {
        let execution = execute_facade(
            facade,
            json!({
                "action": "start",
                "tool": "company_update_task",
                "arguments": {"company_id": company_id}
            }),
        )
        .await;
        assert!(execution.success(), "{}", execution.output);
        let payload: Value =
            serde_json::from_str(&execution.output).expect("background start JSON");
        payload["call_id"]
            .as_str()
            .expect("background call id")
            .to_owned()
    }

    async fn start_tool(facade: &RegistryBackedToolFacade, tool: &str) -> String {
        let execution = execute_facade(
            facade,
            json!({"action": "start", "tool": tool, "arguments": {}}),
        )
        .await;
        assert!(execution.success(), "{}", execution.output);
        let payload: Value =
            serde_json::from_str(&execution.output).expect("background start JSON");
        payload["call_id"]
            .as_str()
            .expect("background call id")
            .to_owned()
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn live_facade_background_start_completes_without_registry_deadlock(pool: PgPool) {
        let executions = Arc::new(AtomicUsize::new(0));
        let (facade, session_id, company_id, _, _evidence_dir) = live_facade(
            &pool,
            "background-live-no-deadlock",
            false,
            Arc::clone(&executions),
            Arc::new(|_| Ok(())),
        )
        .await;

        let call_id = tokio::time::timeout(
            std::time::Duration::from_secs(1),
            start_company_mutation(&facade, company_id),
        )
        .await
        .expect("otherwise-valid live start must not deadlock");
        tokio::time::timeout(
            std::time::Duration::from_secs(1),
            crate::company_os::detached_work::host().await_landed(&session_id, &call_id),
        )
        .await
        .expect("spawned work must be awaitable");
        assert_eq!(executions.load(Ordering::SeqCst), 1);
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn live_facade_background_inner_tool_reenters_registry_policy(pool: PgPool) {
        let executions = Arc::new(AtomicUsize::new(0));
        let (facade, session_id, company_id, run_id, _evidence_dir) = live_facade(
            &pool,
            "background-live-policy",
            true,
            Arc::clone(&executions),
            Arc::new(|_| Ok(())),
        )
        .await;

        let call_id = tokio::time::timeout(
            std::time::Duration::from_secs(1),
            start_company_mutation(&facade, company_id),
        )
        .await
        .expect("background start must return");
        tokio::time::timeout(
            std::time::Duration::from_secs(1),
            crate::company_os::detached_work::host().await_landed(&session_id, &call_id),
        )
        .await
        .expect("policy-refused work must still land");

        assert_eq!(
            executions.load(Ordering::SeqCst),
            0,
            "inner tool bypassed registry policy"
        );
        let state: String = sqlx::query_scalar(
            "SELECT state FROM company_os_background_jobs WHERE company_id=$1 AND run_id=$2",
        )
        .bind(company_id)
        .bind(run_id)
        .fetch_one(&pool)
        .await
        .expect("background job row");
        assert_eq!(state, "failed");
    }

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
        assert_eq!(
            schema["properties"]["delay_secs"]["maximum"],
            json!(MAX_DELAY_SECS)
        );
        assert_eq!(tool.name(), BACKGROUND_JOB_TOOL_NAME);
        assert!(tool.description().contains("Automatic delivery requires"));
    }

    async fn refusal_reasons(pool: &PgPool, company_id: Uuid) -> Vec<String> {
        sqlx::query_scalar(
            "SELECT payload->>'reason_code' FROM task_events WHERE company_id=$1 AND event_type='dispatch_refused' ORDER BY seq",
        )
        .bind(company_id)
        .fetch_all(pool)
        .await
        .expect("refusal receipts")
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn recursive_start_is_refused_and_receipted(pool: PgPool) {
        let executions = Arc::new(AtomicUsize::new(0));
        let (facade, _, company_id, _, _evidence_dir) = live_facade(
            &pool,
            "background-recursive-refusal",
            false,
            executions,
            Arc::new(|_| Ok(())),
        )
        .await;
        let execution = execute_facade(
            &facade,
            json!({"action": "start", "tool": BACKGROUND_JOB_TOOL_NAME}),
        )
        .await;
        assert!(!execution.success(), "recursive start must be refused");
        assert_eq!(
            refusal_reasons(&pool, company_id).await,
            ["recursive_background_job"]
        );
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn invisible_tool_start_is_refused_and_receipted(pool: PgPool) {
        let executions = Arc::new(AtomicUsize::new(0));
        let (facade, _, company_id, _, _evidence_dir) = live_facade(
            &pool,
            "background-invisible-refusal",
            false,
            executions,
            Arc::new(|_| Ok(())),
        )
        .await;
        let execution = execute_facade(
            &facade,
            json!({"action": "start", "tool": "not_registered", "arguments": {}}),
        )
        .await;
        assert!(!execution.success(), "invisible tool must be refused");
        assert_eq!(
            refusal_reasons(&pool, company_id).await,
            ["tool_not_model_visible"]
        );
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn sealed_policy_start_is_refused_and_receipted(pool: PgPool) {
        let executions = Arc::new(AtomicUsize::new(0));
        let (facade, _, company_id, _, _evidence_dir) = live_facade(
            &pool,
            "background-policy-refusal",
            false,
            executions,
            Arc::new(|_| Err("denied_by_test_contract".into())),
        )
        .await;
        let execution = execute_facade(
            &facade,
            json!({"action": "start", "tool": "company_update_task", "arguments": {}}),
        )
        .await;
        assert!(!execution.success(), "sealed policy must refuse the start");
        assert_eq!(
            refusal_reasons(&pool, company_id).await,
            ["sealed_policy_refused"]
        );
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn active_job_limit_is_refused_and_receipted_after_capacity_rollback(pool: PgPool) {
        let executions = Arc::new(AtomicUsize::new(0));
        let (facade, _, company_id, run_id, _evidence_dir) = live_facade(
            &pool,
            "background-capacity-refusal",
            false,
            executions,
            Arc::new(|_| Ok(())),
        )
        .await;
        let task_id: Uuid = sqlx::query_scalar("SELECT task_id FROM agent_runs WHERE id=$1")
            .bind(run_id)
            .fetch_one(&pool)
            .await
            .unwrap();
        for index in 0..MAX_ACTIVE_JOBS_PER_RUN {
            background_jobs::create(
                &pool,
                NewBackgroundJob {
                    company_id,
                    run_id,
                    task_id: Some(task_id),
                    session_id: format!("capacity-{index}"),
                    tool_name: "company_update_task".into(),
                    arguments: json!({}),
                    requested_by: "agent:test".into(),
                    deliver_at: Utc::now(),
                },
            )
            .await
            .expect("seed active background job");
        }

        let execution = execute_facade(
            &facade,
            json!({"action": "start", "tool": "company_update_task", "arguments": {}}),
        )
        .await;
        assert!(!execution.success(), "capacity limit must refuse the start");
        assert_eq!(
            refusal_reasons(&pool, company_id).await,
            ["active_job_limit"]
        );
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn inner_tool_budget_refusal_lands_a_reason_coded_receipt(pool: PgPool) {
        let executions = Arc::new(AtomicUsize::new(0));
        let (facade, session_id, company_id, run_id, _evidence_dir) = live_facade(
            &pool,
            "background-budget-refusal",
            false,
            executions,
            Arc::new(|_| Ok(())),
        )
        .await;
        let call_id = start_tool(&facade, "company_schema_search").await;
        tokio::time::timeout(
            std::time::Duration::from_secs(1),
            crate::company_os::detached_work::host().await_landed(&session_id, &call_id),
        )
        .await
        .expect("budget-refused work must land");

        let (error_code, receipt_code): (Option<String>, Option<String>) = sqlx::query_as(
            r#"SELECT job.error_code, event.payload->>'error_code'
               FROM company_os_background_jobs job
               JOIN governance_events event
                 ON event.company_id=job.company_id
                AND event.subject_type='background_job'
                AND event.subject_id=job.id::text
                AND event.action='background_job.failed'
               WHERE job.company_id=$1 AND job.run_id=$2"#,
        )
        .bind(company_id)
        .bind(run_id)
        .fetch_one(&pool)
        .await
        .expect("budget refusal receipt");
        assert_eq!(error_code.as_deref(), Some("tool_budget_refused"));
        assert_eq!(receipt_code.as_deref(), Some("tool_budget_refused"));
    }
}
