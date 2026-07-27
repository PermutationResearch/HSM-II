//! Bead ↔ Company OS task/run correlation (the authoritative join between the
//! external `br` work ledger and the Postgres task graph).
//!
//! Beads remain task authority for the engineering program and Company OS
//! tasks/runs remain execution authority; this module records which run
//! implemented which bead so "this bead is done" can be a receipt-backed
//! query instead of a prose claim. The table is append-only: a link is one
//! row, a completion is a second row carrying the run outcome and a
//! governance receipt minted in the same transaction. Receipts use the
//! `authored_*` namespace, which `post_governance` refuses from callers, so
//! completion evidence cannot be forged through the public governance lane.

use axum::{
    extract::{Path, Query, State},
    http::{HeaderMap, StatusCode},
    routing::{get, post},
    Json, Router,
};
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sqlx::{PgPool, Postgres, Row, Transaction};
use uuid::Uuid;

use crate::console::ConsoleState;

use super::no_db;
use super::work_package_governance::resolve_principal_tx;

pub const LINK_RECEIPT_ACTION: &str = "authored_bead_link";
pub const COMPLETION_RECEIPT_ACTION: &str = "authored_bead_completion";

#[derive(Clone, Debug, Serialize, sqlx::FromRow)]
pub struct BeadCorrelation {
    pub id: Uuid,
    pub company_id: Uuid,
    pub bead_id: String,
    pub task_id: Uuid,
    pub run_id: Option<Uuid>,
    pub receipt_id: Option<Uuid>,
    pub phase: String,
    pub outcome: Option<String>,
    pub provenance: String,
    pub created_by: String,
    pub created_at: DateTime<Utc>,
}

#[derive(Debug)]
pub enum CorrelationError {
    /// Caller input the database cannot accept (bad bead id, unknown task…).
    Invalid(String),
    /// The correlation would not be truthful (run not finished, not linked…).
    Refused(String),
    Db(sqlx::Error),
}

impl From<sqlx::Error> for CorrelationError {
    fn from(e: sqlx::Error) -> Self {
        Self::Db(e)
    }
}

impl std::fmt::Display for CorrelationError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Invalid(m) => write!(f, "invalid correlation request: {m}"),
            Self::Refused(m) => write!(f, "correlation refused: {m}"),
            Self::Db(e) => write!(f, "correlation storage error: {e}"),
        }
    }
}

async fn insert_receipt_tx(
    tx: &mut Transaction<'_, Postgres>,
    company_id: Uuid,
    actor: &str,
    action: &str,
    bead_id: &str,
    payload: Value,
) -> Result<Uuid, sqlx::Error> {
    sqlx::query_scalar(
        r#"INSERT INTO governance_events (company_id, actor, action, subject_type, subject_id, payload, severity, origin)
           VALUES ($1, $2, $3, 'bead', $4, $5, 'info', 'system')
           RETURNING id"#,
    )
    .bind(company_id)
    .bind(actor)
    .bind(action)
    .bind(bead_id)
    .bind(sqlx::types::Json(payload))
    .fetch_one(&mut **tx)
    .await
}

async fn fetch_link_tx(
    tx: &mut Transaction<'_, Postgres>,
    company_id: Uuid,
    bead_id: &str,
    task_id: Uuid,
) -> Result<Option<BeadCorrelation>, sqlx::Error> {
    sqlx::query_as(
        r#"SELECT * FROM bead_task_correlations
           WHERE company_id = $1 AND bead_id = $2 AND task_id = $3 AND phase = 'linked'"#,
    )
    .bind(company_id)
    .bind(bead_id)
    .bind(task_id)
    .fetch_optional(&mut **tx)
    .await
}

/// Link a bead to a Company OS task. Exact-request idempotent: an existing link
/// is returned only when its provenance and resolved creator also match; a
/// tuple replay with changed evidence is refused. A new link mints an
/// `authored_bead_link` receipt in the same transaction and binds it to the
/// row, so even the link itself is receipt-backed.
pub async fn link_bead_to_task(
    pool: &PgPool,
    company_id: Uuid,
    bead_id: &str,
    task_id: Uuid,
    provenance: &str,
    created_by: &str,
) -> Result<(BeadCorrelation, bool), CorrelationError> {
    let mut tx = pool.begin().await?;
    // Canonical execution admission locks this exact row first. Taking the
    // same lock before inspecting or creating a link prevents a first-time
    // link from racing an open task into active execution.
    let task_state: Option<String> = sqlx::query_scalar(
        r#"SELECT state
           FROM tasks
           WHERE company_id=$1 AND id=$2
           FOR UPDATE"#,
    )
    .bind(company_id)
    .bind(task_id)
    .fetch_optional(&mut *tx)
    .await?;
    let task_state =
        task_state.ok_or_else(|| CorrelationError::Invalid("task_not_found".to_string()))?;

    // Exact replay wins over current task state: the link was authorized when
    // first written and replay must neither fail nor mint another receipt.
    if let Some(existing) = fetch_link_tx(&mut tx, company_id, bead_id, task_id).await? {
        if existing.provenance != provenance || existing.created_by != created_by {
            return Err(CorrelationError::Refused(
                "bead_link_idempotency_mismatch".to_string(),
            ));
        }
        tx.commit().await?;
        return Ok((existing, false));
    }
    if task_state != "open" {
        return Err(CorrelationError::Refused(
            "bead_link_task_not_open".to_string(),
        ));
    }

    let receipt_id = insert_receipt_tx(
        &mut tx,
        company_id,
        created_by,
        LINK_RECEIPT_ACTION,
        bead_id,
        json!({
            "schema": "company_os.bead_link.v1",
            "bead_id": bead_id,
            "task_id": task_id,
            "provenance": provenance,
        }),
    )
    .await?;

    let inserted: BeadCorrelation = sqlx::query_as(
        r#"INSERT INTO bead_task_correlations
               (company_id, bead_id, task_id, receipt_id, phase, provenance, created_by)
           VALUES ($1, $2, $3, $4, 'linked', $5, $6)
           RETURNING *"#,
    )
    .bind(company_id)
    .bind(bead_id)
    .bind(task_id)
    .bind(receipt_id)
    .bind(provenance)
    .bind(created_by)
    .fetch_one(&mut *tx)
    .await
    .map_err(|e| match &e {
        sqlx::Error::Database(db) if db.constraint().is_some() => {
            CorrelationError::Invalid(format!(
                "link rejected by constraint {}",
                db.constraint().unwrap_or("?")
            ))
        }
        _ => CorrelationError::Db(e),
    })?;

    tx.commit().await?;
    Ok((inserted, true))
}

/// Stamp a bead completion from a finished run. Atomic and idempotent: the
/// `authored_bead_completion` receipt and the completion row commit together
/// or not at all; a duplicate stamp returns the existing completion and mints
/// no second receipt. Refused when the run is not finished, has no task, or
/// its task was never linked to the bead — a completion that does not trace
/// back to a link is not evidence.
pub async fn stamp_completion(
    pool: &PgPool,
    company_id: Uuid,
    bead_id: &str,
    run_id: Uuid,
    created_by: &str,
) -> Result<(BeadCorrelation, bool), CorrelationError> {
    let mut tx = pool.begin().await?;

    // Resolve the parent identity without locking the run, then acquire the
    // task authority row first. Re-reading the run FOR UPDATE below closes the
    // race and avoids run -> task-FK lock inversion with task-first worker
    // finalizers.
    let task_id: Option<Uuid> =
        sqlx::query_scalar("SELECT task_id FROM agent_runs WHERE id=$1 AND company_id=$2")
            .bind(run_id)
            .bind(company_id)
            .fetch_optional(&mut *tx)
            .await?
            .ok_or_else(|| CorrelationError::Invalid("run not found in this company".into()))?;
    let Some(task_id) = task_id else {
        return Err(CorrelationError::Refused(
            "run has no task; completions must bind through a linked task".into(),
        ));
    };
    let task_locked: Option<Uuid> =
        sqlx::query_scalar("SELECT id FROM tasks WHERE company_id=$1 AND id=$2 FOR UPDATE")
            .bind(company_id)
            .bind(task_id)
            .fetch_optional(&mut *tx)
            .await?;
    if task_locked.is_none() {
        return Err(CorrelationError::Invalid("run task not found".into()));
    }

    let run = sqlx::query(
        r#"SELECT task_id, status, finished_at FROM agent_runs
           WHERE id = $1 AND company_id = $2
           FOR UPDATE"#,
    )
    .bind(run_id)
    .bind(company_id)
    .fetch_optional(&mut *tx)
    .await?
    .ok_or_else(|| CorrelationError::Invalid("run not found in this company".into()))?;

    let status: String = run.get("status");
    let finished_at: Option<DateTime<Utc>> = run.get("finished_at");
    let locked_task_id: Option<Uuid> = run.get("task_id");
    let outcome = if status == "settlement_pending" && finished_at.is_none() {
        "success"
    } else if finished_at.is_some() && matches!(status.as_str(), "success" | "error" | "cancelled")
    {
        status.as_str()
    } else {
        return Err(CorrelationError::Refused(format!(
            "run {run_id} has not finished (status: {status})"
        )));
    };
    let Some(locked_task_id) = locked_task_id else {
        return Err(CorrelationError::Refused(
            "run has no task; completions must bind through a linked task".into(),
        ));
    };
    if locked_task_id != task_id {
        return Err(CorrelationError::Refused(
            "run task changed during completion stamping".into(),
        ));
    }

    let linked: Option<Uuid> = sqlx::query_scalar(
        r#"SELECT id FROM bead_task_correlations
           WHERE company_id = $1 AND bead_id = $2 AND task_id = $3 AND phase = 'linked'"#,
    )
    .bind(company_id)
    .bind(bead_id)
    .bind(task_id)
    .fetch_optional(&mut *tx)
    .await?;
    if linked.is_none() {
        return Err(CorrelationError::Refused(format!(
            "bead {bead_id} is not linked to task {task_id}; link before stamping completion"
        )));
    }

    let receipt_id = insert_receipt_tx(
        &mut tx,
        company_id,
        created_by,
        COMPLETION_RECEIPT_ACTION,
        bead_id,
        json!({
            "schema": "company_os.bead_completion.v1",
            "bead_id": bead_id,
            "task_id": task_id,
            "run_id": run_id,
            "outcome": outcome,
        }),
    )
    .await?;

    let inserted: Option<BeadCorrelation> = sqlx::query_as(
        r#"INSERT INTO bead_task_correlations
               (company_id, bead_id, task_id, run_id, receipt_id, phase, outcome, provenance, created_by)
           VALUES ($1, $2, $3, $4, $5, 'completed', $6, 'run_completion', $7)
           ON CONFLICT (company_id, bead_id, run_id) WHERE phase = 'completed' DO NOTHING
           RETURNING *"#,
    )
    .bind(company_id)
    .bind(bead_id)
    .bind(task_id)
    .bind(run_id)
    .bind(receipt_id)
    .bind(outcome)
    .bind(created_by)
    .fetch_optional(&mut *tx)
    .await?;

    match inserted {
        Some(row) => {
            tx.commit().await?;
            Ok((row, true))
        }
        None => {
            // Already stamped (possibly by a concurrent caller): the receipt
            // rolls back with the transaction — exactly one receipt per
            // completion survives.
            tx.rollback().await?;
            let existing: BeadCorrelation = sqlx::query_as(
                r#"SELECT * FROM bead_task_correlations
                   WHERE company_id = $1 AND bead_id = $2 AND run_id = $3 AND phase = 'completed'"#,
            )
            .bind(company_id)
            .bind(bead_id)
            .bind(run_id)
            .fetch_one(pool)
            .await?;
            Ok((existing, false))
        }
    }
}

/// Stamp successful completion evidence for every bead linked to one task as
/// part of the caller's task-first terminal transaction. Worker finalizers use
/// this before exposing `close_pending`, so a crash cannot leave a successful
/// run without the exact receipt needed to prepare its external close.
///
/// The caller must already hold the task row and the run row. Existing exact
/// stamps are replayed without minting another governance receipt.
pub(crate) async fn stamp_linked_successes_tx(
    tx: &mut Transaction<'_, Postgres>,
    company_id: Uuid,
    task_id: Uuid,
    run_id: Uuid,
    created_by: &str,
) -> Result<u32, sqlx::Error> {
    let locally_successful: bool = sqlx::query_scalar(
        r#"SELECT EXISTS(
               SELECT 1
               FROM agent_runs
               WHERE company_id=$1 AND task_id=$2 AND id=$3
                 AND (
                     (status='success' AND finished_at IS NOT NULL)
                     OR (status='settlement_pending' AND finished_at IS NULL)
                 )
           )"#,
    )
    .bind(company_id)
    .bind(task_id)
    .bind(run_id)
    .fetch_one(&mut **tx)
    .await?;
    if !locally_successful {
        return Err(sqlx::Error::Protocol(
            "linked completion requires an exact locally successful run".into(),
        ));
    }

    let bead_ids: Vec<String> = sqlx::query_scalar(
        r#"SELECT bead_id
           FROM bead_task_correlations
           WHERE company_id=$1 AND task_id=$2 AND phase='linked'
           ORDER BY bead_id"#,
    )
    .bind(company_id)
    .bind(task_id)
    .fetch_all(&mut **tx)
    .await?;
    let mut inserted = 0_u32;
    for bead_id in bead_ids {
        let exists: bool = sqlx::query_scalar(
            r#"SELECT EXISTS(
                   SELECT 1 FROM bead_task_correlations
                   WHERE company_id=$1 AND bead_id=$2 AND task_id=$3
                     AND run_id=$4 AND phase='completed'
               )"#,
        )
        .bind(company_id)
        .bind(&bead_id)
        .bind(task_id)
        .bind(run_id)
        .fetch_one(&mut **tx)
        .await?;
        if exists {
            continue;
        }

        let receipt_id = insert_receipt_tx(
            tx,
            company_id,
            created_by,
            COMPLETION_RECEIPT_ACTION,
            &bead_id,
            json!({
                "schema": "company_os.bead_completion.v1",
                "bead_id": bead_id,
                "task_id": task_id,
                "run_id": run_id,
                "outcome": "success",
            }),
        )
        .await?;
        sqlx::query(
            r#"INSERT INTO bead_task_correlations
                   (company_id, bead_id, task_id, run_id, receipt_id, phase, outcome, provenance, created_by)
               VALUES ($1, $2, $3, $4, $5, 'completed', 'success', 'run_completion', $6)"#,
        )
        .bind(company_id)
        .bind(&bead_id)
        .bind(task_id)
        .bind(run_id)
        .bind(receipt_id)
        .bind(created_by)
        .execute(&mut **tx)
        .await?;
        inserted += 1;
    }
    Ok(inserted)
}

#[derive(Debug, Serialize)]
pub struct CloseReadiness {
    pub bead_id: String,
    pub linked_tasks: i64,
    pub completed_runs: i64,
    pub successful_runs: i64,
    /// True when at least one linked run completed successfully with a receipt.
    pub ready: bool,
}

const CLOSE_READINESS_SQL: &str = r#"SELECT
       COUNT(*) FILTER (WHERE phase = 'linked') AS linked_tasks,
       COUNT(*) FILTER (WHERE phase = 'completed') AS completed_runs,
       COUNT(*) FILTER (WHERE phase = 'completed' AND outcome = 'success') AS successful_runs
   FROM bead_task_correlations
   WHERE company_id = $1 AND bead_id = $2"#;

fn close_readiness_from_row(row: sqlx::postgres::PgRow, bead_id: &str) -> CloseReadiness {
    let successful: i64 = row.get("successful_runs");
    CloseReadiness {
        bead_id: bead_id.to_string(),
        linked_tasks: row.get("linked_tasks"),
        completed_runs: row.get("completed_runs"),
        successful_runs: successful,
        ready: successful > 0,
    }
}

pub(crate) async fn close_readiness_tx(
    tx: &mut Transaction<'_, Postgres>,
    company_id: Uuid,
    bead_id: &str,
) -> Result<CloseReadiness, sqlx::Error> {
    let row = sqlx::query(CLOSE_READINESS_SQL)
        .bind(company_id)
        .bind(bead_id)
        .fetch_one(&mut **tx)
        .await?;
    Ok(close_readiness_from_row(row, bead_id))
}

/// Close policy input: a program bead is closeable when at least one
/// correlated run finished successfully. Errored/cancelled runs are evidence
/// of work, not of completion.
pub async fn close_readiness(
    pool: &PgPool,
    company_id: Uuid,
    bead_id: &str,
) -> Result<CloseReadiness, sqlx::Error> {
    let row = sqlx::query(CLOSE_READINESS_SQL)
        .bind(company_id)
        .bind(bead_id)
        .fetch_one(pool)
        .await?;
    Ok(close_readiness_from_row(row, bead_id))
}

#[derive(Debug, Serialize)]
pub struct OrphanReport {
    /// Beads linked to a task but with no completed run stamp at all.
    pub linked_without_completion: Vec<Value>,
    /// Finished runs on linked tasks whose completion was never stamped.
    pub finished_runs_without_stamp: Vec<Value>,
}

/// Both orphan directions: work claimed but never proven, and work finished
/// but never joined back to its bead.
pub async fn orphans(pool: &PgPool, company_id: Uuid) -> Result<OrphanReport, sqlx::Error> {
    let linked_without_completion = sqlx::query(
        r#"SELECT link.bead_id, link.task_id, link.created_at
           FROM bead_task_correlations link
           WHERE link.company_id = $1 AND link.phase = 'linked'
             AND NOT EXISTS (
                 SELECT 1 FROM bead_task_correlations done
                 WHERE done.company_id = link.company_id
                   AND done.bead_id = link.bead_id
                   AND done.phase = 'completed'
             )
           ORDER BY link.created_at"#,
    )
    .bind(company_id)
    .fetch_all(pool)
    .await?
    .into_iter()
    .map(|row| {
        json!({
            "bead_id": row.get::<String, _>("bead_id"),
            "task_id": row.get::<Uuid, _>("task_id"),
            "linked_at": row.get::<DateTime<Utc>, _>("created_at"),
        })
    })
    .collect();

    let finished_runs_without_stamp = sqlx::query(
        r#"SELECT link.bead_id, run.id AS run_id, run.status, run.finished_at
           FROM bead_task_correlations link
           JOIN agent_runs run
             ON run.company_id = link.company_id AND run.task_id = link.task_id
           WHERE link.company_id = $1 AND link.phase = 'linked'
             AND run.finished_at IS NOT NULL
             AND NOT EXISTS (
                 SELECT 1 FROM bead_task_correlations done
                 WHERE done.company_id = link.company_id
                   AND done.bead_id = link.bead_id
                   AND done.run_id = run.id
                   AND done.phase = 'completed'
             )
           ORDER BY run.finished_at"#,
    )
    .bind(company_id)
    .fetch_all(pool)
    .await?
    .into_iter()
    .map(|row| {
        json!({
            "bead_id": row.get::<String, _>("bead_id"),
            "run_id": row.get::<Uuid, _>("run_id"),
            "status": row.get::<String, _>("status"),
            "finished_at": row.get::<DateTime<Utc>, _>("finished_at"),
        })
    })
    .collect();

    Ok(OrphanReport {
        linked_without_completion,
        finished_runs_without_stamp,
    })
}

// ── Reconciliation (auto-stamp) ──────────────────────────────────────────────

/// Actor recorded on reconciler-minted completion receipts.
pub const RECONCILER_ACTOR: &str = "correlation-reconciler";

#[derive(sqlx::FromRow)]
struct PendingStamp {
    company_id: Uuid,
    bead_id: String,
    run_id: Uuid,
}

/// Stamp every finished-but-unstamped run on a linked task, across all
/// companies. Run completion happens on several execution paths (worker,
/// RLM, external adapter, HTTP); rather than hooking each call site, this
/// sweep converges the ledger after the fact — the same idempotent
/// `stamp_completion` used by the API, so duplicate sweeps are harmless.
/// Per-row failures are logged and skipped (fail-soft, daemon-scheduler
/// mold). Returns how many completions were stamped.
pub async fn reconcile_pending_completions(pool: &PgPool) -> Result<u32, sqlx::Error> {
    let pending: Vec<PendingStamp> = sqlx::query_as(
        r#"SELECT link.company_id, link.bead_id, run.id AS run_id
           FROM bead_task_correlations link
           JOIN agent_runs run
             ON run.company_id = link.company_id AND run.task_id = link.task_id
           WHERE link.phase = 'linked'
             AND run.finished_at IS NOT NULL
             AND NOT EXISTS (
                 SELECT 1 FROM bead_task_correlations done
                 WHERE done.company_id = link.company_id
                   AND done.bead_id = link.bead_id
                   AND done.run_id = run.id
                   AND done.phase = 'completed'
             )
           ORDER BY run.finished_at
           LIMIT 200"#,
    )
    .fetch_all(pool)
    .await?;

    let mut stamped = 0u32;
    for row in pending {
        match stamp_completion(
            pool,
            row.company_id,
            &row.bead_id,
            row.run_id,
            RECONCILER_ACTOR,
        )
        .await
        {
            Ok((_, true)) => stamped += 1,
            Ok((_, false)) => {}
            Err(e) => {
                tracing::warn!(
                    target: "hsm_bead_correlation",
                    "reconcile skip bead={} run={}: {e}",
                    row.bead_id,
                    row.run_id
                );
            }
        }
    }
    Ok(stamped)
}

fn reconciler_enabled() -> bool {
    std::env::var("HSM_BEAD_CORRELATION_RECONCILE")
        .map(|v| v != "0")
        .unwrap_or(true)
}

const RECONCILE_INTERVAL: std::time::Duration = std::time::Duration::from_secs(120);

/// Background auto-stamp loop (120-s interval; HSM_BEAD_CORRELATION_RECONCILE=0
/// disables), same fail-soft shape as the replanner.
pub fn start_correlation_reconciler(pool: PgPool) {
    if !reconciler_enabled() {
        tracing::info!(
            target: "hsm_bead_correlation",
            "correlation reconciler disabled via HSM_BEAD_CORRELATION_RECONCILE=0"
        );
        return;
    }
    tokio::spawn(async move {
        loop {
            match reconcile_pending_completions(&pool).await {
                Ok(stamped) if stamped > 0 => {
                    tracing::info!(
                        target: "hsm_bead_correlation",
                        "reconciler stamped {stamped} bead completion(s)"
                    );
                }
                Ok(_) => {}
                Err(e) => {
                    tracing::warn!(
                        target: "hsm_bead_correlation",
                        "reconcile tick failed: {e}"
                    );
                }
            }
            tokio::time::sleep(RECONCILE_INTERVAL).await;
        }
    });
}

// ── HTTP surface ─────────────────────────────────────────────────────────────

pub fn router() -> Router<ConsoleState> {
    Router::new()
        .route(
            "/api/company/companies/:company_id/beads/correlations",
            get(list_correlations).post(post_link),
        )
        .route(
            "/api/company/companies/:company_id/beads/correlations/complete",
            post(post_complete),
        )
        .route(
            "/api/company/companies/:company_id/beads/correlations/orphans",
            get(get_orphans),
        )
        .route(
            "/api/company/companies/:company_id/beads/:bead_id/close-readiness",
            get(get_close_readiness),
        )
        .route(
            "/api/company/companies/:company_id/beads/correlations/reconcile",
            post(post_reconcile),
        )
}

/// On-demand sweep (the background reconciler covers steady state). The
/// sweep is global and idempotent; tenant isolation is enforced per-row by
/// the correlation constraints, so exposing it per-company is safe.
async fn post_reconcile(
    State(st): State<ConsoleState>,
    Path(_company_id): Path<Uuid>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let Some(ref pool) = st.company_db else {
        return Err(no_db());
    };
    let stamped = reconcile_pending_completions(pool)
        .await
        .map_err(internal)?;
    Ok(Json(json!({ "stamped": stamped })))
}

fn correlation_error(e: CorrelationError) -> (StatusCode, Json<Value>) {
    let status = match &e {
        CorrelationError::Invalid(_) => StatusCode::BAD_REQUEST,
        CorrelationError::Refused(_) => StatusCode::CONFLICT,
        CorrelationError::Db(_) => StatusCode::INTERNAL_SERVER_ERROR,
    };
    (status, Json(json!({ "error": e.to_string() })))
}

#[derive(Deserialize)]
struct LinkBody {
    bead_id: String,
    task_id: Uuid,
    #[serde(default)]
    provenance: Option<String>,
    #[serde(default)]
    actor: Option<String>,
}

async fn post_link(
    State(st): State<ConsoleState>,
    Path(company_id): Path<Uuid>,
    headers: HeaderMap,
    Json(body): Json<LinkBody>,
) -> Result<(StatusCode, Json<Value>), (StatusCode, Json<Value>)> {
    let Some(ref pool) = st.company_db else {
        return Err(no_db());
    };
    let mut tx = pool.begin().await.map_err(internal)?;
    let (actor, _auth) = resolve_principal_tx(
        &mut tx,
        company_id,
        &headers,
        body.actor.as_deref().unwrap_or(""),
        "operator",
    )
    .await?;
    tx.commit().await.map_err(internal)?;

    let provenance = body.provenance.as_deref().unwrap_or("console").trim();
    let provenance = if provenance.is_empty() {
        "console"
    } else {
        provenance
    };
    let (row, created) = link_bead_to_task(
        pool,
        company_id,
        body.bead_id.trim(),
        body.task_id,
        provenance,
        &actor,
    )
    .await
    .map_err(correlation_error)?;
    Ok((
        if created {
            StatusCode::CREATED
        } else {
            StatusCode::OK
        },
        Json(json!({ "correlation": row, "created": created })),
    ))
}

#[derive(Deserialize)]
struct CompleteBody {
    bead_id: String,
    run_id: Uuid,
    #[serde(default)]
    actor: Option<String>,
}

async fn post_complete(
    State(st): State<ConsoleState>,
    Path(company_id): Path<Uuid>,
    headers: HeaderMap,
    Json(body): Json<CompleteBody>,
) -> Result<(StatusCode, Json<Value>), (StatusCode, Json<Value>)> {
    let Some(ref pool) = st.company_db else {
        return Err(no_db());
    };
    let mut tx = pool.begin().await.map_err(internal)?;
    let (actor, _auth) = resolve_principal_tx(
        &mut tx,
        company_id,
        &headers,
        body.actor.as_deref().unwrap_or(""),
        "operator",
    )
    .await?;
    tx.commit().await.map_err(internal)?;

    let (row, stamped) =
        stamp_completion(pool, company_id, body.bead_id.trim(), body.run_id, &actor)
            .await
            .map_err(correlation_error)?;
    Ok((
        if stamped {
            StatusCode::CREATED
        } else {
            StatusCode::OK
        },
        Json(json!({ "correlation": row, "stamped": stamped })),
    ))
}

#[derive(Deserialize)]
struct ListQuery {
    #[serde(default)]
    bead_id: Option<String>,
    #[serde(default)]
    task_id: Option<Uuid>,
}

async fn list_correlations(
    State(st): State<ConsoleState>,
    Path(company_id): Path<Uuid>,
    Query(query): Query<ListQuery>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let Some(ref pool) = st.company_db else {
        return Err(no_db());
    };
    let rows: Vec<BeadCorrelation> = sqlx::query_as(
        r#"SELECT * FROM bead_task_correlations
           WHERE company_id = $1
             AND ($2::TEXT IS NULL OR bead_id = $2)
             AND ($3::UUID IS NULL OR task_id = $3)
           ORDER BY created_at DESC
           LIMIT 500"#,
    )
    .bind(company_id)
    .bind(query.bead_id.as_deref())
    .bind(query.task_id)
    .fetch_all(pool)
    .await
    .map_err(internal)?;
    Ok(Json(json!({ "correlations": rows })))
}

async fn get_close_readiness(
    State(st): State<ConsoleState>,
    Path((company_id, bead_id)): Path<(Uuid, String)>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let Some(ref pool) = st.company_db else {
        return Err(no_db());
    };
    let readiness = close_readiness(pool, company_id, &bead_id)
        .await
        .map_err(internal)?;
    Ok(Json(json!({ "close_readiness": readiness })))
}

async fn get_orphans(
    State(st): State<ConsoleState>,
    Path(company_id): Path<Uuid>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let Some(ref pool) = st.company_db else {
        return Err(no_db());
    };
    let report = orphans(pool, company_id).await.map_err(internal)?;
    Ok(Json(json!({ "orphans": report })))
}

fn internal(e: sqlx::Error) -> (StatusCode, Json<Value>) {
    (
        StatusCode::INTERNAL_SERVER_ERROR,
        Json(json!({ "error": e.to_string() })),
    )
}

// ── Tests ────────────────────────────────────────────────────────────────────

#[cfg(test)]
mod tests {
    use super::*;

    async fn company(pool: &PgPool) -> Uuid {
        sqlx::query_scalar(
            r#"INSERT INTO companies (slug, display_name, hsmii_home, metadata)
               VALUES ($1, 'Bead Correlation Co', '/tmp/bead-correlation', '{}')
               RETURNING id"#,
        )
        .bind(format!("bead-corr-{}", Uuid::new_v4()))
        .fetch_one(pool)
        .await
        .expect("company")
    }

    async fn task(pool: &PgPool, company_id: Uuid) -> Uuid {
        sqlx::query_scalar(
            r#"INSERT INTO tasks (company_id, title, display_number)
               VALUES ($1, 'implement bead',
                       (SELECT COALESCE(MAX(display_number), 0) + 1 FROM tasks WHERE company_id = $1))
               RETURNING id"#,
        )
        .bind(company_id)
        .fetch_one(pool)
        .await
        .expect("task")
    }

    async fn finished_run(pool: &PgPool, company_id: Uuid, task_id: Uuid, status: &str) -> Uuid {
        sqlx::query_scalar(
            r#"INSERT INTO agent_runs (company_id, task_id, status, finished_at)
               VALUES ($1, $2, $3, now()) RETURNING id"#,
        )
        .bind(company_id)
        .bind(task_id)
        .bind(status)
        .fetch_one(pool)
        .await
        .expect("run")
    }

    async fn receipt_count(pool: &PgPool, company_id: Uuid, action: &str) -> i64 {
        sqlx::query_scalar(
            r#"SELECT COUNT(*) FROM governance_events WHERE company_id = $1 AND action = $2"#,
        )
        .bind(company_id)
        .bind(action)
        .fetch_one(pool)
        .await
        .expect("count")
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn link_is_idempotent_and_receipt_backed(pool: PgPool) {
        let company_id = company(&pool).await;
        let task_id = task(&pool, company_id).await;

        let (row, created) =
            link_bead_to_task(&pool, company_id, "hsm-test-abc", task_id, "test", "alice")
                .await
                .expect("link");
        assert!(created);
        assert_eq!(row.phase, "linked");
        assert!(row.receipt_id.is_some(), "link must be receipt-backed");

        let (again, created_again) =
            link_bead_to_task(&pool, company_id, "hsm-test-abc", task_id, "test", "alice")
                .await
                .expect("relink");
        assert!(!created_again);
        assert_eq!(again.id, row.id);
        assert_eq!(
            receipt_count(&pool, company_id, LINK_RECEIPT_ACTION).await,
            1
        );

        for (provenance, actor) in [("changed", "alice"), ("test", "mallory")] {
            let error = link_bead_to_task(
                &pool,
                company_id,
                "hsm-test-abc",
                task_id,
                provenance,
                actor,
            )
            .await
            .expect_err("changed replay evidence must be refused");
            assert!(matches!(
                error,
                CorrelationError::Refused(ref code)
                    if code == "bead_link_idempotency_mismatch"
            ));
        }
        assert_eq!(
            receipt_count(&pool, company_id, LINK_RECEIPT_ACTION).await,
            1,
            "mismatched replays must not mint receipts"
        );
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn link_replay_survives_active_task_but_new_link_is_refused(pool: PgPool) {
        let company_id = company(&pool).await;
        let task_id = task(&pool, company_id).await;
        let (original, created) = link_bead_to_task(
            &pool,
            company_id,
            "hsm-link-replay",
            task_id,
            "test",
            "alice",
        )
        .await
        .expect("initial link");
        assert!(created);

        sqlx::query("UPDATE tasks SET state='in_progress' WHERE company_id=$1 AND id=$2")
            .bind(company_id)
            .bind(task_id)
            .execute(&pool)
            .await
            .expect("activate task");

        let (replay, replay_created) = link_bead_to_task(
            &pool,
            company_id,
            "hsm-link-replay",
            task_id,
            "test",
            "alice",
        )
        .await
        .expect("replay link");
        assert!(!replay_created);
        assert_eq!(replay.id, original.id);

        let error = link_bead_to_task(&pool, company_id, "hsm-link-new", task_id, "test", "alice")
            .await
            .expect_err("new link on active task must be refused");
        assert!(matches!(
            error,
            CorrelationError::Refused(ref code) if code == "bead_link_task_not_open"
        ));

        let links: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM bead_task_correlations WHERE company_id=$1 AND phase='linked'",
        )
        .bind(company_id)
        .fetch_one(&pool)
        .await
        .expect("link count");
        assert_eq!(links, 1, "refusal must not write a link");
        assert_eq!(
            receipt_count(&pool, company_id, LINK_RECEIPT_ACTION).await,
            1,
            "replay and refusal must mint no receipt"
        );
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn link_waits_for_admission_task_lock_and_observes_active_state(pool: PgPool) {
        use std::time::Duration;

        let company_id = company(&pool).await;
        let task_id = task(&pool, company_id).await;
        let mut admission_tx = pool.begin().await.expect("admission tx");
        sqlx::query("SELECT id FROM tasks WHERE company_id=$1 AND id=$2 FOR UPDATE")
            .bind(company_id)
            .bind(task_id)
            .fetch_one(&mut *admission_tx)
            .await
            .expect("admission task lock");

        let linker_pool = pool.clone();
        let mut linker = tokio::spawn(async move {
            link_bead_to_task(
                &linker_pool,
                company_id,
                "hsm-link-lock-race",
                task_id,
                "test",
                "alice",
            )
            .await
        });
        assert!(
            tokio::time::timeout(Duration::from_millis(100), &mut linker)
                .await
                .is_err(),
            "link must wait while canonical admission owns the task lock"
        );

        sqlx::query("UPDATE tasks SET state='in_progress' WHERE company_id=$1 AND id=$2")
            .bind(company_id)
            .bind(task_id)
            .execute(&mut *admission_tx)
            .await
            .expect("admit task");
        admission_tx.commit().await.expect("commit admission");

        let error = linker
            .await
            .expect("linker task")
            .expect_err("link must observe admitted state");
        assert!(matches!(
            error,
            CorrelationError::Refused(ref code) if code == "bead_link_task_not_open"
        ));
        assert_eq!(
            receipt_count(&pool, company_id, LINK_RECEIPT_ACTION).await,
            0
        );
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn cross_tenant_task_link_is_rejected(pool: PgPool) {
        let company_a = company(&pool).await;
        let company_b = company(&pool).await;
        let task_b = task(&pool, company_b).await;

        let err = link_bead_to_task(&pool, company_a, "hsm-test-abc", task_b, "test", "alice")
            .await
            .expect_err("cross-tenant link must fail");
        assert!(
            matches!(err, CorrelationError::Invalid(_)),
            "expected constraint rejection, got {err}"
        );
        assert_eq!(
            receipt_count(&pool, company_a, LINK_RECEIPT_ACTION).await,
            0,
            "no receipt may survive a rejected link"
        );
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn stamp_requires_finished_run_and_prior_link(pool: PgPool) {
        let company_id = company(&pool).await;
        let task_id = task(&pool, company_id).await;

        // Unfinished run: refused.
        let running: Uuid = sqlx::query_scalar(
            r#"INSERT INTO agent_runs (company_id, task_id, status) VALUES ($1, $2, 'running') RETURNING id"#,
        )
        .bind(company_id)
        .bind(task_id)
        .fetch_one(&pool)
        .await
        .expect("running run");
        let err = stamp_completion(&pool, company_id, "hsm-test-abc", running, "alice")
            .await
            .expect_err("unfinished run must refuse");
        assert!(matches!(err, CorrelationError::Refused(_)));

        // Finished but unlinked: refused, and the refusal leaves no receipt.
        let run_id = finished_run(&pool, company_id, task_id, "success").await;
        let err = stamp_completion(&pool, company_id, "hsm-test-abc", run_id, "alice")
            .await
            .expect_err("unlinked bead must refuse");
        assert!(matches!(err, CorrelationError::Refused(_)));
        assert_eq!(
            receipt_count(&pool, company_id, COMPLETION_RECEIPT_ACTION).await,
            0
        );
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn stamp_is_atomic_receipt_backed_and_idempotent(pool: PgPool) {
        let company_id = company(&pool).await;
        let task_id = task(&pool, company_id).await;
        link_bead_to_task(&pool, company_id, "hsm-test-abc", task_id, "test", "alice")
            .await
            .expect("link");
        let run_id = finished_run(&pool, company_id, task_id, "success").await;

        let (row, stamped) = stamp_completion(&pool, company_id, "hsm-test-abc", run_id, "alice")
            .await
            .expect("stamp");
        assert!(stamped);
        assert_eq!(row.phase, "completed");
        assert_eq!(row.outcome.as_deref(), Some("success"));
        let receipt_id = row.receipt_id.expect("completion carries its receipt");

        // The receipt row exists and matches the correlation.
        let action: String =
            sqlx::query_scalar(r#"SELECT action FROM governance_events WHERE id = $1"#)
                .bind(receipt_id)
                .fetch_one(&pool)
                .await
                .expect("receipt row");
        assert_eq!(action, COMPLETION_RECEIPT_ACTION);

        // Idempotent: same stamp again returns the same row, mints no receipt.
        let (again, stamped_again) =
            stamp_completion(&pool, company_id, "hsm-test-abc", run_id, "alice")
                .await
                .expect("restamp");
        assert!(!stamped_again);
        assert_eq!(again.id, row.id);
        assert_eq!(
            receipt_count(&pool, company_id, COMPLETION_RECEIPT_ACTION).await,
            1
        );
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn concurrent_duplicate_stamps_yield_one_completion_and_one_receipt(pool: PgPool) {
        let company_id = company(&pool).await;
        let task_id = task(&pool, company_id).await;
        link_bead_to_task(&pool, company_id, "hsm-test-abc", task_id, "test", "alice")
            .await
            .expect("link");
        let run_id = finished_run(&pool, company_id, task_id, "success").await;

        let (a, b) = tokio::join!(
            stamp_completion(&pool, company_id, "hsm-test-abc", run_id, "alice"),
            stamp_completion(&pool, company_id, "hsm-test-abc", run_id, "bob"),
        );
        let a = a.expect("stamp a");
        let b = b.expect("stamp b");
        assert_eq!(a.0.id, b.0.id, "both callers must converge on one row");

        let completed: i64 = sqlx::query_scalar(
            r#"SELECT COUNT(*) FROM bead_task_correlations
               WHERE company_id = $1 AND phase = 'completed'"#,
        )
        .bind(company_id)
        .fetch_one(&pool)
        .await
        .expect("count");
        assert_eq!(completed, 1);
        assert_eq!(
            receipt_count(&pool, company_id, COMPLETION_RECEIPT_ACTION).await,
            1,
            "exactly one completion receipt may survive the race"
        );
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn correlations_are_append_only(pool: PgPool) {
        let company_id = company(&pool).await;
        let task_id = task(&pool, company_id).await;
        let (row, _) =
            link_bead_to_task(&pool, company_id, "hsm-test-abc", task_id, "test", "alice")
                .await
                .expect("link");

        let update =
            sqlx::query(r#"UPDATE bead_task_correlations SET outcome = 'success' WHERE id = $1"#)
                .bind(row.id)
                .execute(&pool)
                .await;
        assert!(update.is_err(), "in-place mutation must be refused");

        let delete = sqlx::query("DELETE FROM bead_task_correlations WHERE id = $1")
            .bind(row.id)
            .execute(&pool)
            .await;
        assert!(delete.is_err(), "direct evidence deletion must be refused");
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn close_readiness_requires_a_successful_completion(pool: PgPool) {
        let company_id = company(&pool).await;
        let task_id = task(&pool, company_id).await;
        link_bead_to_task(&pool, company_id, "hsm-test-abc", task_id, "test", "alice")
            .await
            .expect("link");

        let before = close_readiness(&pool, company_id, "hsm-test-abc")
            .await
            .expect("readiness");
        assert!(!before.ready);
        assert_eq!(before.linked_tasks, 1);

        // An errored run does not make the bead closeable.
        let failed = finished_run(&pool, company_id, task_id, "error").await;
        stamp_completion(&pool, company_id, "hsm-test-abc", failed, "alice")
            .await
            .expect("stamp error run");
        let after_error = close_readiness(&pool, company_id, "hsm-test-abc")
            .await
            .expect("readiness");
        assert!(!after_error.ready);
        assert_eq!(after_error.completed_runs, 1);

        let ok = finished_run(&pool, company_id, task_id, "success").await;
        stamp_completion(&pool, company_id, "hsm-test-abc", ok, "alice")
            .await
            .expect("stamp success run");
        let after_success = close_readiness(&pool, company_id, "hsm-test-abc")
            .await
            .expect("readiness");
        assert!(after_success.ready);
        assert_eq!(after_success.successful_runs, 1);
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn reconciler_auto_stamps_finished_runs_and_is_idempotent(pool: PgPool) {
        let company_id = company(&pool).await;
        let task_id = task(&pool, company_id).await;
        link_bead_to_task(&pool, company_id, "hsm-test-abc", task_id, "test", "alice")
            .await
            .expect("link");
        let run_a = finished_run(&pool, company_id, task_id, "success").await;
        let run_b = finished_run(&pool, company_id, task_id, "error").await;
        // Unfinished runs are not reconciler work.
        sqlx::query(
            r#"INSERT INTO agent_runs (company_id, task_id, status) VALUES ($1, $2, 'running')"#,
        )
        .bind(company_id)
        .bind(task_id)
        .execute(&pool)
        .await
        .expect("running run");

        let stamped = reconcile_pending_completions(&pool).await.expect("sweep");
        assert_eq!(stamped, 2, "both finished runs get stamped");

        let completions: Vec<(Uuid, String)> = sqlx::query_as(
            r#"SELECT run_id, created_by FROM bead_task_correlations
               WHERE company_id = $1 AND phase = 'completed' ORDER BY created_at"#,
        )
        .bind(company_id)
        .fetch_all(&pool)
        .await
        .expect("completions");
        assert_eq!(completions.len(), 2);
        assert!(completions.iter().any(|(id, _)| *id == run_a));
        assert!(completions.iter().any(|(id, _)| *id == run_b));
        assert!(completions.iter().all(|(_, by)| by == RECONCILER_ACTOR));
        assert_eq!(
            receipt_count(&pool, company_id, COMPLETION_RECEIPT_ACTION).await,
            2
        );

        // Idempotent: a second sweep finds nothing and mints nothing.
        let again = reconcile_pending_completions(&pool).await.expect("resweep");
        assert_eq!(again, 0);
        assert_eq!(
            receipt_count(&pool, company_id, COMPLETION_RECEIPT_ACTION).await,
            2
        );
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn orphan_report_covers_both_directions(pool: PgPool) {
        let company_id = company(&pool).await;

        // Direction 1: linked bead with no completion at all.
        let task_a = task(&pool, company_id).await;
        link_bead_to_task(
            &pool,
            company_id,
            "hsm-orphan-link",
            task_a,
            "test",
            "alice",
        )
        .await
        .expect("link a");

        // Direction 2: linked bead whose task has a finished run that was
        // never stamped.
        let task_b = task(&pool, company_id).await;
        link_bead_to_task(&pool, company_id, "hsm-orphan-run", task_b, "test", "alice")
            .await
            .expect("link b");
        let run_b = finished_run(&pool, company_id, task_b, "success").await;

        let report = orphans(&pool, company_id).await.expect("orphans");
        let linked: Vec<&str> = report
            .linked_without_completion
            .iter()
            .filter_map(|v| v["bead_id"].as_str())
            .collect();
        assert!(linked.contains(&"hsm-orphan-link"));
        assert!(linked.contains(&"hsm-orphan-run"));
        let unstamped: Vec<&str> = report
            .finished_runs_without_stamp
            .iter()
            .filter_map(|v| v["bead_id"].as_str())
            .collect();
        assert_eq!(unstamped, vec!["hsm-orphan-run"]);

        // Stamping resolves both directions for that bead.
        stamp_completion(&pool, company_id, "hsm-orphan-run", run_b, "alice")
            .await
            .expect("stamp");
        let after = orphans(&pool, company_id).await.expect("orphans");
        assert!(after
            .finished_runs_without_stamp
            .iter()
            .all(|v| v["bead_id"].as_str() != Some("hsm-orphan-run")));
        assert!(after
            .linked_without_completion
            .iter()
            .all(|v| v["bead_id"].as_str() != Some("hsm-orphan-run")));
    }
}
