//! Exact analytical outcome attribution for Flywheel selection decisions.
//!
//! Applied claims partition a task's run timeline into non-overlapping
//! intervals. A receipt-backed completion belongs only to the decision whose
//! exact claim handoff names the same bead and task and whose interval contains
//! both run start and completion evidence.

use sqlx::{FromRow, PgPool};
use uuid::Uuid;

#[derive(Debug, FromRow)]
pub(super) struct OutcomeRow {
    pub(super) positive_observed: i64,
    pub(super) negative_observed: i64,
    pub(super) missing_censored: i64,
}

pub(super) async fn load_outcomes(
    pool: &PgPool,
    company_id: Uuid,
    days: i32,
) -> Result<OutcomeRow, sqlx::Error> {
    sqlx::query_as::<_, OutcomeRow>(
        r#"WITH applied_claims AS (
               SELECT operation.id AS operation_id,operation.task_id,operation.bead_id,
                      applied.created_at AS applied_at,
                      lead(applied.created_at) OVER (
                          PARTITION BY operation.task_id
                          ORDER BY applied.created_at,operation.ledger_sequence
                      ) AS next_applied_at
               FROM company_bead_outbox_operations operation
               JOIN LATERAL (
                   SELECT event.created_at
                   FROM company_bead_outbox_events event
                   WHERE event.operation_id=operation.id
                     AND event.kind IN ('applied','reconciled_applied')
                   ORDER BY event.sequence DESC LIMIT 1
               ) applied ON true
               WHERE operation.company_id=$1
                 AND operation.operation='claim' AND operation.status='applied'
           ), selected AS (
               SELECT slate.decision_id,claim.task_id,claim.bead_id,
                      claim.applied_at,claim.next_applied_at
               FROM company_flywheel_selection_slates slate
               LEFT JOIN company_flywheel_claim_handoffs handoff
                 ON handoff.company_id=slate.company_id
                AND handoff.decision_id=slate.decision_id
               LEFT JOIN applied_claims claim ON claim.operation_id=handoff.operation_id
                                             AND claim.task_id=slate.selected_task_id
                                             AND claim.applied_at>=slate.evaluated_at
               WHERE slate.company_id=$1
                 AND slate.evaluated_at >= now()-make_interval(days => $2)
           ), observed AS (
               SELECT selected.decision_id,completion.outcome
               FROM selected
               LEFT JOIN LATERAL (
                   SELECT correlation.outcome
                   FROM bead_task_correlations correlation
                   JOIN agent_runs run ON run.company_id=correlation.company_id
                                      AND run.id=correlation.run_id
                                      AND run.task_id=correlation.task_id
                   WHERE correlation.company_id=$1
                     AND correlation.task_id=selected.task_id
                     AND correlation.bead_id=selected.bead_id
                     AND correlation.phase='completed'
                     AND correlation.receipt_id IS NOT NULL
                     AND correlation.outcome=run.status AND run.finished_at IS NOT NULL
                     AND run.started_at >= selected.applied_at
                     AND correlation.created_at >= selected.applied_at
                     AND (selected.next_applied_at IS NULL
                          OR (run.started_at < selected.next_applied_at
                              AND correlation.created_at < selected.next_applied_at))
                   ORDER BY correlation.created_at,correlation.id LIMIT 1
               ) completion ON true
           )
           SELECT count(*) FILTER (WHERE outcome='success')::bigint AS positive_observed,
                  count(*) FILTER (WHERE outcome IN ('error','cancelled'))::bigint AS negative_observed,
                  count(*) FILTER (WHERE outcome IS NULL)::bigint AS missing_censored
           FROM observed"#,
    )
    .bind(company_id)
    .bind(days)
    .fetch_one(pool)
    .await
}
