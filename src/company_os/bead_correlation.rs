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
    Json, Router,
    extract::{Extension, Path, Query, State},
    http::{HeaderMap, StatusCode},
    routing::{get, post},
};
use base64::Engine as _;
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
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

async fn set_tenant_context_tx(
    tx: &mut Transaction<'_, Postgres>,
    company_id: Uuid,
) -> Result<(), sqlx::Error> {
    sqlx::query("SELECT company_set_tenant_context($1)")
        .bind(company_id)
        .execute(&mut **tx)
        .await?;
    Ok(())
}

async fn begin_correlation_transaction(
    pool: &PgPool,
    company_id: Uuid,
) -> Result<Transaction<'_, Postgres>, sqlx::Error> {
    let mut tx = pool.begin().await?;
    set_tenant_context_tx(&mut tx, company_id).await?;
    Ok(tx)
}

fn correlation_procedure_error(error: sqlx::Error) -> CorrelationError {
    let classification = match &error {
        sqlx::Error::Database(database) => match database.code().as_deref() {
            Some("22023" | "P0002" | "23502" | "23503") => Some(false),
            Some("23514" | "40001") => Some(true),
            _ => None,
        },
        _ => None,
    };
    match classification {
        Some(false) => CorrelationError::Invalid(
            error
                .as_database_error()
                .map(|database| database.message().to_string())
                .unwrap_or_else(|| error.to_string()),
        ),
        Some(true) => CorrelationError::Refused(
            error
                .as_database_error()
                .map(|database| database.message().to_string())
                .unwrap_or_else(|| error.to_string()),
        ),
        None => CorrelationError::Db(error),
    }
}

async fn fetch_correlation_tx(
    tx: &mut Transaction<'_, Postgres>,
    company_id: Uuid,
    correlation_id: Uuid,
) -> Result<BeadCorrelation, sqlx::Error> {
    sqlx::query_as(
        r#"SELECT * FROM bead_task_correlations
           WHERE company_id = $1 AND id = $2"#,
    )
    .bind(company_id)
    .bind(correlation_id)
    .fetch_one(&mut **tx)
    .await
}

/// Link a bead to a Company OS task. Exact-request idempotent: an existing link
/// is returned only when its provenance and resolved creator also match; a
/// tuple replay with changed evidence is refused. A new link mints an
/// `authored_bead_link` receipt in the same transaction and binds it to the
/// row, so even the link itself is receipt-backed.
/// The link itself, on a caller-owned transaction. hsm-i8b4: `post_link` has to
/// perform this write inside the same transaction that took the canonical
/// authority lock, or the lock is released before the DML it is meant to
/// serialize. Callers that own no transaction keep using [`link_bead_to_task`].
pub async fn link_bead_to_task_tx(
    tx: &mut Transaction<'_, Postgres>,
    company_id: Uuid,
    bead_id: &str,
    task_id: Uuid,
    provenance: &str,
    created_by: &str,
) -> Result<(BeadCorrelation, bool), CorrelationError> {
    set_tenant_context_tx(tx, company_id).await?;
    let result = sqlx::query(
        r#"SELECT correlation_id,created
             FROM company_runtime_link_bead_to_task($1,$2,$3,$4,$5)"#,
    )
    .bind(company_id)
    .bind(bead_id)
    .bind(task_id)
    .bind(provenance)
    .bind(created_by)
    .fetch_one(&mut **tx)
    .await
    .map_err(correlation_procedure_error)?;
    let correlation_id: Uuid = result.get("correlation_id");
    let created: bool = result.get("created");
    let correlation = fetch_correlation_tx(tx, company_id, correlation_id).await?;
    Ok((correlation, created))
}

pub async fn link_bead_to_task(
    pool: &PgPool,
    company_id: Uuid,
    bead_id: &str,
    task_id: Uuid,
    provenance: &str,
    created_by: &str,
) -> Result<(BeadCorrelation, bool), CorrelationError> {
    let mut tx = begin_correlation_transaction(pool, company_id).await?;
    let outcome = link_bead_to_task_tx(
        &mut tx, company_id, bead_id, task_id, provenance, created_by,
    )
    .await?;
    tx.commit().await?;
    Ok(outcome)
}

/// Stamp a bead completion from a finished run. Atomic and idempotent: the
/// `authored_bead_completion` receipt and the completion row commit together
/// or not at all; a duplicate stamp returns the existing completion and mints
/// no second receipt. Refused when the run is not finished, has no task, or
/// its task was never linked to the bead — a completion that does not trace
/// back to a link is not evidence.
/// Transaction-bound core of `stamp_completion`, so an admitted route can stamp inside the same
/// transaction that took the authority lock and revalidated its admission. The caller is
/// responsible for having set the tenant context, which `begin_correlation_transaction` does.
async fn stamp_completion_tx(
    tx: &mut Transaction<'_, Postgres>,
    company_id: Uuid,
    bead_id: &str,
    run_id: Uuid,
    created_by: &str,
) -> Result<(BeadCorrelation, bool), CorrelationError> {
    let result = sqlx::query(
        r#"SELECT correlation_id,created
             FROM company_runtime_stamp_bead_completion($1,$2,$3,$4)"#,
    )
    .bind(company_id)
    .bind(bead_id)
    .bind(run_id)
    .bind(created_by)
    .fetch_one(&mut **tx)
    .await
    .map_err(correlation_procedure_error)?;
    let correlation_id: Uuid = result.get("correlation_id");
    let created: bool = result.get("created");
    let correlation = fetch_correlation_tx(tx, company_id, correlation_id).await?;
    Ok((correlation, created))
}

pub async fn stamp_completion(
    pool: &PgPool,
    company_id: Uuid,
    bead_id: &str,
    run_id: Uuid,
    created_by: &str,
) -> Result<(BeadCorrelation, bool), CorrelationError> {
    let mut tx = begin_correlation_transaction(pool, company_id).await?;
    let stamped = stamp_completion_tx(&mut tx, company_id, bead_id, run_id, created_by).await?;
    tx.commit().await?;
    Ok(stamped)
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
    let inserted: i32 =
        sqlx::query_scalar("SELECT company_runtime_stamp_linked_successes($1,$2,$3,$4)")
            .bind(company_id)
            .bind(task_id)
            .bind(run_id)
            .bind(created_by)
            .fetch_one(&mut **tx)
            .await?;
    u32::try_from(inserted).map_err(|_| {
        sqlx::Error::Protocol("linked completion procedure returned a negative count".into())
    })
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
/// Selects linked correlations whose run has finished but which carry no completion stamp yet.
/// `company_id` is `None` only for the background sweep, which is a platform-wide job; a
/// company-scoped HTTP caller must pass its own company so it cannot drive another tenant's
/// reconciliation.
async fn pending_completion_stamps(
    pool: &PgPool,
    company_id: Option<Uuid>,
) -> Result<Vec<PendingStamp>, sqlx::Error> {
    sqlx::query_as(
        r#"SELECT link.company_id, link.bead_id, run.id AS run_id
           FROM bead_task_correlations link
           JOIN agent_runs run
             ON run.company_id = link.company_id AND run.task_id = link.task_id
           WHERE link.phase = 'linked'
             AND run.finished_at IS NOT NULL
             AND ($1::uuid IS NULL OR link.company_id = $1)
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
    .bind(company_id)
    .fetch_all(pool)
    .await
}

pub async fn reconcile_pending_completions(pool: &PgPool) -> Result<u32, sqlx::Error> {
    let pending = pending_completion_stamps(pool, None).await?;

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
pub fn start_correlation_reconciler(pool: PgPool) -> Option<tokio::task::JoinHandle<()>> {
    if !reconciler_enabled() {
        tracing::info!(
            target: "hsm_bead_correlation",
            "correlation reconciler disabled via HSM_BEAD_CORRELATION_RECONCILE=0"
        );
        return None;
    }
    // See `replanner`: the supervisor name comes from the wake target so the
    // two cannot disagree. This loop is the reason that matters — its
    // supervisor name is hyphenated while its module is not.
    const NAME: &str = super::work_wake::BEAD_CORRELATION.worker();
    Some(super::worker_supervisor::spawn_supervised_loop(
        NAME,
        move || {
            let pool = pool.clone();
            async move {
                loop {
                    match reconcile_pending_completions(&pool).await {
                        Ok(stamped) => {
                            super::worker_supervisor::heartbeat(NAME);
                            if stamped > 0 {
                                tracing::info!(
                                    target: "hsm_bead_correlation",
                                    "reconciler stamped {stamped} bead completion(s)"
                                );
                            }
                        }
                        Err(error) => {
                            super::worker_supervisor::tick_failed(
                                NAME,
                                "bead_correlation_reconcile_tick_failed",
                            );
                            tracing::warn!(
                                target: "hsm_bead_correlation",
                                "reconcile tick failed: {error}"
                            );
                        }
                    }
                    super::worker_supervisor::wait_for_work(NAME, RECONCILE_INTERVAL).await;
                }
            }
        },
    ))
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
            "/api/company/companies/:company_id/beads/projection-proofs",
            get(list_projection_proofs),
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
/// Reconciles only the company named in the path. This route previously discarded its path
/// company and swept every tenant, so one company's caller drove reconciliation for all of them;
/// the platform-wide sweep remains the background job's responsibility. Each candidate is stamped
/// in its own transaction, which is where the authority lock and the revalidated admission live —
/// one transaction spanning the whole batch would hold the company lock across an unbounded loop.
async fn post_reconcile(
    State(st): State<ConsoleState>,
    Path(company_id): Path<Uuid>,
    headers: HeaderMap,
    Extension(admission): Extension<super::http_api::VerifiedMutationAdmission>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let Some(ref pool) = st.company_db else {
        return Err(no_db());
    };
    admission.require_company(company_id)?;
    let pending = pending_completion_stamps(pool, Some(company_id))
        .await
        .map_err(internal)?;

    let mut stamped = 0u32;
    for row in pending {
        let mut tx = begin_correlation_transaction(pool, company_id)
            .await
            .map_err(internal)?;
        super::http_api::lock_mutation_authority_tx(
            &mut tx,
            company_id,
            super::work_package_governance::SCOPE_TASKS,
        )
        .await?;
        super::http_api::revalidate_mutation_admission_tx(
            &mut tx,
            &headers,
            &admission,
            super::work_package_governance::SCOPE_TASKS,
        )
        .await?;
        // Per-candidate stamping stays tolerant, exactly as the background sweep is: a single
        // unstampable correlation must not fail the whole batch. Authorization failures above are
        // deliberately not swallowed.
        match stamp_completion_tx(
            &mut tx,
            company_id,
            &row.bead_id,
            row.run_id,
            RECONCILER_ACTOR,
        )
        .await
        {
            Ok((_, created)) => {
                tx.commit().await.map_err(internal)?;
                if created {
                    stamped += 1;
                }
            }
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

/// hsm-i8b4: handler-owned admission. This used to resolve the principal in one
/// transaction, COMMIT it, and then hand `pool` to `link_bead_to_task`, which
/// acquired a second connection — while the central guard was still holding a
/// third plus the company advisory lock. Under a bounded pool that is the
/// starvation shape hsm-20f exists to remove. The lock, the revalidation and the
/// link now share one transaction, so the route can be registered handler-owned
/// and the guard hands its connection back before this runs.
async fn post_link(
    State(st): State<ConsoleState>,
    Path(company_id): Path<Uuid>,
    headers: HeaderMap,
    Extension(admission): Extension<super::http_api::VerifiedMutationAdmission>,
    Json(body): Json<LinkBody>,
) -> Result<(StatusCode, Json<Value>), (StatusCode, Json<Value>)> {
    let Some(ref pool) = st.company_db else {
        return Err(no_db());
    };
    let provenance = body.provenance.as_deref().unwrap_or("console").trim();
    let provenance = if provenance.is_empty() {
        "console"
    } else {
        provenance
    };

    let mut tx = pool.begin().await.map_err(internal)?;
    admission.require_company(company_id)?;
    super::http_api::lock_mutation_authority_tx(
        &mut tx,
        company_id,
        super::work_package_governance::SCOPE_TASKS,
    )
    .await?;
    super::http_api::revalidate_mutation_admission_tx(
        &mut tx,
        &headers,
        &admission,
        super::work_package_governance::SCOPE_TASKS,
    )
    .await?;
    let (actor, _auth) = resolve_principal_tx(
        &mut tx,
        company_id,
        &headers,
        body.actor.as_deref().unwrap_or(""),
        "operator",
    )
    .await?;
    let (row, created) = link_bead_to_task_tx(
        &mut tx,
        company_id,
        body.bead_id.trim(),
        body.task_id,
        provenance,
        &actor,
    )
    .await
    .map_err(correlation_error)?;
    tx.commit().await.map_err(internal)?;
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

/// hsm-i8b4: handler-owned admission, for the same reason as [`post_link`] —
/// the completion stamp must commit in the transaction that holds the authority
/// lock, not on a connection taken after that transaction was released.
async fn post_complete(
    State(st): State<ConsoleState>,
    Path(company_id): Path<Uuid>,
    headers: HeaderMap,
    Extension(admission): Extension<super::http_api::VerifiedMutationAdmission>,
    Json(body): Json<CompleteBody>,
) -> Result<(StatusCode, Json<Value>), (StatusCode, Json<Value>)> {
    let Some(ref pool) = st.company_db else {
        return Err(no_db());
    };
    let mut tx = pool.begin().await.map_err(internal)?;
    admission.require_company(company_id)?;
    super::http_api::lock_mutation_authority_tx(
        &mut tx,
        company_id,
        super::work_package_governance::SCOPE_TASKS,
    )
    .await?;
    super::http_api::revalidate_mutation_admission_tx(
        &mut tx,
        &headers,
        &admission,
        super::work_package_governance::SCOPE_TASKS,
    )
    .await?;
    let (actor, _auth) = resolve_principal_tx(
        &mut tx,
        company_id,
        &headers,
        body.actor.as_deref().unwrap_or(""),
        "operator",
    )
    .await?;
    set_tenant_context_tx(&mut tx, company_id)
        .await
        .map_err(|error| correlation_error(CorrelationError::from(error)))?;
    let (row, stamped) = stamp_completion_tx(
        &mut tx,
        company_id,
        body.bead_id.trim(),
        body.run_id,
        &actor,
    )
    .await
    .map_err(correlation_error)?;
    tx.commit().await.map_err(internal)?;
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
    #[serde(default)]
    limit: Option<i64>,
    #[serde(default)]
    offset: Option<i64>,
}

async fn list_correlations(
    State(st): State<ConsoleState>,
    Path(company_id): Path<Uuid>,
    Query(query): Query<ListQuery>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let Some(ref pool) = st.company_db else {
        return Err(no_db());
    };
    let limit = query.limit.unwrap_or(500).clamp(1, 500);
    let offset = query.offset.unwrap_or(0).clamp(0, 100_000);
    let rows: Vec<BeadCorrelation> = sqlx::query_as(
        r#"SELECT * FROM bead_task_correlations
           WHERE company_id = $1
             AND ($2::TEXT IS NULL OR bead_id = $2)
             AND ($3::UUID IS NULL OR task_id = $3)
           ORDER BY created_at DESC,id DESC
           LIMIT $4 OFFSET $5"#,
    )
    .bind(company_id)
    .bind(query.bead_id.as_deref())
    .bind(query.task_id)
    .bind(limit)
    .bind(offset)
    .fetch_all(pool)
    .await
    .map_err(internal)?;
    Ok(Json(
        json!({ "correlations": rows, "limit": limit, "offset": offset }),
    ))
}

#[derive(Debug, Deserialize)]
struct ProjectionProofQuery {
    #[serde(default)]
    limit: Option<i64>,
    #[serde(default)]
    cursor: Option<String>,
}

#[derive(Debug, Deserialize, Serialize)]
struct ProjectionProofCursor {
    version: u8,
    as_of: DateTime<Utc>,
    after_bead_id: String,
    after_task_id: Uuid,
    after_correlation_id: Uuid,
}

#[derive(Debug, Serialize, sqlx::FromRow)]
struct ProjectionProofRow {
    correlation_id: Uuid,
    bead_id: String,
    task_id: Uuid,
    provenance: String,
    linked_by: String,
    linked_at: DateTime<Utc>,
    evidence_id: Option<Uuid>,
    canonical_status: Option<String>,
    evidence_digest: Option<String>,
    source_revision: Option<String>,
    source_snapshot_digest: Option<String>,
    source_epoch_digest: Option<String>,
    evidence_captured_at: Option<DateTime<Utc>>,
    evidence_expires_at: Option<DateTime<Utc>>,
    evidence_recorded_at: Option<DateTime<Utc>>,
    evidence_state: String,
}

#[derive(Debug, sqlx::FromRow)]
struct ProjectionIntegrityRow {
    total_links: i64,
    distinct_beads: i64,
    current_evidence: i64,
    missing_evidence: i64,
    expired_evidence: i64,
    canonical_status_unknown_or_null: i64,
    malformed_source_or_evidence_digest: i64,
    source_revision_mismatch: i64,
    distinct_source_epochs: i64,
    expected_canonical_beads: Option<i64>,
    expected_linked_projections: Option<i64>,
    expected_source_revision: Option<String>,
}

fn projection_proof_bad_request(message: impl Into<String>) -> (StatusCode, Json<Value>) {
    (
        StatusCode::BAD_REQUEST,
        Json(json!({ "error": message.into() })),
    )
}

fn decode_projection_proof_cursor(
    value: &str,
) -> Result<ProjectionProofCursor, (StatusCode, Json<Value>)> {
    let bytes = base64::engine::general_purpose::URL_SAFE_NO_PAD
        .decode(value.trim())
        .map_err(|_| projection_proof_bad_request("invalid projection proof cursor"))?;
    let cursor: ProjectionProofCursor = serde_json::from_slice(&bytes)
        .map_err(|_| projection_proof_bad_request("invalid projection proof cursor"))?;
    if cursor.version != 1
        || cursor.after_bead_id.trim().is_empty()
        || cursor.after_bead_id.len() > 128
        || cursor.as_of > Utc::now() + chrono::Duration::minutes(5)
    {
        return Err(projection_proof_bad_request(
            "unsupported or invalid projection proof cursor",
        ));
    }
    Ok(cursor)
}

fn encode_projection_proof_cursor(cursor: &ProjectionProofCursor) -> Result<String, sqlx::Error> {
    let bytes = serde_json::to_vec(cursor).map_err(|error| {
        sqlx::Error::Protocol(format!("encode projection proof cursor: {error}"))
    })?;
    Ok(base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(bytes))
}

async fn list_projection_proofs(
    State(st): State<ConsoleState>,
    Path(company_id): Path<Uuid>,
    Query(query): Query<ProjectionProofQuery>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let Some(ref pool) = st.company_db else {
        return Err(no_db());
    };
    let limit = query.limit.unwrap_or(100);
    if !(1..=500).contains(&limit) {
        return Err(projection_proof_bad_request(
            "limit must be between 1 and 500",
        ));
    }
    let cursor = query
        .cursor
        .as_deref()
        .map(decode_projection_proof_cursor)
        .transpose()?;
    let after_bead_id = cursor.as_ref().map(|value| value.after_bead_id.as_str());
    let after_task_id = cursor.as_ref().map(|value| value.after_task_id);
    let after_correlation_id = cursor.as_ref().map(|value| value.after_correlation_id);

    let mut tx = begin_correlation_transaction(pool, company_id)
        .await
        .map_err(internal)?;
    let as_of = if let Some(cursor) = cursor.as_ref() {
        cursor.as_of
    } else {
        sqlx::query_scalar("SELECT clock_timestamp()")
            .fetch_one(&mut *tx)
            .await
            .map_err(internal)?
    };
    let integrity = sqlx::query_as::<_, ProjectionIntegrityRow>(
        r#"WITH latest_success AS (
             SELECT source_revision,
                    CASE WHEN summary->>'canonicalBeads' ~ '^[0-9]+$'
                         THEN (summary->>'canonicalBeads')::bigint END AS expected_canonical_beads,
                    CASE WHEN summary->>'linkedProjections' ~ '^[0-9]+$'
                         THEN (summary->>'linkedProjections')::bigint END AS expected_linked_projections
             FROM company_beads_projection_reconciliation_events
             WHERE company_id=$1 AND event_type='succeeded' AND created_at <= $2
             ORDER BY created_at DESC,id DESC LIMIT 1
           ), snapshot_links AS (
             SELECT correlation.bead_id,
                    evidence.id AS evidence_id,
                    evidence.canonical_status,
                    evidence.snapshot_digest,
                    evidence.source_revision,
                    evidence.expires_at,
                    substring(evidence.source_revision from 'beads-snapshot-sha256:([0-9a-f]{64})') AS source_snapshot_digest,
                    substring(evidence.source_revision from 'epoch-sha256:([0-9a-f]{64})') AS source_epoch_digest
             FROM bead_task_correlations correlation
             LEFT JOIN LATERAL (
               SELECT observed.id,observed.canonical_status,observed.snapshot_digest,
                      observed.source_revision,observed.expires_at
               FROM company_flywheel_bead_evidence observed
               WHERE observed.company_id=correlation.company_id
                 AND observed.bead_id=correlation.bead_id
                 AND observed.task_id=correlation.task_id
                 AND observed.created_at <= $2
               ORDER BY observed.captured_at DESC,observed.id DESC LIMIT 1
             ) evidence ON TRUE
             WHERE correlation.company_id=$1
               AND correlation.phase='linked'
               AND correlation.created_at <= $2
           )
           SELECT count(snapshot_links.bead_id) AS total_links,
                  count(DISTINCT snapshot_links.bead_id) AS distinct_beads,
                  count(*) FILTER (
                    WHERE evidence_id IS NOT NULL AND expires_at > $2
                  ) AS current_evidence,
                  count(*) FILTER (
                    WHERE snapshot_links.bead_id IS NOT NULL AND evidence_id IS NULL
                  ) AS missing_evidence,
                  count(*) FILTER (
                    WHERE evidence_id IS NOT NULL AND expires_at <= $2
                  ) AS expired_evidence,
                  count(*) FILTER (
                    WHERE snapshot_links.bead_id IS NOT NULL
                      AND (canonical_status IS NULL OR canonical_status='unknown')
                  ) AS canonical_status_unknown_or_null,
                  count(*) FILTER (
                    WHERE evidence_id IS NOT NULL AND (
                      snapshot_digest !~ '^[0-9a-f]{64}$'
                      OR source_snapshot_digest IS NULL
                      OR source_epoch_digest IS NULL
                    )
                  ) AS malformed_source_or_evidence_digest,
                  count(*) FILTER (
                    WHERE evidence_id IS NOT NULL
                      AND latest_success.source_revision IS NOT NULL
                      AND snapshot_links.source_revision <> latest_success.source_revision
                      -- Evidence written before the complete-snapshot watcher
                      -- stopped adding per-Bead timestamps remains valid when
                      -- its exact epoch prefix still matches. Current writers
                      -- persist the semantic epoch revision without a suffix.
                      AND snapshot_links.source_revision
                          NOT LIKE latest_success.source_revision || ';bead:%'
                  ) AS source_revision_mismatch,
                  count(DISTINCT (source_snapshot_digest,source_epoch_digest)) FILTER (
                    WHERE source_snapshot_digest IS NOT NULL AND source_epoch_digest IS NOT NULL
                  ) AS distinct_source_epochs,
                  latest_success.expected_canonical_beads,
                  latest_success.expected_linked_projections,
                  latest_success.source_revision AS expected_source_revision
           FROM (SELECT 1) anchor
           LEFT JOIN latest_success ON TRUE
           LEFT JOIN snapshot_links ON TRUE
           GROUP BY latest_success.expected_canonical_beads,
                    latest_success.expected_linked_projections,
                    latest_success.source_revision"#,
    )
    .bind(company_id)
    .bind(as_of)
    .fetch_one(&mut *tx)
    .await
    .map_err(internal)?;
    let mut proofs = sqlx::query_as::<_, ProjectionProofRow>(
        r#"SELECT correlation.id AS correlation_id,
                  correlation.bead_id,
                  correlation.task_id,
                  correlation.provenance,
                  correlation.created_by AS linked_by,
                  correlation.created_at AS linked_at,
                  evidence.id AS evidence_id,
                  evidence.canonical_status,
                  evidence.snapshot_digest AS evidence_digest,
                  evidence.source_revision,
                  substring(evidence.source_revision from 'beads-snapshot-sha256:([0-9a-f]{64})') AS source_snapshot_digest,
                  substring(evidence.source_revision from 'epoch-sha256:([0-9a-f]{64})') AS source_epoch_digest,
                  evidence.captured_at AS evidence_captured_at,
                  evidence.expires_at AS evidence_expires_at,
                  evidence.created_at AS evidence_recorded_at,
                  CASE
                    WHEN evidence.id IS NULL THEN 'missing'
                    WHEN evidence.expires_at <= $2 THEN 'expired'
                    ELSE 'current'
                  END AS evidence_state
           FROM bead_task_correlations correlation
           LEFT JOIN LATERAL (
             SELECT observed.id,observed.canonical_status,observed.snapshot_digest,
                    observed.source_revision,observed.captured_at,observed.expires_at,
                    observed.created_at
             FROM company_flywheel_bead_evidence observed
             WHERE observed.company_id=correlation.company_id
               AND observed.bead_id=correlation.bead_id
               AND observed.task_id=correlation.task_id
               AND observed.created_at <= $2
             ORDER BY observed.captured_at DESC,observed.id DESC
             LIMIT 1
           ) evidence ON TRUE
           WHERE correlation.company_id=$1
             AND correlation.phase='linked'
             AND correlation.created_at <= $2
             AND (
               $3::text IS NULL
               OR (correlation.bead_id,correlation.task_id,correlation.id)
                  > ($3,$4::uuid,$5::uuid)
             )
           ORDER BY correlation.bead_id ASC,correlation.task_id ASC,correlation.id ASC
           LIMIT $6"#,
    )
    .bind(company_id)
    .bind(as_of)
    .bind(after_bead_id)
    .bind(after_task_id)
    .bind(after_correlation_id)
    .bind(limit + 1)
    .fetch_all(&mut *tx)
    .await
    .map_err(internal)?;
    tx.commit().await.map_err(internal)?;

    let has_more = proofs.len() > limit as usize;
    if has_more {
        proofs.truncate(limit as usize);
    }
    let next_cursor = if has_more {
        let last = proofs.last().expect("non-empty page when has_more");
        Some(
            encode_projection_proof_cursor(&ProjectionProofCursor {
                version: 1,
                as_of,
                after_bead_id: last.bead_id.clone(),
                after_task_id: last.task_id,
                after_correlation_id: last.correlation_id,
            })
            .map_err(internal)?,
        )
    } else {
        None
    };
    let returned = proofs.len();
    let mixed_source_epochs = integrity.distinct_source_epochs > 1;
    let expected_counts_match = integrity.expected_canonical_beads
        == Some(integrity.distinct_beads)
        && integrity.expected_linked_projections == Some(integrity.total_links);
    let zero_drift = expected_counts_match
        && integrity.missing_evidence == 0
        && integrity.expired_evidence == 0
        && integrity.canonical_status_unknown_or_null == 0
        && integrity.malformed_source_or_evidence_digest == 0
        && integrity.source_revision_mismatch == 0
        && !mixed_source_epochs
        && (integrity.total_links == 0 || integrity.distinct_source_epochs == 1);
    Ok(Json(json!({
        "schema":"hsm.beads_projection.proof_page.v1",
        "company_id":company_id,
        "snapshot_as_of":as_of,
        "cursor_version":1,
        "page_size":limit,
        "returned":returned,
        "total_links":integrity.total_links,
        "has_more":has_more,
        "complete":!has_more,
        "next_cursor":next_cursor,
        "integrity":{
            "distinct_beads":integrity.distinct_beads,
            "current_evidence":integrity.current_evidence,
            "missing_evidence":integrity.missing_evidence,
            "expired_evidence":integrity.expired_evidence,
            "canonical_status_unknown_or_null":integrity.canonical_status_unknown_or_null,
            "malformed_source_or_evidence_digest":integrity.malformed_source_or_evidence_digest,
            "source_revision_mismatch":integrity.source_revision_mismatch,
            "distinct_source_epochs":integrity.distinct_source_epochs,
            "mixed_source_epochs":mixed_source_epochs,
            "expected_canonical_beads":integrity.expected_canonical_beads,
            "expected_linked_projections":integrity.expected_linked_projections,
            "expected_source_revision":integrity.expected_source_revision,
            "expected_counts_match":expected_counts_match,
            "zero_drift":zero_drift,
        },
        "zero_drift":zero_drift,
        "proofs":proofs,
    })))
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

    async fn mutation_auth(
        pool: &PgPool,
        company_id: Uuid,
    ) -> (
        HeaderMap,
        Extension<super::super::http_api::VerifiedMutationAdmission>,
    ) {
        let bootstrap =
            super::super::work_package_api::bootstrap_owner_principal(pool, company_id, true)
                .await
                .expect("bootstrap correlation owner");
        let mut headers = HeaderMap::new();
        headers.insert(
            super::super::work_package_governance::PRINCIPAL_TOKEN_HEADER,
            bootstrap["principal_token"]
                .as_str()
                .expect("bootstrap token")
                .parse()
                .expect("principal header"),
        );
        (
            headers,
            Extension(super::super::http_api::VerifiedMutationAdmission {
                company_id,
                actor: "owner".to_string(),
                platform_authority: false,
            }),
        )
    }

    fn console_state(pool: &PgPool) -> ConsoleState {
        ConsoleState::new(
            std::path::PathBuf::from("/tmp/bead-correlation"),
            Some(pool.clone()),
        )
    }

    /// Seeds one company that has exactly one reconcilable correlation.
    async fn seed_reconcilable(pool: &PgPool, bead_id: &str) -> Uuid {
        let company_id = company(pool).await;
        let task_id = task(pool, company_id).await;
        link_bead_to_task(pool, company_id, bead_id, task_id, "test", "alice")
            .await
            .expect("link");
        finished_run(pool, company_id, task_id, "success").await;
        company_id
    }

    async fn completed_count(pool: &PgPool, company_id: Uuid) -> i64 {
        sqlx::query_scalar(
            r#"SELECT COUNT(*) FROM bead_task_correlations
               WHERE company_id = $1 AND phase = 'completed'"#,
        )
        .bind(company_id)
        .fetch_one(pool)
        .await
        .expect("completed count")
    }

    /// The route is company-scoped in its path but used to discard that company and sweep every
    /// tenant, so one company's caller reconciled all of them.
    #[sqlx::test(migrations = "./migrations")]
    async fn http_reconcile_settles_only_the_path_company(pool: PgPool) {
        let mine = seed_reconcilable(&pool, "hsm-test-mine").await;
        let other = seed_reconcilable(&pool, "hsm-test-other").await;
        let (headers, admission) = mutation_auth(&pool, mine).await;

        let Json(response) =
            post_reconcile(State(console_state(&pool)), Path(mine), headers, admission)
                .await
                .expect("admitted reconcile");

        assert_eq!(response["stamped"], json!(1));
        assert_eq!(completed_count(&pool, mine).await, 1);
        assert_eq!(
            completed_count(&pool, other).await,
            0,
            "another tenant's correlations must not be reconciled by this company's caller"
        );

        // The platform-wide sweep still covers every tenant.
        let swept = reconcile_pending_completions(&pool).await.expect("sweep");
        assert_eq!(swept, 1);
        assert_eq!(completed_count(&pool, other).await, 1);
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn http_reconcile_rejects_admission_bound_to_another_company(pool: PgPool) {
        let target = seed_reconcilable(&pool, "hsm-test-target").await;
        let intruder = seed_reconcilable(&pool, "hsm-test-intruder").await;
        let (headers, admission) = mutation_auth(&pool, intruder).await;

        let (status, Json(error)) = post_reconcile(
            State(console_state(&pool)),
            Path(target),
            headers,
            admission,
        )
        .await
        .expect_err("cross-company reconcile must be refused");

        assert_eq!(status, StatusCode::FORBIDDEN);
        assert_eq!(
            error["error"],
            json!("mutation target belongs to a different company")
        );
        assert_eq!(completed_count(&pool, target).await, 0);
        assert_eq!(completed_count(&pool, intruder).await, 0);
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
    async fn correlation_list_paginates_without_dropping_links(pool: PgPool) {
        let company_id = company(&pool).await;
        for bead_id in ["hsm-page-a", "hsm-page-b", "hsm-page-c"] {
            let task_id = task(&pool, company_id).await;
            link_bead_to_task(&pool, company_id, bead_id, task_id, "test", "alice")
                .await
                .expect("link");
        }
        let state = ConsoleState::new(
            std::path::PathBuf::from("/tmp/hsm-correlation-pagination"),
            Some(pool),
        );
        let list = |limit, offset| {
            list_correlations(
                State(state.clone()),
                Path(company_id),
                Query(ListQuery {
                    bead_id: None,
                    task_id: None,
                    limit: Some(limit),
                    offset: Some(offset),
                }),
            )
        };
        let all = list(3, 0).await.expect("all links");
        let first = list(1, 0).await.expect("first page");
        let second = list(1, 1).await.expect("second page");
        assert_eq!(first.0["correlations"][0], all.0["correlations"][0]);
        assert_eq!(second.0["correlations"][0], all.0["correlations"][1]);
        assert_eq!(second.0["limit"], 1);
        assert_eq!(second.0["offset"], 1);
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
        let _ = link_bead_to_task(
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
        assert!(
            after
                .finished_runs_without_stamp
                .iter()
                .all(|v| v["bead_id"].as_str() != Some("hsm-orphan-run"))
        );
        assert!(
            after
                .linked_without_completion
                .iter()
                .all(|v| v["bead_id"].as_str() != Some("hsm-orphan-run"))
        );
    }

    #[test]
    fn projection_proof_cursor_is_opaque_versioned_and_round_trips() {
        let cursor = ProjectionProofCursor {
            version: 1,
            as_of: Utc::now(),
            after_bead_id: "hsm-proof-cursor".into(),
            after_task_id: Uuid::new_v4(),
            after_correlation_id: Uuid::new_v4(),
        };
        let encoded = encode_projection_proof_cursor(&cursor).expect("encode cursor");
        assert!(!encoded.contains("hsm-proof-cursor"));
        let decoded = decode_projection_proof_cursor(&encoded).expect("decode cursor");
        assert_eq!(decoded.version, cursor.version);
        assert_eq!(decoded.as_of, cursor.as_of);
        assert_eq!(decoded.after_bead_id, cursor.after_bead_id);
        assert_eq!(decoded.after_task_id, cursor.after_task_id);
        assert_eq!(decoded.after_correlation_id, cursor.after_correlation_id);
        assert!(decode_projection_proof_cursor("not-a-cursor").is_err());
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn projection_proofs_are_tenant_scoped_and_snapshot_paginated(pool: PgPool) {
        let company_id = company(&pool).await;
        let task_a = task(&pool, company_id).await;
        let task_b = task(&pool, company_id).await;
        let (link_a, _) = link_bead_to_task(
            &pool,
            company_id,
            "hsm-proof-a",
            task_a,
            "canonical_br_bv_opener",
            "owner",
        )
        .await
        .expect("link a");
        let (link_b, _) = link_bead_to_task(
            &pool,
            company_id,
            "hsm-proof-b",
            task_b,
            "canonical_br_bv_opener",
            "owner",
        )
        .await
        .expect("link b");
        let other_company_id = company(&pool).await;
        let other_task_id = task(&pool, other_company_id).await;
        link_bead_to_task(
            &pool,
            other_company_id,
            "hsm-proof-foreign",
            other_task_id,
            "canonical_br_bv_opener",
            "owner",
        )
        .await
        .expect("foreign link");
        let source_snapshot_digest = "a".repeat(64);
        let source_epoch_digest = "b".repeat(64);
        let source_revision = format!(
            "beads-snapshot-sha256:{source_snapshot_digest};epoch-sha256:{source_epoch_digest}"
        );
        let evidence_source_revision = source_revision.clone();
        let legacy_evidence_source_revision =
            format!("{source_revision};bead:2026-07-30T12:00:00Z");
        sqlx::query(
            r#"INSERT INTO company_flywheel_bead_evidence
               (company_id,bead_id,task_id,canonical_status,snapshot_digest,captured_at,
                expires_at,gate_summary,capacity_summary,source_revision,recorded_by,receipt_id)
               VALUES($1,'hsm-proof-a',$2,'in_progress',$3,now(),now()+interval '1 hour',
                      '{}'::jsonb,'{}'::jsonb,$4,'test',$5)"#,
        )
        .bind(company_id)
        .bind(task_a)
        .bind("c".repeat(64))
        .bind(&legacy_evidence_source_revision)
        .bind(link_a.receipt_id.expect("link receipt"))
        .execute(&pool)
        .await
        .expect("evidence");
        sqlx::query(
            r#"INSERT INTO company_beads_projection_reconciliation_events
               (company_id,reconciliation_id,event_type,source_revision,summary)
               VALUES($1,$2,'succeeded',$3,
                      '{"canonicalBeads":2,"linkedProjections":2,"unresolvedProjectionDrift":0}'::jsonb)"#,
        )
        .bind(company_id)
        .bind(Uuid::new_v4())
        .bind(&source_revision)
        .execute(&pool)
        .await
        .expect("successful reconciliation evidence");

        let state = ConsoleState::new(
            std::path::PathBuf::from("/tmp/hsm-projection-proofs"),
            Some(pool.clone()),
        );
        let first = list_projection_proofs(
            State(state.clone()),
            Path(company_id),
            Query(ProjectionProofQuery {
                limit: Some(1),
                cursor: None,
            }),
        )
        .await
        .expect("first page")
        .0;
        assert_eq!(first["total_links"], 2);
        assert_eq!(first["company_id"], company_id.to_string());
        assert_eq!(first["returned"], 1);
        assert_eq!(first["has_more"], true);
        assert_eq!(first["complete"], false);
        assert_eq!(first["proofs"][0]["bead_id"], "hsm-proof-a");
        assert_eq!(first["proofs"][0]["canonical_status"], "in_progress");
        assert_eq!(first["proofs"][0]["evidence_state"], "current");
        assert_eq!(first["integrity"]["distinct_beads"], 2);
        assert_eq!(first["integrity"]["current_evidence"], 1);
        assert_eq!(first["integrity"]["missing_evidence"], 1);
        assert_eq!(first["integrity"]["canonical_status_unknown_or_null"], 1);
        assert_eq!(first["integrity"]["expected_counts_match"], true);
        assert_eq!(first["integrity"]["mixed_source_epochs"], false);
        assert_eq!(first["zero_drift"], false);
        assert_eq!(
            first["proofs"][0]["source_snapshot_digest"],
            source_snapshot_digest
        );
        assert_eq!(
            first["proofs"][0]["source_epoch_digest"],
            source_epoch_digest
        );

        sqlx::query(
            r#"INSERT INTO company_flywheel_bead_evidence
               (company_id,bead_id,task_id,canonical_status,snapshot_digest,captured_at,
                expires_at,gate_summary,capacity_summary,source_revision,recorded_by,receipt_id)
               VALUES($1,'hsm-proof-b',$2,'closed',$3,now(),now()+interval '1 hour',
                      '{}'::jsonb,'{}'::jsonb,$4,'test',$5)"#,
        )
        .bind(company_id)
        .bind(task_b)
        .bind("d".repeat(64))
        .bind(&evidence_source_revision)
        .bind(link_b.receipt_id.expect("link receipt"))
        .execute(&pool)
        .await
        .expect("later evidence");

        let second = list_projection_proofs(
            State(state.clone()),
            Path(company_id),
            Query(ProjectionProofQuery {
                limit: Some(1),
                cursor: Some(first["next_cursor"].as_str().expect("next cursor").into()),
            }),
        )
        .await
        .expect("second page")
        .0;
        assert_eq!(second["snapshot_as_of"], first["snapshot_as_of"]);
        assert_eq!(second["total_links"], 2);
        assert_eq!(second["integrity"], first["integrity"]);
        assert_eq!(second["zero_drift"], false);
        assert_eq!(second["returned"], 1);
        assert_eq!(second["has_more"], false);
        assert_eq!(second["complete"], true);
        assert!(second["next_cursor"].is_null());
        assert_eq!(second["proofs"][0]["bead_id"], "hsm-proof-b");
        assert_eq!(second["proofs"][0]["evidence_state"], "missing");
        assert!(second["proofs"][0]["canonical_status"].is_null());

        let converged = list_projection_proofs(
            State(state),
            Path(company_id),
            Query(ProjectionProofQuery {
                limit: Some(500),
                cursor: None,
            }),
        )
        .await
        .expect("converged scan")
        .0;
        assert_eq!(converged["integrity"]["current_evidence"], 2);
        assert_eq!(converged["integrity"]["missing_evidence"], 0);
        assert_eq!(
            converged["integrity"]["canonical_status_unknown_or_null"],
            0
        );
        assert_eq!(converged["integrity"]["distinct_source_epochs"], 1);
        assert_eq!(converged["zero_drift"], true);
        assert!(
            converged["proofs"]
                .as_array()
                .expect("proofs")
                .iter()
                .all(|proof| proof["bead_id"] != "hsm-proof-foreign")
        );
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn reconciler_can_stamp_one_completion_without_broader_runtime_completion_authority(
        pool: PgPool,
    ) {
        let privileges: (bool, bool, bool) = sqlx::query_as(
            r#"SELECT
                   has_function_privilege(
                       'hsm_company_reconciler',
                       'public.company_runtime_stamp_bead_completion(uuid,text,uuid,text)',
                       'EXECUTE'
                   ),
                   has_function_privilege(
                       'hsm_company_reconciler',
                       'public.company_runtime_stamp_linked_successes(uuid,uuid,uuid,text)',
                       'EXECUTE'
                   ),
                   has_function_privilege(
                       'hsm_company_readonly',
                       'public.company_runtime_stamp_bead_completion(uuid,text,uuid,text)',
                       'EXECUTE'
                   )"#,
        )
        .fetch_one(&pool)
        .await
        .unwrap();

        assert_eq!(
            privileges,
            (true, false, false),
            "the reconciler gets only the single-row completion procedure; bulk runtime stamping and readonly execution remain denied",
        );
    }
}
