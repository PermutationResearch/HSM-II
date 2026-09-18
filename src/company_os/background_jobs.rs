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
//! with no live host is reconciled to `lost` by [`reconcile_orphans`], never
//! re-run.

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sqlx::{types::Json as SqlxJson, PgPool, Postgres, Transaction};
use uuid::Uuid;

/// Running plus scheduled jobs one run may hold at once.
pub const MAX_ACTIVE_JOBS_PER_RUN: i64 = 16;
/// Longest a job may be deferred.
pub const MAX_DELAY_SECS: i64 = 86_400;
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
              requested_by, deliver_at, state)
           VALUES ($1,$2,$3,$4,$5,$6,$7,$8,$9,$10,$11)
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
    let mut tx = company_os_core::database::begin_tenant_transaction(pool, company_id).await?;
    let Some(row) = sqlx::query_as::<_, BackgroundJobRow>(
        r#"UPDATE company_os_background_jobs
              SET state=$3, result=$4, error_code=$5, updated_at=clock_timestamp()
            WHERE company_id=$1 AND id=$2 AND state = ANY($6)
            RETURNING *"#,
    )
    .bind(company_id)
    .bind(job_id)
    .bind(state.as_str())
    .bind(result.map(SqlxJson))
    .bind(error_code)
    .bind(ACTIVE_STATES)
    .fetch_optional(&mut *tx)
    .await?
    else {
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
    tx.commit().await?;
    Ok(Some(row))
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

/// Marks active jobs with no live host `lost`. Meant for boot-time
/// reconciliation: a job is never re-run from its row.
pub async fn reconcile_orphans(
    pool: &PgPool,
    company_id: Uuid,
    is_live: impl Fn(&str, &str) -> bool,
) -> Result<u64, BackgroundJobError> {
    let mut tx = company_os_core::database::begin_tenant_transaction(pool, company_id).await?;
    let rows: Vec<BackgroundJobRow> = sqlx::query_as(
        "SELECT * FROM company_os_background_jobs WHERE company_id=$1 AND state = ANY($2)",
    )
    .bind(company_id)
    .bind(ACTIVE_STATES)
    .fetch_all(&mut *tx)
    .await?;
    let mut lost = 0;
    for row in rows {
        if is_live(&row.session_id, &row.call_id) {
            continue;
        }
        sqlx::query(
            "UPDATE company_os_background_jobs
                SET state='lost', error_code='host_restarted', updated_at=clock_timestamp()
              WHERE company_id=$1 AND id=$2",
        )
        .bind(company_id)
        .bind(row.id)
        .execute(&mut *tx)
        .await?;
        insert_receipt_tx(
            &mut tx,
            company_id,
            "system",
            "background_job.lost",
            row.id,
            json!({"run_id": row.run_id, "call_id": row.call_id, "tool": row.tool_name}),
        )
        .await?;
        lost += 1;
    }
    tx.commit().await?;
    Ok(lost)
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
        let task_id: Uuid = sqlx::query_scalar(
            "INSERT INTO tasks(company_id,title,state,display_number) VALUES($1,'Job task','in_progress',1) RETURNING id",
        )
        .bind(company_id)
        .fetch_one(pool)
        .await
        .unwrap();
        let run_id: Uuid = sqlx::query_scalar(
            "INSERT INTO agent_runs(company_id,task_id,status,external_system,meta) VALUES($1,$2,'running','claude','{\"task_lifecycle_authority\":\"none\"}'::jsonb) RETURNING id",
        )
        .bind(company_id)
        .bind(task_id)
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

    #[sqlx::test(migrations = "./migrations")]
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

    #[sqlx::test(migrations = "./migrations")]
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

    #[sqlx::test(migrations = "./migrations")]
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

    #[sqlx::test(migrations = "./migrations")]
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

    #[sqlx::test(migrations = "./migrations")]
    async fn orphans_without_a_live_host_are_marked_lost_not_rerun(pool: PgPool) {
        let (company_id, run_id) = seed_run(&pool, "bg-orphans").await;
        let live = create(&pool, new_job(company_id, run_id, 0)).await.unwrap();
        let orphan = create(&pool, new_job(company_id, run_id, 0)).await.unwrap();
        let live_call = live.call_id.clone();
        let lost = reconcile_orphans(&pool, company_id, |_, call_id| call_id == live_call)
            .await
            .unwrap();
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
}
