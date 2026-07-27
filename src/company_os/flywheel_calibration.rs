//! Read-only shadow calibration for the Agent Flywheel selector.
//!
//! This report joins append-only selection decisions to receipt-backed run,
//! gate, spend, reopen, and downstream-unlock outcomes. It never changes the
//! selector score or task admission. Promotion remains a separate held-out
//! evidence decision.

use axum::{
    extract::{Path, Query, State},
    http::StatusCode,
    routing::get,
    Json, Router,
};
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sqlx::{FromRow, PgPool};
use uuid::Uuid;

use crate::console::ConsoleState;

use super::{no_db, verify_company};

const DEFAULT_WINDOW_DAYS: i64 = 30;
const MAX_WINDOW_DAYS: i64 = 180;
const DEFAULT_LIMIT: i64 = 100;
const MAX_LIMIT: i64 = 500;
const MIN_PROMOTION_SAMPLE: usize = 10;

type ApiError = (StatusCode, Json<Value>);

#[derive(Debug, Deserialize)]
struct CalibrationQuery {
    #[serde(default = "default_window_days")]
    window_days: i64,
    #[serde(default = "default_limit")]
    limit: i64,
}

fn default_window_days() -> i64 {
    DEFAULT_WINDOW_DAYS
}

fn default_limit() -> i64 {
    DEFAULT_LIMIT
}

#[derive(Debug, FromRow)]
struct CalibrationRow {
    decision_id: Uuid,
    task_id: Uuid,
    bead_id: Option<String>,
    selector_version: String,
    predicted_score: i64,
    predicted_rank: i64,
    selected_at: DateTime<Utc>,
    completion_outcome: Option<String>,
    completed_at: Option<DateTime<Utc>>,
    verified_quality: Option<f64>,
    latency_ms: Option<f64>,
    cost_usd: f64,
    gate_passed: Option<bool>,
    claim_status: Option<String>,
    reopened: bool,
    direct_downstream: i64,
    downstream_unlocked: i64,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct CalibrationPoint {
    decision_id: Uuid,
    task_id: Uuid,
    bead_id: Option<String>,
    selector_version: String,
    predicted_score: i64,
    predicted_rank: i64,
    selected_at: DateTime<Utc>,
    completion_outcome: Option<String>,
    completed_at: Option<DateTime<Utc>>,
    verified_quality: Option<f64>,
    lead_time_hours: Option<f64>,
    latency_ms: Option<f64>,
    cost_usd: f64,
    gate_passed: Option<bool>,
    claim_status: Option<String>,
    reopened: bool,
    direct_downstream: i64,
    downstream_unlocked: i64,
}

async fn load_rows(
    pool: &PgPool,
    company_id: Uuid,
    window_days: i64,
    limit: i64,
) -> Result<Vec<CalibrationRow>, sqlx::Error> {
    sqlx::query_as::<_, CalibrationRow>(
        r#"WITH decisions AS (
               SELECT decision.*,
                      rank() OVER (
                          PARTITION BY date_trunc('day',decision.created_at),decision.selector_version
                          ORDER BY decision.score DESC,decision.id
                      )::bigint AS predicted_rank
               FROM company_flywheel_selection_decisions decision
               WHERE decision.company_id=$1
                 AND decision.created_at >= now() - make_interval(days => $2::int)
           )
           SELECT decision.id AS decision_id,
                  decision.task_id,
                  bead.bead_id,
                  decision.selector_version,
                  decision.score AS predicted_score,
                  decision.predicted_rank,
                  decision.created_at AS selected_at,
                  completion.outcome AS completion_outcome,
                  completion.created_at AS completed_at,
                  trace.verified_quality,
                  trace.latency_ms,
                  COALESCE(spend.cost_usd,0)::float8 AS cost_usd,
                  gate.gate_passed,
                  claim.status AS claim_status,
                  COALESCE(reopen.reopened,false) AS reopened,
                  COALESCE(downstream.direct_downstream,0) AS direct_downstream,
                  COALESCE(downstream.downstream_unlocked,0) AS downstream_unlocked
           FROM decisions decision
           LEFT JOIN LATERAL (
               SELECT correlation.bead_id
               FROM bead_task_correlations correlation
               WHERE correlation.company_id=decision.company_id
                 AND correlation.task_id=decision.task_id
                 AND correlation.phase='linked'
                 AND correlation.created_at <= decision.created_at
               ORDER BY correlation.created_at DESC,correlation.id DESC LIMIT 1
           ) bead ON true
           LEFT JOIN LATERAL (
               SELECT correlation.outcome,correlation.created_at
               FROM bead_task_correlations correlation
               WHERE correlation.company_id=decision.company_id
                 AND correlation.task_id=decision.task_id
                 AND correlation.phase='completed'
                 AND correlation.created_at >= decision.created_at
                 AND correlation.receipt_id IS NOT NULL
               ORDER BY correlation.created_at ASC,correlation.id ASC LIMIT 1
           ) completion ON true
           LEFT JOIN LATERAL (
               SELECT avg(trace.task_quality)::float8 AS verified_quality,
                      avg(trace.latency_ms)::float8 AS latency_ms
               FROM agent_run_traces trace
               WHERE trace.company_id=decision.company_id
                 AND trace.task_id=decision.task_id
                 AND trace.outcome <> 'settlement_pending'
                 AND trace.created_at >= decision.created_at
                 AND (completion.created_at IS NULL OR trace.created_at <= completion.created_at)
           ) trace ON true
           LEFT JOIN LATERAL (
               SELECT COALESCE(sum(event.amount),0)::float8 AS cost_usd
               FROM spend_events event
               WHERE event.company_id=decision.company_id
                 AND event.task_id=decision.task_id
                 AND event.created_at >= decision.created_at
                 AND (completion.created_at IS NULL OR event.created_at <= completion.created_at)
           ) spend ON true
           LEFT JOIN LATERAL (
               SELECT CASE
                        WHEN operation.status='applied' AND result.gate_evidence_digest IS NOT NULL THEN true
                        WHEN result.classification='gate_failed' OR operation.status IN ('refused','reconciliation_required') THEN false
                        ELSE NULL
                      END AS gate_passed
               FROM company_bead_outbox_operations operation
               LEFT JOIN company_bead_outbox_attempts attempt ON attempt.operation_id=operation.id
               LEFT JOIN company_bead_outbox_attempt_results result ON result.attempt_id=attempt.id
               WHERE operation.company_id=decision.company_id
                 AND operation.task_id=decision.task_id
                 AND operation.operation='close'
                 AND operation.created_at >= decision.created_at
               ORDER BY operation.created_at DESC,attempt.attempt_number DESC NULLS LAST LIMIT 1
           ) gate ON true
           LEFT JOIN LATERAL (
               SELECT operation.status
               FROM company_bead_outbox_operations operation
               WHERE operation.company_id=decision.company_id
                 AND operation.task_id=decision.task_id
                 AND operation.operation='claim'
                 AND operation.created_at >= decision.created_at
               ORDER BY operation.created_at DESC,operation.id DESC LIMIT 1
           ) claim ON true
           LEFT JOIN LATERAL (
               SELECT EXISTS(
                   SELECT 1 FROM governance_events event
                   WHERE event.company_id=decision.company_id
                     AND event.subject_type='task'
                     AND event.subject_id=decision.task_id::text
                     AND event.action='task_state_changed'
                     AND event.payload->>'to'='open'
                     AND completion.created_at IS NOT NULL
                     AND event.created_at > completion.created_at
               ) AS reopened
           ) reopen ON true
           LEFT JOIN LATERAL (
               SELECT count(*)::bigint AS direct_downstream,
                      count(*) FILTER (
                          WHERE completion.outcome='success'
                            AND NOT EXISTS (
                                SELECT 1
                                FROM task_dependencies other_edge
                                JOIN tasks prerequisite ON prerequisite.id=other_edge.depends_on_task_id
                                WHERE other_edge.company_id=edge.company_id
                                  AND other_edge.task_id=edge.task_id
                                  AND prerequisite.state NOT IN ('done','closed','cancelled')
                            )
                      )::bigint AS downstream_unlocked
               FROM task_dependencies edge
               WHERE edge.company_id=decision.company_id
                 AND edge.depends_on_task_id=decision.task_id
           ) downstream ON true
           ORDER BY decision.created_at DESC,decision.id DESC
           LIMIT $3"#,
    )
    .bind(company_id)
    .bind(window_days)
    .bind(limit)
    .fetch_all(pool)
    .await
}

fn ratio(numerator: usize, denominator: usize) -> Option<f64> {
    (denominator > 0).then_some(numerator as f64 / denominator as f64)
}

fn average(values: &[f64]) -> Option<f64> {
    (!values.is_empty()).then(|| values.iter().sum::<f64>() / values.len() as f64)
}

async fn calibration_report(
    State(st): State<ConsoleState>,
    Path(company_id): Path<Uuid>,
    Query(query): Query<CalibrationQuery>,
) -> Result<Json<Value>, ApiError> {
    let Some(pool) = st.company_db.as_ref() else {
        return Err(no_db());
    };
    verify_company(pool, company_id).await?;
    let window_days = query.window_days.clamp(1, MAX_WINDOW_DAYS);
    let limit = query.limit.clamp(1, MAX_LIMIT);
    let rows = load_rows(pool, company_id, window_days, limit)
        .await
        .map_err(|error| {
            (
                StatusCode::INTERNAL_SERVER_ERROR,
                Json(json!({"error":error.to_string()})),
            )
        })?;

    let points: Vec<CalibrationPoint> = rows
        .into_iter()
        .map(|row| CalibrationPoint {
            decision_id: row.decision_id,
            task_id: row.task_id,
            bead_id: row.bead_id,
            selector_version: row.selector_version,
            predicted_score: row.predicted_score,
            predicted_rank: row.predicted_rank,
            selected_at: row.selected_at,
            completion_outcome: row.completion_outcome,
            completed_at: row.completed_at,
            verified_quality: row.verified_quality,
            lead_time_hours: row.completed_at.map(|completed| {
                completed
                    .signed_duration_since(row.selected_at)
                    .num_seconds()
                    .max(0) as f64
                    / 3600.0
            }),
            latency_ms: row.latency_ms,
            cost_usd: row.cost_usd,
            gate_passed: row.gate_passed,
            claim_status: row.claim_status,
            reopened: row.reopened,
            direct_downstream: row.direct_downstream,
            downstream_unlocked: row.downstream_unlocked,
        })
        .collect();

    let completed: Vec<_> = points
        .iter()
        .filter(|point| point.completion_outcome.is_some())
        .collect();
    let quality: Vec<f64> = points
        .iter()
        .filter_map(|point| point.verified_quality)
        .collect();
    let lead_time: Vec<f64> = points
        .iter()
        .filter_map(|point| point.lead_time_hours)
        .collect();
    let gate_observed: Vec<bool> = points
        .iter()
        .filter_map(|point| point.gate_passed)
        .collect();
    let gate_passes = gate_observed.iter().filter(|passed| **passed).count();
    let claim_observed: Vec<_> = points
        .iter()
        .filter_map(|point| point.claim_status.as_deref())
        .collect();
    let failed_claims = claim_observed
        .iter()
        .filter(|status| matches!(**status, "refused" | "reconciliation_required"))
        .count();
    let reopened = completed.iter().filter(|point| point.reopened).count();

    Ok(Json(json!({
        "schema":"hsm.flywheel.shadow-calibration.v1",
        "companyId":company_id,
        "generatedAt":Utc::now(),
        "windowDays":window_days,
        "advisoryOnly":true,
        "changesSelectorScore":false,
        "promotionGate":"held_out_evidence_and_explicit_approval_required",
        "status":if completed.len() >= MIN_PROMOTION_SAMPLE {"shadow_evaluable"} else {"insufficient_outcomes"},
        "minimumPromotionSample":MIN_PROMOTION_SAMPLE,
        "summary":{
            "recordedDecisions":points.len(),
            "observedOutcomes":completed.len(),
            "averageVerifiedQuality":average(&quality),
            "averageLeadTimeHours":average(&lead_time),
            "totalCostUsd":points.iter().map(|point| point.cost_usd).sum::<f64>(),
            "gatePassRate":ratio(gate_passes,gate_observed.len()),
            "gatePassProbabilityShadowEstimate":(gate_passes as f64 + 1.0)/(gate_observed.len() as f64 + 2.0),
            "failedOrReconciledClaimRate":ratio(failed_claims,claim_observed.len()),
            "reopenRate":ratio(reopened,completed.len()),
            "downstreamActuallyUnlocked":points.iter().map(|point| point.downstream_unlocked).sum::<i64>(),
        },
        "rankQualityPairs":points.iter().filter_map(|point| point.verified_quality.map(|quality| json!({
            "decisionId":point.decision_id,
            "predictedRank":point.predicted_rank,
            "predictedScore":point.predicted_score,
            "verifiedQuality":quality,
        }))).collect::<Vec<_>>(),
        "points":points,
        "notes":[
            "Predicted rank is the score rank among recorded selection decisions in the same UTC day and selector version.",
            "Missing outcomes remain missing; they are never scored as failures or successes.",
            "This endpoint is observability only and is not consumed by task admission or selector scoring."
        ]
    })))
}

pub fn router() -> Router<ConsoleState> {
    Router::new().route(
        "/api/company/companies/:company_id/flywheel/calibration-report",
        get(calibration_report),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::{
        body::{to_bytes, Body},
        http::{Method, Request},
    };
    use serde_json::json;
    use tower::ServiceExt;

    #[sqlx::test(migrations = "./migrations")]
    async fn report_joins_predictions_to_verified_outcomes_without_promoting_them(pool: PgPool) {
        let company_id: Uuid = sqlx::query_scalar(
            "INSERT INTO companies(slug,display_name) VALUES('flywheel-calibration','Flywheel Calibration') RETURNING id",
        )
        .fetch_one(&pool)
        .await
        .unwrap();
        let task_id: Uuid = sqlx::query_scalar(
            "INSERT INTO tasks(company_id,title,state,display_number) VALUES($1,'Calibrate','done',1) RETURNING id",
        )
        .bind(company_id)
        .fetch_one(&pool)
        .await
        .unwrap();
        let downstream_id: Uuid = sqlx::query_scalar(
            "INSERT INTO tasks(company_id,title,state,display_number) VALUES($1,'Downstream','open',2) RETURNING id",
        )
        .bind(company_id)
        .fetch_one(&pool)
        .await
        .unwrap();
        sqlx::query("INSERT INTO task_dependencies(company_id,task_id,depends_on_task_id,created_by) VALUES($1,$2,$3,'test')")
            .bind(company_id).bind(downstream_id).bind(task_id).execute(&pool).await.unwrap();
        let selection_receipt: Uuid = sqlx::query_scalar(
            "INSERT INTO governance_events(company_id,actor,action,subject_type,subject_id,payload) VALUES($1,'operator','authored_flywheel_selection_recorded','task',$2,'{}') RETURNING id",
        )
        .bind(company_id).bind(task_id.to_string()).fetch_one(&pool).await.unwrap();
        sqlx::query(
            r#"INSERT INTO company_flywheel_selection_decisions
               (company_id,task_id,idempotency_key,selector_version,score,score_components,required_skills,matched_skills,capability_fit,recommendation,created_by,receipt_id,created_at)
               VALUES($1,$2,'calibration-decision','hsm.flywheel.selector.v1',90,'[]','[]','[]','not_required','{}','operator',$3,now()-interval '2 hours')"#,
        )
        .bind(company_id).bind(task_id).bind(selection_receipt).execute(&pool).await.unwrap();
        sqlx::query("INSERT INTO bead_task_correlations(company_id,bead_id,task_id,phase,provenance,created_by,created_at) VALUES($1,'hsm-calibrate',$2,'linked','test','test',now()-interval '3 hours')")
            .bind(company_id).bind(task_id).execute(&pool).await.unwrap();
        let run_id: Uuid = sqlx::query_scalar(
            "INSERT INTO agent_runs(company_id,task_id,status,external_system,started_at,finished_at) VALUES($1,$2,'success','test',now()-interval '90 minutes',now()-interval '1 hour') RETURNING id",
        )
        .bind(company_id).bind(task_id).fetch_one(&pool).await.unwrap();
        let completion_receipt: Uuid = sqlx::query_scalar(
            "INSERT INTO governance_events(company_id,actor,action,subject_type,subject_id,payload,created_at) VALUES($1,'worker','task_completed','task',$2,'{}',now()-interval '1 hour') RETURNING id",
        )
        .bind(company_id).bind(task_id.to_string()).fetch_one(&pool).await.unwrap();
        sqlx::query("INSERT INTO bead_task_correlations(company_id,bead_id,task_id,run_id,receipt_id,phase,outcome,provenance,created_by,created_at) VALUES($1,'hsm-calibrate',$2,$3,$4,'completed','success','test','test',now()-interval '1 hour')")
            .bind(company_id).bind(task_id).bind(run_id).bind(completion_receipt).execute(&pool).await.unwrap();
        sqlx::query("INSERT INTO agent_run_traces(company_id,run_id,task_id,actor,prompt_hash,outcome,task_quality,latency_ms,created_at) VALUES($1,$2,$3,'worker','hash','success',88,1200,now()-interval '70 minutes')")
            .bind(company_id).bind(run_id).bind(task_id).execute(&pool).await.unwrap();
        sqlx::query("INSERT INTO spend_events(company_id,task_id,kind,amount,created_at) VALUES($1,$2,'tokens',1.25,now()-interval '80 minutes')")
            .bind(company_id).bind(task_id).execute(&pool).await.unwrap();

        let state = ConsoleState::new(
            std::path::PathBuf::from("/tmp/hsm-flywheel-calibration"),
            Some(pool.clone()),
        );
        let response = router()
            .with_state(state)
            .oneshot(
                Request::builder()
                    .method(Method::GET)
                    .uri(format!(
                        "/api/company/companies/{company_id}/flywheel/calibration-report?window_days=30"
                    ))
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::OK);
        let body: Value =
            serde_json::from_slice(&to_bytes(response.into_body(), 1024 * 1024).await.unwrap())
                .unwrap();
        assert_eq!(body["advisoryOnly"], true);
        assert_eq!(body["changesSelectorScore"], false);
        assert_eq!(body["summary"]["observedOutcomes"], 1);
        assert_eq!(body["summary"]["downstreamActuallyUnlocked"], 1);
        assert_eq!(body["points"][0]["verifiedQuality"], json!(88.0));
        assert_eq!(body["points"][0]["completionOutcome"], "success");
        assert_eq!(body["status"], "insufficient_outcomes");
    }
}
