use sqlx::{Postgres, Transaction};
use uuid::Uuid;

use super::{dispatch_database_error, ExternalDispatchError};

/// Crossing into the external lane deliberately invalidates native or manual
/// telemetry. The external runner does not own that dispatch identity, and
/// retaining it would either expose stale observations or prevent exact
/// settlement of the newly admitted external run.
pub(super) async fn reset_for_external_admission(
    tx: &mut Transaction<'_, Postgres>,
    company_id: Uuid,
    task_id: Uuid,
) -> Result<(), ExternalDispatchError> {
    clear(tx, company_id, task_id)
        .await
        .map_err(|error| dispatch_database_error(error, "reset task snapshot for external wake"))
}

pub(super) async fn clear_for_external_settlement(
    tx: &mut Transaction<'_, Postgres>,
    company_id: Uuid,
    task_id: Uuid,
) -> Result<(), sqlx::Error> {
    clear(tx, company_id, task_id).await
}

async fn clear(
    tx: &mut Transaction<'_, Postgres>,
    company_id: Uuid,
    task_id: Uuid,
) -> Result<(), sqlx::Error> {
    sqlx::query("DELETE FROM task_run_snapshots WHERE company_id=$1 AND task_id=$2")
        .bind(company_id)
        .bind(task_id)
        .execute(&mut **tx)
        .await?;
    Ok(())
}
