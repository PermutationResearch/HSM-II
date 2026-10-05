//! Read-only route-label calibration for immutable Trace Router decisions.
//!
//! The scored target is route complexity, never run success. Reports remain
//! descriptive unless immutable policy evidence proves the evaluation slice
//! lies after the model's training cutoff.

use std::collections::BTreeMap;

use axum::{
    extract::{Path, Query, State},
    http::{HeaderMap, StatusCode},
    routing::get,
    Json, Router,
};
use chrono::{DateTime, Duration, Utc};
use serde::Deserialize;
use serde_json::{json, Value};
use sqlx::types::Json as SqlxJson;
use sqlx::{FromRow, PgPool};
use uuid::Uuid;

use crate::console::ConsoleState;

use super::{db_err, no_db, verify_company};

const REPORT_SCHEMA: &str = "hsm.company_os.trace_router_calibration_report.v1";
const TARGET_EVENT: &str = "hsm.company_os.trace_router.route_complexity_event.v1";
const SCORER_VERSION: &str = "hsm.company_os.trace_router.binary_brier_p_substantive.v1";
const BINNING_VERSION: &str = "hsm.company_os.calibration.equal_width_10.v1";
const SPLIT_VERSION: &str = "hsm.company_os.chronological_80_20.v1";
const DEFAULT_WINDOW_DAYS: i64 = 30;
const MAX_WINDOW_DAYS: i64 = 180;
const DEFAULT_LIMIT: i64 = 2_000;
const MAX_LIMIT: i64 = 5_000;
const MATURITY_HORIZON_HOURS: i64 = 24;
const MIN_EVALUATION_SUPPORT: usize = 50;
const MIN_CLASS_SUPPORT: usize = 10;

type ApiError = (StatusCode, Json<Value>);

#[derive(Debug, Deserialize)]
struct CalibrationQuery {
    #[serde(default = "default_window_days")]
    window_days: i64,
    #[serde(default = "default_limit")]
    limit: i64,
    policy_digest: Option<String>,
    risk_slice: Option<String>,
    compare_policy_digest: Option<String>,
}

fn default_window_days() -> i64 {
    DEFAULT_WINDOW_DAYS
}

fn default_limit() -> i64 {
    DEFAULT_LIMIT
}

#[derive(Clone, Debug, FromRow)]
struct CalibrationRow {
    decision_id: Uuid,
    decided_at: DateTime<Utc>,
    router_version_id: Option<Uuid>,
    risk_level: Option<String>,
    payload: SqlxJson<Value>,
    run_id: Option<Uuid>,
    run_status: Option<String>,
    run_started_at: Option<DateTime<Utc>>,
    run_finished_at: Option<DateTime<Utc>>,
    decisions_for_run: i64,
    traces: SqlxJson<Value>,
    gateway_event_count: i64,
    known_cost_event_count: i64,
    cost_usd: Option<f64>,
    gateway_latency_ms: Option<f64>,
}

#[derive(Clone, Debug)]
struct Forecast {
    policy_digest: String,
    p_substantive: f64,
    fallback_reasons: Vec<String>,
}

#[derive(Clone, Debug, Deserialize)]
struct TraceSample {
    outcome: String,
    total_tool_calls: i64,
    decision_id: Option<String>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum RouteComplexityEvent {
    ThinLocal,
    SubstantiveRlm,
}

impl RouteComplexityEvent {
    fn y(self) -> f64 {
        match self {
            Self::ThinLocal => 0.0,
            Self::SubstantiveRlm => 1.0,
        }
    }

    fn as_str(self) -> &'static str {
        match self {
            Self::ThinLocal => "thin_local_event",
            Self::SubstantiveRlm => "substantive_rlm_event",
        }
    }
}

#[derive(Clone, Debug)]
struct Observation {
    event: Option<RouteComplexityEvent>,
    censor_reason: Option<&'static str>,
}

#[derive(Clone, Debug)]
struct MetricPoint {
    probability: f64,
    event: RouteComplexityEvent,
}

#[derive(Clone, Debug)]
struct MetricSummary {
    brier_score: Option<f64>,
    expected_calibration_error: Option<f64>,
    bins: Vec<Value>,
}

#[derive(Clone, Debug, Eq, Ord, PartialEq, PartialOrd)]
struct CohortKey {
    policy_digest: String,
    router_version_id: Option<Uuid>,
    risk_slice: String,
    gate_slice: String,
}

async fn load_rows(
    pool: &PgPool,
    company_id: Uuid,
    window_days: i64,
    limit: i64,
    as_of: DateTime<Utc>,
    policy_digest: Option<&str>,
    risk_slice: Option<&str>,
    compare_policy_digest: Option<&str>,
) -> Result<(Vec<CalibrationRow>, bool), sqlx::Error> {
    let mut tx = company_os_core::database::begin_tenant_transaction(pool, company_id).await?;
    let mut rows = sqlx::query_as::<_, CalibrationRow>(
        r#"WITH recent AS (
               SELECT decision.*
                 FROM public.trace_router_decisions decision
                WHERE decision.company_id=$1
                  AND decision.created_at >= $4-make_interval(days=>$2::int)
                  AND decision.created_at < $4
                  AND ($5::text IS NULL OR
                       decision.features #>> '{decision_evidence,policy_digest}'=$5 OR
                       ($7::text IS NOT NULL AND
                        decision.features #>> '{decision_evidence,policy_digest}'=$7))
                  AND ($6::text IS NULL OR
                       COALESCE(NULLIF(lower(btrim(decision.risk_level)),''),'unknown')=$6)
                ORDER BY decision.created_at ASC,decision.id ASC
                LIMIT $3+1
           )
           SELECT decision.id AS decision_id,
                  decision.created_at AS decided_at,
                  decision.router_version_id,
                  decision.risk_level,
                  decision.features AS payload,
                  decision.run_id,
                  run.status AS run_status,
                  run.started_at AS run_started_at,
                  run.finished_at AS run_finished_at,
                  CASE WHEN decision.run_id IS NULL THEN 0 ELSE
                    (SELECT count(*) FROM public.trace_router_decisions sibling
                      WHERE sibling.company_id=decision.company_id
                        AND sibling.run_id=decision.run_id)
                  END AS decisions_for_run,
                  COALESCE((
                    SELECT jsonb_agg(jsonb_build_object(
                        'id',trace.id,
                        'outcome',trace.outcome,
                        'total_tool_calls',trace.total_tool_calls,
                        'decision_id',trace.context_snapshot #>>
                          '{trace_router,decision_projection,decision_id}'
                    ) ORDER BY trace.created_at ASC,trace.id ASC)
                      FROM public.agent_run_traces trace
                     WHERE trace.company_id=decision.company_id
                       AND trace.run_id=decision.run_id
                       AND trace.outcome <> 'settlement_pending'
                       AND trace.trace_complete
                  ),'[]'::jsonb) AS traces,
                  COALESCE(gateway.event_count,0) AS gateway_event_count,
                  COALESCE(gateway.known_cost_count,0) AS known_cost_event_count,
                  gateway.cost_usd,
                  gateway.gateway_latency_ms
             FROM recent decision
             LEFT JOIN public.agent_runs run
               ON run.company_id=decision.company_id AND run.id=decision.run_id
             LEFT JOIN LATERAL (
                 SELECT count(*)::bigint AS event_count,
                        count(event.cost_usd)::bigint AS known_cost_count,
                        sum(event.cost_usd)::float8 AS cost_usd,
                        sum(event.latency_ms)::float8 AS gateway_latency_ms
                   FROM public.llm_gateway_events event
                  WHERE event.company_id=decision.company_id
                    AND event.run_id=decision.run_id
             ) gateway ON true
            ORDER BY decision.created_at ASC,decision.id ASC"#,
    )
    .bind(company_id)
    .bind(window_days)
    .bind(limit)
    .bind(as_of)
    .bind(policy_digest)
    .bind(risk_slice)
    .bind(compare_policy_digest)
    .fetch_all(&mut *tx)
    .await?;
    tx.commit().await?;
    let truncated = rows.len() > limit as usize;
    if truncated {
        rows.truncate(limit as usize);
    }
    Ok((rows, truncated))
}

fn parse_forecast(row: &CalibrationRow) -> Result<Forecast, &'static str> {
    let status = row
        .payload
        .0
        .get("decision_evidence_status")
        .and_then(|value| value.get("state"))
        .and_then(Value::as_str);
    if status != Some("available") {
        return Err("decision_evidence_unavailable");
    }
    let evidence = row
        .payload
        .0
        .get("decision_evidence")
        .and_then(Value::as_object)
        .ok_or("decision_evidence_invalid")?;
    if evidence.get("schema_version").and_then(Value::as_str)
        != Some("hsm.company_os.decision_evidence.v1")
    {
        return Err("decision_evidence_schema_unsupported");
    }
    let candidates = evidence
        .get("candidates")
        .and_then(Value::as_array)
        .ok_or("candidate_distribution_missing")?;
    let probability = |action: &str| {
        candidates
            .iter()
            .find(|candidate| candidate.get("action").and_then(Value::as_str) == Some(action))
            .and_then(|candidate| candidate.get("probability"))
            .and_then(Value::as_f64)
    };
    let p_thin = probability("thin_local").ok_or("candidate_distribution_missing")?;
    let p_substantive = probability("substantive_rlm").ok_or("candidate_distribution_missing")?;
    if !p_thin.is_finite()
        || !p_substantive.is_finite()
        || !(0.0..=1.0).contains(&p_thin)
        || !(0.0..=1.0).contains(&p_substantive)
        || (p_thin + p_substantive - 1.0).abs() > 1e-9
    {
        return Err("candidate_distribution_invalid");
    }
    let fallback_reasons = evidence
        .get("fallback")
        .and_then(|fallback| fallback.get("reason_codes"))
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .map(str::to_string)
        .collect();
    let required_string = |field: &str| {
        evidence
            .get(field)
            .and_then(Value::as_str)
            .filter(|value| !value.trim().is_empty())
            .map(str::to_string)
            .ok_or("decision_evidence_invalid")
    };
    let policy_digest = required_string("policy_digest")?;
    required_string("input_digest")?;
    required_string("chosen_action")?;
    required_string("effective_action")?;
    Ok(Forecast {
        policy_digest,
        p_substantive,
        fallback_reasons,
    })
}

fn parse_traces(row: &CalibrationRow) -> Result<Vec<TraceSample>, &'static str> {
    serde_json::from_value(row.traces.0.clone()).map_err(|_| "trace_evidence_invalid")
}

fn choose_trace(row: &CalibrationRow) -> Result<TraceSample, &'static str> {
    let traces = parse_traces(row)?;
    let decision_id = row.decision_id.to_string();
    let exact = traces
        .iter()
        .filter(|trace| trace.decision_id.as_deref() == Some(decision_id.as_str()))
        .cloned()
        .collect::<Vec<_>>();
    match exact.as_slice() {
        [trace] => return Ok(trace.clone()),
        [_, _, ..] => return Err("ambiguous_exact_trace_match"),
        [] => {}
    }
    if row.decisions_for_run > 1 {
        return Err("ambiguous_decision_outcome_link");
    }
    match traces.as_slice() {
        [] => Err("missing_trace"),
        [trace] => Ok(trace.clone()),
        _ => Err("ambiguous_run_trace"),
    }
}

fn derive_route_complexity_event(
    trace_outcome: &str,
    total_tool_calls: i64,
) -> RouteComplexityEvent {
    if trace_outcome == "success" && total_tool_calls == 0 {
        RouteComplexityEvent::ThinLocal
    } else {
        RouteComplexityEvent::SubstantiveRlm
    }
}

fn derive_observation(row: &CalibrationRow, as_of: DateTime<Utc>) -> Observation {
    let Some(run_id) = row.run_id else {
        return Observation {
            event: None,
            censor_reason: Some("missing_run_id"),
        };
    };
    let _ = run_id;
    let Some(status_text) = row.run_status.as_deref() else {
        return Observation {
            event: None,
            censor_reason: Some("missing_run"),
        };
    };
    let Some(status) = super::run_status::RunStatus::parse(status_text) else {
        return Observation {
            event: None,
            censor_reason: Some("invalid_run_status"),
        };
    };
    if !status.is_finished() {
        let reason = if row.decided_at + Duration::hours(MATURITY_HORIZON_HOURS) > as_of {
            "right_censored_maturity_horizon"
        } else {
            "nonterminal_after_maturity_horizon"
        };
        return Observation {
            event: None,
            censor_reason: Some(reason),
        };
    }
    if status == super::run_status::RunStatus::Waiting {
        return Observation {
            event: None,
            censor_reason: Some("operator_handoff_not_scored_v1"),
        };
    }
    let Some(finished_at) = row.run_finished_at else {
        return Observation {
            event: None,
            censor_reason: Some("terminal_run_missing_finished_at"),
        };
    };
    if finished_at < row.decided_at
        || row
            .run_started_at
            .is_some_and(|started_at| finished_at < started_at)
    {
        return Observation {
            event: None,
            censor_reason: Some("invalid_run_chronology"),
        };
    }
    let trace = match choose_trace(row) {
        Ok(trace) => trace,
        Err(reason) => {
            return Observation {
                event: None,
                censor_reason: Some(reason),
            };
        }
    };
    let outcomes_agree = match status {
        super::run_status::RunStatus::Success => trace.outcome == "success",
        super::run_status::RunStatus::Error => {
            matches!(trace.outcome.as_str(), "error" | "timeout")
        }
        super::run_status::RunStatus::Cancelled => trace.outcome == "cancelled",
        _ => false,
    };
    if !outcomes_agree || trace.total_tool_calls < 0 {
        return Observation {
            event: None,
            censor_reason: Some("trace_run_outcome_disagreement"),
        };
    }
    Observation {
        event: Some(derive_route_complexity_event(
            &trace.outcome,
            trace.total_tool_calls,
        )),
        censor_reason: None,
    }
}

fn metric_summary(points: &[MetricPoint]) -> MetricSummary {
    let brier_score = (!points.is_empty()).then(|| {
        points
            .iter()
            .map(|point| (point.probability - point.event.y()).powi(2))
            .sum::<f64>()
            / points.len() as f64
    });
    let mut bin_points: Vec<Vec<&MetricPoint>> = (0..10).map(|_| Vec::new()).collect();
    for point in points {
        let index = ((point.probability * 10.0).floor() as usize).min(9);
        bin_points[index].push(point);
    }
    let bins = bin_points
        .iter()
        .enumerate()
        .map(|(index, bin)| {
            let mean_probability = (!bin.is_empty())
                .then(|| bin.iter().map(|point| point.probability).sum::<f64>() / bin.len() as f64);
            let event_rate = (!bin.is_empty())
                .then(|| bin.iter().map(|point| point.event.y()).sum::<f64>() / bin.len() as f64);
            json!({
                "index":index,
                "lowerInclusive":index as f64 / 10.0,
                "upperExclusive":if index == 9 {Value::Null} else {json!((index+1) as f64 / 10.0)},
                "includesOne":index == 9,
                "count":bin.len(),
                "meanProbability":mean_probability,
                "eventRate":event_rate,
            })
        })
        .collect::<Vec<_>>();
    let expected_calibration_error = (!points.is_empty()).then(|| {
        bins.iter()
            .filter_map(|bin| {
                let count = bin["count"].as_u64()? as f64;
                let mean = bin["meanProbability"].as_f64()?;
                let rate = bin["eventRate"].as_f64()?;
                Some((count / points.len() as f64) * (mean - rate).abs())
            })
            .sum()
    });
    MetricSummary {
        brier_score,
        expected_calibration_error,
        bins,
    }
}

fn risk_slice(row: &CalibrationRow) -> String {
    row.risk_level
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(str::to_ascii_lowercase)
        .unwrap_or_else(|| "unknown".into())
}

fn gate_slice(forecast: Option<&Forecast>) -> String {
    match forecast {
        Some(forecast) if forecast.fallback_reasons.is_empty() => "unchanged".into(),
        Some(_) => "fallback".into(),
        None => "unknown".into(),
    }
}

fn mean(values: impl Iterator<Item = f64>) -> Option<f64> {
    let values = values.filter(|value| value.is_finite()).collect::<Vec<_>>();
    (!values.is_empty()).then(|| values.iter().sum::<f64>() / values.len() as f64)
}

fn attach_artifact_digest(mut artifact: Value) -> Value {
    let artifact_digest = super::governed_effect::canonical_digest(&artifact);
    artifact
        .as_object_mut()
        .expect("calibration artifacts are JSON objects")
        .insert("artifactDigest".into(), Value::String(artifact_digest));
    artifact
}

fn operational_summary(rows: &[&CalibrationRow], as_of: DateTime<Utc>) -> Value {
    let forecasts = rows
        .iter()
        .map(|row| parse_forecast(row).ok())
        .collect::<Vec<_>>();
    let observations = rows
        .iter()
        .map(|row| derive_observation(row, as_of))
        .collect::<Vec<_>>();
    let fallback_count = forecasts
        .iter()
        .flatten()
        .filter(|forecast| !forecast.fallback_reasons.is_empty())
        .count();
    let mut fallback_reasons = BTreeMap::<String, usize>::new();
    for forecast in forecasts.iter().flatten() {
        for reason in &forecast.fallback_reasons {
            *fallback_reasons.entry(reason.clone()).or_default() += 1;
        }
    }
    let mut events = BTreeMap::<String, usize>::new();
    let mut censoring = BTreeMap::<String, usize>::new();
    for observation in &observations {
        if let Some(event) = observation.event {
            *events.entry(event.as_str().into()).or_default() += 1;
        }
        if let Some(reason) = observation.censor_reason {
            *censoring.entry(reason.into()).or_default() += 1;
        }
    }
    let complete_costs = rows.iter().filter_map(|row| {
        (row.gateway_event_count > 0 && row.known_cost_event_count == row.gateway_event_count)
            .then_some(row.cost_usd)
            .flatten()
    });
    let gateway_latencies = rows.iter().filter_map(|row| {
        (row.gateway_event_count > 0)
            .then_some(row.gateway_latency_ms)
            .flatten()
    });
    let run_latencies = rows.iter().filter_map(|row| {
        row.run_started_at
            .zip(row.run_finished_at)
            .map(|(start, finish)| (finish - start).num_milliseconds() as f64)
            .filter(|value| *value >= 0.0)
    });
    json!({
        "decisions":rows.len(),
        "forecastAvailable":forecasts.iter().flatten().count(),
        "observed":observations.iter().filter(|item| item.event.is_some()).count(),
        "censored":observations.iter().filter(|item| item.censor_reason.is_some()).count(),
        "fallbackRate":(!rows.is_empty()).then(|| fallback_count as f64 / rows.len() as f64),
        "fallbackReasons":fallback_reasons,
        "routeComplexityEvents":events,
        "censoringReasons":censoring,
        "cost":{
            "completeDecisions":rows.iter().filter(|row| row.gateway_event_count > 0 && row.known_cost_event_count == row.gateway_event_count).count(),
            "unknownDecisions":rows.iter().filter(|row| row.gateway_event_count == 0 || row.known_cost_event_count != row.gateway_event_count).count(),
            "meanCompleteCostUsd":mean(complete_costs),
            "missingCountsAsZero":false,
        },
        "latency":{
            "gatewayCompleteDecisions":rows.iter().filter(|row| row.gateway_event_count > 0 && row.gateway_latency_ms.is_some()).count(),
            "meanGatewayLatencyMs":mean(gateway_latencies),
            "runCompleteDecisions":rows.iter().filter(|row| row.run_started_at.zip(row.run_finished_at).is_some()).count(),
            "meanRunWallClockLatencyMs":mean(run_latencies),
        }
    })
}

fn cohort_json(
    key: &CohortKey,
    rows: &[&CalibrationRow],
    as_of: DateTime<Utc>,
    truncated: bool,
) -> Value {
    let evaluation_count = if rows.is_empty() {
        0
    } else {
        rows.len().div_ceil(5)
    };
    let reference_count = rows.len().saturating_sub(evaluation_count);
    let evaluation = &rows[reference_count..];
    let mut points = Vec::new();
    let mut censored = BTreeMap::<String, usize>::new();
    let mut positives = 0;
    let mut negatives = 0;
    for row in evaluation {
        let forecast = parse_forecast(row);
        let observation = derive_observation(row, as_of);
        match (forecast, observation.event) {
            (Ok(forecast), Some(event)) => {
                positives += usize::from(event == RouteComplexityEvent::SubstantiveRlm);
                negatives += usize::from(event == RouteComplexityEvent::ThinLocal);
                points.push(MetricPoint {
                    probability: forecast.p_substantive,
                    event,
                });
            }
            (Err(reason), _) => *censored.entry(reason.into()).or_default() += 1,
            (_, None) => {
                *censored
                    .entry(
                        observation
                            .censor_reason
                            .unwrap_or("unknown_censoring")
                            .into(),
                    )
                    .or_default() += 1
            }
        }
    }
    let metrics = metric_summary(&points);
    let support_complete = points.len() >= MIN_EVALUATION_SUPPORT
        && positives >= MIN_CLASS_SUPPORT
        && negatives >= MIN_CLASS_SUPPORT;
    let status = if truncated {
        "not_evaluable_truncated_cohort"
    } else if evaluation.is_empty() || !support_complete {
        "not_evaluable_insufficient_support"
    } else if !censored.is_empty() {
        "not_evaluable_censored_evaluation"
    } else {
        // trace_router_versions.evidence is mutable JSON, not an immutable
        // training-artifact authority. Chronology is useful evidence, but it
        // cannot upgrade this report into a held-out calibration claim.
        "descriptive_chronological_evaluation"
    };
    let decision_ids = rows
        .iter()
        .map(|row| row.decision_id.to_string())
        .collect::<Vec<_>>();
    let decision_id_digest = super::governed_effect::canonical_digest(&json!(decision_ids));
    attach_artifact_digest(json!({
        "policyDigest":key.policy_digest,
        "routerVersionId":key.router_version_id,
        "riskSlice":key.risk_slice,
        "gateSlice":key.gate_slice,
        "status":status,
        "targetEvent":TARGET_EVENT,
        "scorerVersion":SCORER_VERSION,
        "binningVersion":BINNING_VERSION,
        "modelHoldoutStatus":"unverified_training_cutoff",
        "modelHoldoutReasonCodes":["immutable_training_artifact_authority_unavailable"],
        "chronologicalSplit":{
            "version":SPLIT_VERSION,
            "ordering":"decided_at_asc_decision_id_asc",
            "referenceDecisions":reference_count,
            "evaluationDecisions":evaluation_count,
            "evaluationStartsAt":evaluation.first().map(|row| row.decided_at),
        },
        "support":{
            "minimumObservedEvaluation":MIN_EVALUATION_SUPPORT,
            "minimumPerClass":MIN_CLASS_SUPPORT,
            "observedEvaluation":points.len(),
            "positiveEvents":positives,
            "negativeEvents":negatives,
            "complete":support_complete,
        },
        "observedOnlyMetrics":{
            "brierScore":metrics.brier_score,
            "expectedCalibrationError":metrics.expected_calibration_error,
            "bins":metrics.bins,
        },
        "censoring":{
            "evaluationCensored":censored.values().sum::<usize>(),
            "byReason":censored,
            "missingCountsAsSuccess":false,
            "missingCountsAsZero":false,
        },
        "operational":operational_summary(rows,as_of),
        "decisionCount":rows.len(),
        "decisionIds":decision_ids,
        "decisionIdDigest":decision_id_digest,
    }))
}

fn comparison_json(cohorts: &[Value], left: &str, right: &str) -> Value {
    let mut comparisons = Vec::new();
    for left_cohort in cohorts
        .iter()
        .filter(|cohort| cohort["policyDigest"] == left)
    {
        let risk = left_cohort["riskSlice"].as_str();
        let gate = left_cohort["gateSlice"].as_str();
        let Some(right_cohort) = cohorts.iter().find(|cohort| {
            cohort["policyDigest"] == right
                && cohort["riskSlice"].as_str() == risk
                && cohort["gateSlice"].as_str() == gate
        }) else {
            continue;
        };
        let left_brier = left_cohort["observedOnlyMetrics"]["brierScore"].as_f64();
        let right_brier = right_cohort["observedOnlyMetrics"]["brierScore"].as_f64();
        let left_ece = left_cohort["observedOnlyMetrics"]["expectedCalibrationError"].as_f64();
        let right_ece = right_cohort["observedOnlyMetrics"]["expectedCalibrationError"].as_f64();
        comparisons.push(json!({
            "riskSlice":risk,
            "gateSlice":gate,
            "left":{"policyDigest":left,"artifactDigest":left_cohort["artifactDigest"]},
            "right":{"policyDigest":right,"artifactDigest":right_cohort["artifactDigest"]},
            "descriptiveDeltaRightMinusLeft":{
                "brierScore":right_brier.zip(left_brier).map(|(right,left)| right-left),
                "expectedCalibrationError":right_ece.zip(left_ece).map(|(right,left)| right-left),
            },
            "causalClaim":false,
        }));
    }
    json!({
        "status":if comparisons.is_empty() {"not_comparable_exact_slice_missing"} else {"descriptive_only"},
        "leftPolicyDigest":left,
        "rightPolicyDigest":right,
        "comparisons":comparisons,
    })
}

fn build_report(
    company_id: Uuid,
    rows: &[CalibrationRow],
    as_of: DateTime<Utc>,
    window_days: i64,
    record_limit: i64,
    truncated: bool,
    comparison: Option<(&str, &str)>,
) -> Value {
    let window_start = as_of - Duration::days(window_days);
    let mut grouped = BTreeMap::<CohortKey, Vec<&CalibrationRow>>::new();
    for row in rows {
        let forecast = parse_forecast(row).ok();
        let key = CohortKey {
            policy_digest: forecast
                .as_ref()
                .map(|forecast| forecast.policy_digest.clone())
                .unwrap_or_else(|| "unavailable".into()),
            router_version_id: row.router_version_id,
            risk_slice: risk_slice(row),
            gate_slice: gate_slice(forecast.as_ref()),
        };
        grouped.entry(key).or_default().push(row);
    }
    let cohorts = grouped
        .iter()
        .map(|(key, cohort_rows)| cohort_json(key, cohort_rows, as_of, truncated))
        .collect::<Vec<_>>();
    let all_rows = rows.iter().collect::<Vec<_>>();
    let expected_loss = serde_json::to_value(
        super::expected_loss::trace_router_shadow_unavailable(),
    )
    .unwrap_or_else(
        |_| json!({"status":"not_evaluable","reasonCodes":["projection_serialization_failed"]}),
    );
    let comparison = comparison
        .map(|(left, right)| comparison_json(&cohorts, left, right))
        .unwrap_or(Value::Null);
    attach_artifact_digest(json!({
        "schema":REPORT_SCHEMA,
        "companyId":company_id,
        "generatedAt":as_of,
        "asOf":as_of,
        "window":{"start":window_start,"endExclusive":as_of,"days":window_days},
        "recordLimit":record_limit,
        "truncated":truncated,
        "target":{
            "eventVersion":TARGET_EVENT,
            "positiveClass":"substantive_rlm_event",
            "meaning":"route_complexity_not_run_success",
        },
        "summary":operational_summary(&all_rows,as_of),
        "cohorts":cohorts,
        "comparison":comparison,
        "expectedLossShadow":expected_loss,
        "changesRouting":false,
        "changesAdmission":false,
        "changesPromotion":false,
        "notes":[
            "Probabilities are calibrated only against a later route-complexity label, never business success.",
            "A chronological evaluation is descriptive until immutable policy evidence proves the training cutoff predates it.",
            "Cost and latency completeness are explicit; missing measurements are never converted to zero.",
            "This GET is read-only and no report output is consumed by routing, admission, promotion, policy, or safety gates."
        ]
    }))
}

async fn calibration_report(
    State(state): State<ConsoleState>,
    Path(company_id): Path<Uuid>,
    headers: HeaderMap,
    Query(query): Query<CalibrationQuery>,
) -> Result<Json<Value>, ApiError> {
    let Some(pool) = state.company_db.as_ref() else {
        return Err(no_db());
    };
    verify_company(pool, company_id).await?;
    super::http_ops::require_company_read_principal(pool, company_id, &headers).await?;
    let window_days = query.window_days.clamp(1, MAX_WINDOW_DAYS);
    let limit = query.limit.clamp(1, MAX_LIMIT);
    let risk_slice = query
        .risk_slice
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(str::to_ascii_lowercase);
    let as_of: DateTime<Utc> = sqlx::query_scalar("SELECT clock_timestamp()")
        .fetch_one(pool)
        .await
        .map_err(|error| db_err("read trace-router calibration ledger clock", error))?;
    let (rows, truncated) = load_rows(
        pool,
        company_id,
        window_days,
        limit,
        as_of,
        query.policy_digest.as_deref(),
        risk_slice.as_deref(),
        query.compare_policy_digest.as_deref(),
    )
    .await
    .map_err(|error| db_err("load trace-router calibration evidence", error))?;
    let comparison = query
        .policy_digest
        .as_deref()
        .zip(query.compare_policy_digest.as_deref());
    Ok(Json(build_report(
        company_id,
        &rows,
        as_of,
        window_days,
        limit,
        truncated,
        comparison,
    )))
}

pub(crate) fn router() -> Router<ConsoleState> {
    Router::new().route(
        "/api/company/companies/:company_id/trace-router/calibration",
        get(calibration_report),
    )
}

#[cfg(test)]
#[path = "decision_calibration/tests.rs"]
mod tests;
