//! Advisory Flywheel outcome-lineage hooks at canonical execution boundaries.
//!
//! The task row is already locked by each caller. We resolve the exact latest
//! definitive claim event in that transaction and pass its immutable operation
//! identity to the database binding primitive. No selector or exploration row
//! can grant execution authority.

use sqlx::{Postgres, Transaction};
use uuid::Uuid;

pub(crate) async fn bind_authoritative_run_tx(
    tx: &mut Transaction<'_, Postgres>,
    company_id: Uuid,
    task_id: Uuid,
    run_id: Uuid,
) -> Result<(), sqlx::Error> {
    sqlx::query("SAVEPOINT flywheel_outcome_lineage")
        .execute(&mut **tx)
        .await?;
    let result: Result<Option<bool>, sqlx::Error> = sqlx::query_scalar(
        r#"WITH exact_claim AS (
               SELECT operation.id
                 FROM company_bead_outbox_operations operation
                 JOIN LATERAL (
                     SELECT event.kind,event.effect_at,event.sequence
                       FROM company_bead_outbox_events event
                      WHERE event.operation_id=operation.id
                      ORDER BY event.sequence DESC LIMIT 1
                 ) terminal ON terminal.kind IN ('applied','reconciled_applied')
                WHERE operation.company_id=$1 AND operation.task_id=$2
                  AND operation.operation='claim'
                ORDER BY operation.ledger_sequence DESC,terminal.effect_at DESC,operation.id DESC
                LIMIT 1
           )
           SELECT company_flywheel_bind_authoritative_run($1,$2,$3,exact_claim.id)
             FROM exact_claim"#,
    )
    .bind(company_id)
    .bind(task_id)
    .bind(run_id)
    .fetch_optional(&mut **tx)
    .await;
    if let Err(error) = result {
        sqlx::query("ROLLBACK TO SAVEPOINT flywheel_outcome_lineage")
            .execute(&mut **tx)
            .await?;
        sqlx::query("RELEASE SAVEPOINT flywheel_outcome_lineage")
            .execute(&mut **tx)
            .await?;
        tracing::warn!(
            target: "hsm.company_os.flywheel",
            %company_id,
            %task_id,
            %run_id,
            %error,
            "advisory outcome-lineage binding failed; authoritative dispatch continues"
        );
        return Ok(());
    }
    sqlx::query("RELEASE SAVEPOINT flywheel_outcome_lineage")
        .execute(&mut **tx)
        .await?;
    Ok(())
}
