use sqlx::{Postgres, Transaction};
use uuid::Uuid;

use super::PostRunTelemetryBody;
use crate::company_os::http_tasks::TaskRunSnapRow;

pub(super) enum SnapshotPatchAdmissionError {
    NotFound,
    Conflict,
    Database(sqlx::Error),
}

impl From<sqlx::Error> for SnapshotPatchAdmissionError {
    fn from(error: sqlx::Error) -> Self {
        Self::Database(error)
    }
}

/// Take the task authority row before inspecting telemetry. An absent snapshot
/// is legacy/manual state only: once any task-bound run or terminal context
/// exists, only the canonical lane may create its run-bound projection.
pub(super) async fn lock_or_create_for_patch(
    tx: &mut Transaction<'_, Postgres>,
    task_id: Uuid,
    body: &PostRunTelemetryBody,
) -> Result<(Uuid, TaskRunSnapRow), SnapshotPatchAdmissionError> {
    let task: Option<(Uuid, String, Option<Uuid>)> =
        sqlx::query_as("SELECT company_id,state,terminal_run_id FROM tasks WHERE id=$1 FOR UPDATE")
            .bind(task_id)
            .fetch_optional(&mut **tx)
            .await?;
    let Some((company_id, task_state, terminal_run_id)) = task else {
        return Err(SnapshotPatchAdmissionError::NotFound);
    };

    if let Some(snapshot) = select_snapshot(tx, company_id, task_id).await? {
        return Ok((company_id, snapshot));
    }

    let has_task_bound_run: bool = sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM agent_runs WHERE company_id=$1 AND task_id=$2)",
    )
    .bind(company_id)
    .bind(task_id)
    .fetch_one(&mut **tx)
    .await?;
    let expects_existing_snapshot = body.expected_run_status.is_some()
        || body.expected_run_id.is_some()
        || body.expected_dispatch_generation.is_some();
    if terminal_run_id.is_some()
        || matches!(task_state.as_str(), "close_pending" | "done" | "closed")
        || has_task_bound_run
        || expects_existing_snapshot
    {
        return Err(SnapshotPatchAdmissionError::Conflict);
    }

    sqlx::query(
        r#"INSERT INTO task_run_snapshots(task_id,company_id)
           VALUES($1,$2) ON CONFLICT(task_id) DO NOTHING"#,
    )
    .bind(task_id)
    .bind(company_id)
    .execute(&mut **tx)
    .await?;
    let snapshot = select_snapshot(tx, company_id, task_id)
        .await?
        .ok_or(SnapshotPatchAdmissionError::Conflict)?;
    Ok((company_id, snapshot))
}

async fn select_snapshot(
    tx: &mut Transaction<'_, Postgres>,
    company_id: Uuid,
    task_id: Uuid,
) -> Result<Option<TaskRunSnapRow>, sqlx::Error> {
    sqlx::query_as(
        r#"SELECT task_id,run_id,dispatch_generation,run_status,tool_calls,
                  log_tail,finished_at,updated_at
           FROM task_run_snapshots
           WHERE company_id=$1 AND task_id=$2
           FOR UPDATE"#,
    )
    .bind(company_id)
    .bind(task_id)
    .fetch_optional(&mut **tx)
    .await
}
