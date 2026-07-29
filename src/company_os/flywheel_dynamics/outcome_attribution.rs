//! Exact receipt-backed outcome attribution for sealed exploration decisions.
//!
//! The database projection owns the append-only decision -> offer -> claim ->
//! run -> terminal-receipt state machine. This layer only aggregates explicit
//! nullable-score states; it never infers a run from timestamps.

use sqlx::{FromRow, PgPool};
use uuid::Uuid;

#[derive(Debug, FromRow)]
pub(super) struct OutcomeRow {
    pub(super) positive_observed: i64,
    pub(super) negative_observed: i64,
    pub(super) pending_censored: i64,
    pub(super) ambiguous_censored: i64,
    pub(super) explicit_censored: i64,
    pub(super) reopened_censored: i64,
    pub(super) expired_censored: i64,
    pub(super) missing_censored: i64,
}

pub(super) async fn load_outcomes(
    pool: &PgPool,
    company_id: Uuid,
    days: i32,
) -> Result<OutcomeRow, sqlx::Error> {
    let mut tx = company_os_core::database::begin_tenant_transaction(pool, company_id).await?;
    let outcomes = sqlx::query_as::<_, OutcomeRow>(
        r#"WITH observed AS (
               SELECT outcome.*
                 FROM company_flywheel_exploration_outcomes($1,clock_timestamp()) outcome
                 JOIN company_flywheel_exploration_decisions decision
                   ON decision.company_id=$1
                  AND decision.id=outcome.exploration_decision_id
                WHERE decision.decision_time>=clock_timestamp()-make_interval(days=>$2)
           )
           SELECT count(*) FILTER (WHERE scorable AND score=1)::bigint AS positive_observed,
                  count(*) FILTER (WHERE scorable AND score=0)::bigint AS negative_observed,
                  count(*) FILTER (WHERE outcome_state='pending')::bigint AS pending_censored,
                  count(*) FILTER (WHERE outcome_state IN ('ambiguous','offer_capture_missing'))::bigint AS ambiguous_censored,
                  count(*) FILTER (WHERE outcome_state='censored')::bigint AS explicit_censored,
                  count(*) FILTER (WHERE outcome_state='reopened')::bigint AS reopened_censored,
                  count(*) FILTER (WHERE outcome_state='expired')::bigint AS expired_censored,
                  count(*) FILTER (WHERE censored)::bigint AS missing_censored
             FROM observed"#,
    )
    .bind(company_id)
    .bind(days)
    .fetch_one(&mut *tx)
    .await?;
    tx.commit().await?;
    Ok(outcomes)
}
