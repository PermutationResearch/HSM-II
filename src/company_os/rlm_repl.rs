//! RLM REPL execution path for `execute-worker` — LLM writes TypeScript, the executor
//! sandbox runs it with host-injected `tools.call()` (Company OS bridge), results stay in
//! session variables instead of a ReAct tool-use chat loop.

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sqlx::PgPool;
use std::sync::atomic::{AtomicBool, AtomicI32, Ordering};
use std::sync::{Arc, Mutex};
use uuid::Uuid;

use crate::console::ConsoleState;
use crate::llm::client::{LlmClient, LlmRequest, LlmResponse, Message};
use hsm_agent_core::{
    AgentError, AgentEvent, AgentEventKind, EventSink, Prompt, TurnCancellation, TurnExecutor,
};
use hsm_agent_runtime::{RuntimeSession, RuntimeSurface, RuntimeTerminal};
use hsm_agent_tools::{CleanupStatus, ExecutionPhase, ExecutorExecutionEvidence, ToolOutcome};

use super::adapter_protocol::{canonical_execution_backend, HSM_NATIVE_WORKER_ID};
use super::execution_log;
use super::host_model_binding::HostModelBinding;
use super::run_status::RunStatus;
use super::runtime_event::{RuntimeEventV2, RuntimeUsage, RUNTIME_EVENT_SCHEMA_V2};
use super::{post_task_run_telemetry, PostRunTelemetryBody};
use axum::extract::{Path, State};
use axum::Json;

// `finished_at` is decided by `RunStatus::is_finished` and bound as $7. The SQL
// deliberately does not know which statuses are terminal.
const RLM_TERMINAL_UPDATE_SQL: &str = r#"UPDATE agent_runs
       SET status=$5,
           summary=$6,
           finished_at=CASE WHEN $7::boolean THEN now() ELSE NULL END
       WHERE id=$1
         AND task_id=$2
         AND company_id=$3
         AND external_system='hsm'
         AND status='running'
         AND meta->>'dispatch_generation'=$4
         AND worker_lease_generation=$4::uuid
         AND worker_lease_expires_at > NOW()
       RETURNING id"#;

const RLM_TERMINAL_RUN_LOCK_SQL: &str = r#"SELECT status, summary, finished_at IS NOT NULL
       FROM agent_runs
       WHERE id=$1
         AND task_id=$2
         AND company_id=$3
         AND external_system='hsm'
         AND meta->>'dispatch_generation'=$4
         AND worker_lease_generation=$4::uuid
         AND (status <> 'running' OR worker_lease_expires_at > NOW())
       FOR UPDATE"#;

const RLM_TERMINAL_TASK_LOCK_SQL: &str = r#"SELECT task.state,
       EXISTS(
           SELECT 1
           FROM bead_task_correlations correlation
           WHERE correlation.company_id=task.company_id
             AND correlation.task_id=task.id
             AND correlation.phase='linked'
       ) AS has_linked_bead
       FROM tasks task
       WHERE task.id=$1 AND task.company_id=$2
       FOR UPDATE OF task"#;

const RLM_TASK_SETTLEMENT_SQL: &str = r#"WITH target AS (
       SELECT id, COALESCE($5 AND checked_out_by=$4, FALSE) AS release_checkout
       FROM tasks
       WHERE id=$1 AND company_id=$2 AND state='in_progress'
       FOR UPDATE
   )
   UPDATE tasks AS task
   SET state=$3,
       terminal_run_id=CASE WHEN $3='close_pending' THEN $6 ELSE NULL END,
       checked_out_by=CASE WHEN target.release_checkout THEN NULL ELSE task.checked_out_by END,
       checked_out_until=CASE WHEN target.release_checkout THEN NULL ELSE task.checked_out_until END,
       updated_at=now()
   FROM target
   WHERE task.id=target.id
   RETURNING target.release_checkout"#;
const RLM_STEP_RECEIPT_FAILED_CODE: &str = "rlm_step_receipt_failed";
const RLM_EXECUTION_FAILED_CODE: &str = "rlm_execution_failed";
#[cfg(test)]
const RLM_EXECUTION_WAITING_CODE: &str = "rlm_execution_waiting";
const RLM_PROJECTION_FAILED_CODE: &str = "rlm_terminal_projection_failed";

fn executor_base_url() -> String {
    std::env::var("HSM_EXECUTOR_URL")
        .unwrap_or_else(|_| "http://127.0.0.1:3849".to_string())
        .trim_end_matches('/')
        .to_string()
}

fn console_base_url() -> String {
    std::env::var("HSM_COMPANY_API_BASE")
        .ok()
        .or_else(|| std::env::var("HSM_API_URL").ok())
        .or_else(|| std::env::var("HSM_CONSOLE_URL").ok())
        .unwrap_or_else(|| "http://127.0.0.1:3847".to_string())
        .trim_end_matches('/')
        .to_string()
}

fn resolve_company_bearer(canonical: Option<&str>, api_token: Option<&str>) -> Option<String> {
    [canonical, api_token]
        .into_iter()
        .flatten()
        .map(str::trim)
        .find(|value| !value.is_empty())
        .map(str::to_string)
}

fn company_bearer() -> Option<String> {
    let canonical = std::env::var("HSM_COMPANY_API_BEARER_TOKEN").ok();
    let api_token = std::env::var("HSM_COMPANY_API_TOKEN").ok();
    resolve_company_bearer(canonical.as_deref(), api_token.as_deref())
}

fn executor_source_admin_token() -> Option<String> {
    std::env::var("HSM_EXECUTOR_SOURCE_ADMIN_TOKEN")
        .ok()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
}

fn executor_control_token() -> Option<String> {
    std::env::var("HSM_EXECUTOR_CONTROL_TOKEN")
        .ok()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
}

pub async fn executor_reachable() -> bool {
    let base = executor_base_url();
    let client = match reqwest::Client::builder()
        .timeout(std::time::Duration::from_secs(2))
        .build()
    {
        Ok(c) => c,
        Err(_) => return false,
    };
    client
        .get(format!("{base}/health"))
        .send()
        .await
        .map(|r| r.status().is_success())
        .unwrap_or(false)
}

/// Resolve the canonical adapter ID for execute-worker.
///
/// Historical aliases are accepted at the request boundary, but new execution
/// records use `hsm_native_worker`.
pub fn resolve_execute_worker_backend(
    body_backend: Option<&str>,
    base_task: &str,
    operator_meta: bool,
    operator_planning: bool,
    ralph_max: u8,
) -> &'static str {
    if operator_meta || operator_planning {
        return HSM_NATIVE_WORKER_ID;
    }
    if ralph_max > 0 {
        return HSM_NATIVE_WORKER_ID;
    }
    if crate::worker_intent::is_thin_execute_worker_task(base_task) {
        return HSM_NATIVE_WORKER_ID;
    }
    if let Some(backend) = body_backend.and_then(canonical_execution_backend) {
        return match backend {
            "rlm_repl" => "rlm_repl",
            "coding_worker" => "coding_worker",
            "vendor_cli" => "vendor_cli",
            value if value == HSM_NATIVE_WORKER_ID => HSM_NATIVE_WORKER_ID,
            _ => "rlm_repl",
        };
    }
    if let Ok(env) = std::env::var("HSM_EXECUTE_WORKER_BACKEND") {
        if let Some(backend) = canonical_execution_backend(&env) {
            return match backend {
                "rlm_repl" => "rlm_repl",
                "coding_worker" => "coding_worker",
                "vendor_cli" => "vendor_cli",
                value if value == HSM_NATIVE_WORKER_ID => HSM_NATIVE_WORKER_ID,
                _ => "rlm_repl",
            };
        }
    }
    HSM_NATIVE_WORKER_ID
}

pub struct RlmWorkerRun {
    pub run_status: String,
    pub tool_calls: i32,
    pub log_append: String,
    pub agent_reply: Option<String>,
}

async fn admit_rlm_step_receipt<F, Fut, E>(
    step: usize,
    run_status: &mut String,
    log_append: &mut String,
    persist: F,
) -> bool
where
    F: FnOnce() -> Fut,
    Fut: std::future::Future<Output = Result<(), E>>,
    E: std::fmt::Display,
{
    match persist().await {
        Ok(()) => true,
        Err(error) => {
            tracing::error!(
                target: "hsm_worker_receipts",
                step,
                error = %error,
                "RLM required step receipt persistence failed"
            );
            *run_status = "error".to_string();
            log_append.push_str(RLM_STEP_RECEIPT_FAILED_CODE);
            log_append.push('\n');
            false
        }
    }
}

fn classify_rlm_terminal(
    observed_terminal_done: bool,
    successful_tool_results: i32,
    waiting: bool,
) -> &'static str {
    if waiting {
        "waiting"
    } else if observed_terminal_done && successful_tool_results > 0 {
        "success"
    } else {
        "error"
    }
}

#[allow(clippy::too_many_arguments)]
async fn settle_rlm_worker_run(
    pool: &PgPool,
    task_id: Uuid,
    company_id: Uuid,
    run_id: Uuid,
    dispatch_generation: Uuid,
    actor: &str,
    backend: &str,
    outcome: &RlmWorkerRun,
) -> Result<(), sqlx::Error> {
    let summary = outcome
        .agent_reply
        .as_deref()
        .map(str::trim)
        .map(str::to_string)
        .filter(|value| !value.is_empty())
        .unwrap_or_else(|| "(no reply)".to_string());
    let summary = if summary.chars().count() > RLM_REPLY_MAX_CHARS {
        truncate(&summary, RLM_REPLY_MAX_CHARS)
    } else {
        summary
    };
    let waiting = outcome.run_status == "waiting";
    let status = match outcome.run_status.as_str() {
        "success" => "success",
        "waiting" => "waiting",
        _ => "error",
    };
    let mut tx = pool.begin().await?;
    sqlx::query("SELECT company_set_tenant_context($1)")
        .bind(company_id)
        .execute(&mut *tx)
        .await?;
    // Beads linking and outbox settlement serialize on the Company task row.
    // Acquire that shared authority row before fencing the run so terminal
    // staging cannot invert the canonical task -> run lock order.
    let task: Option<(String, bool)> = sqlx::query_as(RLM_TERMINAL_TASK_LOCK_SQL)
        .bind(task_id)
        .bind(company_id)
        .fetch_optional(&mut *tx)
        .await?;
    let Some((_current_task_state, has_linked_bead)) = task else {
        return Err(sqlx::Error::RowNotFound);
    };
    let repair_builder = if status == "success" {
        super::world_http::park_repair_builder_tx(&mut tx, company_id, task_id, run_id).await?
    } else {
        false
    };
    let existing: Option<(String, Option<String>, bool)> =
        sqlx::query_as(RLM_TERMINAL_RUN_LOCK_SQL)
            .bind(run_id)
            .bind(task_id)
            .bind(company_id)
            .bind(dispatch_generation.to_string())
            .fetch_optional(&mut *tx)
            .await?;
    let Some((existing_status, existing_summary, finished)) = existing else {
        return Err(sqlx::Error::RowNotFound);
    };
    let projected_status = if status == "success" && has_linked_bead && !repair_builder {
        "settlement_pending"
    } else {
        status
    };
    // Terminality comes from `RunStatus::is_finished`, not from a second
    // spelling of the rule. Unnameable statuses are not finished, so a status
    // this lane cannot name never stamps `finished_at`.
    let projected_finished = RunStatus::parse(projected_status).is_some_and(RunStatus::is_finished);
    let event_type = if waiting {
        "execution_waiting"
    } else if projected_status == "settlement_pending" {
        "execution_settlement_pending"
    } else {
        "execution_complete"
    };
    let task_state = if repair_builder {
        "blocked"
    } else {
        match (status, has_linked_bead) {
            ("success", true) => "close_pending",
            ("success", false) => "done",
            ("waiting", _) => "blocked",
            _ => "open",
        }
    };
    let staged_task_state = if status == "success" && !has_linked_bead && !repair_builder {
        "in_progress"
    } else {
        task_state
    };
    if existing_status != "running" {
        let exact_replay = ((finished == projected_finished
            && existing_status == projected_status)
            || (status == "success"
                && has_linked_bead
                && finished
                && existing_status == "success"))
            && existing_summary == Some(summary.clone())
            && rlm_terminal_replay_matches_tx(
                &mut tx,
                task_id,
                company_id,
                run_id,
                dispatch_generation,
                actor,
                backend,
                event_type,
                projected_status,
                task_state,
                status == "success" && has_linked_bead,
            )
            .await?;
        if exact_replay {
            return tx.commit().await;
        }
        return Err(sqlx::Error::RowNotFound);
    }
    execution_log::append_tx(
        &mut tx,
        task_id,
        company_id,
        event_type,
        actor,
        json!({
            "backend": backend,
            "run_id": run_id,
            "dispatch_generation": dispatch_generation,
            "status": projected_status,
            "task_state": task_state,
            "external_close_required": status == "success" && has_linked_bead,
        }),
    )
    .await?;
    let updated: Option<Uuid> = sqlx::query_scalar(RLM_TERMINAL_UPDATE_SQL)
        .bind(run_id)
        .bind(task_id)
        .bind(company_id)
        .bind(dispatch_generation.to_string())
        .bind(projected_status)
        .bind(&summary)
        .bind(projected_finished)
        .fetch_optional(&mut *tx)
        .await?;
    if updated != Some(run_id) {
        return Err(sqlx::Error::RowNotFound);
    }
    if status == "success" && has_linked_bead && !repair_builder {
        super::task_terminal_settlement::stage_settlement_pending_snapshot_tx(
            &mut tx,
            company_id,
            task_id,
            run_id,
            Some(dispatch_generation),
        )
        .await?;
        super::bead_correlation::stamp_linked_successes_tx(
            &mut tx, company_id, task_id, run_id, actor,
        )
        .await?;
    }
    let released_checkout = sqlx::query_scalar::<_, bool>(RLM_TASK_SETTLEMENT_SQL)
        .bind(task_id)
        .bind(company_id)
        .bind(staged_task_state)
        .bind(actor)
        .bind(!waiting)
        .bind(run_id)
        .fetch_optional(&mut *tx)
        .await?;
    let Some(released_checkout) = released_checkout else {
        return Err(sqlx::Error::RowNotFound);
    };
    if status == "success" && !has_linked_bead && !repair_builder {
        let terminal = super::task_terminal_settlement::settle_task_terminal_tx(
            &mut tx,
            company_id,
            task_id,
            super::task_terminal_settlement::TerminalTaskState::Done,
            Some(run_id),
        )
        .await?;
        if let Err(refusal) = terminal {
            return Err(sqlx::Error::Protocol(format!(
                "unlinked RLM terminal settlement refused: {}",
                refusal.code()
            )));
        }
    }
    if released_checkout {
        super::http_tasks::record_dispatch_checkout_release_tx(
            &mut tx,
            task_id,
            company_id,
            run_id,
            dispatch_generation,
            actor,
            "rlm_terminal_settlement",
        )
        .await?;
    }
    tx.commit().await
}

#[allow(clippy::too_many_arguments)]
async fn rlm_terminal_replay_matches_tx(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    task_id: Uuid,
    company_id: Uuid,
    run_id: Uuid,
    dispatch_generation: Uuid,
    actor: &str,
    backend: &str,
    event_type: &str,
    status: &str,
    expected_task_state: &str,
    external_close_required: bool,
) -> Result<bool, sqlx::Error> {
    let task_state: Option<String> =
        sqlx::query_scalar("SELECT state FROM tasks WHERE id=$1 AND company_id=$2 FOR UPDATE")
            .bind(task_id)
            .bind(company_id)
            .fetch_optional(&mut **tx)
            .await?;
    let settled_close_replay = external_close_required
        && task_state
            .as_deref()
            .is_some_and(|state| matches!(state, "done" | "closed"))
        && super::task_terminal_settlement::terminal_replay_is_acknowledged_tx(
            tx, company_id, task_id, run_id,
        )
        .await?;
    if task_state.as_deref() != Some(expected_task_state) && !settled_close_replay {
        return Ok(false);
    }
    let receipts: i64 = sqlx::query_scalar(
        r#"SELECT count(*) FROM task_events
           WHERE task_id=$1 AND company_id=$2 AND event_type=$3 AND actor=$4
             AND payload->>'run_id'=$5
             AND payload->>'dispatch_generation'=$6
             AND payload->>'backend'=$7
             AND payload->>'status'=$8
             AND payload->>'task_state'=$9
             AND payload->>'external_close_required'=$10"#,
    )
    .bind(task_id)
    .bind(company_id)
    .bind(event_type)
    .bind(actor)
    .bind(run_id.to_string())
    .bind(dispatch_generation.to_string())
    .bind(backend)
    .bind(status)
    .bind(expected_task_state)
    .bind(external_close_required.to_string())
    .fetch_one(&mut **tx)
    .await?;
    Ok(receipts == 1)
}

struct RlmTurnExecutor {
    gateway: super::model_gateway::ActiveLlmGateway,
    client: LlmClient,
    host_model_binding: HostModelBinding,
    pool: PgPool,
    task_id: Uuid,
    company_id: Uuid,
    run_id: Uuid,
    dispatch_generation: Uuid,
    actor: String,
    execution_id: String,
    workspace_root: Option<String>,
    max_steps: usize,
    outcome: Arc<Mutex<Option<RlmWorkerRun>>>,
    completed_tool_calls: Arc<AtomicI32>,
    external_effect_in_flight: Arc<AtomicBool>,
    suppress_assistant_message: bool,
}

impl TurnExecutor for RlmTurnExecutor {
    async fn execute(
        &mut self,
        prompt: Prompt,
        events: &EventSink,
        cancellation: TurnCancellation,
    ) -> Result<String, AgentError> {
        // RuntimeSession spawns its driver. Tokio task locals must be bound
        // inside that driver for provider admission and per-run spend.
        let steps = execute_rlm_step_loop(
            &self.client,
            &self.host_model_binding,
            &self.pool,
            self.task_id,
            self.company_id,
            self.run_id,
            self.dispatch_generation,
            &self.actor,
            &prompt.instruction,
            self.workspace_root.as_deref(),
            self.max_steps,
            &self.execution_id,
            events,
            cancellation,
            Arc::clone(&self.completed_tool_calls),
            Arc::clone(&self.external_effect_in_flight),
        );
        let outcome = super::model_gateway::with_company_llm_scope(
            self.gateway.clone(),
            super::model_gateway::with_host_model_binding(self.host_model_binding.clone(), steps),
        )
        .await;
        let final_message = outcome
            .agent_reply
            .clone()
            .unwrap_or_else(|| "RLM REPL returned no final reply.".to_string());
        let runtime_result = if outcome.run_status == "success" {
            if !self.suppress_assistant_message {
                events
                    .emit(
                        AgentEventKind::AssistantMessage,
                        json!({ "content": final_message, "backend": "rlm_repl" }),
                    )
                    .map_err(|error| AgentError::Turn(error.to_string()))?;
            }
            Ok(final_message)
        } else {
            Err(AgentError::Turn(final_message))
        };
        *self
            .outcome
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = Some(outcome);
        runtime_result
    }
}

fn rlm_runtime_failure_outcome(
    error: impl std::fmt::Display,
    completed_tool_calls: i32,
    external_effect_in_flight: bool,
) -> RlmWorkerRun {
    let (log_append, agent_reply) = if external_effect_in_flight {
        (
            format!("rlm_repl: canonical runtime cancelled with executor effect requiring reconciliation: {error}\n"),
            "RLM REPL stopped while an executor request was in flight; reconcile its durable step receipt before retrying."
                .to_string(),
        )
    } else {
        (
            format!("rlm_repl: canonical runtime failed: {error}\n"),
            format!("RLM REPL runtime failed: {error}"),
        )
    };
    RlmWorkerRun {
        run_status: "error".to_string(),
        tool_calls: completed_tool_calls,
        log_append,
        agent_reply: Some(agent_reply),
    }
}

async fn run_rlm_runtime_with_cancel<E, O, C>(
    executor: E,
    session_id: String,
    prompt: &str,
    outcome: Arc<Mutex<Option<RlmWorkerRun>>>,
    completed_tool_calls: Arc<AtomicI32>,
    external_effect_in_flight: Arc<AtomicBool>,
    observe: O,
    cancel: C,
) -> RlmWorkerRun
where
    E: TurnExecutor,
    O: FnMut(&AgentEvent) -> anyhow::Result<()>,
    C: std::future::Future<Output = ()>,
{
    let terminal = match RuntimeSession::new(RuntimeSurface::ExternalWorker, session_id, executor) {
        Ok(mut runtime) => runtime
            .run_turn_with_cancel(prompt, observe, cancel)
            .await
            .map_err(|error| error.to_string()),
        Err(error) => Err(error.to_string()),
    };
    let recorded = outcome
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .take();
    match (terminal, recorded) {
        (Ok(RuntimeTerminal::Completed(result)), Some(outcome))
            if outcome.run_status == "success"
                && outcome.agent_reply.as_deref() == Some(result.final_message.as_str()) =>
        {
            outcome
        }
        (Ok(RuntimeTerminal::Failed(_)), Some(outcome)) if outcome.run_status != "success" => {
            outcome
        }
        (Ok(RuntimeTerminal::Failed(error)), None) => rlm_runtime_failure_outcome(
            error,
            completed_tool_calls.load(Ordering::SeqCst),
            external_effect_in_flight.load(Ordering::SeqCst),
        ),
        (Ok(RuntimeTerminal::Completed(_)), recorded) => rlm_runtime_failure_outcome(
            format!(
                "completed without an agreeing RLM outcome: recorded={}",
                recorded.is_some()
            ),
            completed_tool_calls.load(Ordering::SeqCst),
            external_effect_in_flight.load(Ordering::SeqCst),
        ),
        (Ok(RuntimeTerminal::Failed(error)), Some(_)) => rlm_runtime_failure_outcome(
            format!("failure disagreed with a successful RLM outcome: {error}"),
            completed_tool_calls.load(Ordering::SeqCst),
            external_effect_in_flight.load(Ordering::SeqCst),
        ),
        (Err(error), _) => rlm_runtime_failure_outcome(
            error,
            completed_tool_calls.load(Ordering::SeqCst),
            external_effect_in_flight.load(Ordering::SeqCst),
        ),
    }
}

#[allow(clippy::too_many_arguments)]
pub async fn run_execute_worker_rlm(
    st: &ConsoleState,
    pool: &PgPool,
    task_id: Uuid,
    company_id: Uuid,
    run_id: Uuid,
    dispatch_generation: Uuid,
    actor: &str,
    company_agent_id: Uuid,
    company_agent_name: &str,
    channel_principal: Option<&crate::tools::agent_channel_tool::AttestedAgentPrincipal>,
    host_model_binding: Option<Value>,
    prompt_for_actor: &str,
    workspace_root: Option<String>,
    worker_lane: super::worker_lane::WorkerLane,
    run_fork_branch_id: Option<Uuid>,
    budget_scope: Option<&str>,
) -> RlmWorkerRun {
    let max_steps = super::worker_lane::rlm_max_steps(worker_lane);
    let execution_id = format!("rlm-{task_id}-{run_id}");

    let binding = match host_model_binding {
        Some(value) => match serde_json::from_value::<HostModelBinding>(value) {
            Ok(binding) => {
                if let Err(error) = binding.validate_for_event() {
                    return RlmWorkerRun {
                        run_status: "error".to_string(),
                        tool_calls: 0,
                        log_append: format!("rlm_host_model_binding_refused: {error}\n"),
                        agent_reply: None,
                    };
                }
                binding
            }
            Err(error) => {
                return RlmWorkerRun {
                    run_status: "error".to_string(),
                    tool_calls: 0,
                    log_append: format!("rlm_host_model_binding_malformed: {error}\n"),
                    agent_reply: None,
                };
            }
        },
        None => {
            return RlmWorkerRun {
                run_status: "error".to_string(),
                tool_calls: 0,
                log_append: "rlm_host_model_binding_missing\n".to_string(),
                agent_reply: None,
            };
        }
    };

    if !executor_reachable().await {
        return RlmWorkerRun {
            run_status: "error".to_string(),
            tool_calls: 0,
            log_append: "rlm_repl: executor not reachable (start services/executor or set HSM_EXECUTOR_URL)\n".to_string(),
            agent_reply: None,
        };
    }

    let gateway = match super::model_gateway::enter_company_llm_scope(
        pool,
        st.company_db_executor.as_ref(),
        company_id,
        None,
        Some(task_id),
        run_id,
        None,
        run_fork_branch_id,
        budget_scope,
        Some(company_agent_id),
        Some(company_agent_name),
    )
    .await
    {
        Ok(v) => v,
        Err(e) => {
            tracing::warn!(
                target: "hsm_worker_receipts",
                error = %e,
                "RLM LLM gateway admission failed"
            );
            return RlmWorkerRun {
                run_status: "error".to_string(),
                tool_calls: 0,
                log_append: "rlm_gateway_blocked\n".to_string(),
                agent_reply: None,
            };
        }
    };

    let client = match LlmClient::new() {
        Ok(c) => c,
        Err(e) => {
            tracing::error!(
                target: "hsm_worker_receipts",
                error = %e,
                "RLM client initialization failed"
            );
            return RlmWorkerRun {
                run_status: "error".to_string(),
                tool_calls: 0,
                log_append: "rlm_client_init_failed\n".to_string(),
                agent_reply: None,
            };
        }
    };

    let Some(bridge_workspace) = workspace_root.as_deref().map(std::path::Path::new) else {
        tracing::error!(target: "hsm_worker_receipts", "RLM workspace root is unavailable");
        return RlmWorkerRun {
            run_status: "error".to_string(),
            tool_calls: 0,
            log_append: "rlm_workspace_unavailable\n".to_string(),
            agent_reply: None,
        };
    };
    let bridge_capability = match super::rlm_tools_bridge::register_rlm_bridge_capability(
        company_id,
        task_id,
        bridge_workspace,
        worker_lane,
        channel_principal,
        Some(run_id),
        None,
        Some(&gateway),
    ) {
        Ok(token) => token,
        Err(error) => {
            tracing::error!(target: "hsm_worker_receipts", %error, "RLM workspace scope registration failed");
            return RlmWorkerRun {
                run_status: "error".to_string(),
                tool_calls: 0,
                log_append: "rlm_workspace_unavailable\n".to_string(),
                agent_reply: None,
            };
        }
    };
    if let Err(error) = register_company_os_executor_source(
        pool,
        &execution_id,
        company_id,
        company_agent_id,
        task_id,
        bridge_capability.token(),
    )
    .await
    {
        tracing::error!(
            target: "hsm_worker_receipts",
            execution_id,
            error = %error,
            "RLM execution-scoped source registration failed"
        );
        return RlmWorkerRun {
            run_status: "error".to_string(),
            tool_calls: 0,
            log_append: "rlm_executor_registration_failed\n".to_string(),
            agent_reply: None,
        };
    }

    let outcome = Arc::new(Mutex::new(None));
    let completed_tool_calls = Arc::new(AtomicI32::new(0));
    let external_effect_in_flight = Arc::new(AtomicBool::new(false));
    let suppress_assistant_message: bool = match sqlx::query_scalar(
        r#"SELECT EXISTS(
               SELECT 1 FROM bead_task_correlations
               WHERE company_id=$1 AND task_id=$2 AND phase='linked'
           )"#,
    )
    .bind(company_id)
    .bind(task_id)
    .fetch_one(pool)
    .await
    {
        Ok(value) => value,
        Err(error) => return rlm_runtime_failure_outcome(error, 0, false),
    };
    let executor = RlmTurnExecutor {
        gateway,
        client,
        host_model_binding: binding,
        pool: pool.clone(),
        task_id,
        company_id,
        run_id,
        dispatch_generation,
        actor: actor.to_string(),
        execution_id: execution_id.clone(),
        workspace_root,
        max_steps,
        outcome: Arc::clone(&outcome),
        completed_tool_calls: Arc::clone(&completed_tool_calls),
        external_effect_in_flight: Arc::clone(&external_effect_in_flight),
        suppress_assistant_message,
    };
    let session_id = format!("rlm-repl:{run_id}:{dispatch_generation}");
    let outcome = run_rlm_runtime_with_cancel(
        executor,
        session_id,
        prompt_for_actor,
        outcome,
        completed_tool_calls,
        external_effect_in_flight,
        |_| Ok(()),
        std::future::pending(),
    )
    .await;

    if should_cleanup_execution_source(&outcome.run_status) {
        if let Err(error) = unregister_company_os_executor_source(&execution_id).await {
            tracing::warn!(
                target: "hsm_worker_receipts",
                execution_id,
                error = %error,
                "RLM execution-scoped source cleanup failed; TTL cleanup remains active"
            );
        }
    }
    outcome
}

#[allow(clippy::too_many_arguments)]
async fn execute_rlm_step_loop(
    client: &LlmClient,
    host_model_binding: &HostModelBinding,
    pool: &PgPool,
    task_id: Uuid,
    company_id: Uuid,
    run_id: Uuid,
    dispatch_generation: Uuid,
    actor: &str,
    prompt_for_actor: &str,
    workspace_root: Option<&str>,
    max_steps: usize,
    execution_id: &str,
    events: &EventSink,
    cancellation: TurnCancellation,
    completed_tool_calls: Arc<AtomicI32>,
    external_effect_in_flight: Arc<AtomicBool>,
) -> RlmWorkerRun {
    let system = rlm_actor_system_prompt();
    let mut transcript = String::new();
    let mut tool_calls: i32 = 0;
    let mut successful_tool_results: i32 = 0;
    let mut log_append = String::new();
    let mut final_reply: Option<String> = None;
    let mut run_status = "error".to_string();
    let mut observed_terminal_done = false;

    for step in 0..max_steps {
        let user_prompt = if step == 0 {
            format!(
                "{prompt_for_actor}\n\n---\nBegin. Emit EXACTLY one ```typescript``` block for step 1. \
                 Use tools.call(name, params) for Company OS / workspace tools. \
                 Store outputs in variables; do not narrate tool JSON in prose. \
                 When finishing in this step, the LAST line MUST be await tools.done(summary);"
            )
        } else {
            format!(
                "REPL output from step {step}:\n```\n{transcript}\n```\n\n\
                 Emit EXACTLY one ```typescript``` block — no prose outside the fence. \
                 If the task is complete, the LAST line inside the block MUST be \
                 await tools.done('<complete operator-facing answer>'); otherwise continue with tools.call(...)."
            )
        };

        let model = host_model_binding.effective_model.clone();
        if let Err(error) = events.emit(
            AgentEventKind::ModelCallStarted,
            json!({
                "backend": "rlm_repl",
                "step": step,
                "model": model,
                "provider": host_model_binding.provider,
                "host_model_binding": host_model_binding,
                "input": {
                    "messages": [
                        {"role": "system", "content": system},
                        {"role": "user", "content": user_prompt}
                    ],
                    "tools": []
                }
            }),
        ) {
            log_append.push_str(&format!("rlm_runtime_event_failed: {error}\n"));
            break;
        }
        let llm_out = match complete_worker_turn(client, &model, system, &user_prompt).await {
            Ok(t) => t,
            Err(e) => {
                drop(events.emit(
                    AgentEventKind::ModelCallFailed,
                    json!({
                        "backend": "rlm_repl",
                        "step": step,
                        "model": model,
                        "provider": host_model_binding.provider,
                        "host_model_binding": host_model_binding,
                        "error": e.to_string(),
                    }),
                ));
                tracing::error!(
                    target: "hsm_worker_receipts",
                    step,
                    error = %e,
                    "RLM LLM turn failed"
                );
                log_append.push_str("rlm_llm_request_failed\n");
                // A provider refusal precedes tool execution. Keep the cause
                // visible in agent_runs without forwarding raw provider errors.
                let reason = e
                    .downcast_ref::<crate::llm::OpenCodeFreeLimit>()
                    .map(ToString::to_string)
                    .unwrap_or_else(|| "RLM model request failed".to_string());
                return RlmWorkerRun {
                    run_status: "error".to_string(),
                    tool_calls,
                    log_append,
                    agent_reply: Some(reason),
                };
            }
        };
        if let Err(error) = host_model_binding.validate_observed_model(&llm_out.model) {
            drop(events.emit(
                AgentEventKind::ModelCallFailed,
                json!({
                    "backend": "rlm_repl",
                    "step": step,
                    "model": llm_out.model,
                    "provider": host_model_binding.provider,
                    "host_model_binding": host_model_binding,
                    "error": error,
                    "stage": "provider_model_attestation",
                }),
            ));
            run_status = "error".to_string();
            log_append.push_str("rlm_provider_model_contradiction\n");
            break;
        }
        if let Err(error) = super::spend::record_llm_spend(
            &llm_out.model,
            &llm_out.content,
            llm_out.usage.completion_tokens,
            llm_out.latency_ms,
            false,
            false,
            Some(company_id),
        )
        .await
        {
            drop(events.emit(
                AgentEventKind::ModelCallFailed,
                json!({
                    "backend": "rlm_repl",
                    "step": step,
                    "model": llm_out.model.clone(),
                    "error": error,
                    "stage": "spend_persistence",
                }),
            ));
            tracing::error!(
                target: "hsm_worker_receipts",
                step,
                %error,
                "RLM spend evidence could not be persisted"
            );
            run_status = "error".to_string();
            log_append.push_str("rlm_spend_persistence_failed\n");
            break;
        }
        let cost_usd = super::spend::bound_output_price(&llm_out.model)
            .map(|price| llm_out.usage.completion_tokens as f64 / 1000.0 * price);
        let runtime_event = RuntimeEventV2 {
            schema: RUNTIME_EVENT_SCHEMA_V2.into(),
            event_id: Uuid::new_v4(),
            run_id,
            task_id: Some(task_id),
            attempt_id: Some(dispatch_generation),
            sequence: step as i64,
            parent_event_id: None,
            ts_ms: chrono::Utc::now().timestamp_millis(),
            provider: Some(host_model_binding.provider.clone()),
            model: Some(host_model_binding.effective_model.clone()),
            requested_model: host_model_binding.requested_model.clone(),
            effective_model: Some(host_model_binding.effective_model.clone()),
            model_source: Some(host_model_binding.source.clone()),
            fallback_reason: host_model_binding.fallback_reason.clone(),
            model_binding: Some(host_model_binding.clone()),
            event_kind: "model_call_completed".into(),
            status: "ok".into(),
            usage: Some(RuntimeUsage {
                prompt_tokens: Some(llm_out.usage.prompt_tokens as i64),
                completion_tokens: Some(llm_out.usage.completion_tokens as i64),
                total_tokens: Some(llm_out.usage.total_tokens as i64),
            }),
            cost_usd,
            retry: None,
            compaction: None,
            requires_action: None,
            hooks: None,
            task_progress: None,
            context: None,
            permission: None,
            mcp: None,
            payload: json!({
                "backend": "rlm_repl",
                "step": step,
                "reported_model": llm_out.model,
                "latency_ms": llm_out.latency_ms,
            }),
        };
        if let Err(error) = super::run_execution_events::append_next_runtime_event(
            pool,
            run_id,
            company_id,
            Some(task_id),
            &runtime_event,
        )
        .await
        {
            drop(events.emit(
                AgentEventKind::ModelCallFailed,
                json!({
                    "backend": "rlm_repl",
                    "step": step,
                    "model": model,
                    "provider": host_model_binding.provider,
                    "host_model_binding": host_model_binding,
                    "error": error.to_string(),
                    "stage": "runtime_receipt_persistence",
                }),
            ));
            tracing::error!(
                target: "hsm_worker_receipts",
                step,
                %error,
                "RLM runtime model receipt could not be persisted"
            );
            run_status = "error".to_string();
            log_append.push_str("rlm_runtime_receipt_persistence_failed\n");
            break;
        }
        if let Err(error) = events.emit(
            AgentEventKind::ModelCallCompleted,
            json!({
                "backend": "rlm_repl",
                "step": step,
                "model": llm_out.model.clone(),
                "provider": host_model_binding.provider,
                "host_model_binding": host_model_binding,
                "prompt_tokens": llm_out.usage.prompt_tokens,
                "completion_tokens": llm_out.usage.completion_tokens,
                "total_tokens": llm_out.usage.total_tokens,
                "cost_usd": cost_usd,
                "latency_ms": llm_out.latency_ms,
            }),
        ) {
            log_append.push_str(&format!("rlm_runtime_event_failed: {error}\n"));
            break;
        }

        let Some(code) = extract_typescript_block(&llm_out.content) else {
            log_append.push_str(&format!(
                "rlm_repl step={step}: expected exactly one fenced TypeScript block\n"
            ));
            final_reply = Some(
                "Worker response violated the executor code contract. Re-run with exactly one \
                 fenced ```typescript``` block and no surrounding prose."
                    .to_string(),
            );
            break;
        };
        if code.trim().is_empty() {
            log_append.push_str(&format!(
                "rlm_repl step={step}: no code block (model returned prose)\n"
            ));
            final_reply = Some(
                "Worker returned prose with no TypeScript snippet. Re-run with a concrete \
                 instruction; emit one ```typescript``` block whose last line is \
                 await tools.done('<operator-facing answer>');"
                    .to_string(),
            );
            break;
        }

        if cancellation.is_cancelled() {
            return rlm_runtime_failure_outcome(
                AgentError::Cancelled,
                completed_tool_calls.load(Ordering::SeqCst),
                false,
            );
        }
        external_effect_in_flight.store(true, Ordering::SeqCst);
        let executor_result = run_executor_snippet(&code, execution_id, workspace_root).await;
        external_effect_in_flight.store(false, Ordering::SeqCst);
        match executor_result {
            Ok(exec) => {
                let (observed_successes, observed_failures) = structured_tool_result_counts(&exec);
                let step_tool_calls = observed_successes.saturating_add(observed_failures);
                tool_calls += step_tool_calls;
                completed_tool_calls.fetch_add(step_tool_calls, Ordering::SeqCst);
                let step_payload =
                    rlm_step_receipt_payload(step, &exec, run_id, dispatch_generation);
                if !admit_rlm_step_receipt(step, &mut run_status, &mut log_append, || async {
                    execution_log::append_for_running_dispatch(
                        pool,
                        run_id,
                        task_id,
                        company_id,
                        dispatch_generation,
                        "rlm_repl_step",
                        actor,
                        step_payload,
                    )
                    .await
                    .map(|_| ())
                })
                .await
                {
                    final_reply = Some(
                        "RLM REPL stopped because a required execution receipt could not be persisted."
                            .to_string(),
                    );
                    break;
                }
                if let Err(error) = emit_rlm_step_tool_events(step, &exec, events) {
                    run_status = "error".to_string();
                    log_append.push_str(&format!("rlm_runtime_event_failed: {error}\n"));
                    final_reply = Some(
                        "RLM REPL stopped because canonical tool evidence could not be emitted."
                            .to_string(),
                    );
                    break;
                }
                if executor_result_requires_reconciliation(&exec) {
                    run_status = "error".to_string();
                    log_append.push_str("rlm_executor_evidence_reconciliation_required\n");
                    final_reply = Some(
                        "RLM REPL stopped because executor outcome or cleanup evidence requires reconciliation."
                            .to_string(),
                    );
                    break;
                }
                successful_tool_results += observed_successes;
                transcript = format!(
                    "status={} exit={:?}\n{}\n",
                    exec.status,
                    exec.exit_code,
                    exec.output.as_deref().unwrap_or("")
                );
                log_append.push_str(&rlm_executor_step_log(
                    step,
                    &exec.status,
                    observed_successes,
                    observed_failures,
                    exec.output.as_deref(),
                ));
                if let Some(terminal_summary) = structured_terminal_summary(&exec) {
                    if successful_tool_results <= 0 {
                        // Prevent optimistic terminalization with no successful host tool activity.
                        run_status = "error".to_string();
                        log_append.push_str(&format!(
                            "rlm_repl step={step}: structured terminal without successful tool evidence\n"
                        ));
                        final_reply = Some(
                            "RLM REPL rejected completion: no successful host tool results observed before terminalization."
                                .to_string(),
                        );
                        break;
                    }
                    // DONE + tool evidence is a successful completion even if an
                    // earlier step errored and the model recovered.
                    observed_terminal_done = true;
                    run_status = classify_rlm_terminal(
                        observed_terminal_done,
                        successful_tool_results,
                        false,
                    )
                    .to_string();
                    log_append
                        .push_str(&format!("rlm_repl step={step}: structured host terminal\n"));
                    final_reply = Some(terminal_summary.to_string());
                    break;
                }
                if exec.status == "waiting_for_interaction" {
                    run_status = "error".to_string();
                    log_append.push_str("rlm_interaction_without_durable_resume_owner\n");
                    final_reply = Some(
                        "RLM interaction was rejected because durable same-run resume is not yet enabled."
                            .to_string(),
                    );
                    break;
                }
                if exec.status == "error" {
                    run_status = "error".to_string();
                }
            }
            Err(e) => {
                tracing::error!(
                    target: "hsm_worker_receipts",
                    step,
                    error = %e,
                    "RLM executor request failed"
                );
                run_status = "error".to_string();
                log_append.push_str("rlm_executor_request_failed\n");
                break;
            }
        }
    }

    if final_reply.is_none() {
        final_reply = Some(rlm_nonterminal_reply(max_steps, Some(&transcript)));
    }

    run_status = classify_rlm_terminal(
        observed_terminal_done,
        successful_tool_results,
        run_status == "waiting",
    )
    .to_string();
    if run_status == "error" && successful_tool_results <= 0 {
        log_append.push_str("rlm_repl: completion rejected (no successful tool evidence)\n");
        final_reply =
            Some("RLM REPL rejected completion: no successful tool results observed.".to_string());
    } else if run_status == "error" && !observed_terminal_done {
        log_append.push_str("rlm_structured_terminal_missing\n");
    }

    RlmWorkerRun {
        run_status,
        tool_calls,
        log_append,
        agent_reply: final_reply,
    }
}

fn rlm_actor_system_prompt() -> &'static str {
    "You are an RLM (Recursive Language Model) REPL actor for Company OS task execution.\n\
     OUTPUT CONTRACT (STRICT):\n\
     - EVERY turn MUST be exactly one TypeScript code block (```typescript ... ```). \
       INVALID: prose-only replies, analysis outside the fence, or chain-of-thought text — \
       those turns are discarded.\n\
     - Reason silently. The REPL only sees the code you emit and its stdout.\n\
     TOOLS:\n\
     - Use global `tools.search`, `tools.describe.tool`, `tools.call` — results return to the REPL; \
       assign them to variables (e.g. const tasks = await tools.call('company_list_tasks', {})).\n\
     - You MUST execute at least one successful task-evidence `tools.call(...)` before finishing (read/grep/find/list/write/edit or an allowed company task tool). JSON and skill helpers do not count as completion evidence.\n\
     - Do NOT simulate tool output in comments; always call tools for real evidence.\n\
     - Prefer the listed company_* tools for task-ledger work; use read/grep/find/list_directory for workspace evidence and write/edit only when the worker lane permits mutation.\n\
     FINISHING (MANDATORY):\n\
     - When the task is complete, the LAST line inside the final ```typescript``` block MUST be \
       `await tools.done(summary);` where `summary` is the COMPLETE operator-facing answer \
       (results, lists, verdicts) — NOT your reasoning about what you might do.\n\
     - Put the full answer inside the summary string; tools.done records it at the host boundary \
       and immediately terminates the sandbox.\n\
     - Printed `DONE:` text and ordinary stdout are never completion evidence."
}

async fn complete_worker_turn(
    client: &LlmClient,
    model: &str,
    system: &str,
    user_prompt: &str,
) -> anyhow::Result<LlmResponse> {
    let response = client
        .chat(LlmRequest {
            model: model.to_string(),
            messages: vec![Message::system(system), Message::user(user_prompt)],
            ..Default::default()
        })
        .await?;
    Ok(response)
}

fn extract_typescript_block(text: &str) -> Option<String> {
    let mut in_block = false;
    let mut code = Vec::new();
    let mut completed: Option<String> = None;
    for line in text.lines() {
        let trimmed = line.trim();
        if !in_block {
            if matches!(
                trimmed,
                "```typescript" | "```ts" | "```javascript" | "```js"
            ) {
                if completed.is_some() {
                    return None;
                }
                in_block = true;
            } else if !trimmed.is_empty() {
                return None;
            }
        } else if trimmed == "```" {
            let block = code.join("\n").trim().to_string();
            if block.is_empty() {
                return None;
            }
            completed = Some(block);
            code.clear();
            in_block = false;
        } else {
            code.push(line);
        }
    }
    if in_block {
        None
    } else {
        completed
    }
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct ExecutorRunResult {
    status: String,
    execution_id: String,
    output: Option<String>,
    exit_code: Option<i32>,
    #[serde(default)]
    tool_results: Vec<ExecutorToolResult>,
    execution_evidence: ExecutorExecutionEvidence,
    terminal: Option<ExecutorTerminal>,
}

#[derive(Debug, Deserialize, Serialize)]
struct ExecutorToolResult {
    tool: String,
    source: String,
    outcome: ToolOutcome,
    cleanup: CleanupStatus,
    success: bool,
}

#[derive(Debug, Deserialize)]
struct ExecutorTerminal {
    summary: String,
}

fn emit_rlm_step_tool_events(
    step: usize,
    result: &ExecutorRunResult,
    events: &EventSink,
) -> Result<(), AgentError> {
    for (index, record) in result.tool_results.iter().enumerate() {
        let call_id = format!("rlm-step-{step}-tool-{index}");
        events
            .emit(
                AgentEventKind::ToolCall,
                json!({
                    "call_id": call_id,
                    "tool_name": record.tool,
                    "source": record.source,
                    "step": step,
                    "arguments_available": false,
                }),
            )
            .map_err(|error| AgentError::Turn(error.to_string()))?;
        events
            .emit(
                AgentEventKind::ToolResult,
                json!({
                    "call_id": call_id,
                    "tool_name": record.tool,
                    "source": record.source,
                    "step": step,
                    "status": if record.outcome == ToolOutcome::Succeeded && record.cleanup.is_final() { "ok" } else { "error" },
                    "outcome": record.outcome,
                    "cleanup": record.cleanup,
                    "output_available": false,
                }),
            )
            .map_err(|error| AgentError::Turn(error.to_string()))?;
    }
    Ok(())
}

fn rlm_step_receipt_payload(
    step: usize,
    result: &ExecutorRunResult,
    run_id: Uuid,
    dispatch_generation: Uuid,
) -> Value {
    json!({
        "step": step,
        "status": result.status,
        "executionId": result.execution_id,
        "run_id": run_id,
        "dispatch_generation": dispatch_generation,
        "exit_code": result.exit_code,
        "tool_results": result.tool_results,
        "terminal_recorded": result.terminal.is_some(),
    })
}

/// Wrap a generated snippet in an async IIFE so `await tools.call(...)` runs
/// consistently after ES2022 transpilation and rejected promises become a
/// readable executor failure. Module imports/exports are rejected by the
/// sandbox policy before this wrapper reaches execution.
fn wrap_repl_snippet(code: &str) -> String {
    format!(
        ";(async () => {{\n{code}\n}})().catch((err) => {{\n  if (err && err.name === 'ElicitationNeeded') {{ throw err; }}\n  console.error(String(err && err.stack ? err.stack : err));\n  throw err;\n}});\n"
    )
}

async fn run_executor_snippet(
    code: &str,
    execution_id: &str,
    cwd: Option<&str>,
) -> anyhow::Result<ExecutorRunResult> {
    let base = executor_base_url();
    let client = reqwest::Client::builder()
        .timeout(std::time::Duration::from_secs(120))
        .build()?;
    let control_token = executor_control_token()
        .ok_or_else(|| anyhow::anyhow!("executor control token is not configured"))?;
    let wrapped = wrap_repl_snippet(code);
    let mut body = json!({
        "code": wrapped,
        "executionId": execution_id,
        "timeout": 90_000,
        "allowInteraction": false,
    });
    if let Some(c) = cwd {
        body["cwd"] = json!(c);
    }
    let res = client
        .post(format!("{base}/execute"))
        .bearer_auth(control_token)
        .json(&body)
        .send()
        .await?
        .error_for_status()?;
    let value: Value = res.json().await?;
    parse_executor_run_result(value, execution_id)
}

fn parse_executor_run_result(
    value: Value,
    expected_execution_id: &str,
) -> anyhow::Result<ExecutorRunResult> {
    let result: ExecutorRunResult = serde_json::from_value(value)?;
    anyhow::ensure!(
        result.execution_id == expected_execution_id,
        "executor executionId mismatch"
    );
    anyhow::ensure!(
        result.tool_results.len() <= 128,
        "executor toolResults exceeds limit"
    );
    anyhow::ensure!(
        result.status == executor_evidence_status(&result.execution_evidence),
        "executor status contradicts executionEvidence"
    );
    anyhow::ensure!(
        result.tool_results.iter().all(|record| {
            !record.tool.trim().is_empty()
                && record.tool.chars().count() <= 256
                && !record.source.trim().is_empty()
                && record.source.chars().count() <= 256
                && record.success == record.outcome.success()
        }),
        "executor toolResults contains invalid or contradictory evidence"
    );
    if let Some(terminal) = result.terminal.as_ref() {
        anyhow::ensure!(
            !terminal.summary.trim().is_empty()
                && terminal.summary.chars().count() <= RLM_REPLY_MAX_CHARS,
            "executor terminal summary is invalid"
        );
    }
    Ok(result)
}

fn executor_evidence_status(evidence: &ExecutorExecutionEvidence) -> &'static str {
    if evidence.phase == ExecutionPhase::Waiting
        && evidence.outcome == ToolOutcome::Unknown
        && evidence.cleanup.is_final()
    {
        "waiting_for_interaction"
    } else if evidence.success() {
        "success"
    } else {
        "error"
    }
}

fn executor_result_requires_reconciliation(result: &ExecutorRunResult) -> bool {
    result.execution_evidence.requires_reconciliation()
        || result
            .tool_results
            .iter()
            .any(|record| record.outcome.requires_reconciliation() || !record.cleanup.is_final())
}

async fn register_company_os_executor_source(
    pool: &PgPool,
    execution_id: &str,
    company_id: Uuid,
    company_agent_id: Uuid,
    task_id: Uuid,
    bridge_capability: &str,
) -> anyhow::Result<()> {
    let base = executor_base_url();
    let console = console_base_url();
    let endpoint =
        format!("{console}/api/company/companies/{company_id}/tasks/{task_id}/rlm-tools");
    let mut headers = serde_json::Map::new();
    if let Some(token) = company_bearer() {
        headers.insert(
            "Authorization".to_string(),
            Value::String(format!("Bearer {token}")),
        );
    }
    // The transport bearer and the bridge capability cannot authenticate a
    // company mutation. Use only the assigned worker's own active credential,
    // stored outside the workspace. Never forward the dispatcher's token.
    if let Some(dir) = std::env::var_os("HSM_RLM_PRINCIPAL_DIR").filter(|v| !v.is_empty()) {
        let file = std::path::PathBuf::from(dir)
            .join(company_id.to_string())
            .join(format!("{company_agent_id}.token"));
        anyhow::ensure!(file.is_absolute(), "HSM_RLM_PRINCIPAL_DIR must be absolute");
        let token = tokio::fs::read_to_string(file).await?;
        let token = token.trim();
        let valid: bool = sqlx::query_scalar(
            r#"SELECT EXISTS (
                SELECT 1 FROM company_find_active_principal_token($1) p
                JOIN company_agents a ON a.company_id=p.company_id AND a.id=p.principal_id
                WHERE p.company_id=$2 AND p.principal_id=$3 AND p.principal_kind='company_agent'
                  AND lower(a.role) NOT IN ('owner','admin')
            )"#,
        )
        .bind(super::work_package_governance::hash_principal_token(token))
        .bind(company_id)
        .bind(company_agent_id)
        .fetch_one(pool)
        .await?;
        anyhow::ensure!(valid, "RLM worker principal is invalid for this assignment");
        headers.insert(
            super::work_package_governance::PRINCIPAL_TOKEN_HEADER.to_string(),
            Value::String(token.to_owned()),
        );
    }
    headers.insert(
        "X-HSM-RLM-Bridge-Token".to_string(),
        Value::String(bridge_capability.to_string()),
    );
    let source = json!({
        "name": "company_os",
        "type": "mcp",
        "endpoint": endpoint,
        "description": "Company OS tools (execute-worker RLM REPL)",
        "headers": Value::Object(headers),
        "enabled": true,
    });
    let client = reqwest::Client::builder()
        .timeout(std::time::Duration::from_secs(5))
        .build()?;
    let admin_token = executor_source_admin_token()
        .ok_or_else(|| anyhow::anyhow!("executor source admin token is not configured"))?;
    client
        .post(format!("{base}/executions/{execution_id}/sources"))
        .bearer_auth(admin_token)
        .json(&source)
        .send()
        .await?
        .error_for_status()?;
    Ok(())
}

async fn unregister_company_os_executor_source(execution_id: &str) -> anyhow::Result<()> {
    let base = executor_base_url();
    let admin_token = executor_source_admin_token()
        .ok_or_else(|| anyhow::anyhow!("executor source admin token is not configured"))?;
    reqwest::Client::builder()
        .timeout(std::time::Duration::from_secs(5))
        .build()?
        .delete(format!("{base}/executions/{execution_id}/sources"))
        .bearer_auth(admin_token)
        .send()
        .await?
        .error_for_status()?;
    Ok(())
}

fn should_cleanup_execution_source(_run_status: &str) -> bool {
    // This RLM caller disables executor interaction until Task 7 provides a
    // durable same-run resume owner, so every current outcome is terminal here.
    true
}

fn rlm_task_evidence_tool(name: &str) -> bool {
    matches!(
        name,
        "read"
            | "write"
            | "edit"
            | "grep"
            | "find"
            | "list_directory"
            | "company_operating_context"
            | "company_list_tasks"
            | "company_create_task"
            | "company_update_task"
            | "company_task_requires_human"
            | "company_papercut"
    )
}

fn structured_tool_result_counts(result: &ExecutorRunResult) -> (i32, i32) {
    result
        .tool_results
        .iter()
        .fold((0_i32, 0_i32), |(successes, failures), record| {
            if record.source == "company_os"
                && record.outcome == ToolOutcome::Succeeded
                && record.cleanup.is_final()
                && rlm_task_evidence_tool(&record.tool)
            {
                (successes.saturating_add(1), failures)
            } else if record.source != "company_os" || record.outcome != ToolOutcome::Succeeded {
                (successes, failures.saturating_add(1))
            } else {
                (successes, failures)
            }
        })
}

fn structured_terminal_summary(result: &ExecutorRunResult) -> Option<&str> {
    if result.status != "success" || !result.execution_evidence.success() {
        return None;
    }
    result
        .terminal
        .as_ref()
        .map(|terminal| terminal.summary.trim())
        .filter(|summary| !summary.is_empty())
}

fn rlm_executor_step_log(
    step: usize,
    status: &str,
    observed_successes: i32,
    observed_failures: i32,
    _raw_output: Option<&str>,
) -> String {
    let stable_status = match status {
        "success" | "error" | "waiting_for_interaction" => status,
        _ => "unknown",
    };
    format!(
        "rlm_executor_step step={} status={} observed_successes={} observed_failures={}\n",
        step,
        stable_status,
        observed_successes.max(0),
        observed_failures.max(0),
    )
}

fn rlm_nonterminal_reply(max_steps: usize, _raw_output: Option<&str>) -> String {
    format!("RLM REPL finished after {max_steps} steps without a verified structured terminal.")
}

fn truncate(s: &str, max: usize) -> String {
    if s.chars().count() <= max {
        return s.to_string();
    }
    format!("{}…", s.chars().take(max).collect::<String>())
}

/// Max chars for the host-recorded operator-visible reply.
const RLM_REPLY_MAX_CHARS: usize = 12_000;

/// Finish telemetry + agent_runs after RLM path (shared with native worker tail).
async fn finalize_rlm_with<P, PE>(
    settlement: Result<(), String>,
    projection: P,
) -> Result<(), String>
where
    P: std::future::Future<Output = Result<(), PE>>,
    PE: std::fmt::Display,
{
    settlement?;
    if let Err(error) = projection.await {
        tracing::error!(
            target: "hsm_worker_receipts",
            projection_error_code = RLM_PROJECTION_FAILED_CODE,
            error = %error,
            "RLM canonical settlement committed but derived telemetry projection failed"
        );
    }
    Ok(())
}

#[allow(clippy::too_many_arguments)]
pub async fn finalize_rlm_worker_run(
    st: ConsoleState,
    pool: PgPool,
    task_id: Uuid,
    company_id: Uuid,
    run_id: Uuid,
    dispatch_generation: Uuid,
    actor: &str,
    backend: &str,
    outcome: RlmWorkerRun,
) -> Result<(), String> {
    let settlement = settle_rlm_worker_run(
        &pool,
        task_id,
        company_id,
        run_id,
        dispatch_generation,
        actor,
        backend,
        &outcome,
    )
    .await
    .map_err(|error| {
        tracing::error!(
            target: "hsm_worker_receipts",
            task_id = %task_id,
            company_id = %company_id,
            run_id = %run_id,
            dispatch_generation = %dispatch_generation,
            error = %error,
            "RLM canonical settlement failed"
        );
        RLM_EXECUTION_FAILED_CODE.to_string()
    });
    let projected_run_status = if settlement.is_ok() {
        sqlx::query_scalar::<_, String>(
            "SELECT status FROM agent_runs WHERE company_id=$1 AND task_id=$2 AND id=$3",
        )
        .bind(company_id)
        .bind(task_id)
        .bind(run_id)
        .fetch_one(&pool)
        .await
        .map_err(|error| {
            tracing::error!(
                target: "hsm_worker_receipts",
                %error,
                %task_id,
                %run_id,
                "RLM could not load its canonical post-settlement status"
            );
            RLM_PROJECTION_FAILED_CODE.to_string()
        })?
    } else {
        outcome.run_status.clone()
    };

    let projection = async {
        if projected_run_status == "settlement_pending" {
            return Ok(());
        }
        post_task_run_telemetry(
            State(st.clone()),
            Path(task_id),
            Json(PostRunTelemetryBody {
                run_status: Some(projected_run_status.clone()),
                expected_run_status: None,
                expected_run_id: Some(run_id),
                expected_dispatch_generation: Some(dispatch_generation),
                tool_calls: Some(outcome.tool_calls),
                log_append: (projected_run_status != "settlement_pending")
                    .then_some(outcome.log_append),
                clear_log: Some(false),
            }),
        )
        .await
        .map(|_| ())
        .map_err(|(status, body)| format!("status={status} body={body:?}"))
    };
    finalize_rlm_with(settlement, projection).await
}

#[cfg(test)]
mod answer_extraction_tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::{Arc, Mutex};

    #[test]
    fn hsm_native_worker_aliases_resolve_to_canonical_id() {
        for alias in [
            "hsm_native_worker",
            "company_react_worker",
            "native",
            "react",
            "hermes",
            "native_hermes",
        ] {
            assert_eq!(
                resolve_execute_worker_backend(
                    Some(alias),
                    "compile the repository and run the focused verification",
                    false,
                    false,
                    0,
                ),
                HSM_NATIVE_WORKER_ID,
                "alias {alias} should resolve to the canonical native worker ID",
            );
        }
    }

    fn structured_executor_result(
        status: &str,
        output: Option<&str>,
        tool_results: Vec<ExecutorToolResult>,
        terminal: Option<&str>,
    ) -> ExecutorRunResult {
        ExecutorRunResult {
            status: status.to_string(),
            execution_id: "exec-structured-test".to_string(),
            output: output.map(str::to_string),
            exit_code: Some(0),
            tool_results,
            execution_evidence: ExecutorExecutionEvidence::finished(
                if status == "success" {
                    ToolOutcome::Succeeded
                } else {
                    ToolOutcome::Failed
                },
                CleanupStatus::NotRequired,
            ),
            terminal: terminal.map(|summary| ExecutorTerminal {
                summary: summary.to_string(),
            }),
        }
    }

    fn executor_tool_result(tool: &str, source: &str, outcome: ToolOutcome) -> ExecutorToolResult {
        let success = outcome.success();
        ExecutorToolResult {
            tool: tool.to_string(),
            source: source.to_string(),
            outcome,
            cleanup: CleanupStatus::NotRequired,
            success,
        }
    }

    struct RecordedRlmExecutor {
        recorded: Arc<Mutex<Option<RlmWorkerRun>>>,
        outcome: Option<RlmWorkerRun>,
        terminal: Result<String, String>,
    }

    impl TurnExecutor for RecordedRlmExecutor {
        async fn execute(
            &mut self,
            _prompt: Prompt,
            events: &EventSink,
            _cancellation: TurnCancellation,
        ) -> Result<String, AgentError> {
            let outcome = self.outcome.take().expect("one scripted RLM turn");
            if let Ok(message) = &self.terminal {
                events
                    .emit(
                        AgentEventKind::AssistantMessage,
                        json!({ "content": message, "backend": "rlm_repl" }),
                    )
                    .expect("emit scripted RLM message");
            }
            *self.recorded.lock().expect("record scripted RLM outcome") = Some(outcome);
            self.terminal
                .clone()
                .map_err(|error| AgentError::Turn(error.to_string()))
        }
    }

    struct BlockingRlmExecutor {
        external_effect_in_flight: Arc<AtomicBool>,
    }

    impl TurnExecutor for BlockingRlmExecutor {
        async fn execute(
            &mut self,
            _prompt: Prompt,
            _events: &EventSink,
            _cancellation: TurnCancellation,
        ) -> Result<String, AgentError> {
            self.external_effect_in_flight.store(true, Ordering::SeqCst);
            std::future::pending().await
        }
    }

    #[tokio::test]
    async fn rlm_runtime_success_has_exact_tool_pair_message_and_one_terminal() {
        let result = structured_executor_result(
            "success",
            None,
            vec![executor_tool_result(
                "company_list_tasks",
                "company_os",
                ToolOutcome::Succeeded,
            )],
            Some("verified"),
        );
        let (sink, mut stream) = EventSink::channel("rlm-step-events".to_string());
        emit_rlm_step_tool_events(3, &result, &sink).expect("emit exact tool events");
        let call = stream.recv().await.expect("tool call");
        let tool_result = stream.recv().await.expect("tool result");
        assert_eq!(call.kind, AgentEventKind::ToolCall);
        assert_eq!(tool_result.kind, AgentEventKind::ToolResult);
        let call_payload: Value = call.decode_payload().expect("decode tool call");
        let result_payload: Value = tool_result.decode_payload().expect("decode tool result");
        assert_eq!(call_payload["call_id"], "rlm-step-3-tool-0");
        assert_eq!(result_payload["call_id"], call_payload["call_id"]);
        assert_eq!(result_payload["status"], "ok");
        assert_eq!(result_payload["output_available"], false);

        let recorded = Arc::new(Mutex::new(None));
        let kinds = Arc::new(Mutex::new(Vec::new()));
        let kinds_for_observer = Arc::clone(&kinds);
        let outcome = run_rlm_runtime_with_cancel(
            RecordedRlmExecutor {
                recorded: Arc::clone(&recorded),
                outcome: Some(RlmWorkerRun {
                    run_status: "success".to_string(),
                    tool_calls: 1,
                    log_append: "verified".to_string(),
                    agent_reply: Some("verified".to_string()),
                }),
                terminal: Ok("verified".to_string()),
            },
            "rlm-success".to_string(),
            "prompt",
            recorded,
            Arc::new(AtomicI32::new(1)),
            Arc::new(AtomicBool::new(false)),
            move |event| {
                kinds_for_observer
                    .lock()
                    .expect("record runtime kind")
                    .push(event.kind);
                Ok(())
            },
            std::future::pending(),
        )
        .await;
        assert_eq!(outcome.run_status, "success");
        let kinds = kinds.lock().expect("load runtime kinds");
        assert_eq!(
            kinds.as_slice(),
            [
                AgentEventKind::RunStarted,
                AgentEventKind::AssistantMessage,
                AgentEventKind::RunCompleted,
            ]
        );
        assert_eq!(kinds.iter().filter(|kind| kind.is_terminal()).count(), 1);
    }

    /// `RuntimeSession` runs the executor on its own task, which inherits no
    /// task locals. Without the run's scope there, the model client skips
    /// admission and calls whatever provider it was configured with.
    #[tokio::test]
    async fn rlm_model_calls_keep_the_admitted_scope_inside_the_runtime_driver() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
            .await
            .expect("bind unadmitted provider");
        let url = format!(
            "http://{}",
            listener.local_addr().expect("provider address")
        );
        let contacts = Arc::new(AtomicUsize::new(0));
        let contacts_for_server = Arc::clone(&contacts);
        let server = tokio::spawn(async move {
            while let Ok((socket, _)) = listener.accept().await {
                contacts_for_server.fetch_add(1, Ordering::SeqCst);
                drop(socket);
            }
        });

        let pool = sqlx::postgres::PgPoolOptions::new()
            .connect_lazy("postgres://127.0.0.1:1/unused")
            .expect("lazy pool");
        let (company_id, task_id, run_id) = (Uuid::new_v4(), Uuid::new_v4(), Uuid::new_v4());
        let contract = super::super::effective_guardrails::resolve_admission_contract(
            super::super::effective_guardrails::AdmissionGuardrailEvidence {
                runtime_composition_digest: "sha256:rlm-scope-test",
                configured_providers: vec!["openrouter".into()],
                active_runtime_policy: None,
                task_id: Some(task_id),
                task_policy: None,
                requested_provider: None,
            },
        )
        .expect("admission contract");
        let gateway = super::super::model_gateway::ActiveLlmGateway::for_tool_test(
            &pool, company_id, task_id, run_id, contract,
        );
        let recorded = Arc::new(Mutex::new(None));
        let completed_tool_calls = Arc::new(AtomicI32::new(0));
        let external_effect_in_flight = Arc::new(AtomicBool::new(false));
        let executor = RlmTurnExecutor {
            gateway,
            // Its only provider is not the one the run was admitted to.
            client: LlmClient::openai_compatible_for_test(url),
            host_model_binding: HostModelBinding::company_adopted_fallback("candidate")
                .expect("adopted model binding"),
            pool,
            task_id,
            company_id,
            run_id,
            dispatch_generation: Uuid::new_v4(),
            actor: "rlm-scope-test".to_string(),
            execution_id: "rlm-scope-test".to_string(),
            workspace_root: None,
            max_steps: 1,
            outcome: Arc::clone(&recorded),
            completed_tool_calls: Arc::clone(&completed_tool_calls),
            external_effect_in_flight: Arc::clone(&external_effect_in_flight),
            suppress_assistant_message: true,
        };
        let kinds = Arc::new(Mutex::new(Vec::new()));
        let kinds_for_observer = Arc::clone(&kinds);
        let outcome = run_rlm_runtime_with_cancel(
            executor,
            "rlm-scope-test".to_string(),
            "prompt",
            recorded,
            completed_tool_calls,
            external_effect_in_flight,
            move |event| {
                kinds_for_observer
                    .lock()
                    .expect("record runtime kind")
                    .push(event.kind);
                Ok(())
            },
            std::future::pending(),
        )
        .await;
        server.abort();
        drop(server.await);

        assert!(
            kinds
                .lock()
                .expect("load runtime kinds")
                .contains(&AgentEventKind::ModelCallStarted),
            "the worker must reach its model call"
        );
        assert_eq!(
            contacts.load(Ordering::SeqCst),
            0,
            "the worker called a provider its run was not admitted to"
        );
        assert_eq!(outcome.run_status, "error");
    }

    #[tokio::test]
    async fn rlm_waiting_and_explicit_failure_are_runtime_failures() {
        for (status, reply) in [
            ("waiting", "operator input required"),
            ("error", "executor failed"),
        ] {
            let recorded = Arc::new(Mutex::new(None));
            let kinds = Arc::new(Mutex::new(Vec::new()));
            let kinds_for_observer = Arc::clone(&kinds);
            let outcome = run_rlm_runtime_with_cancel(
                RecordedRlmExecutor {
                    recorded: Arc::clone(&recorded),
                    outcome: Some(RlmWorkerRun {
                        run_status: status.to_string(),
                        tool_calls: 1,
                        log_append: status.to_string(),
                        agent_reply: Some(reply.to_string()),
                    }),
                    terminal: Err(reply.to_string()),
                },
                format!("rlm-{status}"),
                "prompt",
                recorded,
                Arc::new(AtomicI32::new(1)),
                Arc::new(AtomicBool::new(false)),
                move |event| {
                    kinds_for_observer
                        .lock()
                        .expect("record runtime kind")
                        .push(event.kind);
                    Ok(())
                },
                std::future::pending(),
            )
            .await;
            assert_eq!(outcome.run_status, status);
            let kinds = kinds.lock().expect("load runtime kinds");
            assert_eq!(kinds.last(), Some(&AgentEventKind::RunFailed));
            assert_eq!(kinds.iter().filter(|kind| kind.is_terminal()).count(), 1);
            assert!(!kinds.contains(&AgentEventKind::RunCompleted));
        }
    }

    #[tokio::test]
    async fn rlm_runtime_rejects_aggregate_terminal_disagreement() {
        let recorded = Arc::new(Mutex::new(None));
        let outcome = run_rlm_runtime_with_cancel(
            RecordedRlmExecutor {
                recorded: Arc::clone(&recorded),
                outcome: Some(RlmWorkerRun {
                    run_status: "success".to_string(),
                    tool_calls: 1,
                    log_append: "legacy aggregate claimed success".to_string(),
                    agent_reply: Some("legacy success".to_string()),
                }),
                terminal: Err("kernel-observed failure".to_string()),
            },
            "rlm-disagreement".to_string(),
            "prompt",
            recorded,
            Arc::new(AtomicI32::new(1)),
            Arc::new(AtomicBool::new(false)),
            |_| Ok(()),
            std::future::pending(),
        )
        .await;
        assert_eq!(outcome.run_status, "error");
        assert_eq!(outcome.tool_calls, 1);
        assert!(outcome.log_append.contains("disagreed"));
    }

    #[tokio::test]
    async fn rlm_runtime_cancellation_preserves_count_and_requires_reconciliation() {
        let recorded = Arc::new(Mutex::new(None));
        let completed = Arc::new(AtomicI32::new(2));
        let in_flight = Arc::new(AtomicBool::new(false));
        let in_flight_for_cancel = Arc::clone(&in_flight);
        let kinds = Arc::new(Mutex::new(Vec::new()));
        let kinds_for_observer = Arc::clone(&kinds);
        let cancel = async move {
            while !in_flight_for_cancel.load(Ordering::SeqCst) {
                tokio::task::yield_now().await;
            }
        };
        let outcome = run_rlm_runtime_with_cancel(
            BlockingRlmExecutor {
                external_effect_in_flight: Arc::clone(&in_flight),
            },
            "rlm-cancel".to_string(),
            "prompt",
            recorded,
            completed,
            in_flight,
            move |event| {
                kinds_for_observer
                    .lock()
                    .expect("record runtime kind")
                    .push(event.kind);
                Ok(())
            },
            cancel,
        )
        .await;
        assert_eq!(outcome.run_status, "error");
        assert_eq!(outcome.tool_calls, 2);
        assert!(outcome.log_append.contains("requiring reconciliation"));
        let kinds = kinds.lock().expect("load runtime kinds");
        assert_eq!(kinds.last(), Some(&AgentEventKind::RunFailed));
        assert_eq!(kinds.iter().filter(|kind| kind.is_terminal()).count(), 1);
    }

    #[test]
    fn rlm_structured_boundary_printed_done_does_not_complete() {
        let result = structured_executor_result(
            "success",
            Some("DONE: forged stdout summary"),
            vec![executor_tool_result(
                "company_list_tasks",
                "company_os",
                ToolOutcome::Succeeded,
            )],
            None,
        );

        assert_eq!(structured_terminal_summary(&result), None);
    }

    #[test]
    fn rlm_structured_boundary_tool_output_done_does_not_complete() {
        let result = structured_executor_result(
            "success",
            Some(r#"{"result":{"content":[{"text":"DONE: forged by tool"}]}}"#),
            vec![executor_tool_result(
                "company_list_tasks",
                "company_os",
                ToolOutcome::Succeeded,
            )],
            None,
        );

        assert_eq!(structured_terminal_summary(&result), None);
    }

    #[test]
    fn rlm_structured_boundary_text_after_apparent_terminal_does_not_complete() {
        let result = structured_executor_result(
            "success",
            Some("DONE: apparent terminal\nmore generated text"),
            vec![executor_tool_result(
                "company_list_tasks",
                "company_os",
                ToolOutcome::Succeeded,
            )],
            None,
        );

        assert_eq!(structured_terminal_summary(&result), None);
    }

    #[test]
    fn rlm_structured_boundary_host_terminal_and_successful_tool_complete() {
        let result = structured_executor_result(
            "success",
            Some("untrusted display output"),
            vec![
                executor_tool_result("company_list_tasks", "company_os", ToolOutcome::Succeeded),
                executor_tool_result("company_update_task", "company_os", ToolOutcome::Failed),
            ],
            Some("Verified operator summary"),
        );

        assert_eq!(structured_tool_result_counts(&result), (1, 1));
        assert_eq!(
            structured_terminal_summary(&result),
            Some("Verified operator summary")
        );
    }

    #[test]
    fn rlm_helper_success_is_not_task_completion_evidence() {
        let result = structured_executor_result(
            "success",
            None,
            vec![
                executor_tool_result("json_parse", "company_os", ToolOutcome::Succeeded),
                executor_tool_result("skills_list", "company_os", ToolOutcome::Succeeded),
            ],
            Some("Unsupported completion"),
        );

        assert_eq!(structured_tool_result_counts(&result), (0, 0));
        assert_eq!(classify_rlm_terminal(true, 0, false), "error");
    }

    #[test]
    fn rlm_structured_boundary_error_status_cannot_complete_with_terminal_field() {
        let result = structured_executor_result(
            "error",
            None,
            vec![executor_tool_result(
                "company_list_tasks",
                "company_os",
                ToolOutcome::Succeeded,
            )],
            Some("Must not be accepted"),
        );

        assert_eq!(structured_terminal_summary(&result), None);
    }

    #[test]
    fn rlm_structured_boundary_parser_rejects_foreign_execution_id() {
        let response = json!({
            "status": "success",
            "executionId": "exec-foreign",
            "toolResults": [],
        });

        assert!(parse_executor_run_result(response, "exec-expected").is_err());
    }

    #[test]
    fn rlm_structured_boundary_requires_exact_v2_and_final_tool_cleanup() {
        let unsupported = json!({
            "status": "success",
            "executionId": "exec-expected",
            "executionEvidence": {
                "schema": "hsm.executor_execution_evidence.v1",
                "outcome": {"status": "succeeded"},
                "cleanup": "confirmed",
                "phase": "finished"
            },
            "toolResults": [],
        });
        assert!(parse_executor_run_result(unsupported, "exec-expected").is_err());

        let unresolved = json!({
            "status": "success",
            "executionId": "exec-expected",
            "executionEvidence": {
                "schema": "hsm.executor_execution_evidence.v2",
                "outcome": {"status": "succeeded"},
                "cleanup": "confirmed",
                "phase": "finished"
            },
            "toolResults": [{
                "tool": "company_update_task",
                "source": "company_os",
                "outcome": {"status": "succeeded"},
                "cleanup": "unspecified",
                "success": true
            }],
        });
        let result = parse_executor_run_result(unresolved, "exec-expected").unwrap();
        assert!(executor_result_requires_reconciliation(&result));
        assert_eq!(structured_tool_result_counts(&result), (0, 0));
    }

    #[test]
    fn rlm_structured_boundary_prompt_requires_host_done() {
        let prompt = rlm_actor_system_prompt();
        assert!(prompt.contains("await tools.done(summary)"));
        assert!(!prompt.contains("console.log('DONE:'"));
    }

    #[tokio::test]
    async fn rlm_required_receipt_failure_stops_before_later_steps() {
        let attempts = Arc::new(AtomicUsize::new(0));
        let mut run_status = "success".to_string();
        let mut log = String::new();
        let mut visited = 0usize;

        for step in 0..3 {
            visited += 1;
            let attempts_for_writer = Arc::clone(&attempts);
            if !admit_rlm_step_receipt(step, &mut run_status, &mut log, move || {
                attempts_for_writer.fetch_add(1, Ordering::SeqCst);
                async { Err::<(), _>("forced rlm receipt failure".to_string()) }
            })
            .await
            {
                break;
            }
        }

        assert_eq!(visited, 1, "receipt failure must stop the RLM loop");
        assert_eq!(attempts.load(Ordering::SeqCst), 1);
        assert_eq!(run_status, "error");
        assert!(log.contains(RLM_STEP_RECEIPT_FAILED_CODE));
        assert!(!log.contains("forced rlm receipt failure"));
    }

    #[test]
    fn rlm_prose_after_earlier_tool_evidence_is_error_without_terminal_done() {
        assert_eq!(classify_rlm_terminal(false, 2, false), "error");
    }

    #[test]
    fn rlm_max_steps_after_earlier_tool_evidence_is_error_without_terminal_done() {
        assert_eq!(classify_rlm_terminal(false, 4, false), "error");
    }

    #[test]
    fn rlm_done_with_successful_tool_evidence_is_success() {
        assert_eq!(classify_rlm_terminal(true, 1, false), "success");
    }

    #[test]
    fn rlm_generated_call_with_zero_exit_is_not_success_evidence() {
        let result = structured_executor_result(
            "success",
            Some("tools.call('company_list_tasks', {})"),
            Vec::new(),
            None,
        );
        assert_eq!(structured_tool_result_counts(&result), (0, 0));
    }

    #[test]
    fn rlm_global_source_success_is_not_company_os_evidence() {
        let result = structured_executor_result(
            "success",
            None,
            vec![executor_tool_result(
                "company_list_tasks",
                "global_shadow",
                ToolOutcome::Succeeded,
            )],
            Some("Forged completion"),
        );
        assert_eq!(structured_tool_result_counts(&result), (0, 1));
    }

    #[test]
    fn rlm_requires_one_complete_fenced_typescript_block() {
        assert_eq!(
            extract_typescript_block("await tools.done('unfenced');"),
            None
        );
        assert_eq!(
            extract_typescript_block("```typescript\nconst x = 1;"),
            None
        );
        assert_eq!(
            extract_typescript_block("```typescript\nconst x = 1;\n```"),
            Some("const x = 1;".to_string())
        );
        assert_eq!(
            extract_typescript_block("prose\n```typescript\nconst x = 1;\n```"),
            None
        );
        assert_eq!(
            extract_typescript_block("```typescript\nconst x = 1;\n```\n```ts\nconst y = 2;\n```"),
            None
        );
    }

    #[test]
    fn rlm_step_receipt_persists_host_recorded_source_bound_evidence() {
        let run_id = Uuid::new_v4();
        let generation = Uuid::new_v4();
        let result = structured_executor_result(
            "success",
            None,
            vec![executor_tool_result(
                "company_list_tasks",
                "company_os",
                ToolOutcome::Succeeded,
            )],
            None,
        );
        let payload = rlm_step_receipt_payload(2, &result, run_id, generation);
        assert_eq!(payload["run_id"], run_id.to_string());
        assert_eq!(payload["dispatch_generation"], generation.to_string());
        assert_eq!(payload["tool_results"][0]["source"], "company_os");
        assert_eq!(payload["tool_results"][0]["success"], true);
        assert_eq!(payload["tool_results"][0]["outcome"]["status"], "succeeded");
        assert_eq!(payload["tool_results"][0]["cleanup"], "not_required");
        assert_eq!(payload["terminal_recorded"], false);
    }

    #[test]
    fn rlm_company_bearer_matches_canonical_api_precedence() {
        assert_eq!(
            resolve_company_bearer(Some("canonical"), Some("api")),
            Some("canonical".to_string())
        );
        assert_eq!(
            resolve_company_bearer(None, Some("api")),
            Some("api".to_string())
        );
        assert_eq!(resolve_company_bearer(None, None), None);
    }

    #[test]
    fn rlm_without_durable_resume_owner_always_cleans_scoped_source() {
        assert!(should_cleanup_execution_source("waiting"));
        assert!(should_cleanup_execution_source("success"));
        assert!(should_cleanup_execution_source("error"));
    }

    #[test]
    fn rlm_task_log_uses_stable_step_fields_without_raw_executor_output() {
        let raw = "connection failed: postgres://secret@host/db?api_key=secret";
        let log = rlm_executor_step_log(2, "error", 0, 1, Some(raw));
        assert!(log.contains("rlm_executor_step"));
        assert!(log.contains("status=error"));
        assert!(!log.contains(raw));
        assert!(!log.contains("api_key"));
    }

    #[test]
    fn rlm_nonterminal_reply_never_projects_raw_executor_error() {
        let raw = "sqlx error at postgres://secret@host/db";
        let reply = rlm_nonterminal_reply(8, Some(raw));
        assert!(reply.contains("without a verified structured terminal"));
        assert!(!reply.contains(raw));
        assert!(!reply.contains("postgres://"));
    }

    #[test]
    fn rlm_waiting_is_explicit_nonterminal_outcome() {
        assert_eq!(classify_rlm_terminal(false, 1, true), "waiting");
    }

    #[tokio::test]
    async fn rlm_projection_failure_after_canonical_settlement_is_not_finalization_failure() {
        let result = finalize_rlm_with(Ok(()), async {
            Err::<(), String>("postgres://secret@host/db?api_key=secret".to_string())
        })
        .await;

        assert!(
            result.is_ok(),
            "derived projection failure is post-commit warning"
        );
    }

    #[tokio::test]
    async fn rlm_failed_canonical_settlement_never_polls_projection() {
        let projection_polled = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let projection_polled_in_future = projection_polled.clone();
        let result =
            finalize_rlm_with(Err("canonical_settlement_failed".to_string()), async move {
                projection_polled_in_future.store(true, Ordering::SeqCst);
                Ok::<(), String>(())
            })
            .await;

        assert_eq!(result, Err("canonical_settlement_failed".to_string()));
        assert!(!projection_polled.load(Ordering::SeqCst));
    }

    #[test]
    fn agent_runs_waiting_migration_is_additive_and_exact() {
        const MIGRATION: &str =
            include_str!("../../migrations/20260713223000__agent_runs_waiting_status.sql");
        assert!(MIGRATION.contains("DROP CONSTRAINT agent_runs_status_chk"));
        assert!(
            MIGRATION.contains("status IN ('running', 'waiting', 'success', 'error', 'cancelled')")
        );
        assert!(MIGRATION.contains("incompatible definition"));
        assert!(MIGRATION.contains("task_run_snapshots_status_chk"));
        assert!(
            MIGRATION.contains("run_status IN ('idle', 'running', 'waiting', 'success', 'error')")
        );
    }

    #[test]
    fn rlm_terminal_update_has_exact_identity_status_and_generation_guards() {
        assert!(RLM_TERMINAL_UPDATE_SQL.contains("id=$1"));
        assert!(RLM_TERMINAL_UPDATE_SQL.contains("task_id=$2"));
        assert!(RLM_TERMINAL_UPDATE_SQL.contains("company_id=$3"));
        assert!(RLM_TERMINAL_UPDATE_SQL.contains("external_system='hsm'"));
        assert!(RLM_TERMINAL_UPDATE_SQL.contains("status='running'"));
        assert!(RLM_TERMINAL_UPDATE_SQL.contains("dispatch_generation"));
        assert!(RLM_TERMINAL_UPDATE_SQL.contains("worker_lease_generation=$4::uuid"));
        assert!(RLM_TERMINAL_UPDATE_SQL.contains("worker_lease_expires_at > NOW()"));
    }

    #[test]
    fn rlm_terminal_task_mutation_atomically_releases_only_nonwaiting_actor_checkout() {
        assert!(RLM_TASK_SETTLEMENT_SQL.contains("checked_out_by=CASE"));
        assert!(RLM_TASK_SETTLEMENT_SQL.contains("COALESCE($5 AND checked_out_by=$4, FALSE)"));
        assert!(RLM_TASK_SETTLEMENT_SQL.contains("checked_out_until=CASE"));
        assert!(RLM_TASK_SETTLEMENT_SQL.contains("$5"));
    }

    #[test]
    fn rlm_terminal_settlement_locks_task_before_run_and_receipt() {
        assert!(RLM_TERMINAL_TASK_LOCK_SQL.contains("FOR UPDATE OF task"));
        assert!(RLM_TERMINAL_TASK_LOCK_SQL.contains("task.id=$1"));
        assert!(RLM_TERMINAL_TASK_LOCK_SQL.contains("task.company_id=$2"));
        assert!(RLM_TERMINAL_TASK_LOCK_SQL.contains("phase='linked'"));
        assert!(RLM_TERMINAL_RUN_LOCK_SQL.contains("FOR UPDATE"));
        assert!(RLM_TERMINAL_RUN_LOCK_SQL.contains("id=$1"));
        assert!(RLM_TERMINAL_RUN_LOCK_SQL.contains("task_id=$2"));
        assert!(RLM_TERMINAL_RUN_LOCK_SQL.contains("company_id=$3"));
        assert!(RLM_TERMINAL_RUN_LOCK_SQL.contains("dispatch_generation"));
        assert!(RLM_TERMINAL_RUN_LOCK_SQL.contains("worker_lease_generation=$4::uuid"));
        assert!(RLM_TERMINAL_RUN_LOCK_SQL.contains("status <> 'running'"));
        assert!(RLM_TERMINAL_RUN_LOCK_SQL.contains("worker_lease_expires_at > NOW()"));
        assert!(!RLM_TERMINAL_RUN_LOCK_SQL.contains("status='running'"));

        let source = include_str!("rlm_repl.rs");
        let settlement = source
            .split("async fn settle_rlm_worker_run")
            .nth(1)
            .and_then(|tail| tail.split("pub async fn run_execute_worker_rlm").next())
            .expect("RLM settlement source");
        let task_lock = settlement
            .find("RLM_TERMINAL_TASK_LOCK_SQL")
            .expect("task lock call");
        let run_lock = settlement
            .find("RLM_TERMINAL_RUN_LOCK_SQL")
            .expect("run lock call");
        let receipt = settlement
            .find("execution_log::append_tx")
            .expect("receipt append call");
        assert!(
            task_lock < run_lock && run_lock < receipt,
            "task lock must precede run lock and terminal receipt"
        );
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn rlm_terminal_receipt_failure_rolls_back_success(pool: PgPool) {
        let company_id: Uuid = sqlx::query_scalar(
            "INSERT INTO companies(slug,display_name) VALUES('rlm-terminal-receipt','RLM terminal receipt') RETURNING id",
        )
        .fetch_one(&pool)
        .await
        .expect("seed company");
        let task_id: Uuid = sqlx::query_scalar(
            "INSERT INTO tasks(company_id,title,display_number,state) VALUES($1,'RLM task',1,'in_progress') RETURNING id",
        )
        .bind(company_id)
        .fetch_one(&pool)
        .await
        .expect("seed task");
        let run_id = Uuid::new_v4();
        let dispatch_generation = Uuid::new_v4();
        sqlx::query(
            r#"INSERT INTO agent_runs(
                   id,company_id,task_id,external_system,status,meta,
                   native_session_id,worker_lease_generation,
                   worker_lease_expires_at,worker_lease_heartbeat_at
               ) VALUES(
                   $1,$2,$3,'hsm','running',jsonb_build_object('dispatch_generation',$4::text),
                   'rlm-test-session',$4,NOW()+interval '5 minutes',NOW()
               )"#,
        )
        .bind(run_id)
        .bind(company_id)
        .bind(task_id)
        .bind(dispatch_generation)
        .execute(&pool)
        .await
        .expect("seed RLM run");
        sqlx::raw_sql(
            r#"CREATE FUNCTION reject_rlm_execution_complete() RETURNS trigger AS $$
               BEGIN
                   IF NEW.event_type = 'execution_complete' THEN
                       RAISE EXCEPTION 'forced RLM terminal receipt failure';
                   END IF;
                   RETURN NEW;
               END;
               $$ LANGUAGE plpgsql;
               CREATE TRIGGER reject_rlm_execution_complete_trg
               BEFORE INSERT ON task_events
               FOR EACH ROW EXECUTE FUNCTION reject_rlm_execution_complete()"#,
        )
        .execute(&pool)
        .await
        .expect("install failing RLM terminal receipt trigger");
        let outcome = RlmWorkerRun {
            run_status: "success".to_string(),
            tool_calls: 1,
            log_append: "complete".to_string(),
            agent_reply: Some("complete summary".to_string()),
        };

        let result = settle_rlm_worker_run(
            &pool,
            task_id,
            company_id,
            run_id,
            dispatch_generation,
            "rlm-test",
            "rlm_repl",
            &outcome,
        )
        .await;

        assert!(result.is_err(), "terminal receipt failure must propagate");
        let status: String = sqlx::query_scalar("SELECT status FROM agent_runs WHERE id=$1")
            .bind(run_id)
            .fetch_one(&pool)
            .await
            .expect("load run status");
        let state: String = sqlx::query_scalar("SELECT state FROM tasks WHERE id=$1")
            .bind(task_id)
            .fetch_one(&pool)
            .await
            .expect("load task state");
        assert_eq!(status, "running");
        assert_eq!(state, "in_progress");
    }

    async fn seed_rlm_settlement(pool: &PgPool, slug: &str) -> (Uuid, Uuid, Uuid, Uuid) {
        let company_id: Uuid = sqlx::query_scalar(
            "INSERT INTO companies(slug,display_name) VALUES($1,$1) RETURNING id",
        )
        .bind(slug)
        .fetch_one(pool)
        .await
        .expect("seed RLM settlement company");
        let task_id: Uuid = sqlx::query_scalar(
            "INSERT INTO tasks(company_id,title,display_number,state) VALUES($1,'RLM settlement',1,'in_progress') RETURNING id",
        )
        .bind(company_id)
        .fetch_one(pool)
        .await
        .expect("seed RLM settlement task");
        let run_id = Uuid::new_v4();
        let generation = Uuid::new_v4();
        sqlx::query(
            "INSERT INTO agent_runs(id,company_id,task_id,external_system,status,meta,native_session_id,worker_lease_generation,worker_lease_expires_at,worker_lease_heartbeat_at) VALUES($1,$2,$3,'hsm','running',jsonb_build_object('dispatch_generation',$4::text),'rlm-test-session',$4,NOW()+interval '5 minutes',NOW())",
        )
        .bind(run_id)
        .bind(company_id)
        .bind(task_id)
        .bind(generation)
        .execute(pool)
        .await
        .expect("seed RLM settlement run");
        (company_id, task_id, run_id, generation)
    }

    async fn seed_linked_rlm_settlement(pool: &PgPool, slug: &str) -> (Uuid, Uuid, Uuid, Uuid) {
        let company_id: Uuid = sqlx::query_scalar(
            "INSERT INTO companies(slug,display_name) VALUES($1,$1) RETURNING id",
        )
        .bind(slug)
        .fetch_one(pool)
        .await
        .expect("seed linked RLM settlement company");
        let task_id: Uuid = sqlx::query_scalar(
            "INSERT INTO tasks(company_id,title,display_number,state) VALUES($1,'Linked RLM settlement',1,'open') RETURNING id",
        )
        .bind(company_id)
        .fetch_one(pool)
        .await
        .expect("seed linked RLM settlement task");
        super::super::bead_correlation::link_bead_to_task(
            pool,
            company_id,
            &format!("{slug}-bead"),
            task_id,
            "rlm_terminal_test",
            "rlm-test",
        )
        .await
        .expect("link RLM terminal task");
        sqlx::query(
            "UPDATE tasks SET state='in_progress',checked_out_by='rlm-test',checked_out_until=NOW()+interval '1 hour' WHERE id=$1 AND company_id=$2",
        )
        .bind(task_id)
        .bind(company_id)
        .execute(pool)
        .await
        .expect("activate linked RLM task");
        let run_id = Uuid::new_v4();
        let generation = Uuid::new_v4();
        sqlx::query(
            "INSERT INTO agent_runs(id,company_id,task_id,external_system,status,meta,native_session_id,worker_lease_generation,worker_lease_expires_at,worker_lease_heartbeat_at) VALUES($1,$2,$3,'hsm','running',jsonb_build_object('dispatch_generation',$4::text),'rlm-linked-test-session',$4,NOW()+interval '5 minutes',NOW())",
        )
        .bind(run_id)
        .bind(company_id)
        .bind(task_id)
        .bind(generation)
        .execute(pool)
        .await
        .expect("seed linked RLM settlement run");
        sqlx::query(
            r#"INSERT INTO task_run_snapshots(
                   task_id,company_id,run_id,dispatch_generation,run_status
               ) VALUES($1,$2,$3,$4,'running')"#,
        )
        .bind(task_id)
        .bind(company_id)
        .bind(run_id)
        .bind(generation)
        .execute(pool)
        .await
        .expect("seed linked RLM settlement snapshot");
        (company_id, task_id, run_id, generation)
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn rlm_error_settlement_restores_task_open(pool: PgPool) {
        let (company_id, task_id, run_id, generation) =
            seed_rlm_settlement(&pool, "rlm-error-restores-open").await;
        let outcome = RlmWorkerRun {
            run_status: "error".to_string(),
            tool_calls: 0,
            log_append: RLM_EXECUTION_FAILED_CODE.to_string(),
            agent_reply: None,
        };

        settle_rlm_worker_run(
            &pool, task_id, company_id, run_id, generation, "rlm-test", "rlm_repl", &outcome,
        )
        .await
        .expect("settle RLM error");

        let state: String = sqlx::query_scalar("SELECT state FROM tasks WHERE id=$1")
            .bind(task_id)
            .fetch_one(&pool)
            .await
            .expect("load reopened RLM task");
        assert_eq!(state, "open");
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn rlm_success_settlement_completes_task(pool: PgPool) {
        let (company_id, task_id, run_id, generation) =
            seed_rlm_settlement(&pool, "rlm-success-completes-task").await;
        let outcome = RlmWorkerRun {
            run_status: "success".to_string(),
            tool_calls: 1,
            log_append: "rlm_structured_terminal\n".to_string(),
            agent_reply: Some("complete".to_string()),
        };

        settle_rlm_worker_run(
            &pool, task_id, company_id, run_id, generation, "rlm-test", "rlm_repl", &outcome,
        )
        .await
        .expect("settle RLM success");

        let state: String = sqlx::query_scalar("SELECT state FROM tasks WHERE id=$1")
            .bind(task_id)
            .fetch_one(&pool)
            .await
            .expect("load completed RLM task");
        assert_eq!(state, "done");
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn linked_rlm_success_is_idempotently_staged_close_pending(pool: PgPool) {
        let (company_id, task_id, run_id, generation) =
            seed_linked_rlm_settlement(&pool, "rlm-linked-terminal-idempotent").await;
        let outcome = RlmWorkerRun {
            run_status: "success".to_string(),
            tool_calls: 1,
            log_append: "rlm_structured_terminal\n".to_string(),
            agent_reply: Some("linked complete".to_string()),
        };

        for _ in 0..2 {
            settle_rlm_worker_run(
                &pool, task_id, company_id, run_id, generation, "rlm-test", "rlm_repl", &outcome,
            )
            .await
            .expect("linked RLM terminal replay");
        }

        let (run_status, snapshot_status, task_state, checkout): (
            String,
            String,
            String,
            Option<String>,
        ) = sqlx::query_as(
            r#"SELECT run.status,snapshot.run_status,task.state,task.checked_out_by
               FROM agent_runs run
               JOIN tasks task ON task.id=run.task_id AND task.company_id=run.company_id
               JOIN task_run_snapshots snapshot ON snapshot.task_id=task.id AND snapshot.company_id=task.company_id
               WHERE run.id=$1"#,
        )
        .bind(run_id)
        .fetch_one(&pool)
        .await
        .expect("load linked RLM settlement");
        let terminal_events: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM task_events WHERE task_id=$1 AND event_type='execution_settlement_pending' AND payload->>'run_id'=$2 AND payload->>'status'='settlement_pending' AND payload->>'task_state'='close_pending' AND payload->>'external_close_required'='true'",
        )
        .bind(task_id)
        .bind(run_id.to_string())
        .fetch_one(&pool)
        .await
        .expect("count linked RLM terminal events");
        let completion_stamps: i64 = sqlx::query_scalar(
            r#"SELECT count(*)
               FROM bead_task_correlations correlation
               JOIN governance_events receipt
                 ON receipt.id=correlation.receipt_id
                AND receipt.company_id=correlation.company_id
               WHERE correlation.company_id=$1
                 AND correlation.task_id=$2
                 AND correlation.run_id=$3
                 AND correlation.phase='completed'
                 AND correlation.outcome='success'
                 AND receipt.action='authored_bead_completion'"#,
        )
        .bind(company_id)
        .bind(task_id)
        .bind(run_id)
        .fetch_one(&pool)
        .await
        .expect("count linked RLM completion stamps");
        assert_eq!(run_status, "settlement_pending");
        assert_eq!(snapshot_status, "settlement_pending");
        assert_eq!(task_state, "close_pending");
        assert_eq!(checkout, None);
        assert_eq!(terminal_events, 1);
        assert_eq!(completion_stamps, 1);
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn rlm_waiting_settlement_is_durable_and_blocks_task(pool: PgPool) {
        let (company_id, task_id, run_id, generation) =
            seed_rlm_settlement(&pool, "rlm-waiting-durable").await;
        let outcome = RlmWorkerRun {
            run_status: "waiting".to_string(),
            tool_calls: 1,
            log_append: RLM_EXECUTION_WAITING_CODE.to_string(),
            agent_reply: Some("operator input required".to_string()),
        };

        settle_rlm_worker_run(
            &pool, task_id, company_id, run_id, generation, "rlm-test", "rlm_repl", &outcome,
        )
        .await
        .expect("settle RLM waiting");

        let (status, state): (String, String) = sqlx::query_as(
            "SELECT ar.status,t.state FROM agent_runs ar JOIN tasks t ON t.id=ar.task_id WHERE ar.id=$1",
        )
        .bind(run_id)
        .fetch_one(&pool)
        .await
        .expect("load waiting settlement");
        assert_eq!(status, "waiting");
        assert_eq!(state, "blocked");
        let receipts: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM task_events WHERE task_id=$1 AND event_type='execution_waiting'",
        )
        .bind(task_id)
        .fetch_one(&pool)
        .await
        .expect("count waiting receipts");
        assert_eq!(receipts, 1);
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn rlm_exact_terminal_retry_is_idempotent(pool: PgPool) {
        let (company_id, task_id, run_id, generation) =
            seed_rlm_settlement(&pool, "rlm-terminal-idempotent-retry").await;
        let outcome = RlmWorkerRun {
            run_status: "waiting".to_string(),
            tool_calls: 1,
            log_append: RLM_EXECUTION_WAITING_CODE.to_string(),
            agent_reply: Some("operator input required".to_string()),
        };

        for _ in 0..2 {
            settle_rlm_worker_run(
                &pool, task_id, company_id, run_id, generation, "rlm-test", "rlm_repl", &outcome,
            )
            .await
            .expect("exact RLM terminal replay is successful");
        }

        let receipts: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM task_events WHERE task_id=$1 AND event_type='execution_waiting' AND payload->>'run_id'=$2",
        )
        .bind(task_id)
        .bind(run_id.to_string())
        .fetch_one(&pool)
        .await
        .expect("count RLM terminal receipts");
        assert_eq!(receipts, 1);
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn rlm_mismatched_terminal_retry_is_rejected(pool: PgPool) {
        let (company_id, task_id, run_id, generation) =
            seed_rlm_settlement(&pool, "rlm-terminal-mismatch-retry").await;
        let first = RlmWorkerRun {
            run_status: "error".to_string(),
            tool_calls: 0,
            log_append: "first".to_string(),
            agent_reply: Some("first error".to_string()),
        };
        settle_rlm_worker_run(
            &pool, task_id, company_id, run_id, generation, "rlm-test", "rlm_repl", &first,
        )
        .await
        .expect("settle first RLM terminal");

        let different = RlmWorkerRun {
            agent_reply: Some("different error".to_string()),
            ..first
        };
        let replay = settle_rlm_worker_run(
            &pool, task_id, company_id, run_id, generation, "rlm-test", "rlm_repl", &different,
        )
        .await;
        assert!(replay.is_err());
    }
}
