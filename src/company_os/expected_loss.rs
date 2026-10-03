//! Pure, authority-free expected-loss projection for shadow model governance.
//!
//! This module cannot route, admit, promote, or mutate anything. It accepts
//! only candidates that already carry admissibility evidence and refuses the
//! entire comparison when probability semantics, provenance, or required units
//! are incomplete.

use std::collections::BTreeSet;

use serde::Serialize;

pub(crate) const SCHEMA_VERSION: &str = "hsm.company_os.expected_loss_projection.v1";
pub(crate) const ACCEPTABLE_OUTCOME_EVENT: &str = "hsm.company_os.acceptable_outcome_event.v1";

#[derive(Clone, Debug)]
pub(crate) struct AcceptableOutcomeProbability {
    value: f64,
    target_event_version: String,
    estimator_version: String,
    calibration_artifact_digest: String,
    held_out_support: usize,
}

impl AcceptableOutcomeProbability {
    #[cfg_attr(not(test), allow(dead_code))]
    pub(crate) fn try_new(
        value: f64,
        target_event_version: impl Into<String>,
        estimator_version: impl Into<String>,
        calibration_artifact_digest: impl Into<String>,
        held_out_support: usize,
    ) -> Result<Self, &'static str> {
        let target_event_version = target_event_version.into();
        let estimator_version = estimator_version.into();
        let calibration_artifact_digest = calibration_artifact_digest.into();
        if !value.is_finite() || !(0.0..=1.0).contains(&value) {
            return Err("non_finite_input");
        }
        if target_event_version.trim().is_empty()
            || estimator_version.trim().is_empty()
            || !is_digest(&calibration_artifact_digest)
            || held_out_support == 0
        {
            return Err("probability_provenance_missing");
        }
        Ok(Self {
            value,
            target_event_version,
            estimator_version,
            calibration_artifact_digest,
            held_out_support,
        })
    }
}

#[derive(Clone, Debug)]
#[cfg_attr(not(test), allow(dead_code))]
pub(crate) enum ProbabilityEvidence {
    AcceptableOutcome(AcceptableOutcomeProbability),
    OtherTarget { target_event_version: String },
}

#[derive(Clone, Debug)]
pub(crate) struct Quantity {
    pub value: f64,
    pub unit: &'static str,
}

#[derive(Clone, Debug)]
pub(crate) struct LossPolicy {
    pub version: String,
    pub digest: String,
    pub loss_points_per_usd: f64,
    pub loss_points_per_ms: f64,
}

#[derive(Clone, Debug)]
pub(crate) struct CandidateInput {
    pub candidate_id: String,
    pub admissible: bool,
    pub admissibility_evidence_digest: String,
    pub acceptable_outcome_probability: Option<ProbabilityEvidence>,
    pub unacceptable_outcome_loss_points: f64,
    pub expected_cost: Option<Quantity>,
    pub expected_latency: Option<Quantity>,
    pub safety_escalation_loss_points: f64,
}

#[derive(Clone, Debug)]
pub(crate) struct ProjectionInput {
    pub loss_policy: LossPolicy,
    pub candidates: Vec<CandidateInput>,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct LossComponents {
    pub quality_loss_points: f64,
    pub latency_loss_points: f64,
    pub spend_loss_points: f64,
    pub safety_escalation_loss_points: f64,
    pub total_expected_loss_points: f64,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct RankedCandidate {
    pub rank: usize,
    pub candidate_id: String,
    pub acceptable_outcome_probability: f64,
    pub probability_target_event: String,
    pub probability_estimator_version: String,
    pub calibration_artifact_digest: String,
    pub held_out_support: usize,
    pub components: LossComponents,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ExpectedLossProjection {
    pub schema: &'static str,
    pub status: &'static str,
    pub mode: &'static str,
    pub authority: &'static str,
    pub output_unit: &'static str,
    pub advisory_only: bool,
    pub changes_routing: bool,
    pub changes_admission: bool,
    pub changes_promotion: bool,
    pub changes_policy: bool,
    pub changes_gates: bool,
    pub loss_policy_version: String,
    pub loss_policy_digest: String,
    pub reason_codes: Vec<&'static str>,
    pub ranking: Option<Vec<RankedCandidate>>,
}

fn is_digest(value: &str) -> bool {
    value
        .strip_prefix("sha256:")
        .is_some_and(|digest| digest.len() == 64 && digest.bytes().all(|b| b.is_ascii_hexdigit()))
}

fn finite_nonnegative(value: f64) -> bool {
    value.is_finite() && value >= 0.0
}

fn base_projection(input: &ProjectionInput) -> ExpectedLossProjection {
    ExpectedLossProjection {
        schema: SCHEMA_VERSION,
        status: "not_evaluable",
        mode: "shadow_only",
        authority: "none",
        output_unit: "loss_points",
        advisory_only: true,
        changes_routing: false,
        changes_admission: false,
        changes_promotion: false,
        changes_policy: false,
        changes_gates: false,
        loss_policy_version: input.loss_policy.version.clone(),
        loss_policy_digest: input.loss_policy.digest.clone(),
        reason_codes: Vec::new(),
        ranking: None,
    }
}

pub(crate) fn evaluate(input: ProjectionInput) -> ExpectedLossProjection {
    let mut projection = base_projection(&input);
    let mut reasons = BTreeSet::new();
    if input.loss_policy.version.trim().is_empty()
        || !is_digest(&input.loss_policy.digest)
        || !finite_nonnegative(input.loss_policy.loss_points_per_usd)
        || !finite_nonnegative(input.loss_policy.loss_points_per_ms)
    {
        reasons.insert("weight_policy_missing_or_invalid");
    }
    if input.candidates.len() < 2 {
        reasons.insert("insufficient_comparable_candidates");
    }

    let mut identities = BTreeSet::new();
    let mut ranked = Vec::new();
    for candidate in &input.candidates {
        if candidate.candidate_id.trim().is_empty()
            || !identities.insert(candidate.candidate_id.as_str())
        {
            reasons.insert("duplicate_candidate_identity");
        }
        if !candidate.admissible || !is_digest(&candidate.admissibility_evidence_digest) {
            reasons.insert("candidate_admissibility_unproven");
        }
        if !finite_nonnegative(candidate.unacceptable_outcome_loss_points)
            || !finite_nonnegative(candidate.safety_escalation_loss_points)
        {
            reasons.insert("non_finite_input");
        }

        let probability = match candidate.acceptable_outcome_probability.as_ref() {
            None => {
                reasons.insert("acceptable_outcome_probability_missing");
                None
            }
            Some(ProbabilityEvidence::OtherTarget {
                target_event_version,
            }) => {
                let _ = target_event_version;
                reasons.insert("probability_target_mismatch");
                None
            }
            Some(ProbabilityEvidence::AcceptableOutcome(probability)) => {
                if probability.target_event_version != ACCEPTABLE_OUTCOME_EVENT {
                    reasons.insert("probability_target_mismatch");
                    None
                } else if probability.estimator_version.trim().is_empty()
                    || !is_digest(&probability.calibration_artifact_digest)
                    || probability.held_out_support == 0
                {
                    reasons.insert("probability_provenance_missing");
                    None
                } else {
                    Some(probability)
                }
            }
        };

        let cost = match candidate.expected_cost.as_ref() {
            Some(quantity) if quantity.unit == "usd" && finite_nonnegative(quantity.value) => {
                Some(quantity.value)
            }
            Some(quantity) if !finite_nonnegative(quantity.value) => {
                reasons.insert("non_finite_input");
                None
            }
            Some(_) => {
                reasons.insert("unsupported_or_mixed_units");
                None
            }
            None if input.loss_policy.loss_points_per_usd > 0.0 => {
                reasons.insert("required_cost_estimate_missing");
                None
            }
            None => Some(0.0),
        };
        let latency = match candidate.expected_latency.as_ref() {
            Some(quantity)
                if quantity.unit == "milliseconds" && finite_nonnegative(quantity.value) =>
            {
                Some(quantity.value)
            }
            Some(quantity) if !finite_nonnegative(quantity.value) => {
                reasons.insert("non_finite_input");
                None
            }
            Some(_) => {
                reasons.insert("unsupported_or_mixed_units");
                None
            }
            None if input.loss_policy.loss_points_per_ms > 0.0 => {
                reasons.insert("required_latency_estimate_missing");
                None
            }
            None => Some(0.0),
        };

        if let (Some(probability), Some(cost), Some(latency)) = (probability, cost, latency) {
            let quality_loss_points =
                (1.0 - probability.value) * candidate.unacceptable_outcome_loss_points;
            let spend_loss_points = cost * input.loss_policy.loss_points_per_usd;
            let latency_loss_points = latency * input.loss_policy.loss_points_per_ms;
            let total_expected_loss_points = quality_loss_points
                + spend_loss_points
                + latency_loss_points
                + candidate.safety_escalation_loss_points;
            if !finite_nonnegative(total_expected_loss_points) {
                reasons.insert("non_finite_input");
                continue;
            }
            ranked.push(RankedCandidate {
                rank: 0,
                candidate_id: candidate.candidate_id.clone(),
                acceptable_outcome_probability: probability.value,
                probability_target_event: probability.target_event_version.clone(),
                probability_estimator_version: probability.estimator_version.clone(),
                calibration_artifact_digest: probability.calibration_artifact_digest.clone(),
                held_out_support: probability.held_out_support,
                components: LossComponents {
                    quality_loss_points,
                    latency_loss_points,
                    spend_loss_points,
                    safety_escalation_loss_points: candidate.safety_escalation_loss_points,
                    total_expected_loss_points,
                },
            });
        }
    }

    if !reasons.is_empty() || ranked.len() != input.candidates.len() {
        projection.reason_codes = reasons.into_iter().collect();
        return projection;
    }
    ranked.sort_by(|left, right| {
        left.components
            .total_expected_loss_points
            .total_cmp(&right.components.total_expected_loss_points)
            .then_with(|| left.candidate_id.cmp(&right.candidate_id))
    });
    for (index, candidate) in ranked.iter_mut().enumerate() {
        candidate.rank = index + 1;
    }
    projection.status = "evaluable";
    projection.ranking = Some(ranked);
    projection
}

pub(crate) fn trace_router_shadow_unavailable() -> ExpectedLossProjection {
    let digest = format!("sha256:{}", "0".repeat(64));
    evaluate(ProjectionInput {
        loss_policy: LossPolicy {
            version: "hsm.company_os.expected_loss_weights.unconfigured.v1".into(),
            digest: digest.clone(),
            loss_points_per_usd: 0.0,
            loss_points_per_ms: 0.0,
        },
        candidates: ["thin_local", "substantive_rlm"]
            .into_iter()
            .map(|candidate_id| CandidateInput {
                candidate_id: candidate_id.into(),
                admissible: true,
                admissibility_evidence_digest: digest.clone(),
                acceptable_outcome_probability: None,
                unacceptable_outcome_loss_points: 1.0,
                expected_cost: None,
                expected_latency: None,
                safety_escalation_loss_points: 0.0,
            })
            .collect(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn digest(character: char) -> String {
        format!("sha256:{}", character.to_string().repeat(64))
    }

    fn probability(value: f64) -> ProbabilityEvidence {
        ProbabilityEvidence::AcceptableOutcome(
            AcceptableOutcomeProbability::try_new(
                value,
                ACCEPTABLE_OUTCOME_EVENT,
                "acceptable-outcome-estimator.v1",
                digest('c'),
                75,
            )
            .unwrap(),
        )
    }

    fn candidate(id: &str, probability_value: f64, cost: f64) -> CandidateInput {
        CandidateInput {
            candidate_id: id.into(),
            admissible: true,
            admissibility_evidence_digest: digest('a'),
            acceptable_outcome_probability: Some(probability(probability_value)),
            unacceptable_outcome_loss_points: 10.0,
            expected_cost: Some(Quantity {
                value: cost,
                unit: "usd",
            }),
            expected_latency: Some(Quantity {
                value: 100.0,
                unit: "milliseconds",
            }),
            safety_escalation_loss_points: 1.0,
        }
    }

    fn policy() -> LossPolicy {
        LossPolicy {
            version: "loss-weights.v1".into(),
            digest: digest('b'),
            loss_points_per_usd: 2.0,
            loss_points_per_ms: 0.01,
        }
    }

    #[test]
    fn current_route_probabilities_cannot_become_expected_loss_ranking() {
        let projection = trace_router_shadow_unavailable();
        assert_eq!(projection.status, "not_evaluable");
        assert_eq!(
            projection.reason_codes,
            vec!["acceptable_outcome_probability_missing"]
        );
        assert!(projection.ranking.is_none());
        assert!(!projection.changes_routing);
        assert!(!projection.changes_admission);
    }

    #[test]
    fn one_unsupported_candidate_suppresses_the_entire_ranking() {
        let mut unsupported = candidate("b", 0.8, 1.0);
        unsupported.acceptable_outcome_probability = None;
        let projection = evaluate(ProjectionInput {
            loss_policy: policy(),
            candidates: vec![candidate("a", 0.9, 1.0), unsupported],
        });
        assert_eq!(projection.status, "not_evaluable");
        assert!(
            projection
                .reason_codes
                .contains(&"acceptable_outcome_probability_missing")
        );
        assert!(projection.ranking.is_none());
    }

    #[test]
    fn typed_inputs_produce_exact_components_and_stable_ties() {
        let projection = evaluate(ProjectionInput {
            loss_policy: policy(),
            candidates: vec![candidate("b", 0.8, 1.0), candidate("a", 0.8, 1.0)],
        });
        assert_eq!(projection.status, "evaluable");
        let ranking = projection.ranking.unwrap();
        assert_eq!(ranking[0].candidate_id, "a");
        assert_eq!(ranking[1].candidate_id, "b");
        assert!((ranking[0].components.quality_loss_points - 2.0).abs() < 1e-12);
        assert!((ranking[0].components.spend_loss_points - 2.0).abs() < 1e-12);
        assert!((ranking[0].components.latency_loss_points - 1.0).abs() < 1e-12);
        assert!((ranking[0].components.total_expected_loss_points - 6.0).abs() < 1e-12);
    }

    #[test]
    fn wrong_probability_target_is_reason_coded() {
        let mut wrong = candidate("b", 0.8, 1.0);
        wrong.acceptable_outcome_probability = Some(ProbabilityEvidence::OtherTarget {
            target_event_version: "hsm.company_os.trace_router.route_complexity_event.v1".into(),
        });
        let projection = evaluate(ProjectionInput {
            loss_policy: policy(),
            candidates: vec![candidate("a", 0.9, 1.0), wrong],
        });
        assert!(
            projection
                .reason_codes
                .contains(&"probability_target_mismatch")
        );
        assert!(projection.ranking.is_none());
    }
}
