//! Read-only, propensity-aware shadow evaluation for the Agent Flywheel.
//!
//! The evaluator reads only sealed exploration decisions, exact logged action
//! propensities, and the definitive outcome-lineage projection. Deterministic
//! history is reported as descriptive replay and is never presented as causal
//! uplift. Randomized evidence is evaluated only on a chronological holdout
//! with supported-action clipped IPS/SNIPS and explicit censoring.

mod memory_retrieval;

use std::collections::{BTreeMap, BTreeSet};

use axum::{
    extract::{Path, Query, State},
    http::{HeaderMap, StatusCode},
    routing::get,
    Json, Router,
};
use chrono::{DateTime, Utc};
use serde::Deserialize;
use serde_json::{json, Value};
use sqlx::types::Json as SqlxJson;
use sqlx::{FromRow, PgPool};
use uuid::Uuid;

use crate::console::ConsoleState;

use super::{db_err, no_db, verify_company};

const DEFAULT_WINDOW_DAYS: i64 = 30;
const MAX_WINDOW_DAYS: i64 = 180;
const DEFAULT_LIMIT: i64 = 500;
const MAX_LIMIT: i64 = 2_000;
const MIN_PROMOTION_SAMPLE: usize = 10;
const TEMPORAL_HOLDOUT_DENOMINATOR: usize = 5;
const IMPORTANCE_WEIGHT_CLIP: f64 = 10.0;
const SHADOW_POLICY_VERSION: &str = "hsm.flywheel.shadow-policy.selector-score-linear.v1";
const DECISION_FAMILY: &str = "task_selection";

type ApiError = (StatusCode, Json<Value>);

#[derive(Debug, Deserialize)]
struct CalibrationQuery {
    #[serde(default = "default_window_days")]
    window_days: i64,
    #[serde(default = "default_limit")]
    limit: i64,
    choice_class: Option<String>,
}

fn default_window_days() -> i64 {
    DEFAULT_WINDOW_DAYS
}

fn default_limit() -> i64 {
    DEFAULT_LIMIT
}

#[derive(Clone, Debug, FromRow)]
struct ShadowDecisionRow {
    decision_id: Uuid,
    selection_decision_id: Uuid,
    task_id: Uuid,
    bead_id: Option<String>,
    selector_version: String,
    logging_policy_version: String,
    policy_snapshot: SqlxJson<Value>,
    decision_time: DateTime<Utc>,
    assignment_mode: String,
    chosen_task_id: Uuid,
    chosen_rank: i16,
    selected_propensity: f64,
    selected_score: i64,
    target_task_id: Uuid,
    target_propensity: f64,
    target_score: i64,
    outcome_state: String,
    outcome_reason: String,
    outcome_score: Option<f64>,
    scorable: bool,
    censored: bool,
}

async fn load_rows(
    pool: &PgPool,
    company_id: Uuid,
    window_days: i64,
    limit: i64,
    as_of: DateTime<Utc>,
) -> Result<Vec<ShadowDecisionRow>, sqlx::Error> {
    let mut tx = company_os_core::database::begin_tenant_transaction(pool, company_id).await?;
    let rows = sqlx::query_as::<_, ShadowDecisionRow>(
        r#"WITH recent AS (
               SELECT decision.*
                 FROM public.company_flywheel_exploration_decisions decision
                WHERE decision.company_id=$1
                  AND decision.decision_time>=$4-make_interval(days=>$2::int)
                  AND decision.decision_time<=$4
                ORDER BY decision.decision_time DESC,decision.id DESC
                LIMIT $3
           )
           SELECT decision.id AS decision_id,
                  decision.selection_decision_id,
                  decision.chosen_task_id AS task_id,
                  offer.bead_id,
                  selection.selector_version,
                  decision.policy_version AS logging_policy_version,
                  decision.policy_snapshot,
                  decision.decision_time,
                  decision.assignment_mode,
                  decision.chosen_task_id,
                  decision.chosen_rank,
                  selected_propensity.propensity::float8 AS selected_propensity,
                  selected_candidate.score AS selected_score,
                  target.task_id AS target_task_id,
                  target.propensity AS target_propensity,
                  target.score AS target_score,
                  outcome.outcome_state,
                  outcome.outcome_reason,
                  outcome.score AS outcome_score,
                  outcome.scorable,
                  outcome.censored
             FROM recent decision
             JOIN public.company_flywheel_selection_decisions selection
               ON selection.company_id=decision.company_id
              AND selection.id=decision.selection_decision_id
             JOIN public.company_flywheel_selection_slate_candidates selected_candidate
               ON selected_candidate.company_id=decision.company_id
              AND selected_candidate.slate_id=decision.slate_id
              AND selected_candidate.task_id=decision.chosen_task_id
              AND selected_candidate.selected
             JOIN public.company_flywheel_exploration_propensities selected_propensity
               ON selected_propensity.company_id=decision.company_id
              AND selected_propensity.exploration_decision_id=decision.id
              AND selected_propensity.task_id=decision.chosen_task_id
              AND selected_propensity.selected
             JOIN LATERAL (
                 SELECT candidate.task_id,
                        propensity.propensity::float8 AS propensity,
                        candidate.score
                   FROM public.company_flywheel_selection_slate_candidates candidate
                   JOIN public.company_flywheel_exploration_propensities propensity
                     ON propensity.company_id=candidate.company_id
                    AND propensity.exploration_decision_id=decision.id
                    AND propensity.task_id=candidate.task_id
                  WHERE candidate.company_id=decision.company_id
                    AND candidate.slate_id=decision.slate_id
                  ORDER BY candidate.score DESC,candidate.task_id ASC
                  LIMIT 1
             ) target ON true
             JOIN public.company_flywheel_exploration_outcomes($1,$4) outcome
               ON outcome.exploration_decision_id=decision.id
             LEFT JOIN public.company_flywheel_exploration_offers offer
               ON offer.company_id=decision.company_id
              AND offer.exploration_decision_id=decision.id
            ORDER BY decision.decision_time ASC,decision.id ASC"#,
    )
    .bind(company_id)
    .bind(window_days)
    .bind(limit)
    .bind(as_of)
    .fetch_all(&mut *tx)
    .await?;
    tx.commit().await?;
    Ok(rows)
}

fn ratio(numerator: usize, denominator: usize) -> Option<f64> {
    (denominator > 0).then_some(numerator as f64 / denominator as f64)
}

fn average(values: impl Iterator<Item = f64>) -> Option<f64> {
    let values = values.collect::<Vec<_>>();
    (!values.is_empty()).then(|| values.iter().sum::<f64>() / values.len() as f64)
}

fn finite(value: f64) -> Option<f64> {
    value.is_finite().then_some(value)
}

fn report_json(
    company_id: Uuid,
    window_days: i64,
    record_limit: i64,
    generated_at: DateTime<Utc>,
    rows: &[ShadowDecisionRow],
) -> Value {
    let deterministic = rows
        .iter()
        .filter(|row| row.assignment_mode == "deterministic_shadow")
        .collect::<Vec<_>>();
    let randomized = rows
        .iter()
        .filter(|row| {
            matches!(
                row.assignment_mode.as_str(),
                "randomized_shadow" | "randomized_canary"
            )
        })
        .collect::<Vec<_>>();
    let canary = rows
        .iter()
        .filter(|row| row.assignment_mode == "randomized_canary")
        .collect::<Vec<_>>();

    let deterministic_agreement = deterministic
        .iter()
        .filter(|row| row.chosen_task_id == row.target_task_id)
        .count();
    let deterministic_score_regret = average(
        deterministic
            .iter()
            .map(|row| row.target_score.saturating_sub(row.selected_score).max(0) as f64),
    );

    let holdout_count = if randomized.is_empty() {
        0
    } else {
        randomized
            .len()
            .div_ceil(TEMPORAL_HOLDOUT_DENOMINATOR)
            .max(1)
    };
    let training_count = randomized.len().saturating_sub(holdout_count);
    let holdout = &randomized[training_count..];
    let holdout_cutoff = holdout.first().map(|row| row.decision_time);
    let support_failures = holdout
        .iter()
        .filter(|row| row.target_propensity <= 0.0 || row.selected_propensity <= 0.0)
        .count();
    let holdout_censored = holdout.iter().filter(|row| row.censored).count();
    let holdout_observed = holdout.iter().filter(|row| row.scorable).count();

    let complete_observed_holdout = !holdout.is_empty()
        && holdout
            .iter()
            .all(|row| row.scorable && row.outcome_score.is_some() && !row.censored);
    let weighted = if complete_observed_holdout && support_failures == 0 {
        holdout
            .iter()
            .filter_map(|row| {
                let outcome = row.outcome_score?;
                let raw_weight = if row.chosen_task_id == row.target_task_id {
                    1.0 / row.selected_propensity
                } else {
                    0.0
                };
                Some((outcome, raw_weight.min(IMPORTANCE_WEIGHT_CLIP)))
            })
            .collect::<Vec<_>>()
    } else {
        Vec::new()
    };
    let weight_sum = weighted.iter().map(|(_, weight)| weight).sum::<f64>();
    let weight_square_sum = weighted
        .iter()
        .map(|(_, weight)| weight * weight)
        .sum::<f64>();
    let weighted_outcome_sum = weighted
        .iter()
        .map(|(outcome, weight)| outcome * weight)
        .sum::<f64>();
    let behavior_mean = if complete_observed_holdout {
        average(holdout.iter().filter_map(|row| row.outcome_score))
    } else {
        None
    };
    let ips = (complete_observed_holdout && weight_sum > 0.0)
        .then(|| weighted_outcome_sum / holdout.len() as f64)
        .and_then(finite);
    let snips = (complete_observed_holdout && weight_sum > 0.0)
        .then(|| weighted_outcome_sum / weight_sum)
        .and_then(finite);
    let effective_sample_size = (weight_square_sum > 0.0)
        .then(|| weight_sum * weight_sum / weight_square_sum)
        .and_then(finite);
    let estimated_delta = snips
        .zip(behavior_mean)
        .and_then(|(policy, behavior)| finite(policy - behavior));

    let identifiability = if randomized.is_empty() {
        "non_identifiable_deterministic_history"
    } else if randomized.len() < 2 || training_count == 0 || holdout.is_empty() {
        "non_identifiable_insufficient_temporal_split"
    } else if support_failures > 0 {
        "non_identifiable_unsupported_target_actions"
    } else if holdout_censored > 0 || !complete_observed_holdout {
        "non_identifiable_censored_holdout"
    } else if weight_sum <= 0.0 {
        "non_identifiable_no_target_action_observations"
    } else {
        "identified_supported_randomized_holdout"
    };
    let identified = identifiability == "identified_supported_randomized_holdout";

    let target_assigned_count = holdout
        .iter()
        .filter(|row| row.chosen_task_id == row.target_task_id)
        .count();
    let other_assigned_count = holdout.len().saturating_sub(target_assigned_count);
    let contrast_support_failures = holdout
        .iter()
        .filter(|row| row.target_propensity <= 0.0 || row.target_propensity >= 1.0)
        .count();
    let treatment = holdout
        .iter()
        .filter(|row| row.chosen_task_id == row.target_task_id)
        .filter_map(|row| row.outcome_score)
        .collect::<Vec<_>>();
    let control = holdout
        .iter()
        .filter(|row| row.chosen_task_id != row.target_task_id)
        .filter_map(|row| row.outcome_score)
        .collect::<Vec<_>>();
    let treatment_weighted = if complete_observed_holdout && contrast_support_failures == 0 {
        holdout
            .iter()
            .filter(|row| row.chosen_task_id == row.target_task_id)
            .filter_map(|row| {
                row.outcome_score.map(|outcome| {
                    (
                        outcome,
                        (1.0 / row.target_propensity).min(IMPORTANCE_WEIGHT_CLIP),
                    )
                })
            })
            .collect::<Vec<_>>()
    } else {
        Vec::new()
    };
    let control_weighted = if complete_observed_holdout && contrast_support_failures == 0 {
        holdout
            .iter()
            .filter(|row| row.chosen_task_id != row.target_task_id)
            .filter_map(|row| {
                row.outcome_score.map(|outcome| {
                    (
                        outcome,
                        (1.0 / (1.0 - row.target_propensity)).min(IMPORTANCE_WEIGHT_CLIP),
                    )
                })
            })
            .collect::<Vec<_>>()
    } else {
        Vec::new()
    };
    let weighted_mean = |pairs: &[(f64, f64)]| {
        let weight = pairs.iter().map(|(_, weight)| weight).sum::<f64>();
        (weight > 0.0)
            .then(|| {
                pairs
                    .iter()
                    .map(|(outcome, item_weight)| outcome * item_weight)
                    .sum::<f64>()
                    / weight
            })
            .and_then(finite)
    };
    let treatment_mean = weighted_mean(&treatment_weighted);
    let control_mean = weighted_mean(&control_weighted);
    let contrast_identified = identified
        && contrast_support_failures == 0
        && treatment_mean.is_some()
        && control_mean.is_some();
    let itt_difference = treatment_mean
        .zip(control_mean)
        .and_then(|(treated, control)| finite(treated - control));

    let mut censoring_by_reason = BTreeMap::<String, usize>::new();
    for row in rows.iter().filter(|row| row.censored) {
        *censoring_by_reason
            .entry(row.outcome_reason.clone())
            .or_default() += 1;
    }
    let observed = rows.iter().filter(|row| row.scorable).count();
    let censored = rows.iter().filter(|row| row.censored).count();

    let mut canary_by_utc_day = BTreeMap::<String, usize>::new();
    let mut canary_control_ids = BTreeSet::<String>::new();
    let mut canary_risk_strata = BTreeSet::<String>::new();
    let mut canary_propensity_violations = 0_usize;
    let mut canary_policy_violations = 0_usize;
    let mut canary_blast_radius_violations = 0_usize;
    let mut canary_max_recorded_blast_radius = None::<f64>;
    for row in &canary {
        *canary_by_utc_day
            .entry(row.decision_time.format("%Y-%m-%d").to_string())
            .or_default() += 1;
        let policy = &row.policy_snapshot.0;
        if let Some(control_id) = policy.get("control_id").and_then(Value::as_str) {
            canary_control_ids.insert(control_id.to_string());
        } else {
            canary_policy_violations += 1;
        }
        if let Some(risk_stratum) = policy.get("risk_stratum").and_then(Value::as_str) {
            canary_risk_strata.insert(risk_stratum.to_string());
            if risk_stratum != "low-risk-no-urgent-deadline-no-capability-budget-headroom-v1" {
                canary_policy_violations += 1;
            }
        } else {
            canary_policy_violations += 1;
        }
        let selected_probability = if row.chosen_rank == 1 { 0.9 } else { 0.1 };
        if (row.selected_propensity - selected_probability).abs() > 1e-12
            || (row.target_propensity - 0.9).abs() > 1e-12
        {
            canary_propensity_violations += 1;
        }
        let counts = policy
            .get("canary_count_after")
            .and_then(Value::as_i64)
            .zip(policy.get("selection_count_after").and_then(Value::as_i64))
            .zip(policy.get("blast_radius_bps").and_then(Value::as_i64));
        match counts {
            Some(((canary_count, selection_count), blast_radius_bps))
                if canary_count > 0
                    && selection_count > 0
                    && (100..=500).contains(&blast_radius_bps) =>
            {
                let realized = canary_count as f64 / selection_count as f64;
                canary_max_recorded_blast_radius = Some(
                    canary_max_recorded_blast_radius.map_or(realized, |prior| prior.max(realized)),
                );
                if canary_count * 10_000 > selection_count * blast_radius_bps {
                    canary_blast_radius_violations += 1;
                }
            }
            _ => canary_policy_violations += 1,
        }
    }
    let canary_daily_limit_violations = canary_by_utc_day
        .values()
        .filter(|count| **count > 1)
        .count();
    let canary_rank_one = canary
        .iter()
        .filter(|row| row.chosen_rank == 1)
        .collect::<Vec<_>>();
    let canary_rank_two = canary
        .iter()
        .filter(|row| row.chosen_rank == 2)
        .collect::<Vec<_>>();
    let canary_censored = canary.iter().filter(|row| row.censored).count();
    let canary_complete = !canary.is_empty()
        && canary
            .iter()
            .all(|row| row.scorable && row.outcome_score.is_some() && !row.censored);
    let canary_rank_one_mean = canary_complete
        .then(|| average(canary_rank_one.iter().filter_map(|row| row.outcome_score)))
        .flatten();
    let canary_rank_two_mean = canary_complete
        .then(|| average(canary_rank_two.iter().filter_map(|row| row.outcome_score)))
        .flatten();
    let canary_itt_identified =
        canary_complete && canary_rank_one_mean.is_some() && canary_rank_two_mean.is_some();
    let canary_itt_difference = canary_rank_one_mean
        .zip(canary_rank_two_mean)
        .and_then(|(rank_one, rank_two)| finite(rank_one - rank_two));
    let canary_guardrail_breaches = canary_daily_limit_violations
        + canary_propensity_violations
        + canary_policy_violations
        + canary_blast_radius_violations;

    let points = rows
        .iter()
        .map(|row| {
            json!({
                "decisionId":row.decision_id,
                "selectionDecisionId":row.selection_decision_id,
                "taskId":row.task_id,
                "beadId":row.bead_id,
                "selectorVersion":row.selector_version,
                "loggingPolicyVersion":row.logging_policy_version,
                "selectedAt":row.decision_time,
                "predictedRank":row.chosen_rank,
                "predictedScore":row.selected_score,
                "assignmentMode":row.assignment_mode,
                "selectedPropensity":row.selected_propensity,
                "targetTaskId":row.target_task_id,
                "targetPropensity":row.target_propensity,
                "targetScore":row.target_score,
                "policyAgrees":row.chosen_task_id==row.target_task_id,
                "completionOutcome":if row.scorable {
                    if row.outcome_score==Some(1.0) {Some("success")} else {Some("non_success")}
                } else {None},
                "completedAt":Value::Null,
                "leadTimeHours":Value::Null,
                "latencyMs":Value::Null,
                "costUsd":Value::Null,
                "gatePassed":Value::Null,
                "claimStatus":Value::Null,
                "reopened":row.outcome_state=="reopened",
                "directDownstream":Value::Null,
                "downstreamUnlocked":Value::Null,
                "outcomeState":row.outcome_state,
                "outcomeReason":row.outcome_reason,
                "outcomeScore":row.outcome_score,
                "scorable":row.scorable,
                "censored":row.censored,
                "verifiedQuality":Value::Null,
            })
        })
        .collect::<Vec<_>>();

    json!({
        "schema":"hsm.flywheel.shadow-calibration.v2",
        "companyId":company_id,
        "generatedAt":generated_at,
        "windowDays":window_days,
        "recordLimit":record_limit,
        "sampleMayBeTruncated":rows.len()>=record_limit as usize,
        "decisionFamily":DECISION_FAMILY,
        "advisoryOnly":true,
        "changesSelectorScore":false,
        "changesOrdering":false,
        "changesOffers":false,
        "changesClaims":false,
        "changesAdmission":false,
        "changesPromotion":false,
        "promotionEligible":false,
        "promotionGate":"separate_future_gate_with_explicit_operator_approval",
        "minimumPromotionSample":MIN_PROMOTION_SAMPLE,
        "status":if identified {"shadow_evaluable"} else {"non_identifiable"},
        "shadowPolicy":{
            "version":SHADOW_POLICY_VERSION,
            "kind":"fixed_linear_contextual_baseline",
            "formula":"1.0 * sealed_selector_score",
            "tieBreak":"task_uuid_ascending",
            "actionScope":"sealed_bounded_eligible_slate",
        },
        "summary":{
            "recordedDecisions":rows.len(),
            "observedOutcomes":observed,
            "censoredOutcomes":censored,
            "deterministicDecisions":deterministic.len(),
            "randomizedDecisions":randomized.len(),
            "randomizedCanaryDecisions":canary.len(),
            "randomizedHoldoutObservedOutcomes":holdout_observed,
            "causalUpliftIdentifiable":identified,
        },
        "historicalReplay":{
            "decisions":deterministic.len(),
            "policyAgreementRate":ratio(deterministic_agreement,deterministic.len()),
            "averageScoreRegret":deterministic_score_regret,
            "causalUplift":Value::Null,
            "identifiability":"non_identifiable_without_randomized_propensities",
            "allowedClaims":["support","disagreement","score_regret","censoring"],
        },
        "randomizedEvaluation":{
            "includedAssignmentModes":["randomized_shadow","randomized_canary"],
            "identifiability":identifiability,
            "temporalHoldout":{
                "ordering":"decision_time_asc_decision_id_asc",
                "split":"oldest_80_percent_reference_newest_20_percent_holdout",
                "referenceDecisions":training_count,
                "holdoutDecisions":holdout.len(),
                "holdoutCutoffAt":holdout_cutoff,
                "observedHoldoutOutcomes":holdout_observed,
                "censoredHoldoutOutcomes":holdout_censored,
            },
            "support":{
                "complete":support_failures==0 && !holdout.is_empty(),
                "unsupportedTargetActions":support_failures,
            },
            "intentionToTreat":{
                "identifiability":if contrast_identified {
                    "identified_supported_randomized_assignment_contrast"
                } else {
                    "non_identifiable_without_both_supported_assignment_arms"
                },
                "method":"clipped_inverse_probability_assignment_contrast",
                "targetAssignedCount":target_assigned_count,
                "otherAssignedCount":other_assigned_count,
                "targetAssignedObservedOutcomes":treatment.len(),
                "otherAssignedObservedOutcomes":control.len(),
                "targetAssignedMeanOutcome":if contrast_identified {treatment_mean} else {None},
                "otherAssignedMeanOutcome":if contrast_identified {control_mean} else {None},
                "difference":if contrast_identified {itt_difference} else {None},
            },
            "offPolicy":{
                "weightClip":IMPORTANCE_WEIGHT_CLIP,
                "ips":if identified {ips} else {None},
                "snips":if identified {snips} else {None},
                "effectiveSampleSize":if identified {effective_sample_size} else {None},
                "minimumPrecisionSample":MIN_PROMOTION_SAMPLE,
                "precisionSufficient":identified
                    && effective_sample_size.is_some_and(|ess| ess>=MIN_PROMOTION_SAMPLE as f64),
                "observedBehaviorMean":if identified {behavior_mean} else {None},
                "estimatedPolicyValueDeltaVsBehavior":if identified {estimated_delta} else {None},
            },
        },
        "canaryEvaluation":{
            "decisionCount":canary.len(),
            "observedOutcomes":canary.iter().filter(|row| row.scorable).count(),
            "censoredOutcomes":canary_censored,
            "controlIds":canary_control_ids,
            "riskStrata":canary_risk_strata,
            "guardrails":{
                "durableSource":"sealed policy snapshots, exact propensities, and definitive outcome lineage",
                "dailyCompanyLimit":1,
                "maximumRecordedAssignmentsInOneUtcDay":canary_by_utc_day.values().copied().max().unwrap_or(0),
                "dailyLimitViolations":canary_daily_limit_violations,
                "propensityViolations":canary_propensity_violations,
                "policyEvidenceViolations":canary_policy_violations,
                "blastRadiusViolations":canary_blast_radius_violations,
                "maximumRecordedRealizedBlastRadius":canary_max_recorded_blast_radius,
                "totalBreaches":canary_guardrail_breaches,
                "canonicalAuthorityRecheckRequired":true,
            },
            "intentionToTreat":{
                "primary":true,
                "identifiability":if canary_itt_identified {
                    "identified_complete_two_arm_randomized_assignment_contrast"
                } else if canary_censored>0 {
                    "non_identifiable_censored_canary_outcomes"
                } else {
                    "non_identifiable_without_complete_observed_both_assignment_arms"
                },
                "rankOneAssignedCount":canary_rank_one.len(),
                "rankTwoAssignedCount":canary_rank_two.len(),
                "rankOneMeanOutcome":if canary_itt_identified {canary_rank_one_mean} else {None},
                "rankTwoMeanOutcome":if canary_itt_identified {canary_rank_two_mean} else {None},
                "rankOneMinusRankTwo":if canary_itt_identified {canary_itt_difference} else {None},
            },
        },
        "censoring":{
            "total":censored,
            "rate":ratio(censored,rows.len()),
            "byReason":censoring_by_reason,
            "missingCountsAsSuccess":false,
            "missingCountsAsZero":false,
        },
        "rankQualityPairs":null,
        "points":points,
        "notes":[
            "Deterministic history is descriptive replay and cannot identify causal uplift.",
            "Canary intention-to-treat assignment contrast is primary; IPS, SNIPS, ESS, and policy-value deltas remain secondary held-out analyses.",
            "IPS, SNIPS, ESS, ITT, and policy-value deltas are emitted only for supported randomized evidence with complete definitive outcomes.",
            "Censored or unsupported holdout evidence suppresses causal estimates instead of imputing success or zero.",
            "Rank-quality pairs are unavailable because this report does not compute paired rank observations.",
            "This endpoint is read-only and is not consumed by selector scoring, ordering, offers, claims, admission, or promotion."
        ]
    })
}

async fn calibration_report(
    State(st): State<ConsoleState>,
    Path(company_id): Path<Uuid>,
    headers: HeaderMap,
    Query(query): Query<CalibrationQuery>,
) -> Result<Json<Value>, ApiError> {
    let Some(pool) = st.company_db.as_ref() else {
        return Err(no_db());
    };
    let window_days = query.window_days.clamp(1, MAX_WINDOW_DAYS);
    let limit = query.limit.clamp(1, MAX_LIMIT);
    match query.choice_class.as_deref() {
        Some("memory_retrieval") => {
            return memory_retrieval::report(pool, company_id, &headers, window_days, limit).await;
        }
        None | Some(DECISION_FAMILY) => {}
        Some(_) => {
            return Err((
                StatusCode::BAD_REQUEST,
                Json(json!({"error":"unsupported_flywheel_calibration_choice_class"})),
            ));
        }
    }
    verify_company(pool, company_id).await?;
    let generated_at: DateTime<Utc> = sqlx::query_scalar("SELECT clock_timestamp()")
        .fetch_one(pool)
        .await
        .map_err(|error| db_err("read flywheel calibration ledger clock", error))?;
    let rows = load_rows(pool, company_id, window_days, limit, generated_at)
        .await
        .map_err(|error| db_err("load flywheel shadow evaluation", error))?;
    Ok(Json(report_json(
        company_id,
        window_days,
        limit,
        generated_at,
        &rows,
    )))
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
    use sqlx::types::Json as SqlxJson;
    use tower::ServiceExt;

    fn row(
        index: i64,
        assignment_mode: &str,
        chosen_is_target: bool,
        selected_propensity: f64,
        target_propensity: f64,
        outcome_score: Option<f64>,
        outcome_reason: &str,
    ) -> ShadowDecisionRow {
        let target_task_id = Uuid::from_u128(10_000 + index as u128);
        let chosen_task_id = if chosen_is_target {
            target_task_id
        } else {
            Uuid::from_u128(20_000 + index as u128)
        };
        ShadowDecisionRow {
            decision_id: Uuid::from_u128(index as u128),
            selection_decision_id: Uuid::from_u128(40_000 + index as u128),
            task_id: chosen_task_id,
            bead_id: Some(format!("bead-{index}")),
            selector_version: "hsm.flywheel.selector.v1".into(),
            logging_policy_version: "hsm.flywheel.exploration-policy.v1".into(),
            policy_snapshot: SqlxJson(if assignment_mode == "randomized_canary" {
                json!({
                    "control_id":Uuid::from_u128(30_000).to_string(),
                    "risk_stratum":"low-risk-no-urgent-deadline-no-capability-budget-headroom-v1",
                    "selection_count_after":index*20,
                    "canary_count_after":index,
                    "blast_radius_bps":500,
                })
            } else {
                json!({})
            }),
            decision_time: DateTime::<Utc>::from_timestamp(1_800_000_000 + index, 0).unwrap(),
            assignment_mode: assignment_mode.into(),
            chosen_task_id,
            chosen_rank: if chosen_is_target { 1 } else { 2 },
            selected_propensity,
            selected_score: if chosen_is_target { 100 } else { 90 },
            target_task_id,
            target_propensity,
            target_score: 100,
            outcome_state: if outcome_score.is_some() {
                "mature".into()
            } else {
                "censored".into()
            },
            outcome_reason: outcome_reason.into(),
            outcome_score,
            scorable: outcome_score.is_some(),
            censored: outcome_score.is_none(),
        }
    }

    #[test]
    fn deterministic_history_never_produces_causal_estimates() {
        let rows = vec![
            row(
                1,
                "deterministic_shadow",
                true,
                1.0,
                1.0,
                Some(1.0),
                "definitive_terminal_settlement",
            ),
            row(
                2,
                "deterministic_shadow",
                true,
                1.0,
                1.0,
                Some(0.0),
                "definitive_terminal_settlement",
            ),
        ];
        let report = report_json(Uuid::new_v4(), 30, DEFAULT_LIMIT, Utc::now(), &rows);
        assert_eq!(report["status"], "non_identifiable");
        assert_eq!(
            report["randomizedEvaluation"]["identifiability"],
            "non_identifiable_deterministic_history"
        );
        assert!(report["historicalReplay"]["causalUplift"].is_null());
        assert!(report["randomizedEvaluation"]["offPolicy"]["ips"].is_null());
        assert!(report["randomizedEvaluation"]["offPolicy"]["snips"].is_null());
        assert!(report["randomizedEvaluation"]["offPolicy"]["effectiveSampleSize"].is_null());
    }

    #[test]
    fn supported_randomized_temporal_holdout_reports_itt_ips_snips_and_ess() {
        let mut rows = (1..=8)
            .map(|index| {
                row(
                    index,
                    "randomized_shadow",
                    index % 2 == 0,
                    0.5,
                    0.5,
                    Some((index % 2 == 0) as u8 as f64),
                    "definitive_terminal_settlement",
                )
            })
            .collect::<Vec<_>>();
        rows.push(row(
            9,
            "randomized_shadow",
            false,
            0.5,
            0.5,
            Some(0.0),
            "definitive_terminal_settlement",
        ));
        rows.push(row(
            10,
            "randomized_shadow",
            true,
            0.5,
            0.5,
            Some(1.0),
            "definitive_terminal_settlement",
        ));

        let report = report_json(Uuid::new_v4(), 30, DEFAULT_LIMIT, Utc::now(), &rows);
        let randomized = &report["randomizedEvaluation"];
        assert_eq!(
            randomized["identifiability"],
            "identified_supported_randomized_holdout"
        );
        assert_eq!(randomized["temporalHoldout"]["referenceDecisions"], 8);
        assert_eq!(randomized["temporalHoldout"]["holdoutDecisions"], 2);
        assert_eq!(randomized["intentionToTreat"]["difference"], json!(1.0));
        assert_eq!(randomized["offPolicy"]["ips"], json!(1.0));
        assert_eq!(randomized["offPolicy"]["snips"], json!(1.0));
        assert_eq!(randomized["offPolicy"]["effectiveSampleSize"], json!(1.0));
        assert_eq!(randomized["offPolicy"]["observedBehaviorMean"], json!(0.5));
        assert_eq!(
            randomized["offPolicy"]["estimatedPolicyValueDeltaVsBehavior"],
            json!(0.5)
        );
    }

    #[test]
    fn canary_rows_are_reported_as_primary_itt_with_durable_guardrails() {
        let mut rows = (1..=9)
            .map(|index| {
                let mut row = row(
                    index,
                    "randomized_canary",
                    true,
                    0.9,
                    0.9,
                    Some(1.0),
                    "definitive_terminal_settlement",
                );
                row.decision_time =
                    DateTime::<Utc>::from_timestamp(1_800_000_000 + index * 86_400, 0).unwrap();
                row
            })
            .collect::<Vec<_>>();
        let mut rank_two = row(
            10,
            "randomized_canary",
            false,
            0.1,
            0.9,
            Some(0.0),
            "definitive_terminal_settlement",
        );
        rank_two.decision_time =
            DateTime::<Utc>::from_timestamp(1_800_000_000 + 10 * 86_400, 0).unwrap();
        rows.push(rank_two);

        let report = report_json(Uuid::new_v4(), 30, DEFAULT_LIMIT, Utc::now(), &rows);
        assert_eq!(report["summary"]["randomizedCanaryDecisions"], 10);
        assert_eq!(report["canaryEvaluation"]["guardrails"]["totalBreaches"], 0);
        assert_eq!(
            report["canaryEvaluation"]["intentionToTreat"]["identifiability"],
            "identified_complete_two_arm_randomized_assignment_contrast"
        );
        assert_eq!(
            report["canaryEvaluation"]["intentionToTreat"]["rankOneMinusRankTwo"],
            json!(1.0)
        );
        assert_eq!(report["promotionEligible"], false);
    }

    #[test]
    fn censored_or_unsupported_holdout_suppresses_every_causal_estimate() {
        let mut censored = (1..=9)
            .map(|index| {
                row(
                    index,
                    "randomized_shadow",
                    true,
                    0.5,
                    0.5,
                    Some(1.0),
                    "definitive_terminal_settlement",
                )
            })
            .collect::<Vec<_>>();
        censored.push(row(
            10,
            "randomized_shadow",
            true,
            0.5,
            0.5,
            None,
            "no_definitive_settlement_before_horizon",
        ));
        let censored_report = report_json(Uuid::new_v4(), 30, DEFAULT_LIMIT, Utc::now(), &censored);
        assert_eq!(
            censored_report["randomizedEvaluation"]["identifiability"],
            "non_identifiable_censored_holdout"
        );
        assert!(censored_report["randomizedEvaluation"]["offPolicy"]["ips"].is_null());
        assert_eq!(censored_report["censoring"]["total"], 1);

        let mut unsupported = (1..=10)
            .map(|index| {
                row(
                    index,
                    "randomized_shadow",
                    true,
                    0.5,
                    0.5,
                    Some(1.0),
                    "definitive_terminal_settlement",
                )
            })
            .collect::<Vec<_>>();
        unsupported[9].target_propensity = 0.0;
        let unsupported_report =
            report_json(Uuid::new_v4(), 30, DEFAULT_LIMIT, Utc::now(), &unsupported);
        assert_eq!(
            unsupported_report["randomizedEvaluation"]["identifiability"],
            "non_identifiable_unsupported_target_actions"
        );
        assert!(unsupported_report["randomizedEvaluation"]["offPolicy"]["snips"].is_null());
    }

    #[test]
    fn shadow_report_declares_every_authority_edge_disabled() {
        let report = report_json(Uuid::new_v4(), 30, DEFAULT_LIMIT, Utc::now(), &[]);
        for field in [
            "changesSelectorScore",
            "changesOrdering",
            "changesOffers",
            "changesClaims",
            "changesAdmission",
            "changesPromotion",
            "promotionEligible",
        ] {
            assert_eq!(report[field], false, "{field} must remain false");
        }
        assert_eq!(report["advisoryOnly"], true);
    }

    async fn post_selection(
        state: ConsoleState,
        company_id: Uuid,
        task_id: Uuid,
        key: &str,
    ) -> StatusCode {
        let author = super::super::flywheel_selector::tests::seed_selection_test_author(
            state
                .company_db
                .as_ref()
                .expect("selection tests require Company OS PostgreSQL"),
            company_id,
        )
        .await;
        super::super::flywheel_selector::router()
            .with_state(state)
            .oneshot(
                Request::builder()
                    .method(Method::POST)
                    .uri(format!(
                        "/api/company/companies/{company_id}/flywheel/selection-decisions"
                    ))
                    .header("content-type", "application/json")
                    .header(
                        crate::company_os::work_package_governance::PRINCIPAL_TOKEN_HEADER,
                        author.token,
                    )
                    .body(Body::from(
                        json!({"task_id":task_id,"idempotency_key":key}).to_string(),
                    ))
                    .unwrap(),
            )
            .await
            .unwrap()
            .status()
    }

    async fn company_task(pool: &PgPool, slug: &str) -> (Uuid, Uuid, ConsoleState) {
        let company_id: Uuid = sqlx::query_scalar(
            "INSERT INTO companies(slug,display_name) VALUES($1,$1) RETURNING id",
        )
        .bind(slug)
        .fetch_one(pool)
        .await
        .unwrap();
        let task_id: Uuid = sqlx::query_scalar(
            "INSERT INTO tasks(company_id,title,state,display_number) VALUES($1,'Shadow evaluation','open',1) RETURNING id",
        )
        .bind(company_id)
        .fetch_one(pool)
        .await
        .unwrap();
        let state = ConsoleState::new(format!("/tmp/{slug}").into(), Some(pool.clone()));
        (company_id, task_id, state)
    }

    async fn authority_snapshot(pool: &PgPool, company_id: Uuid) -> Value {
        let SqlxJson(snapshot): SqlxJson<Value> = sqlx::query_scalar(
            r#"SELECT jsonb_build_object(
                 'tasks',COALESCE((
                     SELECT jsonb_agg(jsonb_build_object(
                         'id',task.id,'state',task.state,
                         'checked_out_by',task.checked_out_by,
                         'checked_out_until',task.checked_out_until,
                         'requires_human',task.requires_human
                     ) ORDER BY task.id)
                       FROM tasks task WHERE task.company_id=$1
                 ),'[]'::jsonb),
                 'selection_decisions',COALESCE((
                     SELECT jsonb_agg(jsonb_build_object(
                         'id',decision.id,'task_id',decision.task_id,
                         'score',decision.score,'recommendation',decision.recommendation
                     ) ORDER BY decision.id)
                       FROM company_flywheel_selection_decisions decision
                      WHERE decision.company_id=$1
                 ),'[]'::jsonb),
                 'slate_candidates',COALESCE((
                     SELECT jsonb_agg(jsonb_build_object(
                         'slate_id',candidate.slate_id,'task_id',candidate.task_id,
                         'rank',candidate.rank,'selected',candidate.selected,
                         'score',candidate.score
                     ) ORDER BY candidate.slate_id,candidate.rank)
                       FROM company_flywheel_selection_slate_candidates candidate
                      WHERE candidate.company_id=$1
                 ),'[]'::jsonb),
                 'offers',COALESCE((
                     SELECT jsonb_agg(to_jsonb(offer) ORDER BY offer.id)
                       FROM company_flywheel_exploration_offers offer
                      WHERE offer.company_id=$1
                 ),'[]'::jsonb),
                 'claims',COALESCE((
                     SELECT jsonb_agg(to_jsonb(lineage) ORDER BY lineage.id)
                       FROM company_flywheel_exploration_claim_lineage lineage
                      WHERE lineage.company_id=$1
                 ),'[]'::jsonb),
                 'claim_operations',COALESCE((
                     SELECT jsonb_agg(jsonb_build_object(
                         'id',operation.id,'status',operation.status,
                         'ledger_sequence',operation.ledger_sequence
                     ) ORDER BY operation.id)
                       FROM company_bead_outbox_operations operation
                      WHERE operation.company_id=$1 AND operation.operation='claim'
                 ),'[]'::jsonb),
                 'admission_overrides',COALESCE((
                     SELECT jsonb_agg(to_jsonb(override_row) ORDER BY override_row.id)
                       FROM company_flywheel_admission_overrides override_row
                      WHERE override_row.company_id=$1
                 ),'[]'::jsonb),
                 'promotions',COALESCE((
                     SELECT jsonb_agg(to_jsonb(promotion) ORDER BY promotion.id)
                       FROM trace_skill_promotions promotion
                      WHERE promotion.company_id=$1
                 ),'[]'::jsonb)
             )"#,
        )
        .bind(company_id)
        .fetch_one(pool)
        .await
        .unwrap();
        snapshot
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn live_report_is_tenant_scoped_exact_and_read_only(pool: PgPool) {
        let (company_id, task_id, state) = company_task(&pool, "shadow-eval-tenant-a").await;
        let (other_company_id, other_task_id, other_state) =
            company_task(&pool, "shadow-eval-tenant-b").await;
        assert_eq!(
            post_selection(state.clone(), company_id, task_id, "tenant-a").await,
            StatusCode::OK
        );
        assert_eq!(
            post_selection(other_state, other_company_id, other_task_id, "tenant-b").await,
            StatusCode::OK
        );

        let before = authority_snapshot(&pool, company_id).await;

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
        let report: Value =
            serde_json::from_slice(&to_bytes(response.into_body(), 1024 * 1024).await.unwrap())
                .unwrap();

        let after = authority_snapshot(&pool, company_id).await;
        assert_eq!(
            before, after,
            "GET must not mutate evidence or promotion state"
        );
        assert_eq!(report["summary"]["recordedDecisions"], 1);
        assert_eq!(report["points"].as_array().unwrap().len(), 1);
        assert_eq!(report["points"][0]["taskId"], json!(task_id));
        assert_ne!(report["points"][0]["taskId"], json!(other_task_id));
        assert_eq!(report["status"], "non_identifiable");
        assert_eq!(report["censoring"]["missingCountsAsSuccess"], false);
        assert_eq!(report["censoring"]["missingCountsAsZero"], false);
        assert_eq!(report["changesSelectorScore"], false);
        assert_eq!(report["changesAdmission"], false);
        assert_eq!(report["changesPromotion"], false);
    }
}
