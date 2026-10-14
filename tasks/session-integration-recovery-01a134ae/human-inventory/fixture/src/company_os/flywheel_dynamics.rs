//! Read-only system-dynamics evidence for the Agent Flywheel.
//!
//! Selection slates make non-selection observable: every bounded candidate
//! returned by the selector is retained, not just the chosen task. The report
//! exposes concentration, censored outcomes, and score-only counterfactuals.
//! It never explores, updates weights, changes a score, or grants admission.

use axum::{
    extract::{Path, State},
    http::StatusCode,
    routing::get,
    Json, Router,
};
use chrono::Utc;
use serde_json::{json, Value};
use sqlx::{FromRow, PgPool};
use uuid::Uuid;

use crate::console::ConsoleState;

use super::{db_err, no_db, verify_company};

mod exploration_persistence;
mod outcome_attribution;
pub(crate) use exploration_persistence::persist_selection_slate_tx;
use outcome_attribution::{load_outcomes, OutcomeRow};

const REPORT_WINDOWS_DAYS: [i32; 2] = [7, 30];

type ApiError = (StatusCode, Json<Value>);

#[derive(Debug, FromRow)]
struct DynamicsWindowRow {
    decision_slates: i64,
    candidate_exposures: i64,
    eligible_candidate_denominator: i64,
    truncated_slates: i64,
    hard_task_backlog: i64,
    hard_task_exposed: i64,
    hard_task_selected: i64,
    hard_task_starved: i64,
    selection_entropy: Option<f64>,
    selection_hhi: Option<f64>,
    top_agent: Option<String>,
    top_agent_share: Option<f64>,
    top_skill: Option<String>,
    top_skill_selected_slate_share: Option<f64>,
    repeated_agent_task_pair_share: Option<f64>,
    average_selected_runner_up_score_gap: Option<f64>,
    average_estimated_score_regret: Option<f64>,
    stale_evidence_exposures: i64,
}

#[derive(Debug, FromRow)]
struct FlowStockRow {
    completion_flow: i64,
    admission_flow: i64,
    promoted_skill_flow: i64,
    memory_entry_flow: i64,
    memory_bytes_flow: i64,
    spend_flow_usd: f64,
    selection_stock: i64,
    completed_task_stock: i64,
    promoted_skill_stock: i64,
    memory_entry_stock: i64,
    memory_bytes_stock: i64,
    spend_stock_usd: f64,
}

#[derive(Debug, FromRow)]
struct FrontierRow {
    ready_count: i64,
    oldest_ready_age_hours: Option<f64>,
    average_ready_age_hours: Option<f64>,
}

async fn load_window(
    pool: &PgPool,
    company_id: Uuid,
    days: i32,
) -> Result<(DynamicsWindowRow, OutcomeRow, FlowStockRow), sqlx::Error> {
    let dynamics = sqlx::query_as::<_, DynamicsWindowRow>(
        r#"WITH slates AS (
               SELECT * FROM company_flywheel_selection_slates
               WHERE company_id=$1
                 AND evaluated_at >= now()-make_interval(days => $2)
           ), candidates AS (
               SELECT candidate.*
               FROM company_flywheel_selection_slate_candidates candidate
               JOIN slates slate ON slate.id=candidate.slate_id
                                 AND slate.company_id=candidate.company_id
           ), hard_tasks AS (
               SELECT task.id
               FROM tasks task
               WHERE task.company_id=$1
                 AND task.state IN ('open','in_progress')
                 AND NOT COALESCE(task.requires_human,false)
                 AND (
                     EXISTS(
                         SELECT 1
                         FROM jsonb_array_elements(
                             CASE WHEN jsonb_typeof(task.capability_refs)='array'
                                  THEN task.capability_refs ELSE '[]'::jsonb END
                         ) reference
                         WHERE reference->>'kind'='skill'
                     )
                     OR EXISTS(
                         SELECT 1 FROM agent_runs failed_run
                         WHERE failed_run.company_id=task.company_id
                           AND failed_run.task_id=task.id
                           AND failed_run.status='error'
                     )
                 )
           ), selected AS (
               SELECT *,lower(COALESCE(NULLIF(btrim(agent_ref),''),'unassigned')) AS agent_key
               FROM candidates WHERE selected
           ), agent_counts AS (
               SELECT agent_key,count(*)::float8 AS selections
               FROM selected GROUP BY agent_key
           ), agent_distribution AS (
               SELECT agent_key,selections,
                      selections/NULLIF(sum(selections) OVER (),0) AS share
               FROM agent_counts
           ), skill_counts AS (
               SELECT skill,count(DISTINCT slate_id)::float8 AS selections
               FROM selected
               CROSS JOIN LATERAL jsonb_array_elements_text(required_skills) skill
               GROUP BY skill
           ), skill_distribution AS (
               SELECT skill,selections,
                      selections/NULLIF((SELECT count(*)::float8 FROM selected),0) AS share
               FROM skill_counts
           ), pair_counts AS (
               SELECT count(*)::float8 AS selections,
                      count(DISTINCT (agent_key,task_id))::float8 AS distinct_pairs
               FROM selected
           ), gaps AS (
               SELECT slate_id,
                      max(score) FILTER (WHERE selected)::float8 AS selected_score,
                      max(score) FILTER (WHERE NOT selected)::float8 AS runner_up_score,
                      max(score)::float8 AS top_score
               FROM candidates GROUP BY slate_id
           )
           SELECT (SELECT count(*)::bigint FROM slates) AS decision_slates,
                  (SELECT count(*)::bigint FROM candidates) AS candidate_exposures,
                  COALESCE((SELECT sum(eligible_candidate_count)::bigint FROM slates),0)
                    AS eligible_candidate_denominator,
                  (SELECT count(*)::bigint FROM slates WHERE truncated) AS truncated_slates,
                  (SELECT count(*)::bigint FROM hard_tasks) AS hard_task_backlog,
                  (SELECT count(DISTINCT candidate.task_id)::bigint
                     FROM candidates candidate
                     JOIN hard_tasks hard ON hard.id=candidate.task_id)
                    AS hard_task_exposed,
                  (SELECT count(DISTINCT selected.task_id)::bigint
                     FROM selected
                     JOIN hard_tasks hard ON hard.id=selected.task_id)
                    AS hard_task_selected,
                  (SELECT count(*)::bigint FROM hard_tasks hard
                    WHERE NOT EXISTS(
                        SELECT 1 FROM selected
                        WHERE selected.task_id=hard.id
                    )) AS hard_task_starved,
                  (SELECT -sum(share*ln(share)) FROM agent_distribution WHERE share > 0)
                    AS selection_entropy,
                  (SELECT sum(share*share) FROM agent_distribution) AS selection_hhi,
                  (SELECT agent_key FROM agent_distribution ORDER BY selections DESC,agent_key LIMIT 1)
                    AS top_agent,
                  (SELECT share FROM agent_distribution ORDER BY selections DESC,agent_key LIMIT 1)
                    AS top_agent_share,
                  (SELECT skill FROM skill_distribution ORDER BY selections DESC,skill LIMIT 1)
                    AS top_skill,
                  (SELECT share FROM skill_distribution ORDER BY selections DESC,skill LIMIT 1)
                    AS top_skill_selected_slate_share,
                  (SELECT CASE WHEN selections=0 THEN NULL
                               ELSE (selections-distinct_pairs)/selections END FROM pair_counts)
                    AS repeated_agent_task_pair_share,
                  (SELECT avg(selected_score-runner_up_score) FROM gaps
                    WHERE runner_up_score IS NOT NULL) AS average_selected_runner_up_score_gap,
                  (SELECT avg(greatest(top_score-selected_score,0)) FROM gaps)
                    AS average_estimated_score_regret,
                  (SELECT count(*)::bigint FROM candidates WHERE evidence_status='stale')
                    AS stale_evidence_exposures"#,
    )
    .bind(company_id)
    .bind(days)
    .fetch_one(pool)
    .await?;

    let outcomes = load_outcomes(pool, company_id, days).await?;

    let flows = sqlx::query_as::<_, FlowStockRow>(
        r#"SELECT
             (SELECT count(*)::bigint FROM governance_events event
               WHERE event.company_id=$1 AND event.action='task_completed'
                 AND event.created_at >= now()-make_interval(days => $2)) AS completion_flow,
             (SELECT count(*)::bigint FROM company_bead_outbox_events event
               JOIN company_bead_outbox_operations operation ON operation.id=event.operation_id
               WHERE operation.company_id=$1 AND operation.operation='claim'
                 AND event.kind IN ('applied','reconciled_applied')
                 AND event.created_at >= now()-make_interval(days => $2)) AS admission_flow,
             (SELECT count(*)::bigint FROM trace_skill_promotions promotion
               WHERE promotion.company_id=$1 AND promotion.status='promoted'
                 AND promotion.updated_at >= now()-make_interval(days => $2)) AS promoted_skill_flow,
             (SELECT count(*)::bigint FROM company_memory_entries memory
               WHERE memory.company_id=$1
                 AND memory.created_at >= now()-make_interval(days => $2)) AS memory_entry_flow,
             (SELECT COALESCE(sum(octet_length(memory.title)+octet_length(memory.body)),0)::bigint
                FROM company_memory_entries memory WHERE memory.company_id=$1
                 AND memory.created_at >= now()-make_interval(days => $2)) AS memory_bytes_flow,
             (SELECT COALESCE(sum(event.amount),0)::float8 FROM spend_events event
               WHERE event.company_id=$1 AND event.unit='usd'
                 AND event.created_at >= now()-make_interval(days => $2)) AS spend_flow_usd,
             (SELECT count(*)::bigint FROM company_flywheel_selection_slates slate
               WHERE slate.company_id=$1) AS selection_stock,
             (SELECT count(*)::bigint FROM tasks task
               WHERE task.company_id=$1 AND task.state IN ('done','closed','cancelled')) AS completed_task_stock,
             (SELECT count(*)::bigint FROM trace_skill_promotions promotion
               WHERE promotion.company_id=$1 AND promotion.status='promoted') AS promoted_skill_stock,
             (SELECT count(*)::bigint FROM company_memory_entries memory
               WHERE memory.company_id=$1) AS memory_entry_stock,
             (SELECT COALESCE(sum(octet_length(memory.title)+octet_length(memory.body)),0)::bigint
                FROM company_memory_entries memory WHERE memory.company_id=$1) AS memory_bytes_stock,
             (SELECT COALESCE(sum(event.amount),0)::float8 FROM spend_events event
               WHERE event.company_id=$1 AND event.unit='usd') AS spend_stock_usd"#,
    )
    .bind(company_id)
    .bind(days)
    .fetch_one(pool)
    .await?;
    Ok((dynamics, outcomes, flows))
}

async fn load_frontier(pool: &PgPool, company_id: Uuid) -> Result<FrontierRow, sqlx::Error> {
    let sql = format!(
        r#"SELECT count(*)::bigint AS ready_count,
                  extract(epoch FROM now()-min(t.created_at))::float8/3600.0
                    AS oldest_ready_age_hours,
                  avg(extract(epoch FROM now()-t.created_at))::float8/3600.0
                    AS average_ready_age_hours
           FROM tasks t
           WHERE t.company_id=$1 AND t.state='open' AND t.requires_human=false
             AND (t.checked_out_by IS NULL OR t.checked_out_until < now())
             AND NOT EXISTS(SELECT 1 FROM agent_runs run
                            WHERE run.company_id=t.company_id AND run.task_id=t.id
                              AND run.status='running')
             AND NOT EXISTS(
                 SELECT 1
                 FROM ({effective_overrides}) effective
                 WHERE effective.task_id=t.id AND effective.action='hold'
             )
             AND {gate}"#,
        gate = super::task_admission::FRONTIER_DEPENDENCY_GATE_SQL,
        effective_overrides = super::task_admission::EFFECTIVE_OPERATOR_OVERRIDE_SQL,
    );
    sqlx::query_as::<_, FrontierRow>(&sql)
        .bind(company_id)
        .fetch_one(pool)
        .await
}

fn window_json(days: i32, rows: (DynamicsWindowRow, OutcomeRow, FlowStockRow)) -> Value {
    let (dynamics, outcomes, stocks) = rows;
    let days_float = f64::from(days);
    let coverage_rate = ratio(
        dynamics.candidate_exposures,
        dynamics.eligible_candidate_denominator,
    );
    let hard_task_exposure_rate = ratio(dynamics.hard_task_exposed, dynamics.hard_task_backlog);
    let hard_task_selection_rate = ratio(dynamics.hard_task_selected, dynamics.hard_task_backlog);
    let hard_task_starvation_rate = ratio(dynamics.hard_task_starved, dynamics.hard_task_backlog);
    json!({
        "windowDays":days,
        "decisionSlates":dynamics.decision_slates,
        "candidateExposures":dynamics.candidate_exposures,
        "eligibleCandidateDenominator":dynamics.eligible_candidate_denominator,
        "eligibleDenominatorScope":"bounded_returned_slate_max_50",
        "exposureCoverage":{
            "candidateExposures":dynamics.candidate_exposures,
            "eligibleCandidateDenominator":dynamics.eligible_candidate_denominator,
            "truncatedSlates":dynamics.truncated_slates,
            "omittedEligibleCandidates":(dynamics.eligible_candidate_denominator-
                dynamics.candidate_exposures).max(0),
            "rate":coverage_rate,
            "scope":"returned_candidates_divided_by_eligible_candidates"
        },
        "hardTaskStarvation":{
            "definition":"current open non-human tasks with a required skill or a prior failed run",
            "backlog":dynamics.hard_task_backlog,
            "exposed":dynamics.hard_task_exposed,
            "selected":dynamics.hard_task_selected,
            "starved":dynamics.hard_task_starved,
            "exposureRate":hard_task_exposure_rate,
            "selectionRate":hard_task_selection_rate,
            "starvationRate":hard_task_starvation_rate,
            "scope":"current_task_projection_compared_with_window_slate_evidence"
        },
        "concentration":{
            "selectionEntropyNats":dynamics.selection_entropy,
            "selectionHhi":dynamics.selection_hhi,
            "topAgent":dynamics.top_agent,
            "topAgentShare":dynamics.top_agent_share,
            "topRequiredSkill":dynamics.top_skill,
            "topRequiredSkillSelectedSlateShare":dynamics.top_skill_selected_slate_share,
            "requiredSkillShareDenominator":"selected_decision_slates",
            "repeatedAgentTaskPairShare":dynamics.repeated_agent_task_pair_share,
        },
        "scoreSeparation":{
            "averageSelectedVsRunnerUpGap":dynamics.average_selected_runner_up_score_gap,
        },
        "evidenceFreshness":{
            "staleCandidateExposures":dynamics.stale_evidence_exposures,
        },
        "observedOutcomes":{
            "positive":outcomes.positive_observed,
            "negative":outcomes.negative_observed,
            "missingCensored":outcomes.missing_censored,
            "pendingCensored":outcomes.pending_censored,
            "ambiguousCensored":outcomes.ambiguous_censored,
            "explicitCensored":outcomes.explicit_censored,
            "reopenedCensored":outcomes.reopened_censored,
            "expiredCensored":outcomes.expired_censored,
            "missingCountsAsSuccess":false,
            "missingCountsAsZero":false,
            "lineage":"exploration_offer_claim_run_terminal_receipt_v1",
        },
        "counterfactualShadow":{
            "label":"estimated_score_regret_not_observed_outcome_regret",
            "averageTopVsSelectedScoreRegret":dynamics.average_estimated_score_regret,
            "observed":false,
        },
        "ratesPerDay":{
            "selections":dynamics.decision_slates as f64/days_float,
            "receiptRecordedCompletions":stocks.completion_flow as f64/days_float,
            "appliedClaimAdmissions":stocks.admission_flow as f64/days_float,
            "promotedSkills":stocks.promoted_skill_flow as f64/days_float,
            "memoryEntries":stocks.memory_entry_flow as f64/days_float,
            "memoryBytes":stocks.memory_bytes_flow as f64/days_float,
            "spendUsd":stocks.spend_flow_usd/days_float,
        },
        "flows":{
            "selections":dynamics.decision_slates,
            "receiptRecordedCompletions":stocks.completion_flow,
            "appliedClaimAdmissions":stocks.admission_flow,
            "promotedSkills":stocks.promoted_skill_flow,
            "memoryEntries":stocks.memory_entry_flow,
            "memoryBytes":stocks.memory_bytes_flow,
            "spendUsd":stocks.spend_flow_usd,
        },
        "stocks":{
            "selectionSlates":stocks.selection_stock,
            "terminalTasks":stocks.completed_task_stock,
            "promotedSkills":stocks.promoted_skill_stock,
            "memoryEntries":stocks.memory_entry_stock,
            "memoryBytes":stocks.memory_bytes_stock,
            "lifetimeSpendUsd":stocks.spend_stock_usd,
        }
    })
}

fn ratio(numerator: i64, denominator: i64) -> f64 {
    if denominator <= 0 {
        0.0
    } else {
        numerator as f64 / denominator as f64
    }
}

async fn dynamics_report(
    State(st): State<ConsoleState>,
    Path(company_id): Path<Uuid>,
) -> Result<Json<Value>, ApiError> {
    let Some(pool) = st.company_db.as_ref() else {
        return Err(no_db());
    };
    verify_company(pool, company_id).await?;
    let seven = load_window(pool, company_id, REPORT_WINDOWS_DAYS[0]);
    let thirty = load_window(pool, company_id, REPORT_WINDOWS_DAYS[1]);
    let frontier = load_frontier(pool, company_id);
    let (seven, thirty, frontier) = tokio::try_join!(seven, thirty, frontier)
        .map_err(|error| db_err("load flywheel dynamics", error))?;
    Ok(Json(json!({
        "schema":"hsm.flywheel.dynamics.v1",
        "companyId":company_id,
        "generatedAt":Utc::now(),
        "advisoryOnly":true,
        "explorationEnabled":false,
        "changesSelectorScore":false,
        "changesAdmission":false,
        "readyFrontier":{
            "count":frontier.ready_count,
            "oldestAgeHours":frontier.oldest_ready_age_hours,
            "averageAgeHours":frontier.average_ready_age_hours,
            "authority":"primary_database_current_read_only",
        },
        "windows":[window_json(7,seven),window_json(30,thirty)],
        "notes":[
            "Candidate exposure and score metrics are observations, never execution authority.",
            "Missing receipt-backed completion evidence is censored and never counted as success.",
            "Counterfactual regret compares selector scores only; it is estimated, not an observed outcome.",
            "No randomization, weight updater, replica authority, or admission mutation is enabled."
        ]
    })))
}

pub fn router() -> Router<ConsoleState> {
    Router::new().route(
        "/api/company/companies/:company_id/flywheel/dynamics",
        get(dynamics_report),
    )
}

#[cfg(test)]
mod tests;
