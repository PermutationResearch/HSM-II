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
use sha2::{Digest, Sha256};
use sqlx::types::Json as SqlxJson;
use sqlx::{FromRow, PgPool, Postgres, Transaction};
use uuid::Uuid;

use crate::console::ConsoleState;

use super::flywheel_selector::FlywheelRecommendation;
use super::{db_err, no_db, verify_company};

mod outcome_attribution;
use outcome_attribution::{load_outcomes, OutcomeRow};

const REPORT_WINDOWS_DAYS: [i32; 2] = [7, 30];

type ApiError = (StatusCode, Json<Value>);

#[derive(Debug, FromRow)]
struct DynamicsWindowRow {
    decision_slates: i64,
    candidate_exposures: i64,
    eligible_candidate_denominator: i64,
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

/// Persist a complete bounded slate in the same transaction as its selection
/// decision. Candidate rows precede the sealing header because the deferred FK
/// and insert trigger make a slate impossible to extend after it is sealed.
pub(crate) async fn persist_selection_slate_tx(
    tx: &mut Transaction<'_, Postgres>,
    company_id: Uuid,
    decision_id: Uuid,
    selected_task_id: Uuid,
    candidates: &[FlywheelRecommendation],
) -> Result<Uuid, sqlx::Error> {
    if candidates.is_empty() || candidates.len() > 50 {
        return Err(sqlx::Error::Protocol(
            "selection slate must contain 1..=50 candidates".into(),
        ));
    }
    let selected_index = candidates
        .iter()
        .position(|candidate| candidate.task_id == selected_task_id)
        .ok_or_else(|| sqlx::Error::Protocol("selected task is absent from slate".into()))?;
    let evaluated_at = candidates[0].evaluated_at;
    let selector_version = candidates[0].selector_version;
    if candidates.iter().any(|candidate| {
        candidate.evaluated_at != evaluated_at || candidate.selector_version != selector_version
    }) {
        return Err(sqlx::Error::Protocol(
            "selection slate mixes selector evaluations".into(),
        ));
    }

    let slate_id = Uuid::new_v4();
    for (index, candidate) in candidates.iter().enumerate() {
        let components =
            serde_json::to_value(&candidate.score_components).unwrap_or_else(|_| json!([]));
        let digest = format!("{:x}", Sha256::digest(components.to_string().as_bytes()));
        sqlx::query(
            r#"INSERT INTO company_flywheel_selection_slate_candidates
               (company_id,slate_id,task_id,rank,selected,agent_ref,score,
                score_components,score_components_digest,required_skills,matched_skills,
                capability_fit,evidence_status,evidence_snapshot_digest,
                selector_version,evaluated_at,advisory_only)
               VALUES($1,$2,$3,$4,$5,$6,$7,$8,$9,$10,$11,$12,$13,$14,$15,$16,true)"#,
        )
        .bind(company_id)
        .bind(slate_id)
        .bind(candidate.task_id)
        .bind((index + 1) as i16)
        .bind(index == selected_index)
        .bind(&candidate.agent_ref)
        .bind(candidate.score)
        .bind(SqlxJson(components))
        .bind(digest)
        .bind(SqlxJson(json!(candidate.required_skills)))
        .bind(SqlxJson(json!(candidate.matched_skills)))
        .bind(&candidate.capability_fit)
        .bind(&candidate.bead_evidence.status)
        .bind(&candidate.bead_evidence.snapshot_digest)
        .bind(candidate.selector_version)
        .bind(candidate.evaluated_at)
        .execute(&mut **tx)
        .await?;
    }

    let returned_count = candidates.len() as i16;
    sqlx::query(
        r#"INSERT INTO company_flywheel_selection_slates
           (id,company_id,decision_id,selected_task_id,selected_rank,
            selector_version,evaluated_at,eligible_candidate_count,
            returned_candidate_count,advisory_only)
           VALUES($1,$2,$3,$4,$5,$6,$7,$8,$9,true)"#,
    )
    .bind(slate_id)
    .bind(company_id)
    .bind(decision_id)
    .bind(selected_task_id)
    .bind((selected_index + 1) as i16)
    .bind(selector_version)
    .bind(evaluated_at)
    // The selector returns only eligible candidates. This is the exact,
    // bounded eligible/returned denominator, not an uncapped frontier claim.
    .bind(candidates.len() as i32)
    .bind(returned_count)
    .execute(&mut **tx)
    .await?;
    Ok(slate_id)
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
    json!({
        "windowDays":days,
        "decisionSlates":dynamics.decision_slates,
        "candidateExposures":dynamics.candidate_exposures,
        "eligibleReturnedDenominator":dynamics.eligible_candidate_denominator,
        "eligibleDenominatorScope":"bounded_returned_slate_max_50",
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
            "missingCountsAsSuccess":false,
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
