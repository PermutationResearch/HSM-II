//! Task worker execution — `execute-worker`, run telemetry, Ralph / Hermes loop.
//!
//! NIF contract: `run_skill/2` → `native_api::run_skill` → `execute_worker_inner`
//! `#[rustler::nif(schedule = "DirtyCpu")]`

use super::run_status::RunStatus;
use super::*;
use crate::console::ConsoleState;
use axum::extract::Extension;
use hsm_agent_runtime::RuntimeSurface;
use sha2::{Digest, Sha256};
use sqlx::PgPool;
use std::future::Future;

mod external_dispatch;
mod telemetry_snapshot;

const NATIVE_RECEIPT_DRAIN_MAX_EVENTS: usize = 1_024;
const NATIVE_RECEIPT_JOIN_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(5);
const NATIVE_LIVE_RECEIPT_FAILED_CODE: &str = "native_live_receipt_failed";
const NATIVE_RECEIPT_MONITOR_TIMEOUT_CODE: &str = "native_receipt_monitor_timeout";

const NATIVE_WORKER_TASK_LOCK_SQL: &str = r#"SELECT state, requires_human, capability_refs
       FROM tasks
       WHERE id=$1 AND company_id=$2
       FOR UPDATE"#;

const NATIVE_WORKER_LEASE_HEARTBEAT_INTERVAL: std::time::Duration =
    std::time::Duration::from_secs(60);

fn native_worker_admission_row_not_found(
    stage: &'static str,
    company_id: Uuid,
    task_id: Uuid,
) -> sqlx::Error {
    tracing::warn!(
        target: "hsm_worker_admission",
        %company_id,
        %task_id,
        admission_stage = stage,
        "native worker admission refused before execution_start"
    );
    sqlx::Error::RowNotFound
}

#[cfg(test)]
type PrivateRecoveryTestAgent = EnhancedPersonalAgent;

const NATIVE_WORKER_ACTIVE_RUN_SQL: &str = r#"SELECT id,
              meta->>'dispatch_generation',
              meta->>'execution_backend',
              meta->'execution_envelope',
              meta->>'execution_envelope_digest',
              native_session_id,
              worker_lease_generation,
              worker_lease_expires_at
       FROM agent_runs
       WHERE task_id=$1
         AND company_id=$2
         AND external_system='hsm'
         AND status='running'
       ORDER BY started_at DESC, id DESC
       LIMIT 1"#;

const NATIVE_WORKER_RECLAIM_SQL: &str = r#"UPDATE agent_runs
       SET meta=jsonb_set(meta, '{dispatch_generation}', to_jsonb($4::text), true),
           worker_lease_generation=$4,
           worker_lease_expires_at=NOW() + INTERVAL '5 minutes',
           worker_lease_heartbeat_at=NOW()
       WHERE id=$1
         AND task_id=$2
         AND company_id=$3
         AND external_system='hsm'
         AND status='running'
         AND worker_lease_generation=$5
         AND worker_lease_expires_at <= NOW()
       RETURNING id"#;

const NATIVE_WORKER_SNAPSHOT_RECLAIM_SQL: &str = r#"UPDATE task_run_snapshots
       SET run_status='running',
           finished_at=NULL,
           run_id=$3,
           dispatch_generation=$4,
           updated_at=NOW()
       WHERE task_id=$1 AND company_id=$2
       RETURNING task_id"#;

const NATIVE_WORKER_LEASE_HEARTBEAT_SQL: &str = r#"UPDATE agent_runs
       SET worker_lease_expires_at=NOW() + INTERVAL '5 minutes',
           worker_lease_heartbeat_at=NOW()
       WHERE id=$1
         AND task_id=$2
         AND company_id=$3
         AND external_system='hsm'
         AND status='running'
         AND meta->>'dispatch_generation'=$4
         AND worker_lease_generation=$4::uuid
         AND worker_lease_expires_at > NOW()
       RETURNING id"#;

const NATIVE_WORKER_TASK_START_SQL: &str = r#"UPDATE tasks
       SET state='in_progress', updated_at=now()
       WHERE id=$1
         AND company_id=$2
         AND state IN ('open','in_progress')
       RETURNING id"#;

/// A direct native-worker request is authoritative over the best-effort
/// auto-dispatch lane. This transition runs while the task row is locked, so
/// auto-finalization either commits first (and the native request is refused)
/// or is durably cancelled before native execution starts; the two lanes can
/// never both settle the same task.
const NATIVE_WORKER_SUPERSEDE_AUTO_DISPATCH_SQL: &str = r#"UPDATE agent_runs
       SET status='cancelled',
           finished_at=NOW(),
           meta=jsonb_set(
             meta,
             '{superseded_by_native_worker}',
             jsonb_build_object('run_id', $3::text, 'dispatch_generation', $4::text),
             true
           )
       WHERE task_id=$1
         AND company_id=$2
         AND external_system='hsm_auto'
         AND status='running'
       RETURNING id"#;

const NATIVE_WORKER_START_INSERT_SQL: &str = r#"INSERT INTO agent_runs
       (id, company_id, task_id, external_system, status, meta,
        native_session_id, worker_lease_generation,
        worker_lease_expires_at, worker_lease_heartbeat_at)
       SELECT $1, company_id, id, 'hsm', 'running',
              jsonb_build_object(
                  'dispatch_generation', $4::text,
                  'execution_backend', $5::text,
                  'execution_envelope', $7::jsonb,
                  'execution_envelope_digest', $8::text
              ),
              $6, $4, NOW() + INTERVAL '5 minutes', NOW()
       FROM tasks
       WHERE id=$2 AND company_id=$3
       RETURNING id"#;

const NATIVE_WORKER_SNAPSHOT_START_SQL: &str = r#"INSERT INTO task_run_snapshots
       (task_id, company_id, run_status, tool_calls, log_tail, finished_at, run_id, dispatch_generation)
       VALUES ($1, $2, 'running', 0, '', NULL, $3, $4)
       ON CONFLICT (task_id) DO UPDATE SET
         company_id=EXCLUDED.company_id,
         run_status='running',
         tool_calls=0,
         log_tail='',
         finished_at=NULL,
         run_id=EXCLUDED.run_id,
         dispatch_generation=EXCLUDED.dispatch_generation,
         updated_at=now()"#;

// `finished_at` is decided by `RunStatus::is_finished` and bound as $7. The SQL
// deliberately does not know which statuses are terminal — restating that rule
// here is how the four copies of it drifted apart.
const NATIVE_WORKER_TERMINAL_UPDATE_SQL: &str = r#"UPDATE agent_runs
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

const NATIVE_WORKER_TERMINAL_RUN_LOCK_SQL: &str = r#"SELECT status, summary, finished_at IS NOT NULL
       FROM agent_runs
       WHERE id=$1
         AND task_id=$2
         AND company_id=$3
         AND external_system='hsm'
         AND meta->>'dispatch_generation'=$4
         AND worker_lease_generation=$4::uuid
         AND (status <> 'running' OR worker_lease_expires_at > NOW())
       FOR UPDATE"#;

const NATIVE_WORKER_TERMINAL_TASK_LOCK_SQL: &str = r#"SELECT task.state,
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

const NATIVE_WORKER_SUCCESS_TASK_SQL: &str = r#"WITH target AS (
       SELECT id, COALESCE(checked_out_by=$5, FALSE) AS release_checkout
       FROM tasks
       WHERE id=$1 AND company_id=$2 AND state='in_progress'
       FOR UPDATE
   )
   UPDATE tasks AS task
   SET state=$4,
       terminal_run_id=CASE WHEN $4='close_pending' THEN $6 ELSE NULL END,
       context_notes=task.context_notes || COALESCE($3::jsonb, '[]'::jsonb),
       checked_out_by=CASE WHEN target.release_checkout THEN NULL ELSE task.checked_out_by END,
       checked_out_until=CASE WHEN target.release_checkout THEN NULL ELSE task.checked_out_until END,
       updated_at=now()
   FROM target
   WHERE task.id=target.id
   RETURNING target.release_checkout"#;

const NATIVE_WORKER_ERROR_TASK_SQL: &str = r#"WITH target AS (
       SELECT id, COALESCE(checked_out_by=$3, FALSE) AS release_checkout
       FROM tasks
       WHERE id=$1 AND company_id=$2 AND state='in_progress'
       FOR UPDATE
   )
   UPDATE tasks AS task
   SET state='open',
       checked_out_by=CASE WHEN target.release_checkout THEN NULL ELSE task.checked_out_by END,
       checked_out_until=CASE WHEN target.release_checkout THEN NULL ELSE task.checked_out_until END,
       updated_at=now()
   FROM target
   WHERE task.id=target.id
   RETURNING target.release_checkout"#;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct NativeWorkerDispatchIdentity {
    pub(crate) run_id: Uuid,
    pub(crate) dispatch_generation: Uuid,
}

impl NativeWorkerDispatchIdentity {
    fn new() -> Self {
        Self {
            run_id: Uuid::new_v4(),
            dispatch_generation: Uuid::new_v4(),
        }
    }

    fn correlation_key(self) -> String {
        format!("{}:{}", self.run_id, self.dispatch_generation)
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
struct NativeWorkerDispatch {
    identity: NativeWorkerDispatchIdentity,
    native_session_id: String,
    execution_backend: String,
    execution_envelope: NativeWorkerExecutionEnvelope,
    execution_envelope_digest: String,
}

#[derive(Clone, Debug, Eq, PartialEq, serde::Deserialize, serde::Serialize)]
struct NativeWorkerExecutionEnvelope {
    schema: String,
    runtime_surface: RuntimeSurface,
    actor: String,
    base_task: String,
    skill_slug: String,
    ralph_iterations: u8,
    risk_level: Option<String>,
    worker_lane: String,
    execution_backend: String,
    task_spec_for_ralph: String,
    high_risk: bool,
    context_prefix: String,
    context_digest: String,
    skill_instruction_block: String,
    prompt_raw: String,
    prompt_digest: String,
    capability_resolution: Value,
    approval_snapshot: Value,
    budget_agent_id: Uuid,
    budget_agent_name: String,
    budget_agent_role: String,
    budget_monthly_cents: Option<i32>,
}

impl NativeWorkerExecutionEnvelope {
    const SCHEMA: &'static str = "company_os.native_worker_execution_envelope.v1";

    fn digest(&self) -> Result<String, serde_json::Error> {
        serde_json::to_vec(self).map(|bytes| format!("sha256:{:x}", Sha256::digest(bytes)))
    }

    fn validate(&self, expected_digest: &str) -> Result<(), sqlx::Error> {
        if self.schema != Self::SCHEMA
            || self.context_digest
                != format!(
                    "sha256:{:x}",
                    Sha256::digest(self.context_prefix.as_bytes())
                )
            || self.prompt_digest
                != format!("sha256:{:x}", Sha256::digest(self.prompt_raw.as_bytes()))
            || self
                .digest()
                .map_err(|error| sqlx::Error::Protocol(error.to_string()))?
                != expected_digest
        {
            return Err(sqlx::Error::Protocol(
                "native worker execution envelope failed integrity validation".into(),
            ));
        }
        Ok(())
    }
}

async fn load_native_worker_execution_envelope(
    pool: &PgPool,
    company_id: Uuid,
    task_id: Uuid,
) -> Result<Option<NativeWorkerExecutionEnvelope>, sqlx::Error> {
    let mut tx = company_os_core::database::begin_tenant_transaction(pool, company_id).await?;
    let row: Option<(Option<SqlxJson<Value>>, Option<String>)> = sqlx::query_as(
        r#"SELECT meta->'execution_envelope', meta->>'execution_envelope_digest'
           FROM agent_runs
           WHERE company_id=$1
             AND task_id=$2
             AND external_system='hsm'
             AND status='running'
           ORDER BY started_at DESC,id DESC
           LIMIT 1"#,
    )
    .bind(company_id)
    .bind(task_id)
    .fetch_optional(&mut *tx)
    .await?;
    tx.commit().await?;
    let Some((Some(value), Some(digest))) = row else {
        return Ok(None);
    };
    let envelope: NativeWorkerExecutionEnvelope = serde_json::from_value(value.0)
        .map_err(|error| sqlx::Error::Protocol(error.to_string()))?;
    envelope.validate(&digest)?;
    Ok(Some(envelope))
}

#[derive(Clone, Debug, Eq, PartialEq)]
enum NativeWorkerDispatchAdmission {
    Started(NativeWorkerDispatch),
    Reused(NativeWorkerDispatch),
    Reclaimed(NativeWorkerDispatch),
}

impl NativeWorkerDispatchAdmission {
    fn identity(&self) -> NativeWorkerDispatchIdentity {
        match self {
            Self::Started(dispatch) | Self::Reused(dispatch) | Self::Reclaimed(dispatch) => {
                dispatch.identity
            }
        }
    }

    fn started(&self) -> bool {
        matches!(self, Self::Started(_) | Self::Reclaimed(_))
    }

    fn reclaimed(&self) -> bool {
        matches!(self, Self::Reclaimed(_))
    }

    fn native_session_id(&self) -> &str {
        match self {
            Self::Started(dispatch) | Self::Reused(dispatch) | Self::Reclaimed(dispatch) => {
                &dispatch.native_session_id
            }
        }
    }

    fn execution_backend(&self) -> &str {
        match self {
            Self::Started(dispatch) | Self::Reused(dispatch) | Self::Reclaimed(dispatch) => {
                &dispatch.execution_backend
            }
        }
    }

    fn execution_envelope(&self) -> &NativeWorkerExecutionEnvelope {
        match self {
            Self::Started(dispatch) | Self::Reused(dispatch) | Self::Reclaimed(dispatch) => {
                &dispatch.execution_envelope
            }
        }
    }

    fn execution_envelope_digest(&self) -> &str {
        match self {
            Self::Started(dispatch) | Self::Reused(dispatch) | Self::Reclaimed(dispatch) => {
                &dispatch.execution_envelope_digest
            }
        }
    }
}

pub(crate) struct NativeWorkerTerminal {
    backend: String,
    status: &'static str,
    summary: Option<String>,
    completion_note: Option<String>,
    complete_task: bool,
}

impl NativeWorkerTerminal {
    fn success(
        backend: &str,
        summary: Option<&str>,
        completion_note: Option<&str>,
        complete_task: bool,
    ) -> Self {
        Self {
            backend: backend.to_string(),
            status: "success",
            summary: summary.map(ToOwned::to_owned),
            completion_note: completion_note.map(ToOwned::to_owned),
            complete_task,
        }
    }

    fn error(backend: &str, summary: Option<&str>) -> Self {
        Self {
            backend: backend.to_string(),
            status: "error",
            summary: summary.map(ToOwned::to_owned),
            completion_note: None,
            complete_task: false,
        }
    }
}

fn native_terminal_fingerprint(terminal: &NativeWorkerTerminal) -> String {
    let canonical = json!([
        "native-worker-terminal/v1",
        terminal.backend,
        terminal.status,
        terminal.summary,
        terminal.completion_note,
        terminal.complete_task,
    ])
    .to_string();
    format!("{:x}", Sha256::digest(canonical.as_bytes()))
}

#[cfg(test)]
fn test_native_worker_execution_envelope(
    actor: &str,
    backend: &str,
    worker_lane: super::worker_lane::WorkerLane,
) -> NativeWorkerExecutionEnvelope {
    NativeWorkerExecutionEnvelope {
        schema: NativeWorkerExecutionEnvelope::SCHEMA.into(),
        runtime_surface: RuntimeSurface::Console,
        actor: actor.into(),
        base_task: "test native dispatch".into(),
        skill_slug: "operator-chat".into(),
        ralph_iterations: 0,
        risk_level: None,
        worker_lane: worker_lane.as_str().into(),
        execution_backend: backend.into(),
        task_spec_for_ralph: "test native dispatch".into(),
        high_risk: false,
        context_prefix: String::new(),
        context_digest: format!("sha256:{:x}", Sha256::digest(b"")),
        skill_instruction_block: String::new(),
        prompt_raw: "test native dispatch".into(),
        prompt_digest: format!("sha256:{:x}", Sha256::digest(b"test native dispatch")),
        capability_resolution: json!({"admission":"eligible","test_fixture":true}),
        approval_snapshot: json!({"requires_human":false,"test_fixture":true}),
        budget_agent_id: Uuid::nil(),
        budget_agent_name: actor.into(),
        budget_agent_role: "test".into(),
        budget_monthly_cents: None,
    }
}

#[cfg(test)]
async fn begin_native_worker_dispatch(
    pool: &PgPool,
    task_id: Uuid,
    company_id: Uuid,
    identity: NativeWorkerDispatchIdentity,
    actor: &str,
    backend: &str,
    worker_lane: super::worker_lane::WorkerLane,
) -> Result<NativeWorkerDispatchAdmission, sqlx::Error> {
    let envelope = test_native_worker_execution_envelope(actor, backend, worker_lane);
    begin_native_worker_dispatch_with_resume_and_envelope(
        pool,
        task_id,
        company_id,
        identity,
        actor,
        backend,
        worker_lane,
        false,
        &envelope,
    )
    .await
}

#[cfg(test)]
pub(crate) async fn begin_native_worker_dispatch_for_test(
    pool: &PgPool,
    task_id: Uuid,
    company_id: Uuid,
    actor: &str,
) -> Result<(), sqlx::Error> {
    let mut envelope = test_native_worker_execution_envelope(
        actor,
        "native_hermes",
        super::worker_lane::WorkerLane::Full,
    );
    if let Some(identity) =
        super::spend_identity::resolve_active_spend_agent(pool, company_id, actor).await?
    {
        envelope.budget_agent_id = identity.id;
        envelope.budget_agent_name = identity.name;
        envelope.budget_agent_role = identity.role;
        envelope.budget_monthly_cents = identity.budget_monthly_cents;
    }
    begin_native_worker_dispatch_with_resume_and_envelope(
        pool,
        task_id,
        company_id,
        NativeWorkerDispatchIdentity::new(),
        actor,
        "native_hermes",
        super::worker_lane::WorkerLane::Full,
        false,
        &envelope,
    )
    .await
    .map(|_| ())
}

#[allow(clippy::too_many_arguments)]
#[cfg(test)]
async fn begin_native_worker_dispatch_with_resume(
    pool: &PgPool,
    task_id: Uuid,
    company_id: Uuid,
    candidate_identity: NativeWorkerDispatchIdentity,
    actor: &str,
    backend: &str,
    worker_lane: super::worker_lane::WorkerLane,
    resume_if_stale: bool,
) -> Result<NativeWorkerDispatchAdmission, sqlx::Error> {
    let envelope = test_native_worker_execution_envelope(actor, backend, worker_lane);
    begin_native_worker_dispatch_with_resume_and_envelope(
        pool,
        task_id,
        company_id,
        candidate_identity,
        actor,
        backend,
        worker_lane,
        resume_if_stale,
        &envelope,
    )
    .await
}

#[allow(clippy::too_many_arguments)]
async fn begin_native_worker_dispatch_with_resume_and_envelope(
    pool: &PgPool,
    task_id: Uuid,
    company_id: Uuid,
    candidate_identity: NativeWorkerDispatchIdentity,
    actor: &str,
    backend: &str,
    worker_lane: super::worker_lane::WorkerLane,
    resume_if_stale: bool,
    candidate_envelope: &NativeWorkerExecutionEnvelope,
) -> Result<NativeWorkerDispatchAdmission, sqlx::Error> {
    let mut tx = company_os_core::database::begin_tenant_transaction(pool, company_id).await?;
    if !super::task_admission::lock_task_admission_scope_tx(&mut tx, company_id, task_id).await? {
        return Err(native_worker_admission_row_not_found(
            "task_admission_scope_missing",
            company_id,
            task_id,
        ));
    }
    let task_context: Option<(String, bool, SqlxJson<Value>)> =
        sqlx::query_as(NATIVE_WORKER_TASK_LOCK_SQL)
            .bind(task_id)
            .bind(company_id)
            .fetch_optional(&mut *tx)
            .await?;
    let Some((task_state, requires_human, capability_refs)) = task_context else {
        return Err(native_worker_admission_row_not_found(
            "task_context_missing",
            company_id,
            task_id,
        ));
    };
    if requires_human {
        return Err(native_worker_admission_row_not_found(
            "requires_human",
            company_id,
            task_id,
        ));
    }
    if capability_refs.0.as_array().is_some_and(|references| {
        references.iter().any(|reference| {
            reference.get("kind").and_then(Value::as_str) == Some("replanner")
                && reference.get("ref").and_then(Value::as_str)
                    == Some(super::replanner::PROPOSAL_MARKER)
        })
    }) {
        return Err(native_worker_admission_row_not_found(
            "recovery_proposal",
            company_id,
            task_id,
        ));
    }
    if !super::capability_integrity::unresolved_required_capability_refs_tx(
        &mut tx,
        company_id,
        &capability_refs.0,
    )
    .await?
    .is_empty()
    {
        return Err(native_worker_admission_row_not_found(
            "unresolved_required_capability",
            company_id,
            task_id,
        ));
    }
    let active: Option<(
        Uuid,
        Option<String>,
        Option<String>,
        Option<SqlxJson<Value>>,
        Option<String>,
        Option<String>,
        Option<Uuid>,
        Option<chrono::DateTime<Utc>>,
    )> = sqlx::query_as(NATIVE_WORKER_ACTIVE_RUN_SQL)
        .bind(task_id)
        .bind(company_id)
        .fetch_optional(&mut *tx)
        .await?;
    if let Some((
        run_id,
        generation,
        persisted_backend,
        persisted_envelope,
        persisted_envelope_digest,
        native_session_id,
        lease_generation,
        lease_expires_at,
    )) = active
    {
        let dispatch_generation = generation
            .as_deref()
            .and_then(|value| Uuid::parse_str(value).ok())
            .ok_or(sqlx::Error::RowNotFound)?;
        let native_session_id = native_session_id
            .filter(|value| !value.trim().is_empty())
            .ok_or(sqlx::Error::RowNotFound)?;
        let persisted_backend = persisted_backend
            .filter(|value| {
                matches!(
                    value.as_str(),
                    "native_hermes" | "rlm_repl" | "coding_worker" | "vendor_cli"
                )
            })
            .ok_or(sqlx::Error::RowNotFound)?;
        let persisted_envelope: NativeWorkerExecutionEnvelope =
            serde_json::from_value(persisted_envelope.ok_or(sqlx::Error::RowNotFound)?.0)
                .map_err(|error| sqlx::Error::Protocol(error.to_string()))?;
        let persisted_envelope_digest =
            persisted_envelope_digest.ok_or(sqlx::Error::RowNotFound)?;
        persisted_envelope.validate(&persisted_envelope_digest)?;
        if persisted_envelope.execution_backend != persisted_backend {
            return Err(sqlx::Error::Protocol(
                "native worker execution envelope backend mismatch".into(),
            ));
        }
        let lease_generation = lease_generation.ok_or(sqlx::Error::RowNotFound)?;
        let lease_expires_at = lease_expires_at.ok_or(sqlx::Error::RowNotFound)?;
        if dispatch_generation != lease_generation {
            return Err(sqlx::Error::RowNotFound);
        }
        let active_dispatch = NativeWorkerDispatch {
            identity: NativeWorkerDispatchIdentity {
                run_id,
                dispatch_generation,
            },
            native_session_id,
            execution_backend: persisted_backend,
            execution_envelope: persisted_envelope,
            execution_envelope_digest: persisted_envelope_digest,
        };
        if !resume_if_stale || lease_expires_at > Utc::now() {
            tx.commit().await?;
            return Ok(NativeWorkerDispatchAdmission::Reused(active_dispatch));
        }
        let reclaimed: Option<Uuid> = sqlx::query_scalar(NATIVE_WORKER_RECLAIM_SQL)
            .bind(run_id)
            .bind(task_id)
            .bind(company_id)
            .bind(candidate_identity.dispatch_generation)
            .bind(lease_generation)
            .fetch_optional(&mut *tx)
            .await?;
        if reclaimed != Some(run_id) {
            return Err(sqlx::Error::RowNotFound);
        }
        let recovered_identity = NativeWorkerDispatchIdentity {
            run_id,
            dispatch_generation: candidate_identity.dispatch_generation,
        };
        let snapshot: Option<Uuid> = sqlx::query_scalar(NATIVE_WORKER_SNAPSHOT_RECLAIM_SQL)
            .bind(task_id)
            .bind(company_id)
            .bind(run_id)
            .bind(recovered_identity.dispatch_generation)
            .fetch_optional(&mut *tx)
            .await?;
        if snapshot != Some(task_id) {
            return Err(sqlx::Error::RowNotFound);
        }
        execution_log::append_tx(
            &mut tx,
            task_id,
            company_id,
            "execution_recovered",
            actor,
            json!({
                "run_id": run_id,
                "dispatch_generation": recovered_identity.dispatch_generation,
                "reason": "expired_lease",
                "worker_lane": worker_lane.as_str(),
            }),
        )
        .await?;
        tx.commit().await?;
        return Ok(NativeWorkerDispatchAdmission::Reclaimed(
            NativeWorkerDispatch {
                identity: recovered_identity,
                native_session_id: active_dispatch.native_session_id,
                execution_backend: active_dispatch.execution_backend,
                execution_envelope: active_dispatch.execution_envelope,
                execution_envelope_digest: active_dispatch.execution_envelope_digest,
            },
        ));
    }
    if !matches!(task_state.as_str(), "open" | "in_progress") {
        return Err(native_worker_admission_row_not_found(
            "task_state_not_executable",
            company_id,
            task_id,
        ));
    }
    // Fresh execution admission locks every predecessor before the shared
    // company policy mutex. This is the canonical target -> predecessors ->
    // policy -> run order used by every task-bound execution lane.
    if task_state == "open" {
        match super::task_admission::check_checkout_admission_tx(
            &mut tx, company_id, task_id, actor,
        )
        .await?
        {
            Ok(_) => {}
            Err(_) => {
                return Err(native_worker_admission_row_not_found(
                    "checkout_admission_refused",
                    company_id,
                    task_id,
                ));
            }
        }
    }
    if super::company_capacity::lock_company_capacity_tx(&mut tx, company_id, task_id)
        .await?
        .is_some_and(|capacity| !capacity.available())
    {
        return Err(native_worker_admission_row_not_found(
            "company_capacity_unavailable",
            company_id,
            task_id,
        ));
    }
    let superseded_auto_dispatch_runs: Vec<Uuid> =
        sqlx::query_scalar(NATIVE_WORKER_SUPERSEDE_AUTO_DISPATCH_SQL)
            .bind(task_id)
            .bind(company_id)
            .bind(candidate_identity.run_id)
            .bind(candidate_identity.dispatch_generation)
            .fetch_all(&mut *tx)
            .await?;
    // Native execution intentionally supersedes only the best-effort auto
    // lane. Any remaining authoritative row belongs to another execution
    // lane and makes this start illegal, including task renewals.
    if super::company_capacity::authoritative_running_task_exists_tx(&mut tx, company_id, task_id)
        .await?
    {
        return Err(native_worker_admission_row_not_found(
            "authoritative_run_exists",
            company_id,
            task_id,
        ));
    }
    let claimed_task: Option<Uuid> = sqlx::query_scalar(NATIVE_WORKER_TASK_START_SQL)
        .bind(task_id)
        .bind(company_id)
        .fetch_optional(&mut *tx)
        .await?;
    if claimed_task != Some(task_id) {
        return Err(native_worker_admission_row_not_found(
            "task_start_update_missing",
            company_id,
            task_id,
        ));
    }
    let inserted: Option<Uuid> = sqlx::query_scalar(NATIVE_WORKER_START_INSERT_SQL)
        .bind(candidate_identity.run_id)
        .bind(task_id)
        .bind(company_id)
        .bind(candidate_identity.dispatch_generation)
        .bind(backend)
        .bind(format!("native-worker:{}", candidate_identity.run_id))
        .bind(
            serde_json::to_value(candidate_envelope)
                .map_err(|error| sqlx::Error::Protocol(error.to_string()))?,
        )
        .bind(
            candidate_envelope
                .digest()
                .map_err(|error| sqlx::Error::Protocol(error.to_string()))?,
        )
        .fetch_optional(&mut *tx)
        .await?;
    if inserted != Some(candidate_identity.run_id) {
        return Err(native_worker_admission_row_not_found(
            "run_insert_missing",
            company_id,
            task_id,
        ));
    }
    super::flywheel_outcome_lineage::bind_authoritative_run_tx(
        &mut tx,
        company_id,
        task_id,
        candidate_identity.run_id,
    )
    .await?;
    sqlx::query(NATIVE_WORKER_SNAPSHOT_START_SQL)
        .bind(task_id)
        .bind(company_id)
        .bind(candidate_identity.run_id)
        .bind(candidate_identity.dispatch_generation)
        .execute(&mut *tx)
        .await?;
    execution_log::append_tx(
        &mut tx,
        task_id,
        company_id,
        "execution_start",
        actor,
        json!({
            "backend": backend,
            "run_id": candidate_identity.run_id,
            "dispatch_generation": candidate_identity.dispatch_generation,
            "worker_lane": worker_lane.as_str(),
            "lane_audit": super::worker_lane::lane_audit_json(worker_lane),
            "superseded_auto_dispatch_runs": superseded_auto_dispatch_runs,
        }),
    )
    .await?;
    tx.commit().await?;
    Ok(NativeWorkerDispatchAdmission::Started(
        NativeWorkerDispatch {
            identity: candidate_identity,
            native_session_id: format!("native-worker:{}", candidate_identity.run_id),
            execution_backend: backend.to_string(),
            execution_envelope: candidate_envelope.clone(),
            execution_envelope_digest: candidate_envelope
                .digest()
                .map_err(|error| sqlx::Error::Protocol(error.to_string()))?,
        },
    ))
}

async fn renew_native_worker_lease(
    pool: &PgPool,
    task_id: Uuid,
    company_id: Uuid,
    identity: NativeWorkerDispatchIdentity,
) -> Result<(), sqlx::Error> {
    let mut tx = company_os_core::database::begin_tenant_transaction(pool, company_id).await?;
    let renewed: Option<Uuid> = sqlx::query_scalar(NATIVE_WORKER_LEASE_HEARTBEAT_SQL)
        .bind(identity.run_id)
        .bind(task_id)
        .bind(company_id)
        .bind(identity.dispatch_generation.to_string())
        .fetch_optional(&mut *tx)
        .await?;
    if renewed == Some(identity.run_id) {
        execution_log::append_tx(
            &mut tx,
            task_id,
            company_id,
            "execution_heartbeat",
            "native-worker-heartbeat",
            json!({
                "run_id": identity.run_id,
                "dispatch_generation": identity.dispatch_generation,
            }),
        )
        .await?;
        tx.commit().await?;
        Ok(())
    } else {
        Err(sqlx::Error::RowNotFound)
    }
}

/// Construct the sole private tool-cycle scope used by an admitted native
/// worker.  Recovery must reuse the authoritative run/session selected by
/// lease admission; it must never derive either value from a fresh process.
fn native_worker_private_tool_cycle_scope(
    pool: PgPool,
    company_id: Uuid,
    task_id: Uuid,
    identity: NativeWorkerDispatchIdentity,
    native_session_id: String,
) -> anyhow::Result<super::tool_cycle_journal::ToolCycleJournalRunScope> {
    super::tool_cycle_journal::ToolCycleJournalRunScope::new(
        pool,
        company_id,
        Some(task_id),
        identity.run_id,
        native_session_id,
    )
    .map(|scope| scope.with_lease_generation(identity.dispatch_generation))
}

/// A lost lease is a hard authority boundary: the worker may still finish a
/// local computation, but its receipts and terminal state are fenced out.  The
/// task owns this monitor, so dropping it aborts the background heartbeat on
/// every early-return path.
struct NativeWorkerLeaseHeartbeat {
    lost: std::sync::Arc<std::sync::atomic::AtomicBool>,
    #[cfg(test)]
    lost_tx: tokio::sync::watch::Sender<bool>,
    lost_rx: tokio::sync::watch::Receiver<bool>,
    handle: tokio::task::JoinHandle<()>,
}

impl NativeWorkerLeaseHeartbeat {
    fn spawn(
        pool: PgPool,
        task_id: Uuid,
        company_id: Uuid,
        identity: NativeWorkerDispatchIdentity,
    ) -> Self {
        let lost = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let lost_bg = lost.clone();
        let (lost_tx, lost_rx) = tokio::sync::watch::channel(false);
        let lost_tx_bg = lost_tx.clone();
        let handle = tokio::spawn(async move {
            let mut interval = tokio::time::interval(NATIVE_WORKER_LEASE_HEARTBEAT_INTERVAL);
            interval.tick().await;
            loop {
                if let Err(error) =
                    renew_native_worker_lease(&pool, task_id, company_id, identity).await
                {
                    lost_bg.store(true, std::sync::atomic::Ordering::Release);
                    let _ = lost_tx_bg.send(true);
                    tracing::warn!(
                        target: "hsm_worker_receipts",
                        %task_id,
                        %company_id,
                        run_id = %identity.run_id,
                        dispatch_generation = %identity.dispatch_generation,
                        %error,
                        "native worker lease heartbeat lost authority"
                    );
                    return;
                }
                interval.tick().await;
            }
        });
        Self {
            lost,
            #[cfg(test)]
            lost_tx,
            lost_rx,
            handle,
        }
    }

    fn lost_flag(&self) -> std::sync::Arc<std::sync::atomic::AtomicBool> {
        self.lost.clone()
    }

    async fn cancelled(&self) {
        let mut lost_rx = self.lost_rx.clone();
        while !*lost_rx.borrow_and_update() {
            if lost_rx.changed().await.is_err() {
                return;
            }
        }
    }

    #[cfg(test)]
    fn signal_loss_for_test(&self) {
        self.lost.store(true, std::sync::atomic::Ordering::Release);
        let _ = self.lost_tx.send(true);
    }
}

impl Drop for NativeWorkerLeaseHeartbeat {
    fn drop(&mut self) {
        self.handle.abort();
    }
}

async fn settle_native_worker_run(
    pool: &PgPool,
    task_id: Uuid,
    company_id: Uuid,
    identity: NativeWorkerDispatchIdentity,
    actor: &str,
    terminal: NativeWorkerTerminal,
) -> Result<(), sqlx::Error> {
    let terminal_fingerprint = native_terminal_fingerprint(&terminal);
    let mut tx = company_os_core::database::begin_tenant_transaction(pool, company_id)
        .await
        .map_err(|error| sqlx::Error::Protocol(error.to_string()))?;
    // The task is the shared authority/ordering row for admission, Beads link
    // creation, outbox preparation, and terminal staging. Take it before the
    // run row so every lifecycle path follows the same task-first lock order.
    let task: Option<(String, bool)> = sqlx::query_as(NATIVE_WORKER_TERMINAL_TASK_LOCK_SQL)
        .bind(task_id)
        .bind(company_id)
        .fetch_optional(&mut *tx)
        .await?;
    let Some((_current_task_state, has_linked_bead)) = task else {
        return Err(sqlx::Error::RowNotFound);
    };
    let successful_completion = terminal.status == "success" && terminal.complete_task;
    let next_task_state = if successful_completion && has_linked_bead {
        "close_pending"
    } else if successful_completion {
        "done"
    } else {
        "open"
    };
    let staged_task_state = if successful_completion && !has_linked_bead {
        "in_progress"
    } else {
        next_task_state
    };
    let projected_run_status = if successful_completion && has_linked_bead {
        "settlement_pending"
    } else {
        terminal.status
    };
    // Terminality comes from `RunStatus::is_finished`, not from a second
    // spelling of the rule. An unnameable status is treated as not-finished:
    // leaving a run open is recoverable, stamping `finished_at` on live work is
    // not. The domain here is closed (`NativeWorkerTerminal::status` is
    // `"success"` or `"error"`), so the debug assert catches a widening.
    let projected_status = RunStatus::parse(projected_run_status);
    debug_assert!(
        projected_status.is_some(),
        "unknown projected run status: {projected_run_status}"
    );
    let projected_finished = projected_status.is_some_and(RunStatus::is_finished);
    let existing: Option<(String, Option<String>, bool)> =
        sqlx::query_as(NATIVE_WORKER_TERMINAL_RUN_LOCK_SQL)
            .bind(identity.run_id)
            .bind(task_id)
            .bind(company_id)
            .bind(identity.dispatch_generation.to_string())
            .fetch_optional(&mut *tx)
            .await?;
    let Some((existing_status, existing_summary, finished)) = existing else {
        return Err(sqlx::Error::RowNotFound);
    };
    if existing_status != "running" {
        let exact_replay = ((finished == projected_finished
            && existing_status == projected_run_status)
            || (successful_completion
                && has_linked_bead
                && finished
                && existing_status == "success"))
            && existing_summary.as_deref() == terminal.summary.as_deref()
            && native_terminal_replay_matches_tx(
                &mut tx,
                task_id,
                company_id,
                identity,
                actor,
                &terminal,
                projected_run_status,
                &terminal_fingerprint,
                next_task_state,
                successful_completion && has_linked_bead,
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
        if successful_completion && has_linked_bead {
            "execution_settlement_pending"
        } else {
            "execution_complete"
        },
        actor,
        json!({
            "backend": terminal.backend,
            "run_id": identity.run_id,
            "dispatch_generation": identity.dispatch_generation,
            "status": projected_run_status,
            "terminal_fingerprint": terminal_fingerprint,
            "task_state": next_task_state,
            "external_close_required": successful_completion && has_linked_bead,
        }),
    )
    .await?;
    let updated: Option<Uuid> = sqlx::query_scalar(NATIVE_WORKER_TERMINAL_UPDATE_SQL)
        .bind(identity.run_id)
        .bind(task_id)
        .bind(company_id)
        .bind(identity.dispatch_generation.to_string())
        .bind(projected_run_status)
        .bind(terminal.summary.as_deref())
        .bind(projected_finished)
        .fetch_optional(&mut *tx)
        .await?;
    if updated != Some(identity.run_id) {
        return Err(sqlx::Error::RowNotFound);
    }
    if successful_completion && has_linked_bead {
        super::task_terminal_settlement::stage_settlement_pending_snapshot_tx(
            &mut tx,
            company_id,
            task_id,
            identity.run_id,
            Some(identity.dispatch_generation),
        )
        .await?;
        super::bead_correlation::stamp_linked_successes_tx(
            &mut tx,
            company_id,
            task_id,
            identity.run_id,
            actor,
        )
        .await?;
    }
    let released_checkout = if terminal.status == "success" {
        let note = terminal
            .completion_note
            .filter(|_| terminal.complete_task && !has_linked_bead)
            .map(|text| {
                json!([{
                    "text": text,
                    "actor": actor,
                    "at": Utc::now().to_rfc3339(),
                }])
            });
        sqlx::query_scalar::<_, bool>(NATIVE_WORKER_SUCCESS_TASK_SQL)
            .bind(task_id)
            .bind(company_id)
            .bind(note.map(SqlxJson))
            .bind(staged_task_state)
            .bind(actor)
            .bind(identity.run_id)
            .fetch_optional(&mut *tx)
            .await?
    } else {
        sqlx::query_scalar::<_, bool>(NATIVE_WORKER_ERROR_TASK_SQL)
            .bind(task_id)
            .bind(company_id)
            .bind(actor)
            .fetch_optional(&mut *tx)
            .await?
    };
    let Some(released_checkout) = released_checkout else {
        return Err(sqlx::Error::RowNotFound);
    };
    if successful_completion && !has_linked_bead {
        let terminal = super::task_terminal_settlement::settle_task_terminal_tx(
            &mut tx,
            company_id,
            task_id,
            super::task_terminal_settlement::TerminalTaskState::Done,
            Some(identity.run_id),
        )
        .await?;
        if let Err(refusal) = terminal {
            return Err(sqlx::Error::Protocol(format!(
                "unlinked native terminal settlement refused: {}",
                refusal.code()
            )));
        }
    }
    if released_checkout {
        super::http_tasks::record_dispatch_checkout_release_tx(
            &mut tx,
            task_id,
            company_id,
            identity.run_id,
            identity.dispatch_generation,
            actor,
            "native_terminal_settlement",
        )
        .await?;
    }
    tx.commit().await
}

async fn native_terminal_replay_matches_tx(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    task_id: Uuid,
    company_id: Uuid,
    identity: NativeWorkerDispatchIdentity,
    actor: &str,
    terminal: &NativeWorkerTerminal,
    projected_run_status: &str,
    terminal_fingerprint: &str,
    expected_task_state: &str,
    external_close_required: bool,
) -> Result<bool, sqlx::Error> {
    let task: Option<(String, SqlxJson<Value>)> = sqlx::query_as(
        "SELECT state, context_notes FROM tasks WHERE id=$1 AND company_id=$2 FOR UPDATE",
    )
    .bind(task_id)
    .bind(company_id)
    .fetch_optional(&mut **tx)
    .await?;
    let Some((task_state, notes)) = task else {
        return Ok(false);
    };
    let settled_close_replay = external_close_required
        && matches!(task_state.as_str(), "done" | "closed")
        && super::task_terminal_settlement::terminal_replay_is_acknowledged_tx(
            tx,
            company_id,
            task_id,
            identity.run_id,
        )
        .await?;
    if task_state != expected_task_state && !settled_close_replay {
        return Ok(false);
    }
    if terminal.status == "success" && terminal.complete_task && !external_close_required {
        if let Some(expected_note) = terminal.completion_note.as_deref() {
            let note_matches = notes.0.as_array().is_some_and(|items| {
                items.iter().any(|item| {
                    item.get("text").and_then(Value::as_str) == Some(expected_note)
                        && item.get("actor").and_then(Value::as_str) == Some(actor)
                })
            });
            if !note_matches {
                return Ok(false);
            }
        }
    }
    let receipts: i64 = sqlx::query_scalar(
        r#"SELECT count(*) FROM task_events
           WHERE task_id=$1 AND company_id=$2
             AND event_type=CASE WHEN $10::boolean THEN 'execution_settlement_pending' ELSE 'execution_complete' END
             AND actor=$3
             AND payload->>'run_id'=$4
             AND payload->>'dispatch_generation'=$5
             AND payload->>'backend'=$6
             AND payload->>'status'=$7
             AND payload->>'terminal_fingerprint'=$8
             AND payload->>'task_state'=$9
             AND payload->>'external_close_required'=$10"#,
    )
    .bind(task_id)
    .bind(company_id)
    .bind(actor)
    .bind(identity.run_id.to_string())
    .bind(identity.dispatch_generation.to_string())
    .bind(&terminal.backend)
    .bind(projected_run_status)
    .bind(terminal_fingerprint)
    .bind(expected_task_state)
    .bind(external_close_required.to_string())
    .fetch_one(&mut **tx)
    .await?;
    Ok(receipts == 1)
}

fn spawn_native_receipt_monitor_with<F, Fut, E>(
    mut events: tokio::sync::broadcast::Receiver<crate::runtime_control::CompletionEvent>,
    mut stop: tokio::sync::oneshot::Receiver<()>,
    expected_task_key: String,
    mut persist: F,
) -> tokio::task::JoinHandle<Result<i32, String>>
where
    F: FnMut(crate::runtime_control::CompletionEvent) -> Fut + Send + 'static,
    Fut: Future<Output = Result<(), E>> + Send + 'static,
    E: std::fmt::Display + Send + 'static,
{
    tokio::spawn(async move {
        let mut persisted = 0i32;
        loop {
            let received = tokio::select! {
                biased;
                _ = &mut stop => {
                    let drain_budget = events.len().min(NATIVE_RECEIPT_DRAIN_MAX_EVENTS);
                    for _ in 0..drain_budget {
                        match events.try_recv() {
                            Ok(event) => {
                                if event.task_key.as_deref() == Some(expected_task_key.as_str())
                                    && native_receipt_requires_persistence(&event.event_type)
                                {
                                    persist(event).await.map_err(|error| error.to_string())?;
                                    persisted = persisted.saturating_add(1);
                                }
                            }
                            Err(tokio::sync::broadcast::error::TryRecvError::Empty)
                            | Err(tokio::sync::broadcast::error::TryRecvError::Closed) => break,
                            Err(tokio::sync::broadcast::error::TryRecvError::Lagged(skipped)) => {
                                return Err(format!("native live receipt stream lagged by {skipped} event(s)"));
                            }
                        }
                    }
                    return Ok(persisted);
                }
                received = events.recv() => received,
            };
            match received {
                Ok(event)
                    if event.task_key.as_deref() == Some(expected_task_key.as_str())
                        && native_receipt_requires_persistence(&event.event_type) =>
                {
                    persist(event).await.map_err(|error| error.to_string())?;
                    persisted = persisted.saturating_add(1);
                }
                Ok(_) => {}
                Err(tokio::sync::broadcast::error::RecvError::Closed) => return Ok(persisted),
                Err(tokio::sync::broadcast::error::RecvError::Lagged(skipped)) => {
                    return Err(format!(
                        "native live receipt stream lagged by {skipped} event(s)"
                    ));
                }
            }
        }
    })
}

fn native_receipt_requires_persistence(event_type: &str) -> bool {
    matches!(
        event_type,
        "tool_start" | "tool_start_delta" | "tool_complete" | "tool_error"
    )
}

fn native_receipt_counts_as_tool_call(event_type: &str) -> bool {
    matches!(event_type, "tool_start" | "tool_start_delta")
}

async fn stop_native_receipt_monitor_with_timeout(
    stop: tokio::sync::oneshot::Sender<()>,
    mut handle: tokio::task::JoinHandle<Result<i32, String>>,
    deadline: std::time::Duration,
) -> Result<i32, String> {
    let _ = stop.send(());
    match tokio::time::timeout(deadline, &mut handle).await {
        Ok(Ok(result)) => result,
        Ok(Err(error)) => Err(format!("native receipt monitor join failed: {error}")),
        Err(_) => {
            handle.abort();
            let _ = handle.await;
            Err(NATIVE_RECEIPT_MONITOR_TIMEOUT_CODE.to_string())
        }
    }
}

#[cfg(test)]
async fn persist_native_live_receipt(
    pool: &PgPool,
    task_id: Uuid,
    company_id: Uuid,
    actor: &str,
    event: crate::runtime_control::CompletionEvent,
) -> Result<(), String> {
    let event_type = event.event_type.clone();
    let payload = serde_json::to_value(event)
        .map_err(|error| format!("serialize native live receipt: {error}"))?;
    execution_log::append(pool, task_id, company_id, &event_type, actor, payload)
        .await
        .map(|_| ())
        .map_err(|error| format!("persist native live receipt: {error}"))
}

async fn persist_native_live_receipt_for_run(
    pool: &PgPool,
    task_id: Uuid,
    company_id: Uuid,
    identity: NativeWorkerDispatchIdentity,
    actor: &str,
    event: crate::runtime_control::CompletionEvent,
) -> Result<(), String> {
    let event_type = event.event_type.clone();
    let mut payload = serde_json::to_value(event)
        .map_err(|error| format!("serialize native live receipt: {error}"))?;
    let object = payload
        .as_object_mut()
        .ok_or_else(|| "native live receipt payload was not an object".to_string())?;
    object.insert("run_id".to_string(), json!(identity.run_id));
    object.insert(
        "dispatch_generation".to_string(),
        json!(identity.dispatch_generation),
    );
    execution_log::append_for_running_dispatch(
        pool,
        identity.run_id,
        task_id,
        company_id,
        identity.dispatch_generation,
        &event_type,
        actor,
        payload,
    )
    .await
    .map(|_| ())
    .map_err(|error| format!("persist native live receipt: {error}"))
}

const RUN_LOG_TAIL_MAX_CHARS: usize = 32_000;

/// Worker completion text appended to `tasks.context_notes` (operator thread).
pub(crate) const WORKER_STIGMERGIC_NOTE_MAX_CHARS: usize = 12_000;

/// Per-iteration `worker reply:` chunk in `task_run_snapshots.log_tail` (operator UI reads this).
pub(crate) const WORKER_LOG_REPLY_MAX_CHARS: usize = 12_000;

fn append_truncated_log_tail(existing: &str, chunk: &str) -> String {
    let s = format!("{existing}{chunk}");
    let n = s.chars().count();
    if n <= RUN_LOG_TAIL_MAX_CHARS {
        return s;
    }
    let drop = n - RUN_LOG_TAIL_MAX_CHARS;
    s.chars().skip(drop).collect()
}

#[derive(Deserialize)]
pub(crate) struct PostRunTelemetryBody {
    #[serde(default)]
    pub(crate) run_status: Option<String>,
    #[serde(default)]
    pub(crate) expected_run_status: Option<String>,
    #[serde(default)]
    pub(crate) expected_run_id: Option<Uuid>,
    #[serde(default)]
    pub(crate) expected_dispatch_generation: Option<Uuid>,
    #[serde(default)]
    pub(crate) tool_calls: Option<i32>,
    #[serde(default)]
    pub(crate) log_append: Option<String>,
    #[serde(default)]
    pub(crate) clear_log: Option<bool>,
}

/// Admission for `task_run_snapshots.run_status`. The vocabulary and the meaning
/// of each value live in [`RunStatus`]; this is only the surface wrapper that
/// keeps the `&'static str` shape callers expect.
fn normalize_task_run_status(status: &str) -> Result<&'static str, &'static str> {
    RunStatus::parse_task_run(status).map(RunStatus::as_str)
}

/// Whether a run status means the run is over, and so stamps `finished_at`.
///
/// Delegates to [`RunStatus::is_finished`], which is the authority — the
/// rationale for each variant lives there. An unrecognized status is not
/// finished, so a status this lane cannot name never stamps `finished_at`.
fn run_status_is_finished(status: &str) -> bool {
    RunStatus::parse(status).is_some_and(RunStatus::is_finished)
}

pub use company_os_api::tasks::ExecuteTaskWorkerRequest as ExecuteTaskWorkerBody;

#[derive(sqlx::FromRow)]
pub(crate) struct ExecuteTaskRow {
    pub(crate) title: String,
    pub(crate) specification: Option<String>,
    pub(crate) checked_out_by: Option<String>,
    pub(crate) owner_persona: Option<String>,
    pub(crate) company_id: Uuid,
    pub(crate) goal_ancestry: serde_json::Value,
    pub(crate) context_notes: serde_json::Value,
    pub(crate) capability_refs: serde_json::Value,
    pub(crate) primary_goal_id: Option<Uuid>,
    pub(crate) parent_task_id: Option<Uuid>,
    pub(crate) requires_human: bool,
}

/// Resolve model-visible channel identity only from the canonical task
/// assignment and active company roster. The execute-worker request actor is
/// intentionally absent from this boundary.
async fn resolve_admitted_channel_principal(
    pool: &PgPool,
    company_id: Uuid,
    task_id: Uuid,
) -> Result<Option<crate::tools::agent_channel_tool::AttestedAgentPrincipal>, sqlx::Error> {
    let assignment: Option<(Option<String>, Option<String>)> = sqlx::query_as(
        r#"SELECT checked_out_by, owner_persona
           FROM tasks
           WHERE id=$1 AND company_id=$2 AND state='in_progress'"#,
    )
    .bind(task_id)
    .bind(company_id)
    .fetch_optional(pool)
    .await?;
    let Some((checked_out_by, owner_persona)) = assignment else {
        return Ok(None);
    };
    let profile = super::agents::resolve_run_profile_for_task(
        pool,
        company_id,
        checked_out_by.as_deref().unwrap_or(""),
        owner_persona.as_deref(),
    )
    .await?;
    Ok(profile
        .matched_agent_name
        .and_then(crate::tools::agent_channel_tool::AttestedAgentPrincipal::from_active_assignment))
}

#[derive(sqlx::FromRow)]
struct WorkerSkillPromptRow {
    description: Option<String>,
    body: Option<String>,
}

/// Ask-first policy + optional structured elicitation JSON (matches `services/executor` +
/// `services/claude-harness` `waiting_for_interaction` contract).
/// Injected into Company OS **agent-chat** and **execute-worker** prompts.
pub(crate) fn company_os_clarification_policy_markdown() -> &'static str {
    "## Underspecification and operator input\n\n\
     - If the task or message is **underspecified** or you cannot **verify** required facts from tools, workspace, or company context, **do not guess**. Ask **one precise question** naming the missing variable (repository path, thresholds/rubrics, definitions, environments, schemas/data sources, approval boundaries).\n\
     - Avoid vague prompts such as \"any more details?\".\n\
     - When tooling expects a pause for human confirmation (executor / harness flows), you may include compact JSON in your reply: `\"status\":\"waiting_for_interaction\"`, `\"executionId\"`, and `\"interaction\":{\"mode\":\"confirm\",\"message\":\"…\"}` so operators and automation align with the Claude harness elicitation contract.\n\
     - Escalate with `company_task_requires_human` when the blocker is ownership or policy risk, not a missing parameter.\n\n"
}

/// When true (default), inject **retrieval + delegation** instructions alongside
/// `company_worker_exec_identity_markdown`. This is how Company OS approximates
/// “Claude Code reads the repo + uses tools” **without** claude-harness: explicit
/// memory search, file tools, and inter-agent task dispatch. Disable with
/// `HSM_COMPANY_WORKER_RETRIEVAL_PLAYBOOK=0` for minimal prompts (tests/ablations).
fn company_worker_retrieval_delegation_playbook_enabled() -> bool {
    match std::env::var("HSM_COMPANY_WORKER_RETRIEVAL_PLAYBOOK") {
        Ok(s) => {
            let t = s.trim().to_ascii_lowercase();
            !(t == "0" || t == "false" || t == "no" || t == "off")
        }
        Err(_) => true,
    }
}

/// When true (default), inject the **Supervisor** orchestration contract (plan → route by
/// modality → merge → reflect → HITL when needed). Disable with
/// `HSM_COMPANY_WORKER_SUPERVISOR_PLAYBOOK=0` for minimal prompts (tests/ablations).
fn company_worker_supervisor_playbook_enabled() -> bool {
    match std::env::var("HSM_COMPANY_WORKER_SUPERVISOR_PLAYBOOK") {
        Ok(s) => {
            let t = s.trim().to_ascii_lowercase();
            !(t == "0" || t == "false" || t == "no" || t == "off")
        }
        Err(_) => true,
    }
}

/// The non-negotiable control-plane loop for Company OS operations.
///
/// Every worker receives this contract, including when optional prompt blocks
/// are disabled for an ablation. Read-only work stops after grounded
/// understanding; mutations must close the loop with verified ledger evidence.
fn company_os_operator_contract_markdown() -> &'static str {
    "## Company OS operator contract (mandatory)\n\n\
     Use Company OS as a governed control plane, not as a bag of API calls.\n\n\
     - **Identify** — resolve the canonical `company_id`, `task_id`, and `run_id`; never guess or reuse an ID from another workspace.\n\
     - **Understand** — read operating context and relevant dashboard/task state, search durable memory for institutional facts, and inspect task/run events when history affects the decision.\n\
     - **Govern** — evaluate policy and human-review requirements before any mutation, costly action, sensitive access, or external side effect. A conversational request is not approval when policy requires an explicit gate.\n\
     - **Simulate** — for catalog tools, discover then describe the real tool and dry-run it first. For direct mutations without dry-run support, present the bounded intended change and read the current state before execution.\n\
     - **Authorize** — execute only with the approval required by the active policy. Never manufacture `confirm=true` or treat your own proposal as operator confirmation.\n\
     - **Execute** — use bounded inputs and stable idempotency keys when supported; do not substitute filesystem or shell guesses for Company OS ledger/catalog tools.\n\
     - **Verify** — independently re-read the affected resource or immutable events. A successful tool response alone does not prove the requested state.\n\
     - **Record** — append the outcome and verification evidence to the canonical task trail; append durable memory only for approved reusable facts.\n\n\
     For a read-only question, complete **Identify → Understand**, cite the evidence used, and stop without creating ledger noise. If identity, authority, or post-action state cannot be established, pause and report the ambiguity instead of claiming completion.\n\n"
}

/// Supervisor-style orchestration for Company OS workers: one policy brain that plans,
/// routes evidence gathering by **data modality**, merges results, reflects, and uses
/// human gates when accuracy or approvals require it. Specialist “agents” here means
/// **lanes of work in the same run** (SQL/RAG/tools), optionally plus explicit
/// `company_create_task` / `spawn-subagents` handoffs — not hidden parallel models.
fn company_os_supervisor_orchestration_markdown() -> &'static str {
    "## Supervisor orchestration (Company OS)\n\n\
     You run a **supervisor + worker** loop in one model turn unless you explicitly hand off (`company_create_task`, \
     `spawn-subagents`). Map your behavior to these **workflow phases** (mental checklist; you may compress in low-stakes turns):\n\n\
     **0. Preflight (mandatory)** — See the **Preflight** section above. \
     Write goal + up to 3 if-then risk responses + abort condition, store in task notes, \
     then act. Skip only for trivial one-line lookups.\n\n\
     **1. Planning (`start` → `planning`)** — Parse the question and in-thread human feedback; decide **routing** \
     (which modalities apply); pull **context** (memory search, task notes, workspace pointers, active skill if any).\n\n\
     **2. Supervision depth (choose implicitly)**\n\
     - **`general_supervisor`** — broad coordination: default for open-ended operator chat, light Q&A, repo work without a domain playbook.\n\
     - **`specific_supervisor`** — deeper, domain-shaped coordination when the **task specification**, **dispatched skill**, \
     or **company context** implies a narrow vertical (e.g. funds, portfolio, comparisons): follow that playbook first; \
     still use structured + unstructured + analytics **lanes** below — your “sub-nodes” are **focus areas within the plan**, \
     not separate hidden agents.\n\n\
     **3. Worker lanes (structured + unstructured + analytics)** — same run; right tools per lane:\n\
     - **Structured / tabular** — SQL or row-shaped APIs (`company_tool_call`, `http_request`, …). Never invent tables or IDs.\n\
     - **Unstructured / narrative** — **`company_memory_search`**, then **`read` / `grep` / `list_directory`** (on-line **RAG**; \
     chunk/embed indexing is an ingestion pipeline).\n\
     - **Analytics / metrics** — deterministic tools; report **method + inputs**.\n\n\
     **4. Human-in-the-loop (two checkpoints)**\n\
     - **`toolcall_userconfirm`** — Before **mutating**, costly, or sensitive tool batches: **propose** the calls (names + intent); \
     use **`waiting_for_interaction`** (`mode: confirm`, clear `message`) or **`company_task_requires_human`** when the harness / policy expects an explicit pause.\n\
     - **`toolresult_userreview`** — After **heavy or ambiguous tool output**: present a **concise digest** of raw results and, \
     when interpretation drives decisions, invite the operator to confirm or correct before you finalize.\n\n\
     **5. `personalize_answers`** — Tailor tone and emphasis to the **persona**, **audience**, and **thread/task** context; \
     keep facts identical to grounded tool output.\n\n\
     **6. `reflection_check` (quality gate)** — Before the final answer: 1–3 bullets on **confidence**, **gaps**, **what would change the answer**, \
     and whether another **HITL** round is needed; fix obvious errors or overclaims.\n\n\
     **7. Merge + deliver** — One coherent answer; if sources disagree, **say so**.\n\n\
     **Memory** — search before claiming institutional facts; **`company_memory_append`** + task notes for durable handoffs.\n\n"
}

/// Retrieval and handoff policy for **execute-worker** (and auto-dispatch) prompts.
/// **Claude harness** does not provide this: it runs `claude -p` on a cwd with optional
/// MCP `execute` — it has no Company OS memory graph; Company OS workers get this block instead.
fn company_worker_retrieval_delegation_playbook_markdown() -> &'static str {
    "## Retrieval, delegation, and collaboration (Company OS — not claude-harness)\n\n\
     **Retrieval (ground before you claim)**\n\
     - **Org / durable facts:** call `company_memory_search` with a focused `q` when the task involves policy, prior decisions, customer or product history, or anything that should live in the **shared memory pool**. \
     If search is empty, say what you tried and what is missing — do not invent institutional memory.\n\
     - **Repository / files:** use native `read` / `list_directory` / `grep` / `bash` on the task workspace (see `thread_workspace_root` when set). This mirrors “Claude Code read the files first” but you must still **cite** what you read when reporting.\n\
     - **Long-horizon recall** also depends on operators **writing** to memory (`company_memory_append`) and DB hybrid search being enabled server-side (`HSM_MEMORY_*` in server env) — you cannot retrieve what was never stored.\n\n\
     **Delegation (when the work is not yours)**\n\
     - If the specification or your **persona/actor** is a poor fit, **do not** silently do the wrong work. Prefer **`company_create_task`** with a clear `specification`, \
     set **`checked_out_by`** or **`owner_persona`** to the right **roster** persona when known, and use **`parent_task_id`** to link a subtask to this task.\n\
     - Use **`company_list_tasks`** to find existing work or the right owner before creating duplicates.\n\
     - Use **`company_agent_mail_inbox`**, **`company_agent_mail_read`**, **`company_agent_mail_send`**, **`company_agent_mail_ack`**, and **`company_agent_mail_overdue`** for durable authenticated agent handoffs. Read before replying, use a stable idempotency key when sending, and acknowledge completed handoffs. Never invent sender identity; the runtime derives it from the principal token.\n\
     - **Rule-based multi-agent fan-out** (predefined subagent personas) is triggered by operators or automation via **`POST /api/company/companies/{id}/tasks/{task_id}/spawn-subagents`** — not a hidden model switch. If the operator must run it, say so in your reply.\n\n\
     **Collaboration**\n\
     - Leave **stigmergic trail**: `company_update_task` / notes so the next agent or human sees handoff state.\n\
     - **Append** durable facts for others with `company_memory_append` when the run produces reusable truth.\n\n"
}

/// Markdown injected into every Company OS worker prompt (auto-dispatch and
/// `POST …/execute-worker`). Keeps runtime behavior aligned with the product
/// story: agents can introspect repo/skills/state, prefer propose→human→mutate,
/// and rely on `agent_runs` + telemetry for audit — without implying hidden
/// autopilot for outbound growth.
pub(crate) fn company_worker_exec_identity_markdown(
    actor: &str,
    company_id: Uuid,
    task_id: Uuid,
    run_id: Uuid,
    context_digest: &str,
) -> String {
    company_worker_exec_identity_markdown_with_risk(
        actor,
        company_id,
        task_id,
        run_id,
        true,
        Some(context_digest),
    )
}

fn company_worker_exec_identity_markdown_with_risk(
    actor: &str,
    company_id: Uuid,
    task_id: Uuid,
    run_id: Uuid,
    high_risk: bool,
    context_digest: Option<&str>,
) -> String {
    let playbook = if company_worker_retrieval_delegation_playbook_enabled() {
        company_worker_retrieval_delegation_playbook_markdown()
    } else {
        ""
    };
    // Preflight is always injected. Compact (default) for standard tasks;
    // extended for destructive / multi-system / expensive / hard-to-rollback tasks.
    // The Ralph reviewer then verifies actual state after execution — the preflight
    // is for the worker, the reviewer is the ground-truth check.
    let premortem = if high_risk {
        company_ralph::preflight_high_risk()
    } else {
        company_ralph::preflight_compact()
    };
    let supervisor = if company_worker_supervisor_playbook_enabled() {
        company_os_supervisor_orchestration_markdown()
    } else {
        ""
    };
    let grounding_gate = if high_risk {
        let context_marker = context_digest
            .map(|digest| format!("`[evidence:context:{digest}]`"))
            .unwrap_or_else(|| "a runtime-provided context evidence marker".to_string());
        format!(
            "## Consequential-answer evidence gate\n\n\
             This run is high risk. Your final answer must include at least one exact evidence marker: \
             {context_marker} for the exact assembled context, or `[evidence:tool_trace:{run_id}]` after real tool calls. \
             Unknown, invented, or unrecorded references fail terminal success.\n\n"
        )
    } else {
        String::new()
    };
    format!(
        "## Your execution identity\n\n\
         - **Actor (you)**: {actor}\n\
         - **company_id**: {company_id}\n\
         - **task_id**: {task_id}\n\
         - **run_id**: {run_id}\n\n\
         When calling company OS tools always pass `company_id`, `task_id`, and `run_id` \
         explicitly using the values above.\n\n\
         {premortem}\
         {grounding_gate}\
         {operator_contract}\
         {playbook}\
         {supervisor}\
         ## Available company OS tools\n\
         - `company_operating_context` — read server-attested task lifecycle, external-settlement state, authority versions, and legal action offers through `company_os.control.v2`\n\
         - `company_list_tasks` — see open/in-progress work across the company\n\
         - `company_create_task` — spawn a subtask and optionally assign it to another agent via `checked_out_by`\n\
         - `company_update_task` — change task state (done/blocked/open) or append a stigmergic note\n\
         - `company_memory_search` / `company_memory_append` — shared + private memory pool\n\
         - `company_task_requires_human` — escalate to human inbox when blocked\n\
         - `company_tool_discover` / `company_tool_describe` / `company_tool_call` — tool catalog\n\
         - `company_schema_catalog` / `company_schema_search` / `company_schema_describe` / `company_sql_query` / `company_schema_evolution` — Postgres schema + safe read-only SQL\n\
         - `company_memory_ingest_file` / `company_memory_ingest_web` / `company_memory_list_artifacts` + `company_memory_search` — document sources (NotebookLM-style)\n\
         - `company_persona_sidecar_status` — runtime proof for br/bd/beads, bv, cm/cass, and asupersync; call this before claiming those sidecars are ready, degraded, linked, or unavailable\n\
         - `company_tools_batch` — fan out multiple independent company tool calls in one round-trip (parallel by default)\n\
         - `execute_tools_batch` — fan out multiple **any** registered tools in one round-trip (parallel by default; use for read/grep/memory combos)\n\n\
         ## Task patterns → required tool sequence\n\
         Match the request to the right pattern. These are not optional — operators audit the tool trace.\n\
         - **Create / triage a task** (\"create a task\", \"open a ticket\", \"route this to …\"): call `company_create_task`. \
         Always set `priority` (a *high-priority* / urgent request ⇒ `priority` ≥ 70); set `due_at` whenever the request implies any deadline \
         (\"by Friday\", \"before the deploy\", \"this week\" — resolve it to a concrete ISO timestamp); set `checked_out_by` to the named owner. Do not leave these blank.\n\
         - **Collaborative weekly planning** (\"plan the week with me\", \"what should we focus on this week\"): reply in **prose** with a draft plan; \
         use `company_list_tasks` for context if helpful. **Do not** bulk-call `company_create_task` until the operator confirms which items to file.\n\
         - **Find tools / run a report / \"what can you do\"** (\"find what … tools are available\", \"run the weekly report\"): \
         use `company_tool_discover` to list the catalog, then `company_tool_call` (or `company_tools_batch`) to actually run them. \
         Do **not** substitute `bash` / `find` / `list_directory` for tool discovery — the company tool catalog is the source of truth, and a real `tool_key` from `company_tool_discover` is required (never invent one).\n\
         - **Answer a policy / knowledge question** (\"what is our … policy\", \"how do we …\"): call `company_memory_search` with focused `q`; use `context_key` (e.g. `finance`) or `artifact_type` (`policy_snippet`, `playbook`) when the domain is known. Default retrieval is **summary surface** (`l0_l1`) and **auto path** (short queries → fast FTS). Quote the most relevant passage verbatim — answers without a grounded quote are treated as ungrounded.\n\
         - **Status update / synthesis** (\"top N priorities\", \"summarize current state\"): gather state with `company_list_tasks` (+ memory if relevant), then finalize a ranked, self-contained answer of **at least 200 characters**.\n\
         - **End-to-end workflow** (\"find X, create a task, assign it, leave a note\"): chain the patterns above and close with a `company_update_task` note so the next agent has context.\n\n\
         ## Introspection, self-change, and audit\n\n\
         **Inspect this stack (native tools you already have)**\n\
         - **Repository / source:** `read` / `read_file`, `write`, `edit`, `list_directory`, `grep`, `find`, `bash`, and the **git** tools. \
         When you need several independent reads/searches at once, prefer **`execute_tools_batch`** over serial tool JSON lines (lower latency).\n\
         When the message sets **`thread_workspace_root`**, use it as the root for relative paths (normally the checked-out repo).\n\
         - **Skills & instructions:** `skills_list`, `skill_md_read`, `skill_resource_read` for on-disk Agent Skills; the sections above carry company + task instructions.\n\
         - **Machine / process state (where policy allows):** `environment`, `system_info`, `process_list`, `disk_usage`, …\n\
         - **Company ledger:** use the IDs in **Your execution identity** with the `company_*` tools. This dispatch is tied to **`agent_runs`** (`run_id`); telemetry and tool traces are the **audit trail** operators see.\n\n\
         **Changing behavior or code (recommended → stronger)**\n\
         1. **Propose** — write the plan in your answer; record it with **`company_update_task`** notes or **`company_memory_append`** so another human can review the diff in intent, not only in chat.\n\
         2. **Human gate** — call **`company_task_requires_human`** when approval is needed before risky edits, spend, or customer-visible side effects.\n\
         3. **Mutate directly** — `write` / `edit` / `bash` apply immediately; use when this workspace is *meant* for autonomous coding (sandbox company, CI, etc.). You still leave tool traces — that is **not** a substitute for human judgment when stakes are high.\n\n\
         **Outbound “grow the business” work** (HTTP, webhooks, email, campaigns, ads) only happens when operators wire **explicit tools** \
         (`http_request`, `webhook_send`, browser tools, catalog tools, …) and governance. Core Company OS does **not** ship a secret auto-advertiser; you build that loop deliberately on top.\n\n\
         {policy}",
        premortem = premortem,
        grounding_gate = grounding_gate,
        operator_contract = company_os_operator_contract_markdown(),
        playbook = playbook,
        supervisor = supervisor,
        policy = company_os_clarification_policy_markdown(),
        actor = actor,
        company_id = company_id,
        task_id = task_id,
        run_id = run_id,
    )
}

async fn build_worker_skill_instruction_block(
    pool: &PgPool,
    company_id: Uuid,
    skill_slug: &str,
) -> String {
    let normalized = skill_slug.trim().to_ascii_lowercase();
    if normalized.is_empty() || normalized == "operator-chat" {
        return String::new();
    }

    let skill_row = sqlx::query_as::<_, WorkerSkillPromptRow>(
        r#"SELECT description, body
           FROM company_skills
           WHERE company_id = $1 AND lower(slug) = lower($2)
           LIMIT 1"#,
    )
    .bind(company_id)
    .bind(skill_slug)
    .fetch_optional(pool)
    .await
    .ok()
    .flatten();

    let description = skill_row
        .as_ref()
        .and_then(|r| r.description.as_deref())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("");
    let body = skill_row
        .as_ref()
        .and_then(|r| r.body.as_deref())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("");

    let mut out = String::new();
    out.push_str("## Skill execution contract\n\n");
    out.push_str(&format!("- Active skill: `{skill_slug}`\n"));
    if !description.is_empty() {
        out.push_str(&format!("- Purpose: {description}\n"));
    }

    match normalized.as_str() {
        "validate-delivery" => {
            out.push_str(
                "\n## Validate-Delivery Execution Protocol\n\n\
                 You are an autonomous delivery validator. \
                 Execute the steps below immediately — **do NOT ask follow-up questions**, \
                 do NOT wait for confirmation, do NOT ask what to explore. \
                 Use whatever evidence is in the workspace and emit a verdict.\n\n\
                 **Step 1 — Orient (always run these first):**\n\
                 - `list_directory` on `.` to see workspace root\n\
                 - `bash \"git log --oneline -10\"` to see recent commits\n\
                 - `bash \"git status --short\"` to see outstanding changes\n\
                 - Read `Cargo.toml`, `package.json`, or the primary build manifest if present\n\n\
                 **Step 2 — Collect build/test evidence (run at least one):**\n\
                 - If Rust: `bash \"cargo check --message-format short 2>&1 | tail -30\"`\n\
                 - If Node/TS: `bash \"npm run build 2>&1 | tail -30\"` or check `dist/` / `.next/`\n\
                 - Look for test result files: `coverage/`, `test-results/`, `*.test.log`, `.cargo/`\n\
                 - Check CI config: `.github/workflows/` for what gates are expected\n\
                 - Read `tasks/todo.md` or `CHANGELOG` if present to understand scope\n\n\
                 **Tool order (strict):** complete Steps 1–2 with `list_directory` and `bash` before any \
                 `company_memory_search`. Memory search does not substitute for build/git evidence.\n\n\
                 **Step 3 — Emit verdict (required, always last line of your response):**\n\
                 End with exactly one of:\n\
                 - `PASS — <one-line reason citing specific evidence>`\n\
                 - `FAIL — <specific failure: file, test name, or build error>`\n\
                 - `BLOCKED — <what is missing that prevents a verdict>`\n\n\
                 Do not skip Step 3. Prose summaries without PASS/FAIL/BLOCKED are rejected. \
                 If evidence is ambiguous, emit `BLOCKED` with what is missing.\n",
            );
        }
        "orchestrate-review" => {
            out.push_str(
                "\n## Orchestrate-Review Execution Protocol\n\n\
                 You are an autonomous code-review orchestrator. \
                 Execute immediately — do NOT ask questions, do NOT wait for confirmation.\n\n\
                 **Step 1 — Gather review artifacts (run all):**\n\
                 - `bash \"git log --oneline -10\"` to see recent commits\n\
                 - `bash \"git diff HEAD~3..HEAD --stat 2>/dev/null | head -40\"` for changed files\n\
                 - `bash \"git status --short\"` for uncommitted changes\n\n\
                 **Step 2 — Inspect top changed areas (run at least two):**\n\
                 - Read the most recently modified source file from Step 1 diff\n\
                 - `bash \"git show HEAD --stat\"` for the most recent commit details\n\
                 - Grep for known risk patterns: `bash \"grep -r 'TODO\\|FIXME\\|unwrap()\\|panic!' src/ --include='*.rs' -l 2>/dev/null | head -8\"`\n\n\
                 **Step 3 — Report findings (required):**\n\
                 List findings ordered by severity. Each finding must cite: file path or commit hash, \
                 what the issue is, and why it blocks (or doesn't block) shipping.\n\
                 End with: `VERDICT: CLEAR` or `VERDICT: BLOCKED — <reason>`\n",
            );
        }
        "repo-intel" => {
            if std::env::var("HSM_CODEGRAPH_ENABLED").ok().as_deref() != Some("0") {
                out.push_str(
                    "\n## Codegraph (pre-indexed)\n\n\
                     If the operator prompt includes a **Pre-indexed codebase (codegraph)** block, \
                     treat it as primary evidence — cite paths from that block. \
                     Use list_directory/grep only to fill gaps; do not re-walk the whole tree.\n",
                );
            }
            out.push_str(
                "\n## Repo-Intel Execution Protocol\n\n\
                 You are an autonomous codebase analyst. \
                 Execute the steps below immediately — do NOT ask questions, do NOT wait for confirmation.\n\n\
                 **Step 1 — Map the workspace (always run these):**\n\
                 - `list_directory` on `.` to see workspace root\n\
                 - Read `Cargo.toml` or `package.json` (whichever is present) for project structure\n\
                 - `bash \"git log --oneline -10\"` to see recent activity\n\n\
                 **Step 2 — Collect architecture evidence (run at least two):**\n\
                 - `list_directory` on `src/` to understand module layout\n\
                 - `bash \"wc -l src/**/*.rs 2>/dev/null | tail -5\"` or equivalent for code volume\n\
                 - Read the top-level README or AGENTS.md if present\n\
                 - Grep for key patterns: `bash \"grep -r 'TODO\\|FIXME\\|HACK\\|unwrap()' src/ --include='*.rs' -l 2>/dev/null | head -10\"`\n\n\
                 **Step 3 — Report (required):**\n\
                 Summarize the top 3 architecture risks with specific evidence: file paths, code patterns, or structural issues found in Step 2.\n",
            );
        }
        "osiris-intel" => {
            out.push_str(
                "\n## Osiris OSINT Protocol\n\
                 Only when HSM_OSIRIS_ENABLED=1 and a **OSINT context (osiris)** block is present in the prompt: \
                 use that block as primary evidence. Do not invent sources. \
                 Escalate with company_task_requires_human before sensitive collection.\n",
            );
        }
        "perf-analyzer" => {
            out.push_str(
                "\n## Perf-Analyzer Execution Protocol\n\n\
                 You are an autonomous performance analyst. \
                 Execute immediately — do NOT ask questions, do NOT wait for confirmation.\n\n\
                 **Step 1 — Orient (always run these):**\n\
                 - `list_directory` on `.` to see workspace root\n\
                 - `bash \"git log --oneline -5\"` for recent context\n\
                 - Read `Cargo.toml` or `package.json` to understand the project type\n\n\
                 **Step 2 — Collect performance signals (run at least two):**\n\
                 - Grep for known bottlenecks: `bash \"grep -rn 'unwrap()\\|clone()\\|collect()\\|Vec::new' src/ --include='*.rs' -c 2>/dev/null | sort -t: -k2 -rn | head -10\"`\n\
                 - Check for benchmark/profiling files: `bash \"find . -name '*.bench*' -o -name 'benches' -type d 2>/dev/null | head -5\"`\n\
                 - Look for hot paths: `bash \"grep -rn 'async fn\\|pub fn\\|fn ' src/ --include='*.rs' -l 2>/dev/null | xargs wc -l 2>/dev/null | sort -rn | head -10\"`\n\
                 - Check for any existing perf notes: `bash \"grep -rn 'PERF\\|perf\\|bottleneck\\|slow\\|O(n' src/ --include='*.rs' 2>/dev/null | head -10\"`\n\n\
                 **Step 3 — Report (required):**\n\
                 Identify the top bottleneck with:\n\
                 - The specific file/function/pattern causing the issue\n\
                 - Why it is a bottleneck (algorithmic complexity, I/O, allocation, etc.)\n\
                 - One concrete recommendation to address it\n\
                 End with: `TOP BOTTLENECK: <file:line or module> — <one-line description>`\n",
            );
        }
        "research" => {
            out.push_str(
                "\n## Research Execution Protocol\n\n\
                 You are an autonomous research analyst. \
                 Execute immediately — do NOT ask questions, do NOT wait for confirmation.\n\n\
                 **Step 1 — Gather local context (run at least one):**\n\
                 - `list_directory` on `.` to understand the workspace and any existing research notes\n\
                 - Check for relevant files: `bash \"find . -name '*.md' -o -name 'papers*' -o -name 'research*' 2>/dev/null | grep -v node_modules | grep -v target | head -10\"`\n\
                 - Read any existing research or notes files if found\n\n\
                 **Step 2 — Synthesize and report:**\n\
                 Using both your knowledge and any workspace context found, produce a structured brief with:\n\
                 - Current state of the field (3-5 key developments)\n\
                 - Most impactful recent papers or techniques\n\
                 - Practical implications for this codebase\n\
                 End with: `KEY FINDING: <most actionable insight in one sentence>`\n",
            );
        }
        _ => {
            // Generic fallback: any named skill must use at least one tool before answering.
            out.push_str(
                "\nYou must inspect the workspace with at least one real tool call before producing your answer. \
                 Do not answer from memory or assumptions alone.\n",
            );
        }
    }

    if !body.is_empty() {
        let excerpt: String = body.chars().take(1200).collect();
        out.push_str("\n### Skill notes\n");
        out.push_str(&excerpt);
        if body.chars().count() > 1200 {
            out.push_str("\n...[truncated]");
        }
        out.push('\n');
    }

    out.push('\n');
    out
}

fn worker_reply_is_llm_unavailable(reply: &str) -> bool {
    let s = reply.to_ascii_lowercase();
    s.contains("llm unavailable for agentic execution")
        || s.contains("no llm providers configured")
        || s.contains("ollama returned status 404")
}

async fn fetch_open_tasks_for_planning(
    pool: &PgPool,
    company_id: Uuid,
) -> Vec<crate::worker_intent::OpenTaskLine> {
    #[derive(sqlx::FromRow)]
    struct PlanningRow {
        title: String,
        state: String,
        priority: Option<i32>,
    }
    sqlx::query_as::<_, PlanningRow>(
        "SELECT title, state, priority FROM tasks
         WHERE company_id = $1 AND state IN ('open','in_progress')
         ORDER BY priority DESC NULLS LAST, updated_at DESC LIMIT 12",
    )
    .bind(company_id)
    .fetch_all(pool)
    .await
    .unwrap_or_default()
    .into_iter()
    .map(|r| crate::worker_intent::OpenTaskLine {
        title: r.title,
        state: r.state,
        priority: r.priority,
    })
    .collect()
}

/// Assemble the rich company context prefix injected into every execute-worker prompt.
/// Fetches goals, team roster, skills catalog, active assignments, agent memories,
/// sibling task stigmergic notes, and this task's own handoff notes.
pub(crate) async fn build_worker_context_prefix(
    pool: &PgPool,
    task: &ExecuteTaskRow,
    actor: &str,
) -> String {
    build_worker_context_prefix_with_report(pool, task, actor)
        .await
        .0
}

/// As [`build_worker_context_prefix`], but also reports what the learned-evidence
/// injection did, so the run can be assigned to an A/B arm at the point of
/// injection. Callers that do not measure the self-improvement loop should keep
/// using the plain variant.
pub(crate) async fn build_worker_context_prefix_with_report(
    pool: &PgPool,
    task: &ExecuteTaskRow,
    actor: &str,
) -> (String, crate::company_os::self_improvement::LearnedEvidenceInjection) {
    let cid = task.company_id;
    let mut out = String::with_capacity(4096);

    // ── Company context markdown ───────────────────────────────────────────────
    if let Ok(Some(md)) = sqlx::query_scalar::<_, Option<String>>(
        "SELECT context_markdown FROM companies WHERE id = $1",
    )
    .bind(cid)
    .fetch_optional(pool)
    .await
    {
        if let Some(md) = md.filter(|s| !s.trim().is_empty()) {
            out.push_str("## Company context\n\n");
            // include first 1500 chars to stay compact
            let truncated: String = md.chars().take(1500).collect();
            out.push_str(&truncated);
            if md.chars().count() > 1500 {
                out.push_str("\n\n*(context continues — see `/company-context` for full text)*");
            }
            out.push_str("\n\n");
        }
    }

    // ── Active RuntimePolicy version ─────────────────────────────────────────
    crate::company_os::runtime_policy_apply::append_active_policy_section(&mut out, pool, cid)
        .await;

    // ── Active goals ──────────────────────────────────────────────────────────
    #[derive(sqlx::FromRow)]
    struct GoalBriefRow {
        title: String,
        status: String,
        parent_goal_id: Option<Uuid>,
    }
    if let Ok(goals) = sqlx::query_as::<_, GoalBriefRow>(
        "SELECT title, status, parent_goal_id FROM goals WHERE company_id = $1
         ORDER BY sort_order, created_at LIMIT 20",
    )
    .bind(cid)
    .fetch_all(pool)
    .await
    {
        if !goals.is_empty() {
            out.push_str("## Company goals\n\n");
            for g in &goals {
                let indent = if g.parent_goal_id.is_some() {
                    "  - "
                } else {
                    "- "
                };
                out.push_str(&format!("{indent}[{}] {}\n", g.status, g.title));
            }
            out.push('\n');
        }
    }

    // ── Goal ancestry for this task ────────────────────────────────────────────
    let ancestry = task.goal_ancestry.as_array().cloned().unwrap_or_default();
    if !ancestry.is_empty() {
        out.push_str("## This task's goal chain\n\n");
        for entry in &ancestry {
            if let Some(title) = entry.get("title").and_then(|v| v.as_str()) {
                let status = entry.get("status").and_then(|v| v.as_str()).unwrap_or("?");
                out.push_str(&format!("- [{status}] {title}\n"));
            }
        }
        out.push('\n');
    }

    // ── Team roster + current assignments ─────────────────────────────────────
    #[derive(sqlx::FromRow)]
    struct AgentRow {
        name: String,
        role: String,
        title: Option<String>,
    }
    if let Ok(agents) = sqlx::query_as::<_, AgentRow>(
        "SELECT a.name, a.role, a.title
         FROM company_agents a
         WHERE a.company_id = $1 AND a.status = 'active'
         ORDER BY a.sort_order, a.name LIMIT 20",
    )
    .bind(cid)
    .fetch_all(pool)
    .await
    {
        if !agents.is_empty() {
            out.push_str("## Team roster\n\n");
            // Collect agents with their current task assignments
            for ag in &agents {
                let display_title = ag
                    .title
                    .as_deref()
                    .filter(|s| !s.is_empty())
                    .unwrap_or(&ag.role);
                // check what task this agent currently has checked out
                let current: Option<String> = sqlx::query_scalar(
                    "SELECT title FROM tasks WHERE company_id = $1 AND checked_out_by = $2
                     AND state NOT IN ('done','closed','cancelled') LIMIT 1",
                )
                .bind(cid)
                .bind(&ag.name)
                .fetch_optional(pool)
                .await
                .unwrap_or(None);
                if let Some(task_title) = current {
                    out.push_str(&format!(
                        "- **{}** ({}) — currently working on: *{}*\n",
                        ag.name, display_title, task_title
                    ));
                } else {
                    out.push_str(&format!(
                        "- **{}** ({}) — available\n",
                        ag.name, display_title
                    ));
                }
            }
            out.push('\n');
        }
    }

    // ── Open / in-progress tasks (work-in-flight overview) ────────────────────
    #[derive(sqlx::FromRow)]
    struct TaskSummaryRow {
        title: String,
        state: String,
        owner_persona: Option<String>,
    }
    if let Ok(active) = sqlx::query_as::<_, TaskSummaryRow>(
        "SELECT title, state, owner_persona FROM tasks
         WHERE company_id = $1 AND state IN ('open','in_progress')
         ORDER BY priority DESC, updated_at DESC LIMIT 10",
    )
    .bind(cid)
    .fetch_all(pool)
    .await
    {
        if !active.is_empty() {
            out.push_str("## Active task queue\n\n");
            for t in &active {
                let owner = t
                    .owner_persona
                    .as_deref()
                    .filter(|s| !s.is_empty())
                    .unwrap_or("unassigned");
                out.push_str(&format!("- [{}] {} (owner: {})\n", t.state, t.title, owner));
            }
            out.push('\n');
        }
    }

    // ── Available skills catalog ───────────────────────────────────────────────
    #[derive(sqlx::FromRow)]
    struct SkillRow {
        slug: String,
        description: String,
    }
    if let Ok(skills) = sqlx::query_as::<_, SkillRow>(
        "SELECT slug, LEFT(description, 120) as description FROM company_skills
         WHERE company_id = $1 ORDER BY slug LIMIT 30",
    )
    .bind(cid)
    .fetch_all(pool)
    .await
    {
        if !skills.is_empty() {
            out.push_str("## Available skills\n\n");
            for sk in &skills {
                let desc = if sk.description.trim().is_empty() {
                    String::new()
                } else {
                    format!(" — {}", sk.description.trim())
                };
                out.push_str(&format!("- `{}`{}\n", sk.slug, desc));
            }
            out.push('\n');
        }
    }

    // ── Linked capability refs for this task ──────────────────────────────────
    let caps = task.capability_refs.as_array().cloned().unwrap_or_default();
    if !caps.is_empty() {
        out.push_str("## Linked resources\n\n");
        for cap in &caps {
            if let Some(obj) = cap.as_object() {
                let kind = obj
                    .get("kind")
                    .and_then(|v| v.as_str())
                    .unwrap_or("resource");
                let r = obj.get("ref").and_then(|v| v.as_str()).unwrap_or("");
                out.push_str(&format!("- [{kind}] `{r}`\n"));
            } else if let Some(s) = cap.as_str() {
                out.push_str(&format!("- `{s}`\n"));
            }
        }
        out.push('\n');
    }

    // ── Stigmergic handoff notes on this task ─────────────────────────────────
    let notes = task.context_notes.as_array().cloned().unwrap_or_default();
    if !notes.is_empty() {
        out.push_str("## Handoff notes (stigmergic context)\n\n");
        // Show up to 10 most recent notes (array is ordered oldest-first)
        let start = notes.len().saturating_sub(10);
        for note in &notes[start..] {
            let note_actor = note.get("actor").and_then(|v| v.as_str()).unwrap_or("?");
            let text = note.get("text").and_then(|v| v.as_str()).unwrap_or("");
            let at = note.get("at").and_then(|v| v.as_str()).unwrap_or("");
            out.push_str(&format!("**{}** ({}):\n{}\n\n", note_actor, at, text));
        }
    }

    // ── Sibling / goal-scoped stigmergic notes (predecessor tasks) ────────────
    // Surface completion notes from other tasks under the same goal or parent task
    // so the agent understands what collaborators have already accomplished.
    if let Some(goal_id) = task.primary_goal_id.or(task.parent_task_id) {
        #[derive(sqlx::FromRow)]
        struct SiblingNotesRow {
            title: String,
            context_notes: serde_json::Value,
        }
        if let Ok(siblings) = sqlx::query_as::<_, SiblingNotesRow>(
            "SELECT title, context_notes FROM tasks
             WHERE company_id = $1
               AND primary_goal_id = $2
               AND context_notes != '[]'::jsonb
               AND context_notes != 'null'::jsonb
             ORDER BY updated_at DESC LIMIT 5",
        )
        .bind(cid)
        .bind(goal_id)
        .fetch_all(pool)
        .await
        {
            // Only show siblings that actually have notes
            let siblings_with_notes: Vec<_> = siblings
                .iter()
                .filter(|s| s.context_notes.as_array().is_some_and(|a| !a.is_empty()))
                .collect();
            if !siblings_with_notes.is_empty() {
                out.push_str("## Related task completions (same goal)\n\n");
                for sib in siblings_with_notes {
                    let sib_notes = sib.context_notes.as_array().cloned().unwrap_or_default();
                    // Only show the most recent note from each sibling
                    if let Some(last_note) = sib_notes.last() {
                        let sib_actor = last_note
                            .get("actor")
                            .and_then(|v| v.as_str())
                            .unwrap_or("?");
                        let text = last_note.get("text").and_then(|v| v.as_str()).unwrap_or("");
                        let at = last_note.get("at").and_then(|v| v.as_str()).unwrap_or("");
                        out.push_str(&format!(
                            "**{}** by {} ({}):\n{}\n\n",
                            sib.title, sib_actor, at, text
                        ));
                    }
                }
            }
        }
    }

    // ── Agent memory (this agent's persisted knowledge + shared company memory) ─
    // This is the live consumer for the explicitly mapped eval/runtime field;
    // rendering a setting into prompt copy is not sufficient runtime mapping.
    match crate::company_os::runtime_policy_apply::active_memory_injection_enabled(pool, cid).await
    {
        Ok(Some(false)) => {
            out.push_str("## Agent memory\n\n*Omitted by the active RuntimePolicy.*\n\n");
        }
        Ok(_) => {
            crate::company_os::memory_arbitrator::append_worker_memory_section(
                &mut out, pool, cid, actor,
            )
            .await;
        }
        Err(error) => {
            tracing::error!(target: "hsm.runtime_policy_apply", company_id=%cid, %error, "memory policy resolution failed; suppressing memory context");
            out.push_str(
                "## Agent memory\n\n*Omitted because RuntimePolicy resolution failed.*\n\n",
            );
        }
    }

    // ── Learned skills (self-improvement) ─
    // Close the compound loop's runtime arm: inject the currently-applied
    // self-improvement patches so a fix the loop applied actually changes this
    // run's behavior. Only skills whose proposal is still `applied` (not rolled
    // back by the effectiveness sweep) are shown. Bounded for prompt/cost
    // discipline.
    let learned_evidence =
        crate::company_os::self_improvement::append_learned_skills_section(&mut out, pool, cid)
            .await;

    (out, learned_evidence)
}

pub(crate) fn truncate_worker_log(s: &str, max_chars: usize) -> String {
    let t = s.trim();
    if t.is_empty() {
        return String::new();
    }
    let out: String = t.chars().take(max_chars).collect();
    if out.chars().count() < t.chars().count() {
        format!("{out}…")
    } else {
        out
    }
}

/// Core execute-worker dispatch — HTTP and future NIF adapters call this.
pub async fn execute_worker_inner(
    st: &ConsoleState,
    task_id: Uuid,
    body: ExecuteTaskWorkerBody,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    execute_worker_inner_for_surface(st, task_id, body, RuntimeSurface::Console).await
}

/// Execute-phase boundary.
///
/// Every worker run — Console, daemon, external adapter — reaches the runtime
/// through here, which is what makes it the honest place to time the phase.
/// A thin wrapper rather than timing inside the body so that early returns and
/// the `?` paths are all covered; an internal timer would have reported only
/// the runs that got far enough to reach it.
pub(crate) async fn execute_worker_inner_for_surface(
    st: &ConsoleState,
    task_id: Uuid,
    body: ExecuteTaskWorkerBody,
    runtime_surface: RuntimeSurface,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    use crate::control_loop_metrics::{Phase, PhaseOutcome, PhaseTimer};
    let timer = PhaseTimer::start(Phase::Execute);
    let result = execute_worker_inner_for_surface_timed(st, task_id, body, runtime_surface).await;
    timer.finish(if result.is_ok() {
        PhaseOutcome::Ok
    } else {
        PhaseOutcome::Failed
    });
    result
}

async fn execute_worker_inner_for_surface_timed(
    st: &ConsoleState,
    task_id: Uuid,
    body: ExecuteTaskWorkerBody,
    runtime_surface: RuntimeSurface,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    if super::agent_runtime::companion_mode_enabled() {
        return Err((
            StatusCode::SERVICE_UNAVAILABLE,
            Json(json!({
                "error": "companion_host_managed_execution",
                "message": "Native Company OS model execution is disabled in companion mode; execute through the connected harness."
            })),
        ));
    }
    let Some(ref pool) = st.company_db else {
        return Err(no_db());
    };
    let task = sqlx::query_as::<_, ExecuteTaskRow>(
        r#"SELECT title, specification, checked_out_by, owner_persona,
                  company_id, goal_ancestry, context_notes, capability_refs,
                  primary_goal_id, parent_task_id, requires_human
           FROM tasks WHERE id = $1"#,
    )
    .bind(task_id)
    .fetch_optional(pool)
    .await
    .map_err(|e| {
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "error": e.to_string() })),
        )
    })?;
    let Some(task) = task else {
        return Err((
            StatusCode::NOT_FOUND,
            Json(json!({ "error": "task not found" })),
        ));
    };

    if task.requires_human {
        return Err((
            StatusCode::CONFLICT,
            Json(json!({
                "error": "human_approval_required",
                "message": "task execution is paused by requires_human; record the human decision before dispatch",
                "task_id": task_id,
                "company_id": task.company_id,
            })),
        ));
    }
    let capability_resolution = super::capability_integrity::required_capability_resolution(
        pool,
        task.company_id,
        &task.capability_refs,
    )
    .await
    .map_err(|error| {
        tracing::error!(target: "hsm.capability_integrity", %task_id, company_id=%task.company_id, %error, "resolve execution capability refs");
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "error": "capability_resolution_failed" })),
        )
    })?;
    if capability_resolution["admission"] != "eligible" {
        return Err((
            StatusCode::CONFLICT,
            Json(json!({
                "error": "required_capability_unresolved",
                "message": "task execution requires capabilities absent from the company catalogs",
                "task_id": task_id,
                "company_id": task.company_id,
                "capability_resolution": capability_resolution,
            })),
        ));
    }

    let resumed_envelope = if body.resume_if_stale {
        load_native_worker_execution_envelope(pool, task.company_id, task_id)
            .await
            .map_err(|error| {
                tracing::error!(target: "hsm_worker_receipts", %task_id, company_id=%task.company_id, %error, "load persisted execution envelope for recovery");
                (
                    StatusCode::CONFLICT,
                    Json(json!({
                        "error":"native_execution_envelope_unavailable",
                        "message":"expired native work cannot resume without an intact persisted execution envelope",
                    })),
                )
            })?
            .ok_or_else(|| {
                (
                    StatusCode::CONFLICT,
                    Json(json!({
                        "error":"native_execution_envelope_unavailable",
                        "message":"expired native work cannot resume without an intact persisted execution envelope",
                    })),
                )
            })?
            .into()
    } else {
        None
    };
    let effective_body = if let Some(envelope) = resumed_envelope.as_ref() {
        ExecuteTaskWorkerBody {
            actor: Some(envelope.actor.clone()),
            prompt: Some(envelope.base_task.clone()),
            skill_slug: Some(envelope.skill_slug.clone()),
            ralph_iterations: Some(envelope.ralph_iterations),
            risk_level: envelope.risk_level.clone(),
            backend: Some(envelope.execution_backend.clone()),
            worker_lane: Some(envelope.worker_lane.clone()),
            resume_if_stale: true,
        }
    } else {
        body
    };

    let actor = effective_body
        .actor
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(|s| s.to_string())
        .or_else(|| {
            task.checked_out_by
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(|s| s.to_string())
        })
        .unwrap_or_else(|| "worker-agent-loop".to_string());

    let skill_slug = effective_body
        .skill_slug
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(|s| s.to_string())
        .unwrap_or_else(|| "operator-chat".to_string());

    // An expired native run must re-enter its persisted native backend/session;
    // reassignment metadata cannot divert recovery into the external lane.
    if !effective_body.resume_if_stale {
        if let Some(response) = external_dispatch::try_dispatch(
            pool,
            task_id,
            &task,
            &effective_body,
            &actor,
            &skill_slug,
        )
        .await?
        {
            return Ok(response);
        }
    }

    let budget_identity =
        super::http_api::enforce_runtime_budget_stop(pool, task.company_id, &actor).await?;
    if resumed_envelope.as_ref().is_some_and(|envelope| {
        envelope.budget_agent_id != budget_identity.id
            || envelope.budget_agent_name != budget_identity.name
            || envelope.budget_agent_role != budget_identity.role
            || envelope.budget_monthly_cents != budget_identity.budget_monthly_cents
    }) {
        return Err((
            StatusCode::CONFLICT,
            Json(json!({
                "error":"native_execution_authority_changed",
                "message":"the admitted budget/agent authority no longer matches the persisted execution envelope",
            })),
        ));
    }

    // Assemble the base task instruction
    let base_task = effective_body
        .prompt
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(|s| s.to_string())
        .unwrap_or_else(|| {
            format!(
                "Execute this task with real tools and return what was done.\n\nTitle: {}\n\nSpecification:\n{}",
                task.title,
                task.specification.as_deref().unwrap_or("(no specification)")
            )
        });

    let operator_meta = crate::worker_intent::is_operator_meta_question(&base_task);
    let operator_planning = crate::worker_intent::is_operator_collaborative_planning(&base_task);
    // Refuse an unrecognized lane instead of dispatching. Every plausible typo
    // here ("scuot", "read-only") is an operator asking for the restricted
    // lane, and the lenient form this replaces answered all of them with
    // `worker_full` — granting mutation authority to a run whose operator
    // believed they had withheld it.
    let worker_lane = super::worker_lane::WorkerLane::parse(effective_body.worker_lane.as_deref())
        .map_err(|error| (StatusCode::BAD_REQUEST, Json(json!({ "error": error }))))?;
    let lane_policy = super::worker_lane::worker_lane_policy_markdown(worker_lane);

    // ── Ralph Loop config (resolved before prompt build so high_risk is available) ──
    let ralph_max = effective_body.ralph_iterations.unwrap_or(0).min(5);
    let trace_route = super::trace_router::route_worker_path(
        Some(pool),
        Some(task.company_id),
        &base_task,
        effective_body.risk_level.as_deref(),
        None,
    )
    .await;
    let explicit_backend = effective_body
        .backend
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty());
    let requested_worker_backend =
        if super::trace_router::trace_router_enabled() && explicit_backend.is_none() {
            super::trace_router::backend_from_router_decision(&trace_route)
        } else {
            rlm_repl::resolve_execute_worker_backend(
                effective_body.backend.as_deref(),
                &base_task,
                operator_meta,
                operator_planning,
                ralph_max,
            )
        };
    let task_spec_for_ralph = resumed_envelope
        .as_ref()
        .map(|envelope| envelope.task_spec_for_ralph.clone())
        .unwrap_or_else(|| {
            task.specification
                .clone()
                .unwrap_or_else(|| task.title.clone())
        });
    // High-risk when explicitly flagged OR when Ralph is enabled (multi-iteration = consequential)
    let high_risk = effective_body.risk_level.as_deref() == Some("high") || ralph_max > 0;

    let candidate_identity = NativeWorkerDispatchIdentity::new();
    let execution_backend_label = match requested_worker_backend {
        "rlm_repl" => "rlm_repl",
        "coding_worker" => "coding_worker",
        "vendor_cli" => "vendor_cli",
        _ => "native_hermes",
    };
    // Provider for the vendor-CLI lane, carried beside the static backend label
    // (`vendor_cli:codex` → `codex`). Absent for every other backend; a bare
    // `vendor_cli` yields `None` and the lane refuses rather than defaulting.
    let vendor_provider = effective_body
        .backend
        .as_deref()
        .map(str::trim)
        .map(str::to_ascii_lowercase)
        .filter(|value| value.starts_with("vendor_cli:"))
        .and_then(|value| {
            value
                .split_once(':')
                .map(|(_, provider)| provider.trim().to_string())
        })
        .filter(|provider| !provider.is_empty());
    let context_prefix = resumed_envelope
        .as_ref()
        .map(|envelope| envelope.context_prefix.clone())
        .unwrap_or_else(String::new);
    // A resumed run replays a prefix built by an earlier run, so no injection
    // happens here and this run carries no observable arm. `None` keeps it out
    // of the paired comparison rather than mislabelling it as control.
    let (context_prefix, learned_evidence_arm) = if resumed_envelope.is_some() {
        (context_prefix, None)
    } else {
        let (prefix, injection) =
            build_worker_context_prefix_with_report(pool, &task, &actor).await;
        (prefix, Some(injection))
    };
    let context_digest = resumed_envelope
        .as_ref()
        .map(|envelope| envelope.context_digest.clone())
        .unwrap_or_else(|| format!("sha256:{:x}", Sha256::digest(context_prefix.as_bytes())));
    let skill_instruction_block = if let Some(envelope) = resumed_envelope.as_ref() {
        envelope.skill_instruction_block.clone()
    } else {
        build_worker_skill_instruction_block(pool, task.company_id, &skill_slug).await
    };
    let exec_identity = company_worker_exec_identity_markdown_with_risk(
        &actor,
        task.company_id,
        task_id,
        candidate_identity.run_id,
        high_risk,
        Some(&context_digest),
    );
    let prompt_raw = if let Some(envelope) = resumed_envelope.as_ref() {
        envelope.prompt_raw.clone()
    } else if context_prefix.is_empty() {
        format!(
            "/agent {lane_policy}{skill_instruction_block}{exec_identity}\n---\n\n## Your task\n\n{base_task}"
        )
    } else {
        format!(
            "/agent {context_prefix}{lane_policy}{skill_instruction_block}{exec_identity}\n---\n\n## Your task\n\n{base_task}"
        )
    };
    let execution_envelope =
        resumed_envelope
            .clone()
            .unwrap_or_else(|| NativeWorkerExecutionEnvelope {
                schema: NativeWorkerExecutionEnvelope::SCHEMA.into(),
                runtime_surface,
                actor: actor.clone(),
                base_task: base_task.clone(),
                skill_slug: skill_slug.clone(),
                ralph_iterations: ralph_max,
                risk_level: effective_body.risk_level.clone(),
                worker_lane: worker_lane.as_str().into(),
                execution_backend: execution_backend_label.into(),
                task_spec_for_ralph: task_spec_for_ralph.clone(),
                high_risk,
                context_prefix: context_prefix.clone(),
                context_digest: context_digest.clone(),
                skill_instruction_block: skill_instruction_block.clone(),
                prompt_digest: format!("sha256:{:x}", Sha256::digest(prompt_raw.as_bytes())),
                prompt_raw: prompt_raw.clone(),
                capability_resolution: capability_resolution.clone(),
                approval_snapshot: json!({
                    "requires_human": task.requires_human,
                    "human_gate":"not_required_at_admission",
                    "capability_admission": capability_resolution["admission"],
                    "lease_fenced": true,
                }),
                budget_agent_id: budget_identity.id,
                budget_agent_name: budget_identity.name.clone(),
                budget_agent_role: budget_identity.role.clone(),
                budget_monthly_cents: budget_identity.budget_monthly_cents,
            });
    let execution_envelope_digest = execution_envelope.digest().map_err(|error| {
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({"error":format!("serialize native execution envelope: {error}")})),
        )
    })?;
    execution_envelope
        .validate(&execution_envelope_digest)
        .map_err(|error| {
            (
                StatusCode::CONFLICT,
                Json(json!({"error":error.to_string()})),
            )
        })?;
    let dispatch_admission = begin_native_worker_dispatch_with_resume_and_envelope(
        pool,
        task_id,
        task.company_id,
        candidate_identity,
        &actor,
        execution_backend_label,
        worker_lane,
        effective_body.resume_if_stale,
        &execution_envelope,
    )
    .await
    .map_err(|error| {
        tracing::error!(
            target: "hsm_worker_receipts",
            task_id = %task_id,
            company_id = %task.company_id,
            run_id = %candidate_identity.run_id,
            dispatch_generation = %candidate_identity.dispatch_generation,
            error = %error,
            "native worker dispatch rejected because execution_start receipt did not commit"
        );
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "error": "failed to persist worker dispatch receipt" })),
        )
    })?;
    let admitted_identity = dispatch_admission.identity();
    if !dispatch_admission.started() {
        return Ok(Json(json!({
            "started": false,
            "reused": true,
            "status": "running",
            "task_id": task_id,
            "run_id": admitted_identity.run_id,
            "dispatch_generation": admitted_identity.dispatch_generation,
            "actor": actor,
            "skill_slug": skill_slug,
        })));
    }
    let dispatch_identity = admitted_identity;
    let run_id = dispatch_identity.run_id;
    let recovered_dispatch = dispatch_admission.reclaimed();
    let native_session_id = dispatch_admission.native_session_id().to_string();
    let worker_backend = dispatch_admission.execution_backend().to_string();
    if dispatch_admission.execution_envelope_digest() != execution_envelope_digest
        || dispatch_admission.execution_envelope() != &execution_envelope
    {
        return Err((
            StatusCode::CONFLICT,
            Json(json!({
                "error":"native_execution_envelope_changed_during_admission",
            })),
        ));
    }
    if !recovered_dispatch {
        debug_assert_eq!(admitted_identity, candidate_identity);
    }
    // Admission committed the authoritative task/run state. Mint channel
    // identity only now, from the persisted assignment—not `body.actor`.
    let channel_principal = resolve_admitted_channel_principal(pool, task.company_id, task_id)
        .await
        .unwrap_or_else(|error| {
            tracing::error!(
                target: "hsm_worker_receipts",
                task_id = %task_id,
                company_id = %task.company_id,
                run_id = %run_id,
                %error,
                "failed to resolve admitted channel principal; channel tool withheld"
            );
            None
        });

    let (_prompt, controller_stats) = apply_typed_combinator_controller(&prompt_raw);
    tracing::info!(
        target: "hsm_typed_controller",
        company_id = %task.company_id,
        task_id = %task_id,
        run_id = %run_id,
        recovered_dispatch,
        actor = %actor,
        applied = controller_stats.applied,
        original_chars = controller_stats.original_chars,
        reduced_chars = controller_stats.reduced_chars,
        chunk_count = controller_stats.chunk_count,
        kept_chunks = controller_stats.kept_chunks,
        "{}", controller_stats.summary()
    );
    let controller_summary = controller_stats.summary();
    super::trace_router::log_decision(
        pool,
        task.company_id,
        &trace_route,
        Some(task_id),
        Some(run_id),
        effective_body.risk_level.as_deref(),
        "execute-worker",
    )
    .await;

    let actor_for_response = actor.clone();
    let skill_slug_for_response = skill_slug.clone();
    let run_id_for_response = run_id;
    let st_bg = st.clone();
    let pool_bg = pool.clone();
    let task_company_id = task.company_id;
    let task_title_for_memory = task.title.clone();
    let native_session_id_bg = native_session_id.clone();
    let operator_meta_bg = operator_meta;
    let operator_planning_bg = operator_planning;
    let worker_backend_bg = worker_backend.to_string();
    let vendor_provider_bg = vendor_provider.clone();
    let worker_lane_bg = worker_lane;
    let prompt_raw_bg = prompt_raw.clone();
    let trace_route_bg = trace_route.clone();
    let learned_evidence_arm_bg = learned_evidence_arm.clone();
    let channel_principal_bg = channel_principal.clone();
    let budget_identity_bg = budget_identity.clone();
    let high_risk_bg = high_risk;
    let context_digest_bg = context_digest.clone();
    tokio::spawn(async move {
        let lease_heartbeat = NativeWorkerLeaseHeartbeat::spawn(
            pool_bg.clone(),
            task_id,
            task_company_id,
            dispatch_identity,
        );
        let lease_lost = lease_heartbeat.lost_flag();
        let work = async move {
            let _llm_permit_worker = match st_bg.llm_gateway_run_sem.clone().acquire_owned().await {
                Ok(p) => p,
                Err(_) => {
                    tracing::warn!(target: "hsm_llm_gateway", "execute-worker: LLM concurrency semaphore unavailable");
                    if let Err(error) = settle_native_worker_run(
                        &pool_bg,
                        task_id,
                        task_company_id,
                        dispatch_identity,
                        &actor,
                        NativeWorkerTerminal::error(
                            &worker_backend_bg,
                            Some("LLM concurrency semaphore unavailable"),
                        ),
                    )
                    .await
                    {
                        tracing::error!(target: "hsm_worker_receipts", %error, %task_id, %run_id, "failed to persist semaphore failure receipt");
                    }
                    return;
                }
            };
            if lease_lost.load(std::sync::atomic::Ordering::Acquire) {
                tracing::warn!(
                    target: "hsm_worker_receipts",
                    %task_id,
                    %run_id,
                    "native worker lease was lost before execution started"
                );
                return;
            }

            if operator_planning_bg {
                let snapshot = fetch_open_tasks_for_planning(&pool_bg, task_company_id).await;
                let local_reply =
                    crate::worker_intent::operator_collaborative_planning_reply(&snapshot);
                let reply = match super::native_runtime_adapter::run_local_reply(
                    runtime_surface,
                    &native_session_id_bg,
                    &base_task,
                    local_reply,
                )
                .await
                {
                    Ok(reply) => reply,
                    Err(error) => {
                        tracing::error!(target: "hsm_worker_receipts", %error, %task_id, %run_id, "planning runtime contract failed");
                        if let Err(settlement_error) = settle_native_worker_run(
                            &pool_bg,
                            task_id,
                            task_company_id,
                            dispatch_identity,
                            &actor,
                            NativeWorkerTerminal::error(
                                &worker_backend_bg,
                                Some("planning runtime contract failed"),
                            ),
                        )
                        .await
                        {
                            tracing::error!(target: "hsm_worker_receipts", %settlement_error, %task_id, %run_id, "planning runtime failure settlement failed");
                        }
                        return;
                    }
                };
                if let Err(error) = settle_native_worker_run(
                    &pool_bg,
                    task_id,
                    task_company_id,
                    dispatch_identity,
                    &actor,
                    NativeWorkerTerminal::success(&worker_backend_bg, Some(&reply), None, false),
                )
                .await
                {
                    tracing::error!(target: "hsm_worker_receipts", %error, %task_id, %run_id, "planning worker terminal receipt failed");
                    return;
                }
                if let Err(error) = post_task_run_telemetry(
                    State(st_bg.clone()),
                    Path(task_id),
                    Json(PostRunTelemetryBody {
                        run_status: Some("success".to_string()),
                        expected_run_status: None,
                        expected_run_id: Some(run_id),
                        expected_dispatch_generation: Some(dispatch_identity.dispatch_generation),
                        tool_calls: Some(1),
                        log_append: Some(format!("worker reply: {reply}\n")),
                        clear_log: Some(true),
                    }),
                )
                .await
                {
                    tracing::error!(target: "hsm_worker_receipts", error = ?error, %task_id, %run_id, "planning worker telemetry failed after terminal receipt");
                }
                return;
            }

            if operator_meta_bg {
                let local_reply = crate::worker_intent::operator_capability_reply();
                let reply = match super::native_runtime_adapter::run_local_reply(
                    runtime_surface,
                    &native_session_id_bg,
                    &base_task,
                    local_reply,
                )
                .await
                {
                    Ok(reply) => reply,
                    Err(error) => {
                        tracing::error!(target: "hsm_worker_receipts", %error, %task_id, %run_id, "meta runtime contract failed");
                        if let Err(settlement_error) = settle_native_worker_run(
                            &pool_bg,
                            task_id,
                            task_company_id,
                            dispatch_identity,
                            &actor,
                            NativeWorkerTerminal::error(
                                &worker_backend_bg,
                                Some("meta runtime contract failed"),
                            ),
                        )
                        .await
                        {
                            tracing::error!(target: "hsm_worker_receipts", %settlement_error, %task_id, %run_id, "meta runtime failure settlement failed");
                        }
                        return;
                    }
                };
                if let Err(error) = settle_native_worker_run(
                    &pool_bg,
                    task_id,
                    task_company_id,
                    dispatch_identity,
                    &actor,
                    NativeWorkerTerminal::success(&worker_backend_bg, Some(&reply), None, false),
                )
                .await
                {
                    tracing::error!(target: "hsm_worker_receipts", %error, %task_id, %run_id, "meta worker terminal receipt failed");
                    return;
                }
                if let Err(error) = post_task_run_telemetry(
                    State(st_bg.clone()),
                    Path(task_id),
                    Json(PostRunTelemetryBody {
                        run_status: Some("success".to_string()),
                        expected_run_status: None,
                        expected_run_id: Some(run_id),
                        expected_dispatch_generation: Some(dispatch_identity.dispatch_generation),
                        tool_calls: Some(1),
                        log_append: Some(format!("worker reply: {reply}\n")),
                        clear_log: Some(true),
                    }),
                )
                .await
                {
                    tracing::error!(target: "hsm_worker_receipts", error = ?error, %task_id, %run_id, "meta worker telemetry failed after terminal receipt");
                }
                return;
            }

            // ── External coding-worker path (typed NDJSON protocol, bead 5dq) ─────
            // Assembles the composable pieces built by earlier arcs: admit_run
            // (kill switches → one-time run authority), the sandboxed allowlisted
            // worker process, the governed rlm-bridge tool re-entry, the
            // reconnect-idempotent AdapterSession, redacted tool-traffic receipts,
            // and terminal reconciliation through the shared settlement path.
            // Misconfiguration settles deterministically as an error — there is no
            // silent fallback to another backend.
            if worker_backend_bg == "coding_worker" {
                let outcome = super::coding_worker_runtime::run_execute_worker_coding(
                    &pool_bg,
                    task_id,
                    task_company_id,
                    run_id,
                    dispatch_identity.dispatch_generation,
                    &actor,
                    channel_principal_bg.as_ref(),
                    &prompt_raw_bg,
                    worker_lane_bg,
                )
                .await;
                if let Err(error) = rlm_repl::finalize_rlm_worker_run(
                    st_bg.clone(),
                    pool_bg.clone(),
                    task_id,
                    task_company_id,
                    run_id,
                    dispatch_identity.dispatch_generation,
                    &actor,
                    "coding_worker",
                    outcome,
                )
                .await
                {
                    tracing::error!(
                        target: "hsm_worker_receipts",
                        task_id = %task_id,
                        company_id = %task_company_id,
                        run_id = %run_id,
                        dispatch_generation = %dispatch_identity.dispatch_generation,
                        error = %error,
                        "coding worker finalization failed"
                    );
                }
                return;
            }

            // ── Vendor coding-CLI path (Claude Code / Codex / Gemini / inline) ────
            // Shares the whole governed spine with the coding_worker branch
            // above — admission, one-time run authority, typed frames, governed
            // ToolRegistry re-entry, redacted receipts, shared settlement. It
            // differs only in containment tier: a weaker Seatbelt profile plus a
            // copy-on-write clone, because a vendor CLI must reach its provider
            // API and launch itself. A missing or unknown provider settles
            // deterministically as an error; there is no fallback backend and no
            // default provider.
            if worker_backend_bg == "vendor_cli" {
                let outcome = match vendor_provider_bg.as_deref() {
                    Some(provider) => {
                        super::coding_worker_runtime::run_execute_worker_vendor_cli(
                            &pool_bg,
                            task_id,
                            task_company_id,
                            run_id,
                            dispatch_identity.dispatch_generation,
                            &actor,
                            channel_principal_bg.as_ref(),
                            &prompt_raw_bg,
                            worker_lane_bg,
                            provider,
                        )
                        .await
                    }
                    None => super::coding_worker_runtime::error_run(
                        "vendor_cli: no provider selected; use vendor_cli:<provider>\n",
                        "Vendor CLI backend requires an explicit provider.",
                    ),
                };
                if let Err(error) = rlm_repl::finalize_rlm_worker_run(
                    st_bg.clone(),
                    pool_bg.clone(),
                    task_id,
                    task_company_id,
                    run_id,
                    dispatch_identity.dispatch_generation,
                    &actor,
                    "vendor_cli",
                    outcome,
                )
                .await
                {
                    tracing::error!(
                        target: "hsm_worker_receipts",
                        task_id = %task_id,
                        company_id = %task_company_id,
                        run_id = %run_id,
                        dispatch_generation = %dispatch_identity.dispatch_generation,
                        error = %error,
                        "vendor CLI finalization failed"
                    );
                }
                return;
            }

            // ── RLM REPL path (executor + host-injected Company OS tools) ─────────
            if worker_backend_bg == "rlm_repl" {
                if rlm_repl::executor_reachable().await {
                    let workspace_root = std::env::current_dir()
                        .ok()
                        .map(|p| p.to_string_lossy().to_string());
                    let outcome = rlm_repl::run_execute_worker_rlm(
                        &st_bg,
                        &pool_bg,
                        task_id,
                        task_company_id,
                        run_id,
                        dispatch_identity.dispatch_generation,
                        &actor,
                        budget_identity_bg.id,
                        &budget_identity_bg.name,
                        channel_principal_bg.as_ref(),
                        &prompt_raw_bg,
                        workspace_root,
                        worker_lane_bg,
                    )
                    .await;
                    if let Err(error) = rlm_repl::finalize_rlm_worker_run(
                        st_bg.clone(),
                        pool_bg.clone(),
                        task_id,
                        task_company_id,
                        run_id,
                        dispatch_identity.dispatch_generation,
                        &actor,
                        "rlm_repl",
                        outcome,
                    )
                    .await
                    {
                        tracing::error!(
                            target: "hsm_worker_receipts",
                            task_id = %task_id,
                            company_id = %task_company_id,
                            run_id = %run_id,
                            dispatch_generation = %dispatch_identity.dispatch_generation,
                            error = %error,
                            "RLM worker finalization failed"
                        );
                    }
                    return;
                }
                let _ = post_task_run_telemetry(
                State(st_bg.clone()),
                Path(task_id),
                Json(PostRunTelemetryBody {
                    run_status: Some("running".to_string()),
                    expected_run_status: None,
                    expected_run_id: Some(run_id),
                    expected_dispatch_generation: Some(dispatch_identity.dispatch_generation),
                    tool_calls: Some(0),
                    log_append: Some(
                        "rlm_repl: executor unreachable — falling back to native_hermes (ReAct)\n"
                            .to_string(),
                    ),
                    clear_log: Some(false),
                }),
            )
            .await;
            }

            let ralph_note = if ralph_max > 0 {
                format!(" ralph_max={}", ralph_max)
            } else {
                String::new()
            };
            let _ = post_task_run_telemetry(
                State(st_bg.clone()),
                Path(task_id),
                Json(PostRunTelemetryBody {
                    run_status: Some("running".to_string()),
                    expected_run_status: None,
                    expected_run_id: Some(run_id),
                    expected_dispatch_generation: Some(dispatch_identity.dispatch_generation),
                    tool_calls: Some(0),
                    log_append: Some(format!(
                        "worker start actor={} skill={} at={}{}\ncontroller {}\n",
                        actor,
                        skill_slug,
                        Utc::now().to_rfc3339(),
                        ralph_note,
                        controller_summary
                    )),
                    clear_log: Some(true),
                }),
            )
            .await;

            // ── SFT capture setup (manual execute path) ───────────────────────────
            let sft_cap_manual = if crate::sft::capture_enabled() {
                let cap = crate::sft::SftCapture::new(&actor);
                cap.0.lock().await.task_id = Some(task_id.to_string());
                cap.0.lock().await.run_id = Some(run_id.to_string());
                cap.0.lock().await.company_id = Some(task_company_id.to_string());
                Some(cap)
            } else {
                None
            };

            let start_ms = Utc::now().timestamp_millis();

            // ── Trace writer setup ─────────────────────────────────────────────────
            let context_snapshot = {
                let mut snap = trace_store::build_context_snapshot(
                    !context_prefix.is_empty(),
                    !skill_instruction_block.is_empty(),
                    false,
                    false,
                    &[&skill_slug],
                );
                if let Some(obj) = snap.as_object_mut() {
                    obj.insert(
                        "trace_router".into(),
                        super::trace_router::router_context_json(&trace_route_bg),
                    );
                    // Arm assignment for the self-improvement A/B. Absent on
                    // resumed runs, which the collector then skips.
                    if let Some(ref injection) = learned_evidence_arm_bg {
                        obj.insert("learned_evidence".into(), injection.to_snapshot_json());
                    }
                }
                snap
            };
            let skill_snapshot =
                trace_store::load_skill_snapshot(&pool_bg, task_company_id, &skill_slug).await;
            let mut trace_writer = st_bg.company_db.as_ref().map(|p| {
                trace_store::TraceWriter::new(
                    p.clone(),
                    task_company_id,
                    Some(run_id),
                    Some(task_id),
                    actor.clone(),
                    &prompt_raw,
                    context_snapshot,
                    skill_snapshot,
                )
            });
            if let Some(ref mut tw) = trace_writer {
                tw.record_step(trace_store::TraceStep {
                    turn: 0,
                    step_kind: "decision".into(),
                    tool_name: Some("trace_router".into()),
                    input: Some(super::trace_router::router_context_json(&trace_route_bg)),
                    output: None,
                    latency_ms: None,
                });
            }

            let (_gw_guard, _) = match self::model_gateway::enter_company_llm_scope(
                &pool_bg,
                st_bg.company_db_executor.as_ref(),
                task_company_id,
                None,
                Some(task_id),
                run_id,
                None,
                Some(budget_identity_bg.id),
                Some(budget_identity_bg.name.as_str()),
            )
            .await
            {
                Ok(v) => v,
                Err(e) => {
                    tracing::warn!(target: "hsm_llm_gateway", error = %e, "execute-worker LLM gateway blocked");
                    if let Err(error) = settle_native_worker_run(
                        &pool_bg,
                        task_id,
                        task_company_id,
                        dispatch_identity,
                        &actor,
                        NativeWorkerTerminal::error(
                            &worker_backend_bg,
                            Some("LLM gateway blocked"),
                        ),
                    )
                    .await
                    {
                        tracing::error!(target: "hsm_worker_receipts", %error, %task_id, %run_id, "gateway failure receipt failed");
                        return;
                    }
                    if let Err(error) = post_task_run_telemetry(
                        State(st_bg.clone()),
                        Path(task_id),
                        Json(PostRunTelemetryBody {
                            run_status: Some("error".to_string()),
                            expected_run_status: None,
                            expected_run_id: Some(run_id),
                            expected_dispatch_generation: Some(
                                dispatch_identity.dispatch_generation,
                            ),
                            tool_calls: Some(0),
                            log_append: Some("llm_gateway_blocked\n".to_string()),
                            clear_log: Some(false),
                        }),
                    )
                    .await
                    {
                        tracing::error!(target: "hsm_worker_receipts", error = ?error, %task_id, %run_id, "gateway failure telemetry failed after receipt");
                    }
                    return;
                }
            };

            // ── Ralph Loop or single-shot execution ───────────────────────────────
            // ralph_max == 0  → single-shot (one worker turn, no reviewer)
            // ralph_max >= 1  → worker → reviewer → SHIP/REVISE/BLOCKED, up to ralph_max cycles
            let iterations = if ralph_max == 0 {
                1usize
            } else {
                ralph_max as usize
            };
            let mut current_base_task = base_task.clone();
            let mut run_status = "success".to_string();
            let mut tool_calls: i32 = 0;
            let mut log_append = String::new();
            let mut agent_reply: Option<String> = None;
            let mut trace_turn: i16 = 0;

            // Spawn a background task to update telemetry in real-time as tools execute.
            // This allows the Next.js telemetry poller to see tool_calls > 0 during execution.
            // IMPORTANT: Subscribe BEFORE spawning so no events are missed.
            let live_rx = crate::runtime_control::subscribe_completions();
            let live_tool_counter = std::sync::Arc::new(std::sync::atomic::AtomicI32::new(0));
            let live_counter_clone = live_tool_counter.clone();
            let pool_live = pool_bg.clone();
            let task_id_live = task_id;
            let company_id_live = task_company_id;
            let identity_live = dispatch_identity;
            let st_live = st_bg.clone();
            let (live_receipt_stop, live_receipt_stop_rx) = tokio::sync::oneshot::channel();
            let live_telemetry_handle =
                spawn_native_receipt_monitor_with(
                    live_rx,
                    live_receipt_stop_rx,
                    dispatch_identity.correlation_key(),
                    move |event| {
                        let pool = pool_live.clone();
                        let state = st_live.clone();
                        let counter = live_counter_clone.clone();
                        async move {
                            let counts_as_tool_call =
                                native_receipt_counts_as_tool_call(&event.event_type);
                            persist_native_live_receipt_for_run(
                                &pool,
                                task_id_live,
                                company_id_live,
                                identity_live,
                                "native_hermes",
                                event,
                            )
                            .await?;
                            if !counts_as_tool_call {
                                return Ok(());
                            }
                            let new_count =
                                counter.fetch_add(1, std::sync::atomic::Ordering::Relaxed) + 1;
                            post_task_run_telemetry(
                        State(state),
                        Path(task_id_live),
                        Json(PostRunTelemetryBody {
                            run_status: Some("running".to_string()),
                            expected_run_status: None,
                            expected_run_id: Some(run_id),
                            expected_dispatch_generation: Some(
                                dispatch_identity.dispatch_generation,
                            ),
                            tool_calls: Some(new_count),
                            log_append: None,
                            clear_log: Some(false),
                        }),
                    )
                    .await
                    .map(|_| ())
                    .map_err(|(status, body)| {
                        format!("persist native live telemetry ({status}) after receipt: {body:?}")
                    })
                        }
                    },
                );

            'ralph: for ralph_iter in 0..iterations {
                // Re-subscribe each iteration so we only count this iteration's tool calls.
                let mut rx = crate::runtime_control::subscribe_completions();

                // Build the prompt for this iteration (first iter = original, subsequent = feedback-prefixed)
                let iter_prompt_raw = if context_prefix.is_empty() {
                    format!(
                        "/agent {skill_instruction_block}{exec_identity}\n---\n\n## Your task\n\n{current_base_task}"
                    )
                } else {
                    format!(
                        "/agent {context_prefix}{skill_instruction_block}{exec_identity}\n---\n\n## Your task\n\n{current_base_task}"
                    )
                };
                let (iter_prompt, _) = apply_typed_combinator_controller(&iter_prompt_raw);

                // Serialize concurrent cold inits: acquire the permit, initialize, then drop it
                // so the next worker can start initializing while this one executes its task.
                let _init_permit = st_bg.worker_init_sem.acquire().await.ok();
                let init_result = EnhancedPersonalAgent::initialize(&st_bg.home).await;
                drop(_init_permit);

                let (iter_status, iter_tool_calls, iter_log, iter_reply) = match init_result {
                    Ok(mut agent) => {
                        agent.sft_capture = sft_cap_manual.clone();
                        super::trace_router::apply_frontier_model_to_agent(
                            &mut agent,
                            &trace_route_bg,
                        );

                        // This is the authenticated run/session admitted by the
                        // lease transaction. A reclaimed worker receives the same
                        // immutable session, so ToolRegistry plans the existing
                        // private journal instead of manufacturing a new cycle.
                        agent.tool_registry.set_private_tool_cycle_journal_scope(
                            native_worker_private_tool_cycle_scope(
                                pool_bg.clone(),
                                task_company_id,
                                task_id,
                                dispatch_identity,
                                native_session_id_bg.clone(),
                            )
                            .expect("worker-generated private tool-cycle scope is valid"),
                        );

                        let msg = Message {
                            id: format!("task-{task_id}-r{ralph_iter}"),
                            platform: Platform::Web,
                            channel_id: "company-os".to_string(),
                            channel_name: Some("company-os".to_string()),
                            user_id: actor.clone(),
                            user_name: actor.clone(),
                            content: iter_prompt,
                            timestamp: Utc::now(),
                            attachments: Vec::new(),
                            reply_to: None,
                            thread_workspace_root: std::env::current_dir()
                                .ok()
                                .map(|p| p.to_string_lossy().to_string()),
                        };
                        let worker_timeout_secs = operator_worker_timeout_secs();
                        match super::native_runtime_adapter::run_native_hermes_turn(
                            agent,
                            super::native_runtime_adapter::NativeRuntimeTurnContext::new(
                                runtime_surface,
                                &native_session_id_bg,
                                dispatch_identity.correlation_key(),
                                task_company_id.to_string(),
                                task_id.to_string(),
                                std::time::Duration::from_secs(worker_timeout_secs),
                            ),
                            msg,
                        )
                        .await
                        {
                            Ok(reply) => {
                                let mut log = if ralph_max > 0 {
                                    format!(
                                        "[ralph {}/{}] worker reply: {}\n",
                                        ralph_iter + 1,
                                        iterations,
                                        truncate_worker_log(&reply, WORKER_LOG_REPLY_MAX_CHARS)
                                    )
                                } else {
                                    format!(
                                        "worker reply: {}\n",
                                        truncate_worker_log(&reply, WORKER_LOG_REPLY_MAX_CHARS)
                                    )
                                };
                                let mut status = "success".to_string();
                                if worker_reply_is_llm_unavailable(&reply) {
                                    status = "error".to_string();
                                    log.push_str(
                                    "[gate] worker LLM unavailable; run marked error before task completion.\n",
                                );
                                }
                                if skill_slug.trim().eq_ignore_ascii_case("validate-delivery")
                                    && !shipping_verdict_present(&reply)
                                {
                                    status = "error".to_string();
                                    log.push_str(
                                    "[gate] validate-delivery: missing PASS/FAIL/BLOCKED verdict; \
                                     run marked error (re-run with bash/git evidence + explicit verdict).\n",
                                );
                                }
                                (status, 0i32, log, Some(reply))
                            }
                            Err(
                                super::native_runtime_adapter::NativeRuntimeTurnError::TimedOut(_),
                            ) => (
                                "error".to_string(),
                                0i32,
                                format!("worker timed out after {worker_timeout_secs}s\n"),
                                None,
                            ),
                            Err(e) => {
                                tracing::error!(
                                    target: "hsm_worker_receipts",
                                    error = %e,
                                    %task_id,
                                    %run_id,
                                    "native worker execution failed"
                                );
                                (
                                    "error".to_string(),
                                    0i32,
                                    "native_worker_execution_failed\n".to_string(),
                                    None,
                                )
                            }
                        }
                    }
                    Err(e) => {
                        tracing::error!(
                            target: "hsm_worker_receipts",
                            error = %e,
                            %task_id,
                            %run_id,
                            "native worker initialization failed"
                        );
                        (
                            "error".to_string(),
                            0i32,
                            "native_worker_initialization_failed\n".to_string(),
                            None,
                        )
                    }
                };

                // Drain the broadcast channel for this iteration's tool call events
                loop {
                    match rx.try_recv() {
                        Ok(evt) => {
                            if evt.task_key.as_deref()
                                == Some(dispatch_identity.correlation_key().as_str())
                                && evt.ts_ms >= start_ms
                            {
                                if evt.event_type == "tool_start"
                                    || evt.event_type == "tool_start_delta"
                                {
                                    tool_calls += 1;
                                    if let Some(ref mut tw) = trace_writer {
                                        tw.record_step(trace_store::TraceStep::tool_start(
                                            trace_turn,
                                            evt.tool_name.as_deref().unwrap_or("unknown"),
                                            evt.input.clone(),
                                        ));
                                    }
                                } else if evt.event_type == "tool_complete" {
                                    if let Some(ref mut tw) = trace_writer {
                                        let msg: String = evt.message.chars().take(2000).collect();
                                        let mut out = serde_json::json!({
                                            "success": evt.success,
                                            "message": msg,
                                        });
                                        if let Some(code) =
                                            trace_store::parse_exit_code_from_tool_message(
                                                &evt.message,
                                            )
                                        {
                                            out["exit_code"] = serde_json::json!(code);
                                        }
                                        if let Some(n) = evt.output_len {
                                            out["output_len"] = serde_json::json!(n);
                                        }
                                        tw.record_step(trace_store::TraceStep::tool_end(
                                            trace_turn,
                                            evt.tool_name.as_deref().unwrap_or("unknown"),
                                            Some(out),
                                            None,
                                        ));
                                    }
                                    trace_turn = trace_turn.saturating_add(1);
                                }
                            }
                        }
                        Err(tokio::sync::broadcast::error::TryRecvError::Empty)
                        | Err(tokio::sync::broadcast::error::TryRecvError::Closed) => break,
                        Err(tokio::sync::broadcast::error::TryRecvError::Lagged(_)) => continue,
                    }
                }

                tool_calls += iter_tool_calls;
                log_append.push_str(&iter_log);
                agent_reply = iter_reply.clone();

                if iter_status != "success" {
                    run_status = iter_status;
                    break 'ralph;
                }

                // ── Ralph reviewer phase ─────────────────────────────────────────
                // Skip if single-shot mode OR this is the last allowed iteration.
                if ralph_max == 0 || ralph_iter + 1 >= iterations {
                    run_status = "success".to_string();
                    break 'ralph;
                }

                let reply_text = iter_reply.as_deref().unwrap_or("");
                let verdict = company_ralph::review_worker_output(company_ralph::ReviewContext {
                    task_id,
                    company_id: task_company_id,
                    run_id,
                    task_spec: &task_spec_for_ralph,
                    worker_reply: reply_text,
                    home: &st_bg.home,
                    worker_init_sem: &st_bg.worker_init_sem,
                })
                .await;

                match verdict {
                    company_ralph::CompanyRalphVerdict::Ship => {
                        tracing::info!(
                            target: "hsm_ralph",
                            task_id = %task_id,
                            iteration = ralph_iter + 1,
                            "Ralph reviewer: SHIP"
                        );
                        log_append.push_str(&format!(
                            "[ralph {}/{}] reviewer: SHIP\n",
                            ralph_iter + 1,
                            iterations
                        ));
                        run_status = "success".to_string();
                        break 'ralph;
                    }
                    company_ralph::CompanyRalphVerdict::Revise { ref feedback } => {
                        tracing::info!(
                            target: "hsm_ralph",
                            task_id = %task_id,
                            iteration = ralph_iter + 1,
                            feedback = %&feedback[..feedback.len().min(120)],
                            "Ralph reviewer: REVISE"
                        );
                        log_append.push_str(&format!(
                            "[ralph {}/{}] reviewer: REVISE — {}\n",
                            ralph_iter + 1,
                            iterations,
                            &feedback[..feedback.len().min(200)]
                        ));

                        // Persist feedback to context_notes so the next worker iteration
                        // can read it via company_memory_search or the context prefix.
                        let review_note = serde_json::json!({
                            "text": format!("[ralph reviewer iter {}] {}", ralph_iter + 1, feedback),
                            "actor": "ralph-reviewer",
                            "at": Utc::now().to_rfc3339(),
                        });
                        let _ = sqlx::query(
                            "UPDATE tasks SET context_notes = context_notes || $1::jsonb, \
                         updated_at = now() WHERE id = $2",
                        )
                        .bind(serde_json::json!([review_note]))
                        .bind(task_id)
                        .execute(&pool_bg)
                        .await;

                        // Rebuild base_task with feedback so the next iteration addresses it
                        current_base_task = format!(
                            "## Review feedback from previous attempt\n\n\
                         {feedback}\n\n\
                         Address every point above completely before declaring done.\n\n\
                         ---\n\n\
                         {original}",
                            feedback = feedback,
                            original = base_task
                        );
                    }
                    company_ralph::CompanyRalphVerdict::Blocked { ref reason } => {
                        tracing::warn!(
                            target: "hsm_ralph",
                            task_id = %task_id,
                            iteration = ralph_iter + 1,
                            reason = %reason,
                            "Ralph reviewer: BLOCKED"
                        );
                        log_append.push_str(&format!(
                            "[ralph {}/{}] reviewer: BLOCKED — {}\n",
                            ralph_iter + 1,
                            iterations,
                            reason
                        ));
                        run_status = "error".to_string();

                        // Emit a governance event so operators can see what blocked the task
                        let _ = sqlx::query(
                            r#"INSERT INTO governance_events
                           (company_id, actor, action, subject_type, subject_id, payload, severity)
                           VALUES ($1, $2, 'task_blocked', 'task', $3, $4, 'warning')"#,
                        )
                        .bind(task_company_id)
                        .bind("ralph-reviewer")
                        .bind(task_id.to_string())
                        .bind(serde_json::json!({
                            "reason": reason,
                            "ralph_iteration": ralph_iter + 1,
                            "ralph_max": ralph_max,
                        }))
                        .execute(&pool_bg)
                        .await;

                        break 'ralph;
                    }
                }
            } // end 'ralph

            if run_status == "success"
                && skill_slug.trim().eq_ignore_ascii_case("validate-delivery")
                && !shipping_verdict_present(agent_reply.as_deref().unwrap_or(""))
            {
                run_status = "error".to_string();
                log_append.push_str(
                    "[gate] validate-delivery: worker finished without PASS/FAIL/BLOCKED verdict\n",
                );
            }

            // Stop and join the owned receipt monitor. A lost/failed required tool
            // receipt is a worker error and is resolved before terminal success is
            // admitted.
            if let Err(error) = stop_native_receipt_monitor_with_timeout(
                live_receipt_stop,
                live_telemetry_handle,
                NATIVE_RECEIPT_JOIN_TIMEOUT,
            )
            .await
            {
                tracing::error!(
                    target: "hsm_worker_receipts",
                    %error,
                    %task_id,
                    %run_id,
                    "native required receipt monitor failed during owner synchronization"
                );
                run_status = "error".to_string();
                log_append.push_str(NATIVE_LIVE_RECEIPT_FAILED_CODE);
                log_append.push('\n');
            }
            // Merge live counter into tool_calls (in case broadcast drain missed some)
            let live_count = live_tool_counter.load(std::sync::atomic::Ordering::Relaxed);
            if live_count > tool_calls {
                tool_calls = live_count;
            }

            if run_status == "success" && high_risk_bg {
                let answer = agent_reply.as_deref().unwrap_or("");
                if let Err(failure) = super::grounded_answer::verify_high_risk_answer(
                    answer,
                    run_id,
                    tool_calls.max(0) as usize,
                    &context_digest_bg,
                ) {
                    run_status = "error".to_string();
                    log_append.push_str(&format!(
                        "[gate] grounded-answer: {} invalid_refs={:?}\n",
                        failure.reason, failure.invalid_refs
                    ));
                    let _ = sqlx::query(
                    r#"INSERT INTO governance_events
                       (company_id,actor,action,subject_type,subject_id,payload,severity,origin)
                       VALUES($1,$2,'grounded_answer_refused','agent_run',$3,$4,'warning','system')"#,
                )
                .bind(task_company_id)
                .bind(&actor)
                .bind(run_id.to_string())
                .bind(SqlxJson(json!({
                    "schema":"company_os.grounded_answer_refusal.v1",
                    "task_id":task_id,
                    "run_id":run_id,
                    "reason":failure.reason,
                    "invalid_refs":failure.invalid_refs,
                    "recorded_tool_calls":tool_calls,
                })))
                .execute(&pool_bg)
                .await;
                }
            }

            let terminal_summary = agent_reply
                .as_deref()
                .map(|reply| truncate_worker_log(reply, WORKER_STIGMERGIC_NOTE_MAX_CHARS));
            let terminal = if run_status == "success" {
                NativeWorkerTerminal::success(
                    &worker_backend_bg,
                    terminal_summary.as_deref(),
                    terminal_summary.as_deref(),
                    true,
                )
            } else {
                NativeWorkerTerminal::error(&worker_backend_bg, terminal_summary.as_deref())
            };
            if let Err(error) = settle_native_worker_run(
                &pool_bg,
                task_id,
                task_company_id,
                dispatch_identity,
                &actor,
                terminal,
            )
            .await
            {
                tracing::error!(
                    target: "hsm_worker_receipts",
                    task_id = %task_id,
                    company_id = %task_company_id,
                    run_id = %run_id,
                    dispatch_generation = %dispatch_identity.dispatch_generation,
                    error = %error,
                    "native worker terminal receipt/status transaction failed; suppressing terminal projections"
                );
                return;
            }
            let projected_run_status: String = match sqlx::query_scalar(
                "SELECT status FROM agent_runs WHERE company_id=$1 AND task_id=$2 AND id=$3",
            )
            .bind(task_company_id)
            .bind(task_id)
            .bind(run_id)
            .fetch_one(&pool_bg)
            .await
            {
                Ok(status) => status,
                Err(error) => {
                    tracing::error!(
                        target: "hsm_worker_receipts",
                        %error,
                        %task_id,
                        %run_id,
                        "native worker could not load its canonical post-settlement status"
                    );
                    return;
                }
            };

            // ── Flush trace to DB ──────────────────────────────────────────────────
            let elapsed_ms = (Utc::now().timestamp_millis() - start_ms) as i32;
            if let Some(tw) = trace_writer {
                let outcome = if projected_run_status == "settlement_pending" {
                    "settlement_pending"
                } else if projected_run_status == "success" {
                    "success"
                } else {
                    "error"
                };
                // Pending trace rows are durable but invisible to public/learning
                // queries. The task settlement trigger promotes the exact row;
                // TraceWriter locks the run so a concurrent promotion cannot miss
                // a post-terminal trace insert.
                let trace_id = tw
                    .finish(
                        outcome,
                        None,
                        trace_store::RunStats {
                            total_turns: trace_turn,
                            total_tool_calls: tool_calls as i16,
                            total_tokens: None,
                            latency_ms: Some(elapsed_ms),
                        },
                    )
                    .await;
                if trace_id.is_none() {
                    tracing::error!(
                        target: "hsm_worker_receipts",
                        %task_id,
                        %run_id,
                        "native worker trace persistence failed after terminal receipt"
                    );
                }
            }

            if projected_run_status != "settlement_pending" {
                if let Err(error) = post_task_run_telemetry(
                    State(st_bg.clone()),
                    Path(task_id),
                    Json(PostRunTelemetryBody {
                        run_status: Some(projected_run_status.clone()),
                        expected_run_status: None,
                        expected_run_id: Some(run_id),
                        expected_dispatch_generation: Some(dispatch_identity.dispatch_generation),
                        tool_calls: Some(tool_calls),
                        log_append: (projected_run_status != "settlement_pending")
                            .then_some(log_append),
                        clear_log: Some(false),
                    }),
                )
                .await
                {
                    tracing::error!(
                        target: "hsm_worker_receipts",
                        error = ?error,
                        %task_id,
                        %run_id,
                        "native worker terminal telemetry failed after terminal receipt"
                    );
                }
            }

            // ── SFT capture teardown (manual execute path) ────────────────────────
            if projected_run_status != "settlement_pending" {
                if let Some(cap) = sft_cap_manual {
                    let trace = cap.finish(&projected_run_status).await;
                    let trace_path = st_bg.home.join("memory/sft_traces.jsonl");
                    if let Err(e) = crate::sft::write_trace(&trace_path, &trace).await {
                        tracing::warn!(target: "hsm_sft", "manual path: failed to write sft trace: {e}");
                    }
                }
            }

            // The terminal run/task/note state and execution_complete receipt have
            // already committed atomically. Optional derived projections follow.
            if projected_run_status == "success" {
                if let Some(reply) = agent_reply {
                    let summary = truncate_worker_log(&reply, WORKER_STIGMERGIC_NOTE_MAX_CHARS);
                    if crate::company_os::memory_arbitrator::task_memory_auto_promote_enabled() {
                        let mem_title = format!("Task completed: {}", task_title_for_memory);
                        let req = crate::company_os::memory_arbitrator::MemoryWriteRequest::shared_task_completion(
                        task_company_id,
                        task_id,
                        mem_title,
                        summary,
                        actor.clone(),
                    );
                        if let Err(error) =
                            crate::company_os::memory_arbitrator::write_memory(&pool_bg, req).await
                        {
                            tracing::error!(
                                target: "hsm_worker_receipts",
                                %error,
                                %task_id,
                                %run_id,
                                "native worker completion memory projection failed after terminal receipt"
                            );
                        }
                    }
                }

                // Emit a governance event so the activity feed reflects the completed work
                let _ = sqlx::query(
                    r#"INSERT INTO governance_events
                   (company_id, actor, action, subject_type, subject_id, payload, severity)
                   VALUES ($1, $2, 'task_completed', 'task', $3, $4, 'info')"#,
                )
                .bind(task_company_id)
                .bind(&actor)
                .bind(task_id.to_string())
                .bind(serde_json::json!({ "skill": skill_slug }))
                .execute(&pool_bg)
                .await;
            }
        };
        tokio::pin!(work);
        tokio::select! {
            _ = lease_heartbeat.cancelled() => {
                tracing::warn!(
                    target: "hsm_worker_receipts",
                    %task_id,
                    %run_id,
                    dispatch_generation = %dispatch_identity.dispatch_generation,
                    "native worker future cancelled immediately after lease authority loss"
                );
            }
            _ = &mut work => {}
        }
    });

    Ok(Json(json!({
        "started": true,
        "reused": false,
        "recovered": recovered_dispatch,
        "task_id": task_id,
        "run_id": run_id_for_response,
        "dispatch_generation": dispatch_identity.dispatch_generation,
        "execution_envelope_digest": execution_envelope_digest,
        "actor": actor_for_response,
        "skill_slug": skill_slug_for_response,
    })))
}

pub(crate) async fn post_task_run_telemetry(
    State(st): State<ConsoleState>,
    Path(task_id): Path<Uuid>,
    Json(body): Json<PostRunTelemetryBody>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let Some(ref pool) = st.company_db else {
        return Err(no_db());
    };
    let mut tx = pool.begin().await.map_err(|e| {
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "error": e.to_string() })),
        )
    })?;
    if let Some(ref st) = body.run_status {
        if let Err(error) = normalize_task_run_status(st) {
            return Err((StatusCode::BAD_REQUEST, Json(json!({ "error": error }))));
        }
    }
    if let Some(ref expected) = body.expected_run_status {
        if let Err(error) = normalize_task_run_status(expected) {
            return Err((StatusCode::BAD_REQUEST, Json(json!({ "error": error }))));
        }
    }

    // Serialize telemetry with every task-first settlement writer and refuse
    // to manufacture an unbound snapshot after a canonical lane owns the task.
    let (company_id, mut snap) =
        telemetry_snapshot::lock_or_create_for_patch(&mut tx, task_id, &body)
            .await
            .map_err(|error| match error {
                telemetry_snapshot::SnapshotPatchAdmissionError::NotFound => (
                    StatusCode::NOT_FOUND,
                    Json(json!({ "error": "task not found" })),
                ),
                telemetry_snapshot::SnapshotPatchAdmissionError::Conflict => (
                    StatusCode::CONFLICT,
                    Json(json!({
                        "error":"task telemetry cannot create an unbound canonical snapshot",
                        "code":"task_run_telemetry_authority_required",
                    })),
                ),
                telemetry_snapshot::SnapshotPatchAdmissionError::Database(error) => (
                    StatusCode::INTERNAL_SERVER_ERROR,
                    Json(json!({ "error": error.to_string() })),
                ),
            })?;

    if snap.run_id.is_some() || snap.dispatch_generation.is_some() {
        if body.expected_run_id != snap.run_id
            || body.expected_dispatch_generation != snap.dispatch_generation
        {
            return Err((
                StatusCode::CONFLICT,
                Json(json!({
                    "error":"canonical task telemetry requires its exact run and dispatch generation",
                    "code":"task_run_telemetry_identity_required",
                })),
            ));
        }
        let authoritative_status: Option<String> = sqlx::query_scalar(
            "SELECT status FROM agent_runs WHERE company_id=$1 AND task_id=$2 AND id=$3 FOR SHARE",
        )
        .bind(company_id)
        .bind(task_id)
        .bind(snap.run_id)
        .fetch_optional(&mut *tx)
        .await
        .map_err(|e| {
            (
                StatusCode::INTERNAL_SERVER_ERROR,
                Json(json!({ "error": e.to_string() })),
            )
        })?;
        if authoritative_status.as_deref() == Some("settlement_pending")
            || snap.run_status == "settlement_pending"
        {
            return Err((
                StatusCode::CONFLICT,
                Json(json!({
                    "error":"settlement-pending task telemetry is immutable until external close",
                    "code":"task_run_telemetry_settlement_pending",
                })),
            ));
        }
        if let Some(requested_status) = body.run_status.as_deref() {
            let authoritative_projection = match authoritative_status.as_deref() {
                Some("running") => Some("running"),
                Some("waiting") => Some("waiting"),
                Some("success") => Some("success"),
                Some("error" | "cancelled") => Some("error"),
                _ => None,
            };
            if authoritative_projection != Some(requested_status) {
                return Err((
                    StatusCode::CONFLICT,
                    Json(json!({
                        "error":"task telemetry cannot advance beyond its authoritative run",
                        "code":"task_run_telemetry_authority_mismatch",
                    })),
                ));
            }
        }
    }

    if body.clear_log == Some(true) {
        snap.log_tail.clear();
    }
    if let Some(ref app) = body.log_append {
        if !app.is_empty() {
            snap.log_tail = append_truncated_log_tail(&snap.log_tail, app);
        }
    }
    if let Some(tc) = body.tool_calls {
        if tc >= 0 {
            snap.tool_calls = tc;
        }
    }

    let status = body
        .run_status
        .clone()
        .unwrap_or_else(|| snap.run_status.clone());
    let finished_at = if body.run_status.is_some() {
        if run_status_is_finished(&status) {
            Some(chrono::Utc::now())
        } else {
            None
        }
    } else {
        snap.finished_at
    };

    let updated = sqlx::query_as::<_, super::http_tasks::TaskRunSnapRow>(
        r#"UPDATE task_run_snapshots SET
             run_status = $2,
             tool_calls = $3,
             log_tail = $4,
             finished_at = $5,
             updated_at = NOW()
           WHERE task_id = $1
             AND company_id = $9
             AND ($6::text IS NULL OR run_status = $6)
             AND ($7::uuid IS NULL OR run_id = $7)
             AND ($8::uuid IS NULL OR dispatch_generation = $8)
           RETURNING task_id, run_id, dispatch_generation, run_status, tool_calls,
                     log_tail, finished_at, updated_at"#,
    )
    .bind(task_id)
    .bind(&status)
    .bind(snap.tool_calls)
    .bind(&snap.log_tail)
    .bind(finished_at)
    .bind(body.expected_run_status.as_deref())
    .bind(body.expected_run_id)
    .bind(body.expected_dispatch_generation)
    .bind(company_id)
    .fetch_optional(&mut *tx)
    .await
    .map_err(|e| {
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "error": e.to_string() })),
        )
    })?;
    let Some(updated) = updated else {
        return Err((
            StatusCode::CONFLICT,
            Json(json!({ "error": "task run status changed" })),
        ));
    };
    tx.commit().await.map_err(|e| {
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "error": e.to_string() })),
        )
    })?;

    if matches!(body.run_status.as_deref(), Some("success") | Some("error")) {
        let run_status = body.run_status.as_deref().unwrap_or("error");
        let reputation_query = format!(
            "task_run:{} company:{} status:{} tool_calls:{}",
            task_id, company_id, run_status, updated.tool_calls
        );
        let reputation_score = super::reputation::query_reputation(&reputation_query).await;
        super::reputation::record_reputation_event(
            Some(pool),
            Some(company_id),
            Some(task_id),
            None,
            None,
            "run",
            &task_id.to_string(),
            if run_status == "success" {
                "success"
            } else {
                "failure"
            },
            Some(&reputation_score),
            json!({
                "surface": "task_run_telemetry",
                "run_status": run_status,
                "tool_calls": updated.tool_calls,
            }),
        )
        .await;
        let active_policy = runtime_policy_activation::active_runtime_policy(pool, company_id)
            .await
            .ok()
            .flatten()
            .map(|policy| {
                json!({
                    "id": policy.id,
                    "version": policy.version,
                    "title": policy.title,
                    "source_delta_id": policy.source_delta_id,
                })
            });
        let _ = sqlx::query(
            r#"INSERT INTO governance_events (company_id, actor, action, subject_type, subject_id, payload, severity)
               VALUES ($1, 'run_telemetry', 'task_run_terminal', 'task', $2, $3, 'info')"#,
        )
        .bind(company_id)
        .bind(task_id.to_string())
        .bind(SqlxJson(json!({
            "run_status": updated.run_status,
            "tool_calls": updated.tool_calls,
            "active_runtime_policy": active_policy,
        })))
        .execute(pool)
        .await;
    }

    Ok(Json(json!({
        "run": {
            "status": updated.run_status,
            "tool_calls": updated.tool_calls,
            "log_tail": if updated.run_status == "settlement_pending" {
                ""
            } else {
                updated.log_tail.as_str()
            },
            "finished_at": updated.finished_at.map(|d| d.to_rfc3339()),
            "updated_at": updated.updated_at.to_rfc3339(),
        }
    })))
}

pub(crate) async fn post_execute_task_worker(
    State(st): State<ConsoleState>,
    Path(task_id): Path<Uuid>,
    Json(body): Json<ExecuteTaskWorkerBody>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    execute_worker_inner(&st, task_id, body).await
}

async fn admitted_task_company(
    st: &ConsoleState,
    admission: &super::http_api::VerifiedMutationAdmission,
    task_id: Uuid,
) -> Result<(), (StatusCode, Json<Value>)> {
    let Some(ref pool) = st.company_db else {
        return Err(no_db());
    };
    let company_id: Uuid = sqlx::query_scalar("SELECT company_id FROM tasks WHERE id=$1")
        .bind(task_id)
        .fetch_optional(pool)
        .await
        .map_err(|error| db_err("worker mutation admission", error))?
        .ok_or_else(|| {
            (
                StatusCode::NOT_FOUND,
                Json(json!({ "error": "task not found" })),
            )
        })?;
    admission.require_company(company_id)
}

async fn post_execute_task_worker_admitted(
    State(st): State<ConsoleState>,
    Path(task_id): Path<Uuid>,
    Extension(admission): Extension<super::http_api::VerifiedMutationAdmission>,
    Json(body): Json<ExecuteTaskWorkerBody>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    admitted_task_company(&st, &admission, task_id).await?;
    post_execute_task_worker(State(st), Path(task_id), Json(body)).await
}

async fn post_task_run_telemetry_admitted(
    State(st): State<ConsoleState>,
    Path(task_id): Path<Uuid>,
    Extension(admission): Extension<super::http_api::VerifiedMutationAdmission>,
    Json(body): Json<PostRunTelemetryBody>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    admitted_task_company(&st, &admission, task_id).await?;
    post_task_run_telemetry(State(st), Path(task_id), Json(body)).await
}

pub fn router() -> Router<ConsoleState> {
    Router::new()
        .route(
            company_os_api::http::EXECUTE_WORKER_PATH,
            post(post_execute_task_worker_admitted),
        )
        .route(
            company_os_api::http::RUN_TELEMETRY_PATH,
            post(post_task_run_telemetry_admitted),
        )
}

#[cfg(test)]
mod tests;
