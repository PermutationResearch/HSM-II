//! Durable record and receipts for model-facing background jobs (bead
//! `hsm-runtime-parity-sagent-5pxt.2`).
//!
//! `company_os_background_jobs` is the ledger the `background_job` tool
//! writes; the running work is in-process detached tool work keyed by the
//! run's session id and the job's call id (`bg-<job id>`), so the row and the
//! live host agree on one join key. Every state transition writes one
//! `governance_events` row with `origin='system'`: this module is reachable
//! only from the governed tool after registry admission, so trusted receipts
//! opt in explicitly like the agent-channel receipts do.
//!
//! Jobs do not survive a server restart: a row still `scheduled` or `running`
//! whose owner lease expired is reconciled from an exact landing event when
//! available, or to `lost` when the execution outcome is uncertain; jobs are
//! never re-run.

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sqlx::{types::Json as SqlxJson, PgPool, Postgres, Transaction};
use std::sync::OnceLock;
use uuid::Uuid;

/// Running plus scheduled jobs one run may hold at once.
pub const MAX_ACTIVE_JOBS_PER_RUN: i64 = 16;
/// Longest a job may be deferred.
pub const MAX_DELAY_SECS: i64 = 86_400;
/// The lease covers both deferred waits and execution. Work must stop if renewal fails.
pub const OWNER_LEASE_SECS: i64 = 90;
pub const OWNER_HEARTBEAT_SECS: u64 = 20;

fn owner_instance_id() -> Uuid {
    static OWNER: OnceLock<Uuid> = OnceLock::new();
    *OWNER.get_or_init(Uuid::new_v4)
}

/// States in which a job still has (or expects) live work.
pub const ACTIVE_STATES: &[&str] = &[
    BackgroundJobState::Scheduled.as_str(),
    BackgroundJobState::Running.as_str(),
];

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize, sqlx::Type)]
#[serde(rename_all = "lowercase")]
#[sqlx(type_name = "text", rename_all = "lowercase")]
pub enum BackgroundJobState {
    Scheduled,
    Running,
    Landed,
    Failed,
    Cancelled,
    Lost,
}

impl BackgroundJobState {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Scheduled => "scheduled",
            Self::Running => "running",
            Self::Landed => "landed",
            Self::Failed => "failed",
            Self::Cancelled => "cancelled",
            Self::Lost => "lost",
        }
    }

    pub fn parse(raw: &str) -> Option<Self> {
        Some(match raw {
            "scheduled" => Self::Scheduled,
            "running" => Self::Running,
            "landed" => Self::Landed,
            "failed" => Self::Failed,
            "cancelled" => Self::Cancelled,
            "lost" => Self::Lost,
            _ => return None,
        })
    }
}

impl std::fmt::Display for BackgroundJobState {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(self.as_str())
    }
}

/// The detached-work call id a job lands on.
#[must_use]
pub fn call_id_for(job_id: Uuid) -> String {
    format!("bg-{job_id}")
}

/// Recovers the job id from a job call id.
#[must_use]
pub fn job_id_from_call_id(call_id: &str) -> Option<Uuid> {
    call_id
        .strip_prefix("bg-")
        .and_then(|raw| Uuid::parse_str(raw).ok())
}

#[derive(Clone, Debug, Serialize, sqlx::FromRow)]
pub struct BackgroundJobRow {
    pub id: Uuid,
    pub company_id: Uuid,
    pub run_id: Uuid,
    pub task_id: Option<Uuid>,
    pub session_id: String,
    pub call_id: String,
    pub tool_name: String,
    pub arguments: SqlxJson<Value>,
    pub requested_by: String,
    pub deliver_at: DateTime<Utc>,
    pub state: BackgroundJobState,
    pub result: Option<SqlxJson<Value>>,
    pub error_code: Option<String>,
    pub receipt_event_id: Option<Uuid>,
    pub owner_instance_id: Option<Uuid>,
    pub lease_expires_at: Option<DateTime<Utc>>,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

impl BackgroundJobRow {
    /// Bounded, model-visible projection of the row.
    #[must_use]
    pub fn model_view(&self) -> Value {
        json!({
            "job_id": self.id,
            "call_id": self.call_id,
            "tool": self.tool_name,
            "state": self.state,
            "deliver_at": self.deliver_at.to_rfc3339(),
            "error_code": self.error_code,
            "created_at": self.created_at.to_rfc3339(),
            "updated_at": self.updated_at.to_rfc3339(),
        })
    }
}

/// A job to record before its work is spawned.
#[derive(Clone, Debug)]
pub struct NewBackgroundJob {
    pub company_id: Uuid,
    pub run_id: Uuid,
    pub task_id: Option<Uuid>,
    pub session_id: String,
    pub tool_name: String,
    pub arguments: Value,
    pub requested_by: String,
    pub deliver_at: DateTime<Utc>,
}

#[derive(Debug, thiserror::Error)]
pub enum BackgroundJobError {
    #[error("run already holds {active} active background jobs; the limit is {limit}")]
    TooManyActiveJobs { active: i64, limit: i64 },
    #[error("background job database error: {0}")]
    Database(#[from] sqlx::Error),
}

async fn insert_receipt_tx(
    tx: &mut Transaction<'_, Postgres>,
    company_id: Uuid,
    actor: &str,
    action: &str,
    job_id: Uuid,
    payload: Value,
) -> Result<Uuid, sqlx::Error> {
    super::system_receipts::insert_tx(
        tx,
        company_id,
        actor,
        action,
        "background_job",
        &job_id.to_string(),
        payload,
        "info",
    )
    .await
}

async fn active_count_tx(
    tx: &mut Transaction<'_, Postgres>,
    company_id: Uuid,
    run_id: Uuid,
) -> Result<i64, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT COUNT(*) FROM company_os_background_jobs
          WHERE company_id=$1 AND run_id=$2 AND state = ANY($3)",
    )
    .bind(company_id)
    .bind(run_id)
    .bind(ACTIVE_STATES)
    .fetch_one(&mut **tx)
    .await
}

/// Records a job (state `scheduled` when deferred, else `running`) with its
/// creation receipt, refusing when the run already holds the maximum.
pub async fn create(
    pool: &PgPool,
    job: NewBackgroundJob,
) -> Result<BackgroundJobRow, BackgroundJobError> {
    let mut tx = company_os_core::database::begin_tenant_transaction(pool, job.company_id).await?;
    super::run_execution_events::ensure_append_allowed_tx(
        &mut tx,
        job.run_id,
        job.company_id,
        job.task_id,
    )
    .await?;
    let admitted: bool = sqlx::query_scalar(
        "SELECT status='running' AND cancel_requested_at IS NULL FROM agent_runs WHERE company_id=$1 AND id=$2",
    ).bind(job.company_id).bind(job.run_id).fetch_one(&mut *tx).await?;
    if !admitted {
        return Err(
            sqlx::Error::Protocol("background job parent is no longer running".into()).into(),
        );
    }
    // Serialize count+insert across workers without relying on process RAM.
    sqlx::query("SELECT pg_advisory_xact_lock(hashtextextended($1, 87))")
        .bind(format!("background-jobs:{}:{}", job.company_id, job.run_id))
        .execute(&mut *tx)
        .await?;
    let active = active_count_tx(&mut tx, job.company_id, job.run_id).await?;
    if active >= MAX_ACTIVE_JOBS_PER_RUN {
        return Err(BackgroundJobError::TooManyActiveJobs {
            active,
            limit: MAX_ACTIVE_JOBS_PER_RUN,
        });
    }
    let id = Uuid::new_v4();
    let state = if job.deliver_at > Utc::now() {
        BackgroundJobState::Scheduled
    } else {
        BackgroundJobState::Running
    };
    let row: BackgroundJobRow = sqlx::query_as(
        r#"INSERT INTO company_os_background_jobs
             (id, company_id, run_id, task_id, session_id, call_id, tool_name, arguments,
              requested_by, deliver_at, state, owner_instance_id, lease_expires_at)
           VALUES ($1,$2,$3,$4,$5,$6,$7,$8,$9,$10,$11,$12,clock_timestamp()+make_interval(secs=>$13))
           RETURNING *"#,
    )
    .bind(id)
    .bind(job.company_id)
    .bind(job.run_id)
    .bind(job.task_id)
    .bind(&job.session_id)
    .bind(call_id_for(id))
    .bind(&job.tool_name)
    .bind(SqlxJson(job.arguments.clone()))
    .bind(&job.requested_by)
    .bind(job.deliver_at)
    .bind(state.as_str())
    .bind(owner_instance_id())
    .bind(OWNER_LEASE_SECS as f64)
    .fetch_one(&mut *tx)
    .await?;
    let receipt = insert_receipt_tx(
        &mut tx,
        job.company_id,
        &job.requested_by,
        "background_job.created",
        id,
        json!({
            "run_id": job.run_id,
            "task_id": job.task_id,
            "call_id": row.call_id,
            "tool": job.tool_name,
            "state": state,
            "deliver_at": job.deliver_at.to_rfc3339(),
        }),
    )
    .await?;
    let row: BackgroundJobRow = sqlx::query_as(
        "UPDATE company_os_background_jobs SET receipt_event_id=$3 WHERE company_id=$1 AND id=$2 RETURNING *",
    )
    .bind(job.company_id)
    .bind(id)
    .bind(receipt)
    .fetch_one(&mut *tx)
    .await?;
    tx.commit().await?;
    Ok(row)
}

/// Moves an active job to `state`, recording the transition. Returns `None`
/// when the job is unknown or already terminal, so a late landing after a
/// cancel never rewrites the cancel.
pub async fn transition(
    pool: &PgPool,
    company_id: Uuid,
    job_id: Uuid,
    state: BackgroundJobState,
    result: Option<Value>,
    error_code: Option<&str>,
    actor: &str,
) -> Result<Option<BackgroundJobRow>, BackgroundJobError> {
    transition_inner(
        pool, company_id, job_id, state, result, error_code, actor, None,
    )
    .await
}

/// Commit the durable job result and exact detached landing together. A crash
/// after this transaction cannot leave a completed job without its delivery.
pub async fn complete(
    pool: &PgPool,
    company_id: Uuid,
    job_id: Uuid,
    state: BackgroundJobState,
    result: Value,
    error_code: Option<&str>,
    actor: &str,
    execution: &hsm_agent_tools::ToolExecution,
) -> Result<Option<BackgroundJobRow>, BackgroundJobError> {
    if !matches!(
        state,
        BackgroundJobState::Landed | BackgroundJobState::Failed
    ) {
        return Err(sqlx::Error::Protocol("background completion must be terminal".into()).into());
    }
    transition_inner(
        pool,
        company_id,
        job_id,
        state,
        Some(result),
        error_code,
        actor,
        Some(execution),
    )
    .await
}

async fn transition_inner(
    pool: &PgPool,
    company_id: Uuid,
    job_id: Uuid,
    state: BackgroundJobState,
    result: Option<Value>,
    error_code: Option<&str>,
    actor: &str,
    execution: Option<&hsm_agent_tools::ToolExecution>,
) -> Result<Option<BackgroundJobRow>, BackgroundJobError> {
    let mut tx = company_os_core::database::begin_tenant_transaction(pool, company_id).await?;
    let scope: Option<(Uuid, Option<Uuid>)> = sqlx::query_as(
        "SELECT run_id,task_id FROM company_os_background_jobs WHERE company_id=$1 AND id=$2",
    )
    .bind(company_id)
    .bind(job_id)
    .fetch_optional(&mut *tx)
    .await?;
    let Some((run_id, task_id)) = scope else {
        return Ok(None);
    };
    super::run_execution_events::ensure_append_allowed_tx(&mut tx, run_id, company_id, task_id)
        .await?;
    let Some(row) = sqlx::query_as::<_, BackgroundJobRow>(
        r#"UPDATE company_os_background_jobs
              SET state=$3, result=$4, error_code=$5, updated_at=clock_timestamp()
            WHERE company_id=$1 AND id=$2 AND state = ANY($6)
              AND ($3='cancelled' OR (owner_instance_id=$7 AND lease_expires_at>clock_timestamp()))
            RETURNING *"#,
    )
    .bind(company_id)
    .bind(job_id)
    .bind(state.as_str())
    .bind(result.clone().map(SqlxJson))
    .bind(error_code)
    .bind(ACTIVE_STATES)
    .bind(owner_instance_id())
    .fetch_optional(&mut *tx)
    .await?
    else {
        // A lost commit acknowledgement can make a successful completion look
        // failed. Retry the receipt against the existing exact terminal row,
        // never replace it or report a new uncertain result.
        if let Some(execution) = execution {
            let existing: Option<BackgroundJobRow> = sqlx::query_as(
                "SELECT * FROM company_os_background_jobs WHERE company_id=$1 AND id=$2",
            )
            .bind(company_id)
            .bind(job_id)
            .fetch_optional(&mut *tx)
            .await?;
            if let Some(existing) = existing {
                if existing.state == state
                    && existing.owner_instance_id == Some(owner_instance_id())
                    && existing.result.as_ref().map(|value| &value.0) == result.as_ref()
                    && existing.error_code.as_deref() == error_code
                {
                    super::detached_work::persist_landing_tx(
                        &mut tx,
                        company_id,
                        existing.run_id,
                        existing.task_id,
                        &hsm_agent_transport::LandedResult {
                            session_id: existing.session_id.clone(),
                            call_id: existing.call_id.clone(),
                            turn: 0,
                            tool_name: existing.tool_name.clone(),
                            result: execution.clone(),
                        },
                    )
                    .await?;
                    tx.commit().await?;
                    return Ok(Some(existing));
                }
            }
        }
        return Ok(None);
    };
    insert_receipt_tx(
        &mut tx,
        company_id,
        actor,
        &format!("background_job.{}", state.as_str()),
        job_id,
        json!({
            "run_id": row.run_id,
            "call_id": row.call_id,
            "tool": row.tool_name,
            "state": state,
            "error_code": error_code,
            "result_bytes": row.result.as_ref().map(|r| r.0.to_string().len()),
        }),
    )
    .await?;
    if let Some(execution) = execution {
        super::detached_work::persist_landing_tx(
            &mut tx,
            company_id,
            row.run_id,
            row.task_id,
            &hsm_agent_transport::LandedResult {
                session_id: row.session_id.clone(),
                call_id: row.call_id.clone(),
                turn: 0,
                tool_name: row.tool_name.clone(),
                result: execution.clone(),
            },
        )
        .await?;
    }
    tx.commit().await?;
    Ok(Some(row))
}

/// Extend only this instance's still-live ownership. Expired leases cannot be
/// resurrected, even when a delayed heartbeat arrives before the reconciler.
pub async fn renew_owner_lease(
    pool: &PgPool,
    company_id: Uuid,
    job_id: Uuid,
) -> Result<bool, BackgroundJobError> {
    let mut tx = company_os_core::database::begin_tenant_transaction(pool, company_id).await?;
    let renewed = sqlx::query(
        "UPDATE company_os_background_jobs SET lease_expires_at=clock_timestamp()+make_interval(secs=>$4)
         WHERE company_id=$1 AND id=$2 AND owner_instance_id=$3 AND lease_expires_at>clock_timestamp()
           AND state = ANY($5)
           AND EXISTS(SELECT 1 FROM agent_runs parent WHERE parent.company_id=$1
             AND parent.id=company_os_background_jobs.run_id AND parent.cancel_requested_at IS NULL
             AND parent.status NOT IN ('cancelled','canceled'))",
    ).bind(company_id).bind(job_id).bind(owner_instance_id()).bind(OWNER_LEASE_SECS as f64)
        .bind(ACTIVE_STATES).execute(&mut *tx).await?.rows_affected()==1;
    tx.commit().await?;
    Ok(renewed)
}

/// Every job of the run, newest first.
pub async fn list_for_run(
    pool: &PgPool,
    company_id: Uuid,
    run_id: Uuid,
    limit: i64,
) -> Result<Vec<BackgroundJobRow>, BackgroundJobError> {
    let mut tx = company_os_core::database::begin_tenant_transaction(pool, company_id).await?;
    let rows = sqlx::query_as(
        "SELECT * FROM company_os_background_jobs
          WHERE company_id=$1 AND run_id=$2
          ORDER BY created_at DESC LIMIT $3",
    )
    .bind(company_id)
    .bind(run_id)
    .bind(limit.clamp(1, 200))
    .fetch_all(&mut *tx)
    .await?;
    tx.commit().await?;
    Ok(rows)
}

/// One job by id, scoped to its run.
pub async fn get_for_run(
    pool: &PgPool,
    company_id: Uuid,
    run_id: Uuid,
    job_id: Uuid,
) -> Result<Option<BackgroundJobRow>, BackgroundJobError> {
    let mut tx = company_os_core::database::begin_tenant_transaction(pool, company_id).await?;
    let row = sqlx::query_as(
        "SELECT * FROM company_os_background_jobs WHERE company_id=$1 AND run_id=$2 AND id=$3",
    )
    .bind(company_id)
    .bind(run_id)
    .bind(job_id)
    .fetch_optional(&mut *tx)
    .await?;
    tx.commit().await?;
    Ok(row)
}

/// Marks every active job of a run `cancelled` inside the caller's
/// transaction (the runtime-control cancel path), with one receipt per job.
pub async fn cancel_run_jobs_tx(
    tx: &mut Transaction<'_, Postgres>,
    company_id: Uuid,
    run_id: Uuid,
    actor: &str,
) -> Result<u64, sqlx::Error> {
    let rows: Vec<BackgroundJobRow> = sqlx::query_as(
        r#"UPDATE company_os_background_jobs
              SET state='cancelled', error_code='run_cancelled', updated_at=clock_timestamp()
            WHERE company_id=$1 AND run_id=$2 AND state = ANY($3)
            RETURNING *"#,
    )
    .bind(company_id)
    .bind(run_id)
    .bind(ACTIVE_STATES)
    .fetch_all(&mut **tx)
    .await?;
    for row in &rows {
        insert_receipt_tx(
            tx,
            company_id,
            actor,
            "background_job.cancelled",
            row.id,
            json!({
                "run_id": run_id,
                "call_id": row.call_id,
                "tool": row.tool_name,
                "error_code": "run_cancelled",
            }),
        )
        .await?;
    }
    Ok(rows.len() as u64)
}

pub fn owner_lost_execution() -> hsm_agent_tools::ToolExecution {
    hsm_agent_tools::ToolExecution::unknown(
        "Background job owner lease expired. Execution outcome is uncertain; inspect effects before retrying.",
    )
}

/// Settle only expired owned jobs. Other workers' live leases and legacy
/// ownerless rows are untouched. Uncertain effects are never automatically rerun.
pub async fn reconcile_orphans(pool: &PgPool, company_id: Uuid) -> Result<u64, BackgroundJobError> {
    let mut tx = company_os_core::database::begin_tenant_transaction(pool, company_id).await?;
    let rows: Vec<BackgroundJobRow> = sqlx::query_as(
        "SELECT * FROM company_os_background_jobs
         WHERE company_id=$1 AND state = ANY($2) AND owner_instance_id IS NOT NULL
           AND lease_expires_at<=clock_timestamp() ORDER BY run_id,id LIMIT 64",
    )
    .bind(company_id)
    .bind(ACTIVE_STATES)
    .fetch_all(&mut *tx)
    .await?;
    let mut settled = 0;
    for row in &rows {
        sqlx::query("SAVEPOINT background_job_orphan")
            .execute(&mut *tx)
            .await?;
        let row_result = async {
        // Match the global task -> run -> job order used by cancellation.
        super::run_execution_events::ensure_append_allowed_tx(
            &mut tx,
            row.run_id,
            company_id,
            row.task_id,
        )
        .await?;
        let still_expired: Option<Uuid> = sqlx::query_scalar(
            "SELECT id FROM company_os_background_jobs WHERE company_id=$1 AND id=$2
             AND state = ANY($3) AND lease_expires_at<=clock_timestamp() FOR UPDATE",
        )
        .bind(company_id)
        .bind(row.id)
        .bind(ACTIVE_STATES)
        .fetch_optional(&mut *tx)
        .await?;
        if still_expired.is_none() {
            return Ok::<bool, sqlx::Error>(false);
        }
        // An exact landing may have committed while the job's completion
        // receipt was unavailable. Recover that output instead of replacing
        // it with an invented failure or rerunning its effects.
        let landed: Option<SqlxJson<Value>> = sqlx::query_scalar(
            "SELECT payload->'result' FROM run_execution_events WHERE company_id=$1 AND run_id=$2
             AND event_type=$3 AND payload->>'session_id'=$4 AND payload->>'call_id'=$5",
        )
        .bind(company_id)
        .bind(row.run_id)
        .bind(super::detached_work::LANDING_EVENT)
        .bind(&row.session_id)
        .bind(&row.call_id)
        .fetch_optional(&mut *tx)
        .await?;
        let execution = match landed {
            Some(SqlxJson(value)) => {
                serde_json::from_value::<hsm_agent_tools::ToolExecution>(value)
                    .map_err(|error| sqlx::Error::Protocol(error.to_string()))?
            }
            None => owner_lost_execution(),
        };
        let state = if execution.requires_reconciliation() {
            BackgroundJobState::Lost
        } else if execution.success() {
            BackgroundJobState::Landed
        } else {
            BackgroundJobState::Failed
        };
        sqlx::query("UPDATE company_os_background_jobs SET state=$3,result=$4,error_code=$5,updated_at=clock_timestamp() WHERE company_id=$1 AND id=$2")
            .bind(company_id).bind(row.id).bind(state.as_str())
            .bind(SqlxJson(serde_json::to_value(&execution).map_err(|error| sqlx::Error::Protocol(error.to_string()))?))
            .bind(if state==BackgroundJobState::Lost { Some("owner_lease_expired") } else { None })
            .execute(&mut *tx).await?;
        insert_receipt_tx(&mut tx, company_id, "system", &format!("background_job.{}", state.as_str()), row.id,
            json!({"run_id": row.run_id, "call_id": row.call_id, "tool": row.tool_name,
                "owner_instance_id": row.owner_instance_id,
                "reason": "owner_lease_expired", "reconciliation_required": execution.requires_reconciliation()}),
        ).await?;
        super::detached_work::persist_landing_tx(
            &mut tx,
            company_id,
            row.run_id,
            row.task_id,
            &hsm_agent_transport::LandedResult {
                session_id: row.session_id.clone(),
                call_id: row.call_id.clone(),
                turn: 0,
                tool_name: row.tool_name.clone(),
                result: execution,
            },
        )
        .await?;
        Ok::<bool, sqlx::Error>(true)
        }
        .await;
        match row_result {
            Ok(did_settle) => {
                sqlx::query("RELEASE SAVEPOINT background_job_orphan")
                    .execute(&mut *tx)
                    .await?;
                settled += u64::from(did_settle);
            }
            Err(error) => {
                sqlx::query("ROLLBACK TO SAVEPOINT background_job_orphan")
                    .execute(&mut *tx)
                    .await?;
                sqlx::query("RELEASE SAVEPOINT background_job_orphan")
                    .execute(&mut *tx)
                    .await?;
                tracing::warn!(company_id = %company_id, job_id = %row.id, error = %error,
                    "skipping background job orphan that could not be reconciled");
            }
        }
    }
    tx.commit().await?;
    Ok(settled)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn call_ids_round_trip_the_job_id() {
        let id = Uuid::new_v4();
        assert_eq!(job_id_from_call_id(&call_id_for(id)), Some(id));
        assert_eq!(job_id_from_call_id("call-1"), None);
        assert_eq!(job_id_from_call_id("bg-not-a-uuid"), None);
    }

    async fn seed_run(pool: &PgPool, slug: &str) -> (Uuid, Uuid) {
        let company_id: Uuid = sqlx::query_scalar(
            "INSERT INTO companies(slug,display_name) VALUES($1,'Background jobs') RETURNING id",
        )
        .bind(slug)
        .fetch_one(pool)
        .await
        .unwrap();
        let run_id: Uuid = sqlx::query_scalar(
            "INSERT INTO agent_runs(company_id,status,external_system,meta) VALUES($1,'running','claude','{\"task_lifecycle_authority\":\"none\"}'::jsonb) RETURNING id",
        )
        .bind(company_id)
        .fetch_one(pool)
        .await
        .unwrap();
        (company_id, run_id)
    }

    fn new_job(company_id: Uuid, run_id: Uuid, delay_secs: i64) -> NewBackgroundJob {
        NewBackgroundJob {
            company_id,
            run_id,
            task_id: None,
            session_id: format!("company-chat-{company_id}-{run_id}"),
            tool_name: "read".into(),
            arguments: json!({"path": "README.md"}),
            requested_by: "agent:worker".into(),
            deliver_at: Utc::now() + chrono::Duration::seconds(delay_secs),
        }
    }

    async fn receipts(pool: &PgPool, company_id: Uuid, job_id: Uuid) -> Vec<String> {
        sqlx::query_scalar(
            "SELECT action FROM governance_events WHERE company_id=$1 AND subject_type='background_job' AND subject_id=$2 ORDER BY created_at, id",
        )
        .bind(company_id)
        .bind(job_id.to_string())
        .fetch_all(pool)
        .await
        .unwrap()
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn create_records_the_job_state_and_one_creation_receipt(pool: PgPool) {
        let (company_id, run_id) = seed_run(&pool, "bg-create").await;
        let immediate = create(&pool, new_job(company_id, run_id, 0)).await.unwrap();
        assert_eq!(immediate.state, BackgroundJobState::Running);
        assert_eq!(immediate.call_id, call_id_for(immediate.id));
        assert!(immediate.receipt_event_id.is_some());
        let deferred = create(&pool, new_job(company_id, run_id, 600))
            .await
            .unwrap();
        assert_eq!(deferred.state, BackgroundJobState::Scheduled);
        assert_eq!(
            receipts(&pool, company_id, immediate.id).await,
            vec!["background_job.created".to_owned()]
        );
        let listed = list_for_run(&pool, company_id, run_id, 10).await.unwrap();
        assert_eq!(listed.len(), 2);
        assert!(get_for_run(&pool, company_id, Uuid::new_v4(), immediate.id)
            .await
            .unwrap()
            .is_none());
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn a_terminal_job_never_transitions_again(pool: PgPool) {
        let (company_id, run_id) = seed_run(&pool, "bg-terminal").await;
        let job = create(&pool, new_job(company_id, run_id, 0)).await.unwrap();
        let cancelled = transition(
            &pool,
            company_id,
            job.id,
            BackgroundJobState::Cancelled,
            None,
            Some("cancelled_by_model"),
            "agent:worker",
        )
        .await
        .unwrap()
        .expect("active job cancels");
        assert_eq!(cancelled.state, BackgroundJobState::Cancelled);
        // A late landing after the cancel must not rewrite it.
        let late = transition(
            &pool,
            company_id,
            job.id,
            BackgroundJobState::Landed,
            Some(json!({"output": "late"})),
            None,
            "agent:worker",
        )
        .await
        .unwrap();
        assert!(late.is_none());
        let row = get_for_run(&pool, company_id, run_id, job.id)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(row.state, BackgroundJobState::Cancelled);
        assert_eq!(
            receipts(&pool, company_id, job.id).await,
            vec![
                "background_job.created".to_owned(),
                "background_job.cancelled".to_owned()
            ]
        );
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn a_run_holds_at_most_the_active_job_limit(pool: PgPool) {
        let (company_id, run_id) = seed_run(&pool, "bg-limit").await;
        for _ in 0..MAX_ACTIVE_JOBS_PER_RUN {
            create(&pool, new_job(company_id, run_id, 0)).await.unwrap();
        }
        let refused = create(&pool, new_job(company_id, run_id, 0)).await;
        assert!(matches!(
            refused,
            Err(BackgroundJobError::TooManyActiveJobs { active, limit })
                if active == MAX_ACTIVE_JOBS_PER_RUN && limit == MAX_ACTIVE_JOBS_PER_RUN
        ));
        // Landing one frees a slot.
        let first = list_for_run(&pool, company_id, run_id, 1).await.unwrap()[0].clone();
        transition(
            &pool,
            company_id,
            first.id,
            BackgroundJobState::Landed,
            None,
            None,
            "agent:worker",
        )
        .await
        .unwrap()
        .unwrap();
        create(&pool, new_job(company_id, run_id, 0)).await.unwrap();
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn cancelling_the_run_settles_every_active_job_with_a_receipt(pool: PgPool) {
        let (company_id, run_id) = seed_run(&pool, "bg-cancel-run").await;
        let running = create(&pool, new_job(company_id, run_id, 0)).await.unwrap();
        let scheduled = create(&pool, new_job(company_id, run_id, 900))
            .await
            .unwrap();
        let landed = create(&pool, new_job(company_id, run_id, 0)).await.unwrap();
        transition(
            &pool,
            company_id,
            landed.id,
            BackgroundJobState::Landed,
            None,
            None,
            "agent:worker",
        )
        .await
        .unwrap()
        .unwrap();
        let mut tx = company_os_core::database::begin_tenant_transaction(&pool, company_id)
            .await
            .unwrap();
        let settled = cancel_run_jobs_tx(&mut tx, company_id, run_id, "operator")
            .await
            .unwrap();
        tx.commit().await.unwrap();
        assert_eq!(settled, 2);
        for job in [running.id, scheduled.id] {
            let row = get_for_run(&pool, company_id, run_id, job)
                .await
                .unwrap()
                .unwrap();
            assert_eq!(row.state, BackgroundJobState::Cancelled);
            assert_eq!(row.error_code.as_deref(), Some("run_cancelled"));
            assert_eq!(
                receipts(&pool, company_id, job)
                    .await
                    .last()
                    .map(String::as_str),
                Some("background_job.cancelled")
            );
        }
        let untouched = get_for_run(&pool, company_id, run_id, landed.id)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(untouched.state, BackgroundJobState::Landed);
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn only_expired_owned_jobs_are_marked_lost_not_rerun(pool: PgPool) {
        let (company_id, run_id) = seed_run(&pool, "bg-orphans").await;
        let live = create(&pool, new_job(company_id, run_id, 0)).await.unwrap();
        let orphan = create(&pool, new_job(company_id, run_id, 0)).await.unwrap();
        sqlx::query("UPDATE company_os_background_jobs SET lease_expires_at=clock_timestamp()-interval '1 second' WHERE id=$1")
            .bind(orphan.id).execute(&pool).await.unwrap();
        let lost = reconcile_orphans(&pool, company_id).await.unwrap();
        assert_eq!(lost, 1);
        let row = get_for_run(&pool, company_id, run_id, orphan.id)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(row.state, BackgroundJobState::Lost);
        assert_eq!(
            receipts(&pool, company_id, orphan.id)
                .await
                .last()
                .map(String::as_str),
            Some("background_job.lost")
        );
        let live_row = get_for_run(&pool, company_id, run_id, live.id)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(live_row.state, BackgroundJobState::Running);
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn stale_or_foreign_owners_cannot_renew_or_finish_jobs(pool: PgPool) {
        let (company_id, run_id) = seed_run(&pool, "bg-owner-fence").await;
        let job = create(&pool, new_job(company_id, run_id, 0)).await.unwrap();
        sqlx::query("UPDATE company_os_background_jobs SET owner_instance_id=$2 WHERE id=$1")
            .bind(job.id)
            .bind(Uuid::new_v4())
            .execute(&pool)
            .await
            .unwrap();
        assert!(!renew_owner_lease(&pool, company_id, job.id).await.unwrap());
        assert!(transition(
            &pool,
            company_id,
            job.id,
            BackgroundJobState::Landed,
            None,
            None,
            "stale-worker"
        )
        .await
        .unwrap()
        .is_none());
        assert_eq!(
            reconcile_orphans(&pool, company_id).await.unwrap(),
            0,
            "another owner's live lease must survive reconciliation"
        );
        sqlx::query("UPDATE company_os_background_jobs SET owner_instance_id=NULL,lease_expires_at=NULL WHERE id=$1")
            .bind(job.id).execute(&pool).await.unwrap();
        assert_eq!(
            reconcile_orphans(&pool, company_id).await.unwrap(),
            0,
            "a legacy ownerless job is not evidence of a dead worker"
        );
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn completion_survives_restart_with_its_delivery_receipt(pool: PgPool) {
        use hsm_agent_transport::DetachedWorkHost;
        let (company_id, run_id) = seed_run(&pool, "bg-completion-atomic").await;
        let job = create(&pool, new_job(company_id, run_id, 0)).await.unwrap();
        let execution = hsm_agent_tools::ToolExecution::text("durable job output");
        complete(
            &pool,
            company_id,
            job.id,
            BackgroundJobState::Landed,
            json!({"result":"durable job output"}),
            None,
            "worker",
            &execution,
        )
        .await
        .unwrap()
        .expect("owned job completes");
        let recovered =
            super::super::detached_work::DurableDetachHost::new(pool, company_id, run_id, None);
        let pending = recovered.pending_landed(&job.session_id).await.unwrap();
        assert_eq!(pending.len(), 1);
        assert_eq!(pending[0].call_id, job.call_id);
        assert_eq!(pending[0].result.output, "durable job output");
    }
}
