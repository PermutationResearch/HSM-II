//! Task worker execution — `execute-worker`, run telemetry, Ralph / Hermes loop.
//!
//! NIF contract: `run_skill/2` → `native_api::run_skill` → `execute_worker_inner`
//! `#[rustler::nif(schedule = "DirtyCpu")]`

use super::*;
use crate::console::ConsoleState;
use hsm_agent_runtime::RuntimeSurface;
use sha2::{Digest, Sha256};
use sqlx::PgPool;
use std::future::Future;

const NATIVE_RECEIPT_DRAIN_MAX_EVENTS: usize = 1_024;
const NATIVE_RECEIPT_JOIN_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(5);
const NATIVE_LIVE_RECEIPT_FAILED_CODE: &str = "native_live_receipt_failed";
const NATIVE_RECEIPT_MONITOR_TIMEOUT_CODE: &str = "native_receipt_monitor_timeout";

const NATIVE_WORKER_TASK_LOCK_SQL: &str = r#"SELECT state
       FROM tasks
       WHERE id=$1 AND company_id=$2
       FOR UPDATE"#;

const NATIVE_WORKER_LEASE_HEARTBEAT_INTERVAL: std::time::Duration =
    std::time::Duration::from_secs(60);

const NATIVE_WORKER_ACTIVE_RUN_SQL: &str = r#"SELECT id,
              meta->>'dispatch_generation',
              meta->>'execution_backend',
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
                  'execution_backend', $5::text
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

const NATIVE_WORKER_TERMINAL_UPDATE_SQL: &str = r#"UPDATE agent_runs
       SET status=$5, summary=$6, finished_at=now()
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

const NATIVE_WORKER_SUCCESS_TASK_SQL: &str = r#"WITH target AS (
       SELECT id, COALESCE(checked_out_by=$5, FALSE) AS release_checkout
       FROM tasks
       WHERE id=$1 AND company_id=$2 AND state='in_progress'
       FOR UPDATE
   )
   UPDATE tasks AS task
   SET state=CASE WHEN $4 THEN 'done' ELSE 'open' END,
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
async fn begin_native_worker_dispatch(
    pool: &PgPool,
    task_id: Uuid,
    company_id: Uuid,
    identity: NativeWorkerDispatchIdentity,
    actor: &str,
    backend: &str,
    worker_lane: super::worker_lane::WorkerLane,
) -> Result<NativeWorkerDispatchAdmission, sqlx::Error> {
    begin_native_worker_dispatch_with_resume(
        pool,
        task_id,
        company_id,
        identity,
        actor,
        backend,
        worker_lane,
        false,
    )
    .await
}

#[allow(clippy::too_many_arguments)]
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
    let mut tx = pool.begin().await?;
    let task_state: Option<String> = sqlx::query_scalar(NATIVE_WORKER_TASK_LOCK_SQL)
        .bind(task_id)
        .bind(company_id)
        .fetch_optional(&mut *tx)
        .await?;
    let Some(task_state) = task_state else {
        return Err(sqlx::Error::RowNotFound);
    };
    let active: Option<(
        Uuid,
        Option<String>,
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
                    "native_hermes" | "rlm_repl" | "coding_worker"
                )
            })
            .ok_or(sqlx::Error::RowNotFound)?;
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
            },
        ));
    }
    if !matches!(task_state.as_str(), "open" | "in_progress") {
        return Err(sqlx::Error::RowNotFound);
    }
    let superseded_auto_dispatch_runs: Vec<Uuid> =
        sqlx::query_scalar(NATIVE_WORKER_SUPERSEDE_AUTO_DISPATCH_SQL)
            .bind(task_id)
            .bind(company_id)
            .bind(candidate_identity.run_id)
            .bind(candidate_identity.dispatch_generation)
            .fetch_all(&mut *tx)
            .await?;
    // A fresh native request is another task-admission entry point, not an
    // exception to it. Run this after superseding a best-effort auto-dispatch
    // attempt (the cancellation rolls back if admission refuses) so the
    // canonical running-execution guard sees the authoritative final lane.
    // Existing in-progress work follows the separate lease/recovery branch
    // above and is not re-admitted as a fresh claim.
    if task_state == "open" {
        match super::task_admission::check_checkout_admission_tx(
            &mut tx, company_id, task_id, actor,
        )
        .await?
        {
            Ok(_) => {}
            Err(_) => return Err(sqlx::Error::RowNotFound),
        }
    }
    let claimed_task: Option<Uuid> = sqlx::query_scalar(NATIVE_WORKER_TASK_START_SQL)
        .bind(task_id)
        .bind(company_id)
        .fetch_optional(&mut *tx)
        .await?;
    if claimed_task != Some(task_id) {
        return Err(sqlx::Error::RowNotFound);
    }
    let inserted: Option<Uuid> = sqlx::query_scalar(NATIVE_WORKER_START_INSERT_SQL)
        .bind(candidate_identity.run_id)
        .bind(task_id)
        .bind(company_id)
        .bind(candidate_identity.dispatch_generation)
        .bind(backend)
        .bind(format!("native-worker:{}", candidate_identity.run_id))
        .fetch_optional(&mut *tx)
        .await?;
    if inserted != Some(candidate_identity.run_id) {
        return Err(sqlx::Error::RowNotFound);
    }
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
        },
    ))
}

async fn renew_native_worker_lease(
    pool: &PgPool,
    task_id: Uuid,
    company_id: Uuid,
    identity: NativeWorkerDispatchIdentity,
) -> Result<(), sqlx::Error> {
    let renewed: Option<Uuid> = sqlx::query_scalar(NATIVE_WORKER_LEASE_HEARTBEAT_SQL)
        .bind(identity.run_id)
        .bind(task_id)
        .bind(company_id)
        .bind(identity.dispatch_generation.to_string())
        .fetch_optional(pool)
        .await?;
    if renewed == Some(identity.run_id) {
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
}

/// A lost lease is a hard authority boundary: the worker may still finish a
/// local computation, but its receipts and terminal state are fenced out.  The
/// task owns this monitor, so dropping it aborts the background heartbeat on
/// every early-return path.
struct NativeWorkerLeaseHeartbeat {
    lost: std::sync::Arc<std::sync::atomic::AtomicBool>,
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
        let handle = tokio::spawn(async move {
            let mut interval = tokio::time::interval(NATIVE_WORKER_LEASE_HEARTBEAT_INTERVAL);
            interval.tick().await;
            loop {
                if let Err(error) =
                    renew_native_worker_lease(&pool, task_id, company_id, identity).await
                {
                    lost_bg.store(true, std::sync::atomic::Ordering::Release);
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
        Self { lost, handle }
    }

    fn lost(&self) -> bool {
        self.lost.load(std::sync::atomic::Ordering::Acquire)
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
    let mut tx = pool.begin().await?;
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
        let exact_replay = finished
            && existing_status == terminal.status
            && existing_summary.as_deref() == terminal.summary.as_deref()
            && native_terminal_replay_matches_tx(
                &mut tx,
                task_id,
                company_id,
                identity,
                actor,
                &terminal,
                &terminal_fingerprint,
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
        "execution_complete",
        actor,
        json!({
            "backend": terminal.backend,
            "run_id": identity.run_id,
            "dispatch_generation": identity.dispatch_generation,
            "status": terminal.status,
            "terminal_fingerprint": terminal_fingerprint,
        }),
    )
    .await?;
    let updated: Option<Uuid> = sqlx::query_scalar(NATIVE_WORKER_TERMINAL_UPDATE_SQL)
        .bind(identity.run_id)
        .bind(task_id)
        .bind(company_id)
        .bind(identity.dispatch_generation.to_string())
        .bind(terminal.status)
        .bind(terminal.summary.as_deref())
        .fetch_optional(&mut *tx)
        .await?;
    if updated != Some(identity.run_id) {
        return Err(sqlx::Error::RowNotFound);
    }
    let released_checkout = if terminal.status == "success" {
        let note = terminal
            .completion_note
            .filter(|_| terminal.complete_task)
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
            .bind(terminal.complete_task)
            .bind(actor)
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
    terminal_fingerprint: &str,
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
    let expected_task_state = if terminal.status == "success" && terminal.complete_task {
        "done"
    } else {
        "open"
    };
    if task_state != expected_task_state {
        return Ok(false);
    }
    if terminal.status == "success" && terminal.complete_task {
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
           WHERE task_id=$1 AND company_id=$2 AND event_type='execution_complete' AND actor=$3
             AND payload->>'run_id'=$4
             AND payload->>'dispatch_generation'=$5
             AND payload->>'backend'=$6
             AND payload->>'status'=$7
             AND payload->>'terminal_fingerprint'=$8"#,
    )
    .bind(task_id)
    .bind(company_id)
    .bind(actor)
    .bind(identity.run_id.to_string())
    .bind(identity.dispatch_generation.to_string())
    .bind(&terminal.backend)
    .bind(terminal.status)
    .bind(terminal_fingerprint)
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

async fn ensure_task_run_snapshot_row(
    pool: &PgPool,
    company_id: Uuid,
    task_id: Uuid,
) -> Result<(), sqlx::Error> {
    sqlx::query(
        r#"INSERT INTO task_run_snapshots (task_id, company_id) VALUES ($1, $2)
           ON CONFLICT (task_id) DO NOTHING"#,
    )
    .bind(task_id)
    .bind(company_id)
    .execute(pool)
    .await?;
    Ok(())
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

fn normalize_task_run_status(status: &str) -> Result<&'static str, &'static str> {
    match status {
        "idle" => Ok("idle"),
        "running" => Ok("running"),
        "waiting" => Ok("waiting"),
        "success" => Ok("success"),
        "error" => Ok("error"),
        _ => Err("run_status must be idle|running|waiting|success|error"),
    }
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
) -> String {
    company_worker_exec_identity_markdown_with_risk(actor, company_id, task_id, run_id, false)
}

fn company_worker_exec_identity_markdown_with_risk(
    actor: &str,
    company_id: Uuid,
    task_id: Uuid,
    run_id: Uuid,
    high_risk: bool,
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
    format!(
        "## Your execution identity\n\n\
         - **Actor (you)**: {actor}\n\
         - **company_id**: {company_id}\n\
         - **task_id**: {task_id}\n\
         - **run_id**: {run_id}\n\n\
         When calling company OS tools always pass `company_id`, `task_id`, and `run_id` \
         explicitly using the values above.\n\n\
         {premortem}\
         {playbook}\
         {supervisor}\
         ## Available company OS tools\n\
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
    crate::company_os::memory_arbitrator::append_worker_memory_section(&mut out, pool, cid, actor)
        .await;

    // ── Learned skills (self-improvement) ─
    // Close the compound loop's runtime arm: inject the currently-applied
    // self-improvement patches so a fix the loop applied actually changes this
    // run's behavior. Only skills whose proposal is still `applied` (not rolled
    // back by the effectiveness sweep) are shown. Bounded for prompt/cost
    // discipline.
    crate::company_os::self_improvement::append_learned_skills_section(&mut out, pool, cid).await;

    out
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

pub(crate) async fn execute_worker_inner_for_surface(
    st: &ConsoleState,
    task_id: Uuid,
    body: ExecuteTaskWorkerBody,
    runtime_surface: RuntimeSurface,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let Some(ref pool) = st.company_db else {
        return Err(no_db());
    };
    let task = sqlx::query_as::<_, ExecuteTaskRow>(
        r#"SELECT title, specification, checked_out_by, owner_persona,
                  company_id, goal_ancestry, context_notes, capability_refs,
                  primary_goal_id, parent_task_id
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

    let actor = body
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

    super::http_api::enforce_runtime_budget_stop(pool, task.company_id, &actor).await?;

    let agent_run_profile = super::agents::resolve_run_profile_for_task(
        pool,
        task.company_id,
        &actor,
        task.owner_persona.as_deref(),
    )
    .await
    .map_err(|e| {
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "error": e.to_string() })),
        )
    })?;
    let skill_slug = body
        .skill_slug
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(|s| s.to_string())
        .unwrap_or_else(|| "operator-chat".to_string());

    if agent_run_profile
        .adapter_type
        .as_deref()
        .map(|s| s.trim().eq_ignore_ascii_case("external"))
        .unwrap_or(false)
    {
        let external_adapter_config = agent_run_profile.adapter_config.clone();
        let role_instruction_contract = external_adapter_config
            .get("role_instruction_contract")
            .cloned()
            .unwrap_or(Value::Null);
        let desired_skills = external_adapter_config
            .get("skills")
            .or_else(|| {
                external_adapter_config
                    .get("paperclip")
                    .and_then(|paperclip| paperclip.get("skills"))
            })
            .cloned()
            .unwrap_or_else(|| json!([]));
        let local_writeback_auth = json!({
            "required": true,
            "scope": "company_agent",
            "company_id": task.company_id,
            "company_agent_id": agent_run_profile.agent_id,
            "token_source": "company_tenant_jwt_keys"
        });
        let system_context_addon = agent_run_profile.system_context_addon.clone();
        let base_prompt = body.prompt.clone().unwrap_or_else(|| {
            format!(
                "Execute this task through the external runner.\n\nTitle: {}\n\nSpecification:\n{}",
                task.title,
                task.specification
                    .as_deref()
                    .unwrap_or("(no specification)")
            )
        });
        let wake = super::external_adapter::ExternalWakeBody {
            task_id: Some(task_id),
            company_agent_id: agent_run_profile.agent_id,
            external_run_id: None,
            adapter_config: Some(external_adapter_config.clone()),
            actor: Some(actor.clone()),
            prompt: Some(base_prompt),
            context: Some(json!({
                "source": "execute-worker",
                "skill_slug": skill_slug,
                "task_title": task.title,
                "task_specification": task.specification,
                "checked_out_by": task.checked_out_by,
                "owner_persona": task.owner_persona,
                "agent_run_profile": {
                    "resolved": agent_run_profile.resolved,
                    "agent_id": agent_run_profile.agent_id,
                    "matched_as": agent_run_profile.matched_as,
                    "matched_agent_name": agent_run_profile.matched_agent_name,
                    "adapter_type": agent_run_profile.adapter_type,
                },
            })),
            instructions_bundle: Some(json!({
                "schema": "hsm.company_os.external_runner.instructions.v1",
                "role_instruction_contract": role_instruction_contract,
                "system_context_addon": system_context_addon,
                "local_writeback_auth": local_writeback_auth,
            })),
            skills: Some(desired_skills),
        };
        let response = super::external_adapter::dispatch_external_wake(pool, task.company_id, wake)
            .await
            .map_err(|e| {
                (
                    StatusCode::BAD_GATEWAY,
                    Json(json!({ "error": format!("external adapter dispatch failed: {e}") })),
                )
            })?;
        return Ok(Json(json!({
            "status": "running",
            "execution_mode": "external_adapter",
            "external_adapter": response,
        })));
    }

    // Assemble the base task instruction
    let base_task = body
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
    let worker_lane = super::worker_lane::WorkerLane::parse(body.worker_lane.as_deref());
    let lane_policy = super::worker_lane::worker_lane_policy_markdown(worker_lane);

    // ── Ralph Loop config (resolved before prompt build so high_risk is available) ──
    let ralph_max = body.ralph_iterations.unwrap_or(0).min(5);
    let trace_route = super::trace_router::route_worker_path(
        Some(pool),
        Some(task.company_id),
        &base_task,
        body.risk_level.as_deref(),
        None,
    )
    .await;
    let explicit_backend = body
        .backend
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty());
    let requested_worker_backend =
        if super::trace_router::trace_router_enabled() && explicit_backend.is_none() {
            super::trace_router::backend_from_router_decision(&trace_route)
        } else {
            rlm_repl::resolve_execute_worker_backend(
                body.backend.as_deref(),
                &base_task,
                operator_meta,
                operator_planning,
                ralph_max,
            )
        };
    let task_spec_for_ralph = task
        .specification
        .clone()
        .unwrap_or_else(|| task.title.clone());
    // High-risk when explicitly flagged OR when Ralph is enabled (multi-iteration = consequential)
    let high_risk = body.risk_level.as_deref() == Some("high") || ralph_max > 0;

    // Admission is intentionally before any prompt or trace identity is built.
    // A stale reclaim must use the persisted run/session, never the freshly
    // generated candidate run ID.
    let candidate_identity = NativeWorkerDispatchIdentity::new();
    let execution_backend_label = match requested_worker_backend {
        "rlm_repl" => "rlm_repl",
        "coding_worker" => "coding_worker",
        _ => "native_hermes",
    };
    let dispatch_admission = begin_native_worker_dispatch_with_resume(
        pool,
        task_id,
        task.company_id,
        candidate_identity,
        &actor,
        execution_backend_label,
        worker_lane,
        body.resume_if_stale,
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

    // Build prompt and trace material only after the authoritative identity is
    // known, so a reclaimed worker cannot mint a second visible run/session.
    let context_prefix = build_worker_context_prefix(pool, &task, &actor).await;
    let skill_instruction_block =
        build_worker_skill_instruction_block(pool, task.company_id, &skill_slug).await;
    let exec_identity = company_worker_exec_identity_markdown_with_risk(
        &actor,
        task.company_id,
        task_id,
        run_id,
        high_risk,
    );
    let prompt_raw = if context_prefix.is_empty() {
        format!(
            "/agent {lane_policy}{skill_instruction_block}{exec_identity}\n---\n\n## Your task\n\n{base_task}"
        )
    } else {
        format!(
            "/agent {context_prefix}{lane_policy}{skill_instruction_block}{exec_identity}\n---\n\n## Your task\n\n{base_task}"
        )
    };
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
        body.risk_level.as_deref(),
        "execute-worker",
    )
    .await;

    let actor_for_response = actor.clone();
    let actor_bg = actor.clone();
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
    let worker_lane_bg = worker_lane;
    let prompt_raw_bg = prompt_raw.clone();
    let trace_route_bg = trace_route.clone();
    let channel_principal_bg = channel_principal.clone();
    tokio::spawn(async move {
        let lease_heartbeat = NativeWorkerLeaseHeartbeat::spawn(
            pool_bg.clone(),
            task_id,
            task_company_id,
            dispatch_identity,
        );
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
        if lease_heartbeat.lost() {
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
            task_company_id,
            None,
            Some(task_id),
            run_id,
            None,
            Some(actor_bg.as_str()),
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
                    NativeWorkerTerminal::error(&worker_backend_bg, Some("LLM gateway blocked")),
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
                        expected_dispatch_generation: Some(dispatch_identity.dispatch_generation),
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
        let live_telemetry_handle = spawn_native_receipt_monitor_with(
            live_rx,
            live_receipt_stop_rx,
            dispatch_identity.correlation_key(),
            move |event| {
                let pool = pool_live.clone();
                let state = st_live.clone();
                let counter = live_counter_clone.clone();
                async move {
                    let counts_as_tool_call = native_receipt_counts_as_tool_call(&event.event_type);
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
                    let new_count = counter.fetch_add(1, std::sync::atomic::Ordering::Relaxed) + 1;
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
                    super::trace_router::apply_frontier_model_to_agent(&mut agent, &trace_route_bg);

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
                        Err(super::native_runtime_adapter::NativeRuntimeTurnError::TimedOut(_)) => {
                            (
                                "error".to_string(),
                                0i32,
                                format!("worker timed out after {worker_timeout_secs}s\n"),
                                None,
                            )
                        }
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
                                        trace_store::parse_exit_code_from_tool_message(&evt.message)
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

        // ── Flush trace to DB ──────────────────────────────────────────────────
        let elapsed_ms = (Utc::now().timestamp_millis() - start_ms) as i32;
        if let Some(tw) = trace_writer {
            let outcome = if run_status == "success" {
                "success"
            } else {
                "error"
            };
            // failure_class will be populated later by record_failure_event; leave null here
            // so the trace record exists immediately without waiting for classification.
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

        if let Err(error) = post_task_run_telemetry(
            State(st_bg.clone()),
            Path(task_id),
            Json(PostRunTelemetryBody {
                run_status: Some(run_status.clone()),
                expected_run_status: None,
                expected_run_id: Some(run_id),
                expected_dispatch_generation: Some(dispatch_identity.dispatch_generation),
                tool_calls: Some(tool_calls),
                log_append: Some(log_append),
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

        // ── SFT capture teardown (manual execute path) ────────────────────────
        if let Some(cap) = sft_cap_manual {
            let trace = cap.finish(&run_status).await;
            let trace_path = st_bg.home.join("memory/sft_traces.jsonl");
            if let Err(e) = crate::sft::write_trace(&trace_path, &trace).await {
                tracing::warn!(target: "hsm_sft", "manual path: failed to write sft trace: {e}");
            }
        }

        // The terminal run/task/note state and execution_complete receipt have
        // already committed atomically. Optional derived projections follow.
        if run_status == "success" {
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
    });

    Ok(Json(json!({
        "started": true,
        "reused": false,
        "recovered": recovered_dispatch,
        "task_id": task_id,
        "run_id": run_id_for_response,
        "dispatch_generation": dispatch_identity.dispatch_generation,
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
    let cid: Option<Uuid> = sqlx::query_scalar("SELECT company_id FROM tasks WHERE id = $1")
        .bind(task_id)
        .fetch_optional(pool)
        .await
        .map_err(|e| {
            (
                StatusCode::INTERNAL_SERVER_ERROR,
                Json(json!({ "error": e.to_string() })),
            )
        })?;
    let Some(company_id) = cid else {
        return Err((
            StatusCode::NOT_FOUND,
            Json(json!({ "error": "task not found" })),
        ));
    };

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

    ensure_task_run_snapshot_row(pool, company_id, task_id)
        .await
        .map_err(|e| {
            (
                StatusCode::INTERNAL_SERVER_ERROR,
                Json(json!({ "error": e.to_string() })),
            )
        })?;

    let mut snap = sqlx::query_as::<_, super::http_tasks::TaskRunSnapRow>(
        r#"SELECT task_id, run_status, tool_calls, log_tail, finished_at, updated_at
           FROM task_run_snapshots WHERE task_id = $1"#,
    )
    .bind(task_id)
    .fetch_one(pool)
    .await
    .map_err(|e| {
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "error": e.to_string() })),
        )
    })?;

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
        if status == "waiting" || status == "success" || status == "error" {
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
             AND ($6::text IS NULL OR run_status = $6)
             AND ($7::uuid IS NULL OR run_id = $7)
             AND ($8::uuid IS NULL OR dispatch_generation = $8)
           RETURNING task_id, run_status, tool_calls, log_tail, finished_at, updated_at"#,
    )
    .bind(task_id)
    .bind(&status)
    .bind(snap.tool_calls)
    .bind(&snap.log_tail)
    .bind(finished_at)
    .bind(body.expected_run_status.as_deref())
    .bind(body.expected_run_id)
    .bind(body.expected_dispatch_generation)
    .fetch_optional(pool)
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
            "log_tail": updated.log_tail,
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

pub fn router() -> Router<ConsoleState> {
    Router::new()
        .route(
            company_os_api::http::EXECUTE_WORKER_PATH,
            post(post_execute_task_worker),
        )
        .route(
            company_os_api::http::RUN_TELEMETRY_PATH,
            post(post_task_run_telemetry),
        )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::personal::{
        gateway::{Message, Platform},
        EnhancedPersonalAgent,
    };
    use crate::tools::{Tool, ToolCall, ToolOutput};
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::Arc;

    struct RecoveredJournalTool {
        executions: Arc<AtomicUsize>,
    }

    #[async_trait::async_trait]
    impl Tool for RecoveredJournalTool {
        fn name(&self) -> &str {
            "recovered_journal_tool"
        }

        fn description(&self) -> &str {
            "test tool that must not execute after private result replay"
        }

        fn parameters_schema(&self) -> Value {
            json!({"type":"object","additionalProperties":false})
        }

        fn annotations(&self) -> crate::tools::ToolAnnotations {
            crate::tools::ToolAnnotations {
                safety: Some("safe".to_string()),
                effect: Some("read_only".to_string()),
                permissions: vec!["filesystem:read".to_string()],
                approval: Some("none".to_string()),
            }
        }

        async fn execute(&self, _params: Value) -> ToolOutput {
            self.executions.fetch_add(1, Ordering::SeqCst);
            ToolOutput::success("unexpected execution")
        }
    }

    async fn seed_native_receipt_task(pool: &PgPool, slug: &str) -> (Uuid, Uuid) {
        let company_id: Uuid = sqlx::query_scalar(
            "INSERT INTO companies(slug,display_name) VALUES($1,$1) RETURNING id",
        )
        .bind(slug)
        .fetch_one(pool)
        .await
        .expect("seed native receipt company");
        let task_id: Uuid = sqlx::query_scalar(
            "INSERT INTO tasks(company_id,title,display_number) VALUES($1,'Receipt task',1) RETURNING id",
        )
        .bind(company_id)
        .fetch_one(pool)
        .await
        .expect("seed native receipt task");
        (company_id, task_id)
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn channel_principal_comes_from_active_canonical_assignment(pool: PgPool) {
        let (company_id, task_id) =
            seed_native_receipt_task(&pool, "channel-principal-canonical-assignment").await;
        sqlx::query(
            r#"INSERT INTO company_agents(company_id,name,role,status)
               VALUES ($1,'canonical-worker','worker','active'),
                      ($1,'request-actor','worker','active')"#,
        )
        .bind(company_id)
        .execute(&pool)
        .await
        .expect("seed active agents");
        sqlx::query(
            "UPDATE tasks SET state='in_progress', checked_out_by='canonical-worker', owner_persona='request-actor' WHERE id=$1",
        )
        .bind(task_id)
        .execute(&pool)
        .await
        .expect("assign task");

        let resolved = resolve_admitted_channel_principal(&pool, company_id, task_id)
            .await
            .expect("resolve assignment");
        assert_eq!(
            resolved.as_ref().map(|principal| principal.as_str()),
            Some("canonical-worker")
        );

        sqlx::query("UPDATE company_agents SET status='inactive' WHERE company_id=$1")
            .bind(company_id)
            .execute(&pool)
            .await
            .expect("deactivate roster");
        let inactive = resolve_admitted_channel_principal(&pool, company_id, task_id)
            .await
            .expect("resolve inactive assignment");
        assert!(
            inactive.is_none(),
            "inactive assignments cannot mint channel identity"
        );
    }

    #[test]
    fn llm_unavailable_reply_is_terminal_error_signal() {
        assert!(worker_reply_is_llm_unavailable(
            "LLM unavailable for agentic execution after 1 attempt(s) on turn 0"
        ));
        assert!(worker_reply_is_llm_unavailable(
            "Ollama returned status 404 while loading model"
        ));
        assert!(!worker_reply_is_llm_unavailable(
            "Worker completed with PASS and cited bash evidence"
        ));
    }

    #[test]
    fn native_worker_required_receipt_start_sql_has_exact_task_and_generation_guard() {
        assert!(NATIVE_WORKER_TASK_START_SQL.contains("id=$1"));
        assert!(NATIVE_WORKER_TASK_START_SQL.contains("company_id=$2"));
        assert!(NATIVE_WORKER_TASK_START_SQL.contains("state IN ('open','in_progress')"));
        assert!(NATIVE_WORKER_TASK_START_SQL.contains("RETURNING id"));
        assert!(NATIVE_WORKER_START_INSERT_SQL.contains("WHERE id=$2 AND company_id=$3"));
        assert!(NATIVE_WORKER_START_INSERT_SQL.contains("dispatch_generation"));
        assert!(NATIVE_WORKER_TERMINAL_UPDATE_SQL.contains("id=$1"));
        assert!(NATIVE_WORKER_TERMINAL_UPDATE_SQL.contains("task_id=$2"));
        assert!(NATIVE_WORKER_TERMINAL_UPDATE_SQL.contains("company_id=$3"));
        assert!(NATIVE_WORKER_TERMINAL_UPDATE_SQL.contains("status='running'"));
        assert!(NATIVE_WORKER_TERMINAL_UPDATE_SQL.contains("dispatch_generation"));
        assert!(execution_log::REQUIRED_DISPATCH_RECEIPT_RUN_GUARD_SQL.contains("id=$1"));
        assert!(execution_log::REQUIRED_DISPATCH_RECEIPT_RUN_GUARD_SQL.contains("task_id=$2"));
        assert!(execution_log::REQUIRED_DISPATCH_RECEIPT_RUN_GUARD_SQL.contains("company_id=$3"));
        assert!(execution_log::REQUIRED_DISPATCH_RECEIPT_RUN_GUARD_SQL.contains("status='running'"));
        assert!(
            execution_log::REQUIRED_DISPATCH_RECEIPT_RUN_GUARD_SQL.contains("dispatch_generation")
        );
        assert!(execution_log::REQUIRED_DISPATCH_RECEIPT_RUN_GUARD_SQL.contains("FOR UPDATE"));
    }

    #[tokio::test]
    async fn native_worker_required_receipt_monitor_returns_first_persistence_failure() {
        use std::sync::atomic::{AtomicUsize, Ordering};
        use std::sync::Arc;

        let (events_tx, events_rx) = tokio::sync::broadcast::channel(4);
        let (_stop_tx, stop_rx) = tokio::sync::oneshot::channel();
        let attempts = Arc::new(AtomicUsize::new(0));
        let attempts_for_writer = Arc::clone(&attempts);
        let handle = spawn_native_receipt_monitor_with(
            events_rx,
            stop_rx,
            "receipt-test".to_string(),
            move |_event| {
                attempts_for_writer.fetch_add(1, Ordering::SeqCst);
                async { Err::<(), _>("forced live receipt failure".to_string()) }
            },
        );

        events_tx
            .send({
                let mut event = crate::runtime_control::CompletionEvent::tool_start(
                    "bash",
                    "receipt-failure",
                    "starting".to_string(),
                );
                event.task_key = Some("receipt-test".to_string());
                event
            })
            .expect("monitor must be subscribed");

        let err = handle
            .await
            .expect("owned monitor must not panic")
            .expect_err("required persistence failure must reach the owner");
        assert!(err.contains("forced live receipt failure"));
        assert_eq!(attempts.load(Ordering::SeqCst), 1);
    }

    #[tokio::test]
    async fn native_receipt_monitor_persists_tool_complete_before_owner_stops() {
        let (events_tx, events_rx) = tokio::sync::broadcast::channel(4);
        let (stop_tx, stop_rx) = tokio::sync::oneshot::channel();
        let observed = std::sync::Arc::new(tokio::sync::Mutex::new(Vec::new()));
        let observed_for_writer = observed.clone();
        let handle = spawn_native_receipt_monitor_with(
            events_rx,
            stop_rx,
            "receipt-complete".to_string(),
            move |event| {
                let observed = observed_for_writer.clone();
                async move {
                    observed.lock().await.push(event.event_type);
                    Ok::<(), String>(())
                }
            },
        );

        let mut event = crate::runtime_control::CompletionEvent::tool_completion(
            "bash",
            "complete-call",
            true,
            "completed".to_string(),
        );
        event.task_key = Some("receipt-complete".to_string());
        events_tx.send(event).expect("monitor must be subscribed");

        let persisted = stop_native_receipt_monitor_with_timeout(
            stop_tx,
            handle,
            std::time::Duration::from_millis(200),
        )
        .await
        .expect("owner synchronization must persist tool completion");
        assert_eq!(persisted, 1);
        assert_eq!(observed.lock().await.as_slice(), ["tool_complete"]);
    }

    #[tokio::test]
    async fn native_receipt_monitor_propagates_tool_error_persistence_failure_to_owner() {
        use std::sync::atomic::{AtomicUsize, Ordering};
        use std::sync::Arc;

        let (events_tx, events_rx) = tokio::sync::broadcast::channel(4);
        let (_stop_tx, stop_rx) = tokio::sync::oneshot::channel();
        let attempts = Arc::new(AtomicUsize::new(0));
        let attempts_for_writer = Arc::clone(&attempts);
        let handle = spawn_native_receipt_monitor_with(
            events_rx,
            stop_rx,
            "receipt-error".to_string(),
            move |_event| {
                attempts_for_writer.fetch_add(1, Ordering::SeqCst);
                async { Err::<(), _>("forced tool error receipt failure".to_string()) }
            },
        );

        let mut event = crate::runtime_control::CompletionEvent::tool_error(
            "bash",
            "error-call",
            "failed".to_string(),
        );
        event.task_key = Some("receipt-error".to_string());
        events_tx.send(event).expect("monitor must be subscribed");

        let err = tokio::time::timeout(std::time::Duration::from_millis(200), handle)
            .await
            .expect("live monitor must process tool error")
            .expect("owned monitor must not panic")
            .expect_err("tool error persistence failure must reach the owner");
        assert!(err.contains("forced tool error receipt failure"));
        assert_eq!(attempts.load(Ordering::SeqCst), 1);
    }

    #[test]
    fn native_receipt_tool_call_counter_excludes_tool_outcomes() {
        assert!(native_receipt_counts_as_tool_call("tool_start"));
        assert!(native_receipt_counts_as_tool_call("tool_start_delta"));
        assert!(!native_receipt_counts_as_tool_call("tool_complete"));
        assert!(!native_receipt_counts_as_tool_call("tool_error"));
    }

    #[tokio::test]
    async fn native_receipt_monitor_accepts_only_exact_dispatch_correlation() {
        let (events_tx, events_rx) = tokio::sync::broadcast::channel(16);
        let (stop_tx, stop_rx) = tokio::sync::oneshot::channel();
        let observed = std::sync::Arc::new(tokio::sync::Mutex::new(Vec::new()));
        let observed_for_writer = observed.clone();
        let handle = spawn_native_receipt_monitor_with(
            events_rx,
            stop_rx,
            "run-a:generation-a".to_string(),
            move |event| {
                let observed = observed_for_writer.clone();
                async move {
                    observed
                        .lock()
                        .await
                        .push(event.call_id.unwrap_or_default());
                    Ok::<(), String>(())
                }
            },
        );

        for (key, call_id) in [
            (Some("run-a:generation-a"), "owned"),
            (Some("run-b:generation-b"), "other"),
            (None, "unscoped"),
        ] {
            let mut event = crate::runtime_control::CompletionEvent::tool_start(
                "bash",
                call_id,
                "starting".to_string(),
            );
            event.task_key = key.map(ToOwned::to_owned);
            events_tx.send(event).expect("monitor is subscribed");
        }

        let persisted = stop_native_receipt_monitor_with_timeout(
            stop_tx,
            handle,
            std::time::Duration::from_millis(200),
        )
        .await
        .expect("exact monitor drain must finish");
        assert_eq!(persisted, 1);
        assert_eq!(observed.lock().await.as_slice(), ["owned"]);
    }

    #[tokio::test]
    async fn native_receipt_monitor_stop_is_bounded_under_continuous_unrelated_traffic() {
        let (events_tx, events_rx) = tokio::sync::broadcast::channel(4096);
        let (stop_tx, stop_rx) = tokio::sync::oneshot::channel();
        let handle = spawn_native_receipt_monitor_with(
            events_rx,
            stop_rx,
            "owned-run:generation".to_string(),
            |_event| async { Ok::<(), String>(()) },
        );
        let traffic = tokio::spawn(async move {
            loop {
                let mut event = crate::runtime_control::CompletionEvent::tool_start(
                    "bash",
                    "other",
                    "starting".to_string(),
                );
                event.task_key = Some("other-run:generation".to_string());
                if events_tx.send(event).is_err() {
                    break;
                }
                tokio::task::yield_now().await;
            }
        });
        tokio::task::yield_now().await;

        let persisted = tokio::time::timeout(
            std::time::Duration::from_millis(250),
            stop_native_receipt_monitor_with_timeout(
                stop_tx,
                handle,
                std::time::Duration::from_millis(100),
            ),
        )
        .await
        .expect("owner stop must have a hard deadline")
        .expect("unrelated traffic is not an owner failure");
        traffic.abort();
        assert_eq!(persisted, 0);
    }

    #[test]
    fn native_dispatch_admission_sql_locks_task_before_active_run_lookup() {
        assert!(NATIVE_WORKER_TASK_LOCK_SQL.contains("id=$1"));
        assert!(NATIVE_WORKER_TASK_LOCK_SQL.contains("company_id=$2"));
        assert!(NATIVE_WORKER_TASK_LOCK_SQL.contains("FOR UPDATE"));
        assert!(NATIVE_WORKER_ACTIVE_RUN_SQL.contains("task_id=$1"));
        assert!(NATIVE_WORKER_ACTIVE_RUN_SQL.contains("company_id=$2"));
        assert!(NATIVE_WORKER_ACTIVE_RUN_SQL.contains("external_system='hsm'"));
        assert!(NATIVE_WORKER_ACTIVE_RUN_SQL.contains("status='running'"));
        assert!(NATIVE_WORKER_ACTIVE_RUN_SQL.contains("dispatch_generation"));
        assert!(NATIVE_WORKER_ACTIVE_RUN_SQL.contains("native_session_id"));
        assert!(NATIVE_WORKER_ACTIVE_RUN_SQL.contains("worker_lease_generation"));
        assert!(NATIVE_WORKER_ACTIVE_RUN_SQL.contains("worker_lease_expires_at"));
        assert!(NATIVE_WORKER_ACTIVE_RUN_SQL.contains("ORDER BY started_at DESC, id DESC"));
        assert!(NATIVE_WORKER_RECLAIM_SQL.contains("worker_lease_expires_at <= NOW()"));
        assert!(NATIVE_WORKER_RECLAIM_SQL.contains("worker_lease_generation=$5"));
    }

    #[test]
    fn native_success_task_mutation_requires_current_in_progress_state() {
        assert!(NATIVE_WORKER_SUCCESS_TASK_SQL.contains("state='in_progress'"));
        assert!(!NATIVE_WORKER_SUCCESS_TASK_SQL.contains("state IN ('in_progress','done')"));
    }

    #[test]
    fn native_terminal_task_mutation_atomically_releases_only_its_actor_checkout() {
        for sql in [NATIVE_WORKER_SUCCESS_TASK_SQL, NATIVE_WORKER_ERROR_TASK_SQL] {
            assert!(sql.contains("checked_out_by=CASE"));
            assert!(sql.contains("COALESCE(checked_out_by=$"));
            assert!(sql.contains(", FALSE) AS release_checkout"));
            assert!(sql.contains("checked_out_until=CASE"));
        }
    }

    #[test]
    fn native_worker_has_no_post_settlement_checkout_release() {
        let source = include_str!("http_worker.rs");
        let production = source
            .split("#[cfg(test)]\nmod tests")
            .next()
            .expect("worker production source");
        assert!(!production.contains("release_task_for_dispatch("));
        assert!(!production.contains("http_tasks::release_task("));
    }

    #[test]
    fn native_terminal_settlement_locks_run_before_task_receipt() {
        assert!(NATIVE_WORKER_TERMINAL_RUN_LOCK_SQL.contains("FOR UPDATE"));
        assert!(NATIVE_WORKER_TERMINAL_RUN_LOCK_SQL.contains("id=$1"));
        assert!(NATIVE_WORKER_TERMINAL_RUN_LOCK_SQL.contains("task_id=$2"));
        assert!(NATIVE_WORKER_TERMINAL_RUN_LOCK_SQL.contains("company_id=$3"));
        assert!(NATIVE_WORKER_TERMINAL_RUN_LOCK_SQL.contains("dispatch_generation"));
        assert!(NATIVE_WORKER_TERMINAL_RUN_LOCK_SQL.contains("worker_lease_generation=$4::uuid"));
        assert!(NATIVE_WORKER_TERMINAL_RUN_LOCK_SQL.contains("status <> 'running'"));
        assert!(NATIVE_WORKER_TERMINAL_RUN_LOCK_SQL.contains("worker_lease_expires_at > NOW()"));
        assert!(!NATIVE_WORKER_TERMINAL_RUN_LOCK_SQL.contains("status='running'"));

        let source = include_str!("http_worker.rs");
        let settlement = source
            .split("async fn settle_native_worker_run")
            .nth(1)
            .and_then(|tail| tail.split("fn spawn_native_receipt_monitor_with").next())
            .expect("native settlement source");
        let run_lock = settlement
            .find("NATIVE_WORKER_TERMINAL_RUN_LOCK_SQL")
            .expect("run lock call");
        let receipt = settlement
            .find("execution_log::append_tx")
            .expect("receipt append call");
        assert!(
            run_lock < receipt,
            "run lock must precede task receipt lock"
        );
    }

    #[test]
    fn native_terminal_fingerprint_covers_every_terminal_mutation_field() {
        let baseline = NativeWorkerTerminal::success(
            "native_hermes",
            Some("summary"),
            Some("completion note"),
            true,
        );
        let baseline_fingerprint = native_terminal_fingerprint(&baseline);
        let variants = [
            NativeWorkerTerminal::success(
                "different_backend",
                Some("summary"),
                Some("completion note"),
                true,
            ),
            NativeWorkerTerminal::success(
                "native_hermes",
                Some("different summary"),
                Some("completion note"),
                true,
            ),
            NativeWorkerTerminal::success("native_hermes", Some("summary"), None, true),
            NativeWorkerTerminal::success(
                "native_hermes",
                Some("summary"),
                Some("completion note"),
                false,
            ),
            NativeWorkerTerminal::error("native_hermes", Some("summary")),
        ];

        assert!(variants
            .iter()
            .all(|variant| native_terminal_fingerprint(variant) != baseline_fingerprint));
    }

    #[test]
    fn task_run_snapshot_waiting_status_is_canonical() {
        assert_eq!(normalize_task_run_status("waiting"), Ok("waiting"));
    }

    #[test]
    fn task_run_telemetry_patch_supports_compare_and_set_status_updates() {
        let source = include_str!("http_worker.rs");
        let start = source
            .find("pub(crate) async fn post_task_run_telemetry")
            .expect("telemetry handler");
        let end = source
            .rfind("#[cfg(test)]\nmod tests")
            .expect("test module");
        let production = &source[start..end];
        assert!(production.contains("AND ($6::text IS NULL OR run_status = $6)"));
        assert!(production.contains("AND ($7::uuid IS NULL OR run_id = $7)"));
        assert!(production.contains("AND ($8::uuid IS NULL OR dispatch_generation = $8)"));
        assert!(production.contains("task run status changed"));
    }

    #[test]
    fn native_admission_binds_snapshot_to_run_and_dispatch_generation() {
        assert!(NATIVE_WORKER_SNAPSHOT_START_SQL.contains("run_id"));
        assert!(NATIVE_WORKER_SNAPSHOT_START_SQL.contains("dispatch_generation"));
        assert!(NATIVE_WORKER_SNAPSHOT_START_SQL.contains("run_id=EXCLUDED.run_id"));
        assert!(NATIVE_WORKER_SNAPSHOT_START_SQL
            .contains("dispatch_generation=EXCLUDED.dispatch_generation"));
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn native_worker_required_receipt_start_failure_rolls_back_run(pool: PgPool) {
        let (company_id, task_id) =
            seed_native_receipt_task(&pool, "native-receipt-start-rollback").await;
        sqlx::raw_sql(
            r#"CREATE FUNCTION reject_native_execution_start() RETURNS trigger AS $$
               BEGIN
                   IF NEW.event_type = 'execution_start' THEN
                       RAISE EXCEPTION 'forced execution_start receipt failure';
                   END IF;
                   RETURN NEW;
               END;
               $$ LANGUAGE plpgsql;
               CREATE TRIGGER reject_native_execution_start_trg
               BEFORE INSERT ON task_events
               FOR EACH ROW EXECUTE FUNCTION reject_native_execution_start()"#,
        )
        .execute(&pool)
        .await
        .expect("install failing start receipt trigger");
        let identity = NativeWorkerDispatchIdentity::new();

        let result = begin_native_worker_dispatch(
            &pool,
            task_id,
            company_id,
            identity,
            "worker-test",
            "native_hermes",
            super::super::worker_lane::WorkerLane::Full,
        )
        .await;

        assert!(result.is_err(), "start receipt failure must propagate");
        let run_count: i64 = sqlx::query_scalar("SELECT count(*) FROM agent_runs WHERE id=$1")
            .bind(identity.run_id)
            .fetch_one(&pool)
            .await
            .expect("count rolled back run");
        assert_eq!(
            run_count, 0,
            "run insert must roll back with its start receipt"
        );
        let task_state: String = sqlx::query_scalar("SELECT state FROM tasks WHERE id=$1")
            .bind(task_id)
            .fetch_one(&pool)
            .await
            .expect("load rolled back task state");
        assert_eq!(
            task_state, "open",
            "task claim must roll back with its receipt"
        );
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn native_worker_fresh_start_refuses_human_or_dependency_blocked_work(pool: PgPool) {
        let (company_id, human_task) =
            seed_native_receipt_task(&pool, "native-admission-human").await;
        sqlx::query("UPDATE tasks SET requires_human=true WHERE id=$1")
            .bind(human_task)
            .execute(&pool)
            .await
            .unwrap();
        let human_identity = NativeWorkerDispatchIdentity::new();
        let human = begin_native_worker_dispatch(
            &pool,
            human_task,
            company_id,
            human_identity,
            "worker-test",
            "native_hermes",
            super::super::worker_lane::WorkerLane::Full,
        )
        .await;
        assert!(human.is_err());

        let (dependency_company, blocked_task) =
            seed_native_receipt_task(&pool, "native-admission-dependency").await;
        let predecessor: Uuid = sqlx::query_scalar(
            "INSERT INTO tasks(company_id,title,state,display_number) VALUES($1,'unfinished','open',2) RETURNING id",
        )
        .bind(dependency_company)
        .fetch_one(&pool)
        .await
        .unwrap();
        sqlx::query(
            "INSERT INTO task_dependencies(company_id,task_id,depends_on_task_id,created_by) VALUES($1,$2,$3,'test')",
        )
        .bind(dependency_company)
        .bind(blocked_task)
        .bind(predecessor)
        .execute(&pool)
        .await
        .unwrap();
        let blocked_identity = NativeWorkerDispatchIdentity::new();
        let blocked = begin_native_worker_dispatch(
            &pool,
            blocked_task,
            dependency_company,
            blocked_identity,
            "worker-test",
            "native_hermes",
            super::super::worker_lane::WorkerLane::Full,
        )
        .await;
        assert!(blocked.is_err());

        for (task_id, run_id) in [
            (human_task, human_identity.run_id),
            (blocked_task, blocked_identity.run_id),
        ] {
            let state: String = sqlx::query_scalar("SELECT state FROM tasks WHERE id=$1")
                .bind(task_id)
                .fetch_one(&pool)
                .await
                .unwrap();
            let runs: i64 = sqlx::query_scalar("SELECT count(*) FROM agent_runs WHERE id=$1")
                .bind(run_id)
                .fetch_one(&pool)
                .await
                .unwrap();
            assert_eq!(state, "open");
            assert_eq!(runs, 0);
        }
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn native_dispatch_supersedes_auto_dispatch_under_the_task_fence(pool: PgPool) {
        let (company_id, task_id) =
            seed_native_receipt_task(&pool, "native-supersedes-auto-dispatch").await;
        let auto_run_id: Uuid = sqlx::query_scalar(
            r#"INSERT INTO agent_runs(company_id,task_id,external_system,status)
               VALUES($1,$2,'hsm_auto','running') RETURNING id"#,
        )
        .bind(company_id)
        .bind(task_id)
        .fetch_one(&pool)
        .await
        .expect("seed in-flight auto-dispatch run");
        sqlx::query("UPDATE tasks SET state='in_progress' WHERE id=$1")
            .bind(task_id)
            .execute(&pool)
            .await
            .expect("make auto-dispatch task active");

        let identity = NativeWorkerDispatchIdentity::new();
        begin_native_worker_dispatch(
            &pool,
            task_id,
            company_id,
            identity,
            "worker-test",
            "native_hermes",
            super::super::worker_lane::WorkerLane::Full,
        )
        .await
        .expect("direct worker must take authority from auto-dispatch");

        let (auto_status, auto_meta): (String, SqlxJson<Value>) =
            sqlx::query_as("SELECT status,meta FROM agent_runs WHERE id=$1")
                .bind(auto_run_id)
                .fetch_one(&pool)
                .await
                .expect("load superseded auto-dispatch");
        assert_eq!(auto_status, "cancelled");
        assert_eq!(
            auto_meta.0["superseded_by_native_worker"]["run_id"],
            json!(identity.run_id.to_string())
        );
        let receipt: SqlxJson<Value> = sqlx::query_scalar(
            r#"SELECT payload FROM task_events
               WHERE task_id=$1 AND event_type='execution_start'
               ORDER BY seq DESC LIMIT 1"#,
        )
        .bind(task_id)
        .fetch_one(&pool)
        .await
        .expect("load native start receipt");
        assert_eq!(
            receipt.0["superseded_auto_dispatch_runs"],
            json!([auto_run_id])
        );
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn native_worker_required_receipt_wrong_company_propagates(pool: PgPool) {
        let (company_id, task_id) =
            seed_native_receipt_task(&pool, "native-receipt-company-owner").await;
        let wrong_company_id: Uuid = sqlx::query_scalar(
            "INSERT INTO companies(slug,display_name) VALUES('native-receipt-company-other','Other') RETURNING id",
        )
        .fetch_one(&pool)
        .await
        .expect("seed wrong company");
        let event = crate::runtime_control::CompletionEvent::tool_start(
            "bash",
            "wrong-company",
            "starting".to_string(),
        );

        let result =
            persist_native_live_receipt(&pool, task_id, wrong_company_id, "worker-test", event)
                .await;

        assert!(result.is_err(), "wrong-company receipt must not disappear");
        let event_count: i64 =
            sqlx::query_scalar("SELECT count(*) FROM task_events WHERE task_id=$1")
                .bind(task_id)
                .fetch_one(&pool)
                .await
                .expect("count task events");
        assert_eq!(event_count, 0);
        let owner_count: i64 = sqlx::query_scalar("SELECT count(*) FROM companies WHERE id=$1")
            .bind(company_id)
            .fetch_one(&pool)
            .await
            .expect("owner company remains");
        assert_eq!(owner_count, 1);
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn native_worker_required_receipt_terminal_failure_rolls_back_success(pool: PgPool) {
        let (company_id, task_id) =
            seed_native_receipt_task(&pool, "native-receipt-terminal-rollback").await;
        let identity = NativeWorkerDispatchIdentity::new();
        begin_native_worker_dispatch(
            &pool,
            task_id,
            company_id,
            identity,
            "worker-test",
            "native_hermes",
            super::super::worker_lane::WorkerLane::Full,
        )
        .await
        .expect("begin native dispatch");
        sqlx::raw_sql(
            r#"CREATE FUNCTION reject_native_execution_complete() RETURNS trigger AS $$
               BEGIN
                   IF NEW.event_type = 'execution_complete' THEN
                       RAISE EXCEPTION 'forced execution_complete receipt failure';
                   END IF;
                   RETURN NEW;
               END;
               $$ LANGUAGE plpgsql;
               CREATE TRIGGER reject_native_execution_complete_trg
               BEFORE INSERT ON task_events
               FOR EACH ROW EXECUTE FUNCTION reject_native_execution_complete()"#,
        )
        .execute(&pool)
        .await
        .expect("install failing terminal receipt trigger");

        let result = settle_native_worker_run(
            &pool,
            task_id,
            company_id,
            identity,
            "worker-test",
            NativeWorkerTerminal::success(
                "native_hermes",
                Some("complete summary"),
                Some("completion note"),
                true,
            ),
        )
        .await;

        assert!(result.is_err(), "terminal receipt failure must propagate");
        let run_status: String = sqlx::query_scalar("SELECT status FROM agent_runs WHERE id=$1")
            .bind(identity.run_id)
            .fetch_one(&pool)
            .await
            .expect("load run status");
        let task_state: String = sqlx::query_scalar("SELECT state FROM tasks WHERE id=$1")
            .bind(task_id)
            .fetch_one(&pool)
            .await
            .expect("load task state");
        assert_eq!(run_status, "running");
        assert_eq!(
            task_state, "in_progress",
            "failed terminal transaction must preserve its pre-settlement task state"
        );
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn native_terminal_settlement_releases_matching_checkout_with_audit(pool: PgPool) {
        let (company_id, task_id) =
            seed_native_receipt_task(&pool, "native-terminal-checkout-release").await;
        sqlx::query(
            "UPDATE tasks SET checked_out_by='worker-test', checked_out_until=now()+interval '1 hour' WHERE id=$1",
        )
        .bind(task_id)
        .execute(&pool)
        .await
        .expect("seed owned checkout");
        let identity = NativeWorkerDispatchIdentity::new();
        begin_native_worker_dispatch(
            &pool,
            task_id,
            company_id,
            identity,
            "worker-test",
            "native_hermes",
            super::super::worker_lane::WorkerLane::Full,
        )
        .await
        .expect("begin native dispatch");

        settle_native_worker_run(
            &pool,
            task_id,
            company_id,
            identity,
            "worker-test",
            NativeWorkerTerminal::error("native_hermes", Some("expected failure")),
        )
        .await
        .expect("settle and release checkout");

        let checkout: Option<String> =
            sqlx::query_scalar("SELECT checked_out_by FROM tasks WHERE id=$1")
                .bind(task_id)
                .fetch_one(&pool)
                .await
                .expect("load checkout");
        let receipts: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM governance_events WHERE company_id=$1 AND subject_id=$2 AND action='release_checkout' AND payload->>'via'='native_terminal_settlement'",
        )
        .bind(company_id)
        .bind(task_id.to_string())
        .fetch_one(&pool)
        .await
        .expect("count checkout release receipts");
        assert_eq!(checkout, None);
        assert_eq!(receipts, 1);
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn native_terminal_settlement_preserves_reassigned_checkout(pool: PgPool) {
        let (company_id, task_id) =
            seed_native_receipt_task(&pool, "native-terminal-checkout-reassigned").await;
        let identity = NativeWorkerDispatchIdentity::new();
        begin_native_worker_dispatch(
            &pool,
            task_id,
            company_id,
            identity,
            "worker-test",
            "native_hermes",
            super::super::worker_lane::WorkerLane::Full,
        )
        .await
        .expect("begin native dispatch");
        sqlx::query(
            "UPDATE tasks SET checked_out_by='successor', checked_out_until=now()+interval '1 hour' WHERE id=$1",
        )
        .bind(task_id)
        .execute(&pool)
        .await
        .expect("reassign checkout");

        settle_native_worker_run(
            &pool,
            task_id,
            company_id,
            identity,
            "worker-test",
            NativeWorkerTerminal::error("native_hermes", Some("expected failure")),
        )
        .await
        .expect("settle without clearing successor");

        let checkout: Option<String> =
            sqlx::query_scalar("SELECT checked_out_by FROM tasks WHERE id=$1")
                .bind(task_id)
                .fetch_one(&pool)
                .await
                .expect("load successor checkout");
        assert_eq!(checkout.as_deref(), Some("successor"));
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn native_checkout_release_audit_failure_rolls_back_terminal_settlement(pool: PgPool) {
        let (company_id, task_id) =
            seed_native_receipt_task(&pool, "native-terminal-checkout-audit-rollback").await;
        sqlx::query(
            "UPDATE tasks SET checked_out_by='worker-test', checked_out_until=now()+interval '1 hour' WHERE id=$1",
        )
        .bind(task_id)
        .execute(&pool)
        .await
        .expect("seed owned checkout");
        let identity = NativeWorkerDispatchIdentity::new();
        begin_native_worker_dispatch(
            &pool,
            task_id,
            company_id,
            identity,
            "worker-test",
            "native_hermes",
            super::super::worker_lane::WorkerLane::Full,
        )
        .await
        .expect("begin native dispatch");
        sqlx::raw_sql(
            r#"CREATE FUNCTION reject_dispatch_checkout_release() RETURNS trigger AS $$
               BEGIN
                   IF NEW.action = 'release_checkout' THEN
                       RAISE EXCEPTION 'forced checkout release audit failure';
                   END IF;
                   RETURN NEW;
               END;
               $$ LANGUAGE plpgsql;
               CREATE TRIGGER reject_dispatch_checkout_release_trg
               BEFORE INSERT ON governance_events
               FOR EACH ROW EXECUTE FUNCTION reject_dispatch_checkout_release()"#,
        )
        .execute(&pool)
        .await
        .expect("install failing checkout receipt trigger");

        let result = settle_native_worker_run(
            &pool,
            task_id,
            company_id,
            identity,
            "worker-test",
            NativeWorkerTerminal::error("native_hermes", Some("expected failure")),
        )
        .await;

        assert!(result.is_err());
        let run_status: String = sqlx::query_scalar("SELECT status FROM agent_runs WHERE id=$1")
            .bind(identity.run_id)
            .fetch_one(&pool)
            .await
            .expect("load rolled back run");
        let task: (String, Option<String>) =
            sqlx::query_as("SELECT state, checked_out_by FROM tasks WHERE id=$1")
                .bind(task_id)
                .fetch_one(&pool)
                .await
                .expect("load rolled back task");
        assert_eq!(run_status, "running");
        assert_eq!(task.0, "in_progress");
        assert_eq!(task.1.as_deref(), Some("worker-test"));
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn native_exact_terminal_retry_is_idempotent(pool: PgPool) {
        let (company_id, task_id) =
            seed_native_receipt_task(&pool, "native-terminal-idempotent-retry").await;
        let identity = NativeWorkerDispatchIdentity::new();
        begin_native_worker_dispatch(
            &pool,
            task_id,
            company_id,
            identity,
            "worker-test",
            "native_hermes",
            super::super::worker_lane::WorkerLane::Full,
        )
        .await
        .expect("begin native dispatch");

        for _ in 0..2 {
            settle_native_worker_run(
                &pool,
                task_id,
                company_id,
                identity,
                "worker-test",
                NativeWorkerTerminal::success(
                    "native_hermes",
                    Some("complete summary"),
                    Some("completion note"),
                    true,
                ),
            )
            .await
            .expect("exact terminal replay is successful");
        }

        let receipts: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM task_events WHERE task_id=$1 AND event_type='execution_complete' AND payload->>'run_id'=$2",
        )
        .bind(task_id)
        .bind(identity.run_id.to_string())
        .fetch_one(&pool)
        .await
        .expect("count native terminal receipts");
        let notes: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM tasks, jsonb_array_elements(context_notes) note WHERE tasks.id=$1 AND note->>'text'='completion note' AND note->>'actor'='worker-test'",
        )
        .bind(task_id)
        .fetch_one(&pool)
        .await
        .expect("count native completion notes");
        assert_eq!(receipts, 1);
        assert_eq!(notes, 1);
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn native_mismatched_terminal_retry_is_rejected(pool: PgPool) {
        let (company_id, task_id) =
            seed_native_receipt_task(&pool, "native-terminal-mismatch-retry").await;
        let identity = NativeWorkerDispatchIdentity::new();
        begin_native_worker_dispatch(
            &pool,
            task_id,
            company_id,
            identity,
            "worker-test",
            "native_hermes",
            super::super::worker_lane::WorkerLane::Full,
        )
        .await
        .expect("begin native dispatch");
        settle_native_worker_run(
            &pool,
            task_id,
            company_id,
            identity,
            "worker-test",
            NativeWorkerTerminal::error("native_hermes", Some("first error")),
        )
        .await
        .expect("settle first terminal");

        let replay = settle_native_worker_run(
            &pool,
            task_id,
            company_id,
            identity,
            "worker-test",
            NativeWorkerTerminal::error("native_hermes", Some("different error")),
        )
        .await;
        assert!(replay.is_err());
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn native_terminal_retry_cannot_omit_original_completion_note(pool: PgPool) {
        let (company_id, task_id) =
            seed_native_receipt_task(&pool, "native-terminal-note-omission-retry").await;
        let identity = NativeWorkerDispatchIdentity::new();
        begin_native_worker_dispatch(
            &pool,
            task_id,
            company_id,
            identity,
            "worker-test",
            "native_hermes",
            super::super::worker_lane::WorkerLane::Full,
        )
        .await
        .expect("begin native dispatch");
        settle_native_worker_run(
            &pool,
            task_id,
            company_id,
            identity,
            "worker-test",
            NativeWorkerTerminal::success(
                "native_hermes",
                Some("complete summary"),
                Some("completion note"),
                true,
            ),
        )
        .await
        .expect("settle first terminal");

        let replay = settle_native_worker_run(
            &pool,
            task_id,
            company_id,
            identity,
            "worker-test",
            NativeWorkerTerminal::success("native_hermes", Some("complete summary"), None, true),
        )
        .await;
        assert!(replay.is_err());
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn native_concurrent_dispatch_admission_starts_exactly_one_run(pool: PgPool) {
        let (company_id, task_id) =
            seed_native_receipt_task(&pool, "native-dispatch-concurrent-admission").await;
        let first_candidate = NativeWorkerDispatchIdentity::new();
        let second_candidate = NativeWorkerDispatchIdentity::new();
        let barrier = std::sync::Arc::new(tokio::sync::Barrier::new(3));
        let spawn_admission = |candidate, barrier: std::sync::Arc<tokio::sync::Barrier>| {
            let pool = pool.clone();
            tokio::spawn(async move {
                barrier.wait().await;
                begin_native_worker_dispatch(
                    &pool,
                    task_id,
                    company_id,
                    candidate,
                    "worker-test",
                    "native_hermes",
                    super::super::worker_lane::WorkerLane::Full,
                )
                .await
            })
        };
        let first = spawn_admission(first_candidate, barrier.clone());
        let second = spawn_admission(second_candidate, barrier.clone());
        barrier.wait().await;
        let first = first
            .await
            .expect("first admission joins")
            .expect("first admission");
        let second = second
            .await
            .expect("second admission joins")
            .expect("second admission");

        let identities = [first.identity(), second.identity()];
        assert_eq!(identities[0], identities[1]);
        assert_eq!(
            [first.started(), second.started()]
                .into_iter()
                .filter(|started| *started)
                .count(),
            1
        );
        let running: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM agent_runs WHERE task_id=$1 AND company_id=$2 AND external_system='hsm' AND status='running'",
        )
        .bind(task_id)
        .bind(company_id)
        .fetch_one(&pool)
        .await
        .expect("count running admissions");
        assert_eq!(running, 1);
        let starts: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM task_events WHERE task_id=$1 AND event_type='execution_start'",
        )
        .bind(task_id)
        .fetch_one(&pool)
        .await
        .expect("count start receipts");
        assert_eq!(starts, 1);
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn native_active_dispatch_is_reused_without_second_receipt(pool: PgPool) {
        let (company_id, task_id) =
            seed_native_receipt_task(&pool, "native-dispatch-active-reuse").await;
        let first = begin_native_worker_dispatch(
            &pool,
            task_id,
            company_id,
            NativeWorkerDispatchIdentity::new(),
            "worker-test",
            "native_hermes",
            super::super::worker_lane::WorkerLane::Full,
        )
        .await
        .expect("start first dispatch");
        let reused = begin_native_worker_dispatch(
            &pool,
            task_id,
            company_id,
            NativeWorkerDispatchIdentity::new(),
            "worker-test",
            "native_hermes",
            super::super::worker_lane::WorkerLane::Full,
        )
        .await
        .expect("reuse active dispatch");

        assert!(first.started());
        assert!(!reused.started());
        assert_eq!(first.identity(), reused.identity());
        let lease: (String, Uuid, Option<chrono::DateTime<Utc>>, Option<chrono::DateTime<Utc>>) =
            sqlx::query_as(
                "SELECT native_session_id,worker_lease_generation,worker_lease_expires_at,worker_lease_heartbeat_at FROM agent_runs WHERE id=$1",
            )
            .bind(first.identity().run_id)
            .fetch_one(&pool)
            .await
            .expect("read initialized lease identity");
        assert_eq!(
            lease.0,
            format!("native-worker:{}", first.identity().run_id)
        );
        assert_eq!(lease.1, first.identity().dispatch_generation);
        assert!(lease.2.is_some() && lease.3.is_some());
        let starts: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM task_events WHERE task_id=$1 AND event_type='execution_start'",
        )
        .bind(task_id)
        .fetch_one(&pool)
        .await
        .expect("count start receipts");
        assert_eq!(starts, 1);
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn native_expired_lease_reclaim_preserves_run_and_session_rotates_generation(
        pool: PgPool,
    ) {
        let (company_id, task_id) =
            seed_native_receipt_task(&pool, "native-dispatch-expired-reclaim").await;
        let first = begin_native_worker_dispatch(
            &pool,
            task_id,
            company_id,
            NativeWorkerDispatchIdentity::new(),
            "worker-test",
            "native_hermes",
            super::super::worker_lane::WorkerLane::Full,
        )
        .await
        .expect("start original dispatch");

        let fresh_retry = begin_native_worker_dispatch_with_resume(
            &pool,
            task_id,
            company_id,
            NativeWorkerDispatchIdentity::new(),
            "worker-test",
            "native_hermes",
            super::super::worker_lane::WorkerLane::Full,
            true,
        )
        .await
        .expect("fresh lease remains a duplicate");
        assert!(!fresh_retry.started());
        assert_eq!(fresh_retry.identity(), first.identity());

        sqlx::query(
            "UPDATE agent_runs SET worker_lease_expires_at=NOW()-interval '1 second' WHERE id=$1",
        )
        .bind(first.identity().run_id)
        .execute(&pool)
        .await
        .expect("expire first owner lease");

        let candidate = NativeWorkerDispatchIdentity::new();
        let reclaimed = begin_native_worker_dispatch_with_resume(
            &pool,
            task_id,
            company_id,
            candidate,
            "worker-test",
            "native_hermes",
            super::super::worker_lane::WorkerLane::Full,
            true,
        )
        .await
        .expect("reclaim expired lease");
        assert!(reclaimed.started());
        assert!(reclaimed.reclaimed());
        assert_eq!(reclaimed.identity().run_id, first.identity().run_id);
        assert_eq!(
            reclaimed.identity().dispatch_generation,
            candidate.dispatch_generation
        );
        assert_ne!(
            reclaimed.identity().dispatch_generation,
            first.identity().dispatch_generation
        );
        assert_eq!(reclaimed.native_session_id(), first.native_session_id());

        let (run_id, session, generation): (Uuid, String, Uuid) = sqlx::query_as(
            "SELECT id,native_session_id,worker_lease_generation FROM agent_runs WHERE id=$1",
        )
        .bind(first.identity().run_id)
        .fetch_one(&pool)
        .await
        .expect("read recovered authoritative identity");
        assert_eq!(run_id, first.identity().run_id);
        assert_eq!(session, first.native_session_id());
        assert_eq!(generation, reclaimed.identity().dispatch_generation);
        let (snapshot_run, snapshot_generation): (Uuid, Uuid) = sqlx::query_as(
            "SELECT run_id,dispatch_generation FROM task_run_snapshots WHERE task_id=$1",
        )
        .bind(task_id)
        .fetch_one(&pool)
        .await
        .expect("read recovered snapshot identity");
        assert_eq!(snapshot_run, first.identity().run_id);
        assert_eq!(
            snapshot_generation,
            reclaimed.identity().dispatch_generation
        );
        let events: Vec<String> =
            sqlx::query_scalar("SELECT event_type FROM task_events WHERE task_id=$1 ORDER BY seq")
                .bind(task_id)
                .fetch_all(&pool)
                .await
                .expect("read dispatch receipts");
        assert_eq!(
            events
                .iter()
                .filter(|event| event.as_str() == "execution_start")
                .count(),
            1
        );
        assert_eq!(
            events
                .iter()
                .filter(|event| event.as_str() == "execution_recovered")
                .count(),
            1
        );
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn native_reclaim_rejects_prior_generation_heartbeat_receipts_and_terminal(pool: PgPool) {
        let (company_id, task_id) =
            seed_native_receipt_task(&pool, "native-dispatch-zombie-fence").await;
        let first = begin_native_worker_dispatch(
            &pool,
            task_id,
            company_id,
            NativeWorkerDispatchIdentity::new(),
            "worker-test",
            "native_hermes",
            super::super::worker_lane::WorkerLane::Full,
        )
        .await
        .expect("start original dispatch");
        let old_identity = first.identity();
        sqlx::query(
            "UPDATE agent_runs SET worker_lease_expires_at=NOW()-interval '1 second' WHERE id=$1",
        )
        .bind(old_identity.run_id)
        .execute(&pool)
        .await
        .expect("expire first owner lease");
        let reclaimed = begin_native_worker_dispatch_with_resume(
            &pool,
            task_id,
            company_id,
            NativeWorkerDispatchIdentity::new(),
            "worker-test",
            "native_hermes",
            super::super::worker_lane::WorkerLane::Full,
            true,
        )
        .await
        .expect("reclaim expired owner");

        assert!(
            renew_native_worker_lease(&pool, task_id, company_id, old_identity)
                .await
                .is_err()
        );
        let mut event = crate::runtime_control::CompletionEvent::tool_start(
            "bash",
            "zombie-call",
            "starting".to_string(),
        );
        event.task_key = Some(old_identity.correlation_key());
        assert!(persist_native_live_receipt_for_run(
            &pool,
            task_id,
            company_id,
            old_identity,
            "worker-test",
            event,
        )
        .await
        .is_err());
        assert!(settle_native_worker_run(
            &pool,
            task_id,
            company_id,
            old_identity,
            "worker-test",
            NativeWorkerTerminal::success("native_hermes", Some("zombie"), None, false),
        )
        .await
        .is_err());

        renew_native_worker_lease(&pool, task_id, company_id, reclaimed.identity())
            .await
            .expect("current owner can heartbeat");
        settle_native_worker_run(
            &pool,
            task_id,
            company_id,
            reclaimed.identity(),
            "worker-test",
            NativeWorkerTerminal::error("native_hermes", Some("recovered error")),
        )
        .await
        .expect("current owner can settle");
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn native_reclaim_reopens_same_private_session_and_reuses_completed_tool_result(
        pool: PgPool,
    ) {
        let _env = crate::company_os::tool_cycle_journal::credential_env_lock_for_tests();
        std::env::set_var(
            "HSM_COMPANY_CREDENTIALS_KEY",
            "base64:AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA=",
        );
        std::env::set_var(
            "HSM_COMPANY_CREDENTIALS_KEY_ID",
            "native-reclaim-tool-cycle-test",
        );

        let (company_id, task_id) =
            seed_native_receipt_task(&pool, "native-reclaim-private-journal").await;
        let first = begin_native_worker_dispatch(
            &pool,
            task_id,
            company_id,
            NativeWorkerDispatchIdentity::new(),
            "worker-test",
            "native_hermes",
            super::super::worker_lane::WorkerLane::Full,
        )
        .await
        .expect("start original dispatch");
        sqlx::query(
            "UPDATE agent_runs SET worker_lease_expires_at=NOW()-interval '1 second' WHERE id=$1",
        )
        .bind(first.identity().run_id)
        .execute(&pool)
        .await
        .expect("expire original lease");
        let reclaimed = begin_native_worker_dispatch_with_resume(
            &pool,
            task_id,
            company_id,
            NativeWorkerDispatchIdentity::new(),
            "worker-test",
            "native_hermes",
            super::super::worker_lane::WorkerLane::Full,
            true,
        )
        .await
        .expect("reclaim exact run/session");

        let scope = native_worker_private_tool_cycle_scope(
            pool.clone(),
            company_id,
            task_id,
            reclaimed.identity(),
            reclaimed.native_session_id().to_string(),
        )
        .expect("reclaimed session scope is valid");
        let call_scope = scope.call(7);
        let call_id = "recovered-stable-call".to_string();
        let key = call_scope.key().clone();
        call_scope
            .append(
                &crate::company_os::tool_cycle_resume::CheckpointRecord::AssistantToolCall {
                    key: key.clone(),
                    call_id: call_id.clone(),
                    tool_name: "recovered_journal_tool".to_string(),
                    arguments: json!({}),
                },
            )
            .await
            .expect("persist completed replay call");
        call_scope
            .append(
                &crate::company_os::tool_cycle_resume::CheckpointRecord::ToolClaim {
                    key: key.clone(),
                    call_id: call_id.clone(),
                    destructive: true,
                },
            )
            .await
            .expect("persist completed replay claim");
        call_scope
            .append(
                &crate::company_os::tool_cycle_resume::CheckpointRecord::ToolResult {
                    key,
                    call_id: call_id.clone(),
                    tool_name: "recovered_journal_tool".to_string(),
                    status: "succeeded".to_string(),
                    duration_ms: 1,
                    output: serde_json::to_value(ToolOutput::success("recovered durable result"))
                        .expect("serialize durable output"),
                },
            )
            .await
            .expect("persist completed replay result");

        let executions = Arc::new(AtomicUsize::new(0));
        let mut registry = crate::tools::registry::ToolRegistry::new_with_permissions(
            crate::tools::tool_permissions::ToolPermissionContext::permissive(),
        );
        registry.register(Arc::new(RecoveredJournalTool {
            executions: executions.clone(),
        }));
        registry.set_private_tool_cycle_journal_scope(scope);
        registry
            .bind_private_tool_cycle_call(&call_id, 7)
            .expect("bind recovered private call");
        let replay = registry
            .execute(ToolCall {
                name: "recovered_journal_tool".to_string(),
                parameters: json!({}),
                call_id,
                harness_run: None,
                idempotency_key: Some("recovered-stable-call".to_string()),
            })
            .await;
        assert!(replay.output.success);
        assert_eq!(replay.output.result, "recovered durable result");
        assert_eq!(
            executions.load(Ordering::SeqCst),
            0,
            "same-session completed result must never execute after reclaim"
        );

        // Use the registry configured from the reclaimed admission, rather
        // than a newly minted run/session, to prove that provider recovery
        // uses the preserved native session identity as well. This route is
        // reconcile-only: the only permitted continuation is an encrypted
        // accepted response, never a retrieval/retry call.
        let provider_response = "reclaimed private provider response";
        assert!(registry
            .checkpoint_private_provider_dispatch_intent(8)
            .await
            .expect("persist reclaimed provider dispatch intent"));
        registry
            .checkpoint_private_provider_accepted_response(8, provider_response)
            .await
            .expect("persist reclaimed encrypted provider response");
        assert!(matches!(
            registry
                .recover_private_provider_turn(8)
                .await
                .expect("replay reclaimed encrypted provider response"),
            Some(
                crate::company_os::provider_recovery::RecoveredProviderTurn::ReplayAcceptedResponse { ref response }
            ) if response == provider_response
        ));
        let public_provider_records: serde_json::Value = sqlx::query_scalar(
            "SELECT jsonb_agg(public_metadata) FROM company_tool_cycle_checkpoints WHERE company_id=$1 AND run_id=$2 AND cycle_session_id=$3 AND cycle_turn=8",
        )
        .bind(company_id)
        .bind(reclaimed.identity().run_id)
        .bind(reclaimed.native_session_id())
        .fetch_one(&pool)
        .await
        .expect("load reclaimed provider public records");
        let public_provider_text = public_provider_records.to_string();
        assert!(public_provider_text.contains("provider_resume_receipt"));
        assert!(!public_provider_text.contains(provider_response));
        assert!(!public_provider_text.contains("native-provider-key"));

        std::env::remove_var("HSM_COMPANY_CREDENTIALS_KEY_ID");
        std::env::remove_var("HSM_COMPANY_CREDENTIALS_KEY");
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn native_reclaim_replays_private_provider_response_through_fresh_agent_loop(
        pool: PgPool,
    ) {
        let _env = crate::company_os::tool_cycle_journal::credential_env_lock_for_tests();
        std::env::set_var(
            "HSM_COMPANY_CREDENTIALS_KEY",
            "base64:AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA=",
        );
        std::env::set_var(
            "HSM_COMPANY_CREDENTIALS_KEY_ID",
            "native-reclaim-agent-loop-test",
        );

        let (company_id, task_id) =
            seed_native_receipt_task(&pool, "native-reclaim-agent-loop-response").await;
        let first = begin_native_worker_dispatch(
            &pool,
            task_id,
            company_id,
            NativeWorkerDispatchIdentity::new(),
            "worker-test",
            "native_hermes",
            super::super::worker_lane::WorkerLane::Full,
        )
        .await
        .expect("start original native worker");

        // This is the state that survived the first process after the
        // provider gave an explicit terminal response but before it could
        // settle the worker. It deliberately contains no provider capability
        // that could authorize a second network request.
        let first_scope = native_worker_private_tool_cycle_scope(
            pool.clone(),
            company_id,
            task_id,
            first.identity(),
            first.native_session_id().to_string(),
        )
        .expect("construct original private scope");
        let mut original_registry = crate::tools::registry::ToolRegistry::new_with_permissions(
            crate::tools::tool_permissions::ToolPermissionContext::permissive(),
        );
        original_registry.set_private_tool_cycle_journal_scope(first_scope);
        assert!(original_registry
            .checkpoint_private_provider_dispatch_intent(0)
            .await
            .expect("persist first-process provider intent"));
        let final_message = "Recovered final response without a second provider request.";
        original_registry
            .checkpoint_private_provider_accepted_response(
                0,
                &format!(
                    r#"{{"tool":"finalize_response","parameters":{{"message":"{final_message}"}}}}"#
                ),
            )
            .await
            .expect("persist first-process accepted provider response");
        drop(original_registry);

        sqlx::query(
            "UPDATE agent_runs SET worker_lease_expires_at=NOW()-interval '1 second' WHERE id=$1",
        )
        .bind(first.identity().run_id)
        .execute(&pool)
        .await
        .expect("expire crashed worker lease");
        let reclaimed = begin_native_worker_dispatch_with_resume(
            &pool,
            task_id,
            company_id,
            NativeWorkerDispatchIdentity::new(),
            "worker-test",
            "native_hermes",
            super::super::worker_lane::WorkerLane::Full,
            true,
        )
        .await
        .expect("reclaim exact native run");
        assert!(reclaimed.reclaimed());
        assert_eq!(reclaimed.identity().run_id, first.identity().run_id);
        assert_eq!(reclaimed.native_session_id(), first.native_session_id());

        // Fresh construction models the replacement worker process: it has no
        // in-memory conversation or provider state, only the authenticated
        // reclaimed run/session journal.
        let home = tempfile::tempdir().expect("fresh agent home");
        let mut recovered_agent = EnhancedPersonalAgent::initialize_fresh(home.path())
            .await
            .expect("construct replacement agent");
        recovered_agent
            .tool_registry
            .set_private_tool_cycle_journal_scope(
                native_worker_private_tool_cycle_scope(
                    pool.clone(),
                    company_id,
                    task_id,
                    reclaimed.identity(),
                    reclaimed.native_session_id().to_string(),
                )
                .expect("construct reclaimed private scope"),
            );
        let usage_before = recovered_agent.llm.usage_snapshot();
        let reply = tokio::time::timeout(
            std::time::Duration::from_secs(15),
            recovered_agent.handle_message(Message {
                id: format!("reclaimed-worker-{task_id}"),
                platform: Platform::Web,
                channel_id: "company-os".to_string(),
                channel_name: Some("company-os".to_string()),
                user_id: "worker-test".to_string(),
                user_name: "worker-test".to_string(),
                content: "/agent ## Your execution identity\ncontinue recovered task".to_string(),
                timestamp: Utc::now(),
                attachments: Vec::new(),
                reply_to: None,
                thread_workspace_root: None,
            }),
        )
        .await
        .expect("replayed provider response must not wait on a provider")
        .expect("fresh agent loop completes from private replay");
        assert!(reply.starts_with(final_message));
        assert_eq!(
            recovered_agent.llm.usage_snapshot(),
            usage_before,
            "the fresh process must consume the encrypted response without llm.chat"
        );

        let public_records: serde_json::Value = sqlx::query_scalar(
            "SELECT jsonb_agg(public_metadata) FROM company_tool_cycle_checkpoints WHERE company_id=$1 AND run_id=$2 AND cycle_session_id=$3",
        )
        .bind(company_id)
        .bind(reclaimed.identity().run_id)
        .bind(reclaimed.native_session_id())
        .fetch_one(&pool)
        .await
        .expect("load public replay records");
        let public_text = public_records.to_string();
        assert!(public_text.contains("provider_resume_receipt"));
        assert!(!public_text.contains(final_message));
        assert!(!public_text.contains("native-provider-key"));

        std::env::remove_var("HSM_COMPANY_CREDENTIALS_KEY_ID");
        std::env::remove_var("HSM_COMPANY_CREDENTIALS_KEY");
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn native_terminal_predecessor_allows_new_generation_when_task_is_open(pool: PgPool) {
        let (company_id, task_id) =
            seed_native_receipt_task(&pool, "native-dispatch-terminal-generation").await;
        let first = begin_native_worker_dispatch(
            &pool,
            task_id,
            company_id,
            NativeWorkerDispatchIdentity::new(),
            "worker-test",
            "native_hermes",
            super::super::worker_lane::WorkerLane::Full,
        )
        .await
        .expect("start predecessor");
        settle_native_worker_run(
            &pool,
            task_id,
            company_id,
            first.identity(),
            "worker-test",
            NativeWorkerTerminal::error("native_hermes", Some("expected test failure")),
        )
        .await
        .expect("terminalize predecessor and reopen task");
        let next = begin_native_worker_dispatch(
            &pool,
            task_id,
            company_id,
            NativeWorkerDispatchIdentity::new(),
            "worker-test",
            "native_hermes",
            super::super::worker_lane::WorkerLane::Full,
        )
        .await
        .expect("start successor");

        assert!(next.started());
        assert_ne!(first.identity(), next.identity());
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn native_error_settlement_atomically_restores_task_open(pool: PgPool) {
        let (company_id, task_id) =
            seed_native_receipt_task(&pool, "native-error-restores-open").await;
        let admission = begin_native_worker_dispatch(
            &pool,
            task_id,
            company_id,
            NativeWorkerDispatchIdentity::new(),
            "worker-test",
            "native_hermes",
            super::super::worker_lane::WorkerLane::Full,
        )
        .await
        .expect("start dispatch");

        settle_native_worker_run(
            &pool,
            task_id,
            company_id,
            admission.identity(),
            "worker-test",
            NativeWorkerTerminal::error("native_hermes", Some("stable_error")),
        )
        .await
        .expect("settle error");

        let state: String = sqlx::query_scalar("SELECT state FROM tasks WHERE id=$1")
            .bind(task_id)
            .fetch_one(&pool)
            .await
            .expect("load restored task");
        assert_eq!(state, "open");
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn native_success_rejects_task_already_marked_done(pool: PgPool) {
        let (company_id, task_id) =
            seed_native_receipt_task(&pool, "native-success-rejects-done").await;
        let admission = begin_native_worker_dispatch(
            &pool,
            task_id,
            company_id,
            NativeWorkerDispatchIdentity::new(),
            "worker-test",
            "native_hermes",
            super::super::worker_lane::WorkerLane::Full,
        )
        .await
        .expect("start dispatch");
        sqlx::query("UPDATE tasks SET state='done' WHERE id=$1")
            .bind(task_id)
            .execute(&pool)
            .await
            .expect("simulate competing completion");

        let result = settle_native_worker_run(
            &pool,
            task_id,
            company_id,
            admission.identity(),
            "worker-test",
            NativeWorkerTerminal::success("native_hermes", Some("done"), Some("done"), true),
        )
        .await;

        assert!(result.is_err());
        let run_status: String = sqlx::query_scalar("SELECT status FROM agent_runs WHERE id=$1")
            .bind(admission.identity().run_id)
            .fetch_one(&pool)
            .await
            .expect("load rolled back run");
        assert_eq!(run_status, "running");
    }
}
