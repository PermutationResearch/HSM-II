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
    let result: Result<Option<(Uuid, Option<Uuid>, bool)>, sqlx::Error> = sqlx::query_as(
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
           SELECT exact_claim.id,lineage.selection_decision_id,
                  CASE WHEN EXISTS (
                      SELECT 1 FROM company_flywheel_run_claim_lineage binding
                       WHERE binding.company_id=$1 AND binding.task_id=$2
                         AND binding.run_id=$3 AND binding.claim_operation_id=exact_claim.id
                  ) THEN true
                  ELSE company_flywheel_bind_authoritative_run($1,$2,$3,exact_claim.id)
                  END
             FROM exact_claim
             LEFT JOIN company_flywheel_exploration_claim_lineage lineage
               ON lineage.company_id=$1 AND lineage.task_id=$2
              AND lineage.claim_operation_id=exact_claim.id"#,
    )
    .bind(company_id)
    .bind(task_id)
    .bind(run_id)
    .fetch_optional(&mut **tx)
    .await;
    match result {
        Ok(Some((claim_operation_id, Some(selection_decision_id), false))) => {
            tracing::warn!(
                target: "hsm.company_os.flywheel",
                %company_id,
                %task_id,
                %run_id,
                %claim_operation_id,
                %selection_decision_id,
                reason = "guided_run_binding_refused",
                "advisory outcome-lineage binding refused; authoritative dispatch continues"
            );
        }
        Err(error) => {
            sqlx::query("ROLLBACK TO SAVEPOINT flywheel_outcome_lineage")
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
        }
        Ok(_) => {}
    }
    sqlx::query("RELEASE SAVEPOINT flywheel_outcome_lineage")
        .execute(&mut **tx)
        .await?;
    Ok(())
}
