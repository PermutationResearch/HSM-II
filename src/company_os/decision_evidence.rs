//! Validated, read-only evidence explaining a Company OS decision.
//!
//! Evidence describes a decision; it never authorizes or executes one.

use std::collections::BTreeSet;
use std::fmt;

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

pub(crate) const SCHEMA_VERSION: &str = "hsm.company_os.decision_evidence.v1";
pub(crate) const NUMERIC_TOLERANCE_VERSION: &str =
    "hsm.company_os.decision_evidence.numeric_tolerance.v1";
const PROBABILITY_SUM_TOLERANCE: f64 = 1e-9;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(try_from = "DecisionEvidenceWire")]
pub(crate) struct DecisionEvidenceV1 {
    schema_version: String,
    numeric_tolerance_version: String,
    decision_id: Uuid,
    company_id: Uuid,
    task_id: Option<Uuid>,
    run_id: Option<Uuid>,
    trace_id: Option<Uuid>,
    decided_at: DateTime<Utc>,
    decision_family: String,
    /// The model-selected candidate, before an outer gate changes execution.
    chosen_action: String,
    effective_action: String,
    candidates: Vec<CandidateEvidence>,
    #[serde(skip_serializing_if = "Option::is_none")]
    fallback: Option<FallbackEvidence>,
    policy_digest: String,
    input_digest: String,
    evidence_refs: Vec<EvidenceReference>,
}

#[derive(Clone, Debug)]
pub(crate) struct DecisionEvidenceInput {
    pub decision_id: Uuid,
    pub company_id: Uuid,
    pub task_id: Option<Uuid>,
    pub run_id: Option<Uuid>,
    pub trace_id: Option<Uuid>,
    pub decided_at: DateTime<Utc>,
    pub decision_family: String,
    pub chosen_action: String,
    pub effective_action: String,
    pub candidates: Vec<CandidateEvidenceInput>,
    pub fallback_reason_codes: Vec<FallbackReasonCode>,
    pub policy_digest: String,
    pub input_digest: String,
    pub evidence_refs: Vec<EvidenceRefInput>,
}

#[derive(Clone, Debug)]
pub(crate) struct CandidateEvidenceInput {
    pub action: String,
    pub eligible: bool,
    pub raw_score: f64,
    pub probability: Option<f64>,
    pub bias: f64,
    pub factors: Vec<FactorContributionInput>,
}

#[derive(Clone, Debug)]
pub(crate) struct FactorContributionInput {
    pub name: String,
    pub observed_value: f64,
    pub coefficient: f64,
    pub contribution: f64,
}

#[derive(Clone, Debug)]
pub(crate) struct EvidenceRefInput {
    pub kind: String,
    pub id: String,
    pub digest: Option<String>,
}

#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum FallbackReasonCode {
    LearnedPolicyMissing,
    NovelCluster,
    ConfidenceBelowThreshold,
    RiskHigh,
    RiskCritical,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct CandidateEvidence {
    action: String,
    eligible: bool,
    raw_score: f64,
    #[serde(skip_serializing_if = "Option::is_none")]
    probability: Option<f64>,
    bias: f64,
    factors: Vec<FactorContribution>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct FactorContribution {
    name: String,
    observed_value: f64,
    coefficient: f64,
    contribution: f64,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct FallbackEvidence {
    reason_codes: Vec<FallbackReasonCode>,
    requested_action: String,
    effective_action: String,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct EvidenceReference {
    kind: String,
    id: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    digest: Option<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct DecisionEvidenceWire {
    schema_version: String,
    numeric_tolerance_version: String,
    decision_id: Uuid,
    company_id: Uuid,
    task_id: Option<Uuid>,
    run_id: Option<Uuid>,
    trace_id: Option<Uuid>,
    decided_at: DateTime<Utc>,
    decision_family: String,
    chosen_action: String,
    effective_action: String,
    candidates: Vec<CandidateEvidence>,
    fallback: Option<FallbackEvidence>,
    policy_digest: String,
    input_digest: String,
    evidence_refs: Vec<EvidenceReference>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct DecisionEvidenceError {
    pub code: &'static str,
    pub field: String,
}

impl DecisionEvidenceError {
    fn new(code: &'static str, field: impl Into<String>) -> Self {
        Self {
            code,
            field: field.into(),
        }
    }
}

impl fmt::Display for DecisionEvidenceError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}: {}", self.code, self.field)
    }
}

impl std::error::Error for DecisionEvidenceError {}

impl DecisionEvidenceV1 {
    pub(crate) fn try_new(mut input: DecisionEvidenceInput) -> Result<Self, DecisionEvidenceError> {
        if input.decision_id.is_nil() || input.company_id.is_nil() {
            return Err(DecisionEvidenceError::new("invalid_identity", "identity"));
        }
        require_nonempty("decision_family", &input.decision_family)?;
        require_nonempty("chosen_action", &input.chosen_action)?;
        require_nonempty("effective_action", &input.effective_action)?;
        validate_digest("policy_digest", &input.policy_digest)?;
        validate_digest("input_digest", &input.input_digest)?;
        if input.candidates.is_empty() {
            return Err(DecisionEvidenceError::new(
                "candidates_required",
                "candidates",
            ));
        }

        let probability_count = input
            .candidates
            .iter()
            .filter(|candidate| candidate.probability.is_some())
            .count();
        if probability_count != 0 && probability_count != input.candidates.len() {
            return Err(DecisionEvidenceError::new(
                "partial_probability_distribution",
                "candidates.probability",
            ));
        }

        let mut candidate_actions = BTreeSet::new();
        let mut chosen_eligible = None;
        let mut probability_sum = 0.0;
        for candidate in &mut input.candidates {
            require_nonempty("candidates.action", &candidate.action)?;
            if !candidate_actions.insert(candidate.action.clone()) {
                return Err(DecisionEvidenceError::new(
                    "duplicate_candidate_action",
                    candidate.action.clone(),
                ));
            }
            validate_finite("candidates.raw_score", candidate.raw_score)?;
            validate_finite("candidates.bias", candidate.bias)?;
            if let Some(probability) = candidate.probability {
                validate_finite("candidates.probability", probability)?;
                if !(0.0..=1.0).contains(&probability) {
                    return Err(DecisionEvidenceError::new(
                        "invalid_probability",
                        candidate.action.clone(),
                    ));
                }
                probability_sum += probability;
            }

            let mut factor_names = BTreeSet::new();
            let mut recomposed_score = candidate.bias;
            for factor in &candidate.factors {
                require_nonempty("candidates.factors.name", &factor.name)?;
                if !factor_names.insert(factor.name.clone()) {
                    return Err(DecisionEvidenceError::new(
                        "duplicate_factor_name",
                        format!("{}.{}", candidate.action, factor.name),
                    ));
                }
                validate_finite("candidates.factors.observed_value", factor.observed_value)?;
                validate_finite("candidates.factors.coefficient", factor.coefficient)?;
                validate_finite("candidates.factors.contribution", factor.contribution)?;
                let expected = factor.observed_value * factor.coefficient;
                if !expected.is_finite() || !within_linear_tolerance(factor.contribution, expected)
                {
                    return Err(DecisionEvidenceError::new(
                        "factor_contribution_mismatch",
                        format!("{}.{}", candidate.action, factor.name),
                    ));
                }
                recomposed_score += factor.contribution;
            }
            if !recomposed_score.is_finite()
                || !within_linear_tolerance(candidate.raw_score, recomposed_score)
            {
                return Err(DecisionEvidenceError::new(
                    "raw_score_recomposition_mismatch",
                    candidate.action.clone(),
                ));
            }
            candidate
                .factors
                .sort_by(|left, right| left.name.cmp(&right.name));
            if candidate.action == input.chosen_action {
                chosen_eligible = Some(candidate.eligible);
            }
        }
        if probability_count > 0 && (probability_sum - 1.0).abs() > PROBABILITY_SUM_TOLERANCE {
            return Err(DecisionEvidenceError::new(
                "probability_sum_mismatch",
                "candidates.probability",
            ));
        }
        match chosen_eligible {
            None => {
                return Err(DecisionEvidenceError::new(
                    "chosen_candidate_missing",
                    input.chosen_action,
                ));
            }
            Some(false) => {
                return Err(DecisionEvidenceError::new(
                    "chosen_candidate_ineligible",
                    input.chosen_action,
                ));
            }
            Some(true) => {}
        }

        let fallback = if input.chosen_action == input.effective_action {
            if !input.fallback_reason_codes.is_empty() {
                return Err(DecisionEvidenceError::new(
                    "unexpected_fallback_reasons",
                    "fallback_reason_codes",
                ));
            }
            None
        } else {
            if input.fallback_reason_codes.is_empty() {
                return Err(DecisionEvidenceError::new(
                    "fallback_reasons_required",
                    "fallback_reason_codes",
                ));
            }
            let reason_count = input.fallback_reason_codes.len();
            input.fallback_reason_codes.sort();
            input.fallback_reason_codes.dedup();
            if input.fallback_reason_codes.len() != reason_count {
                return Err(DecisionEvidenceError::new(
                    "duplicate_fallback_reason",
                    "fallback_reason_codes",
                ));
            }
            Some(FallbackEvidence {
                reason_codes: input.fallback_reason_codes,
                requested_action: input.chosen_action.clone(),
                effective_action: input.effective_action.clone(),
            })
        };

        let mut refs_seen = BTreeSet::new();
        for evidence_ref in &input.evidence_refs {
            require_machine_code("evidence_refs.kind", &evidence_ref.kind)?;
            require_nonempty("evidence_refs.id", &evidence_ref.id)?;
            if let Some(digest) = evidence_ref.digest.as_deref() {
                validate_digest("evidence_refs.digest", digest)?;
            }
            if !refs_seen.insert((evidence_ref.kind.clone(), evidence_ref.id.clone())) {
                return Err(DecisionEvidenceError::new(
                    "duplicate_evidence_ref",
                    format!("{}:{}", evidence_ref.kind, evidence_ref.id),
                ));
            }
        }
        input
            .candidates
            .sort_by(|left, right| left.action.cmp(&right.action));
        input
            .evidence_refs
            .sort_by(|left, right| (&left.kind, &left.id).cmp(&(&right.kind, &right.id)));

        Ok(Self {
            schema_version: SCHEMA_VERSION.into(),
            numeric_tolerance_version: NUMERIC_TOLERANCE_VERSION.into(),
            decision_id: input.decision_id,
            company_id: input.company_id,
            task_id: input.task_id,
            run_id: input.run_id,
            trace_id: input.trace_id,
            decided_at: input.decided_at,
            decision_family: input.decision_family,
            chosen_action: input.chosen_action,
            effective_action: input.effective_action,
            candidates: input
                .candidates
                .into_iter()
                .map(|candidate| CandidateEvidence {
                    action: candidate.action,
                    eligible: candidate.eligible,
                    raw_score: candidate.raw_score,
                    probability: candidate.probability,
                    bias: candidate.bias,
                    factors: candidate
                        .factors
                        .into_iter()
                        .map(|factor| FactorContribution {
                            name: factor.name,
                            observed_value: factor.observed_value,
                            coefficient: factor.coefficient,
                            contribution: factor.contribution,
                        })
                        .collect(),
                })
                .collect(),
            fallback,
            policy_digest: input.policy_digest,
            input_digest: input.input_digest,
            evidence_refs: input
                .evidence_refs
                .into_iter()
                .map(|evidence_ref| EvidenceReference {
                    kind: evidence_ref.kind,
                    id: evidence_ref.id,
                    digest: evidence_ref.digest,
                })
                .collect(),
        })
    }
}

impl TryFrom<DecisionEvidenceWire> for DecisionEvidenceV1 {
    type Error = DecisionEvidenceError;

    fn try_from(wire: DecisionEvidenceWire) -> Result<Self, Self::Error> {
        if wire.schema_version != SCHEMA_VERSION {
            return Err(DecisionEvidenceError::new(
                "unsupported_schema_version",
                "schema_version",
            ));
        }
        if wire.numeric_tolerance_version != NUMERIC_TOLERANCE_VERSION {
            return Err(DecisionEvidenceError::new(
                "unsupported_numeric_tolerance",
                "numeric_tolerance_version",
            ));
        }
        let fallback_reason_codes = match wire.fallback {
            Some(fallback) => {
                if fallback.requested_action != wire.chosen_action
                    || fallback.effective_action != wire.effective_action
                {
                    return Err(DecisionEvidenceError::new(
                        "fallback_action_mismatch",
                        "fallback",
                    ));
                }
                fallback.reason_codes
            }
            None => Vec::new(),
        };
        Self::try_new(DecisionEvidenceInput {
            decision_id: wire.decision_id,
            company_id: wire.company_id,
            task_id: wire.task_id,
            run_id: wire.run_id,
            trace_id: wire.trace_id,
            decided_at: wire.decided_at,
            decision_family: wire.decision_family,
            chosen_action: wire.chosen_action,
            effective_action: wire.effective_action,
            candidates: wire
                .candidates
                .into_iter()
                .map(|candidate| CandidateEvidenceInput {
                    action: candidate.action,
                    eligible: candidate.eligible,
                    raw_score: candidate.raw_score,
                    probability: candidate.probability,
                    bias: candidate.bias,
                    factors: candidate
                        .factors
                        .into_iter()
                        .map(|factor| FactorContributionInput {
                            name: factor.name,
                            observed_value: factor.observed_value,
                            coefficient: factor.coefficient,
                            contribution: factor.contribution,
                        })
                        .collect(),
                })
                .collect(),
            fallback_reason_codes,
            policy_digest: wire.policy_digest,
            input_digest: wire.input_digest,
            evidence_refs: wire
                .evidence_refs
                .into_iter()
                .map(|evidence_ref| EvidenceRefInput {
                    kind: evidence_ref.kind,
                    id: evidence_ref.id,
                    digest: evidence_ref.digest,
                })
                .collect(),
        })
    }
}

fn require_nonempty(field: &'static str, value: &str) -> Result<(), DecisionEvidenceError> {
    if value.trim().is_empty() {
        Err(DecisionEvidenceError::new("required_value_empty", field))
    } else {
        Ok(())
    }
}

fn require_machine_code(field: &'static str, value: &str) -> Result<(), DecisionEvidenceError> {
    require_nonempty(field, value)?;
    if value.bytes().all(|byte| {
        byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'_' || byte == b'-'
    }) {
        Ok(())
    } else {
        Err(DecisionEvidenceError::new("invalid_machine_code", field))
    }
}

fn validate_finite(field: &'static str, value: f64) -> Result<(), DecisionEvidenceError> {
    if value.is_finite() {
        Ok(())
    } else {
        Err(DecisionEvidenceError::new("non_finite_number", field))
    }
}

fn validate_digest(field: &'static str, value: &str) -> Result<(), DecisionEvidenceError> {
    let Some(hex) = value.strip_prefix("sha256:") else {
        return Err(DecisionEvidenceError::new("invalid_digest", field));
    };
    if hex.len() == 64
        && hex
            .bytes()
            .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
    {
        Ok(())
    } else {
        Err(DecisionEvidenceError::new("invalid_digest", field))
    }
}

fn within_linear_tolerance(actual: f64, expected: f64) -> bool {
    let tolerance = 1e-12 + 1e-9 * actual.abs().max(expected.abs());
    (actual - expected).abs() <= tolerance
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::Value;

    fn valid_input() -> DecisionEvidenceInput {
        DecisionEvidenceInput {
            decision_id: Uuid::from_u128(1),
            company_id: Uuid::from_u128(2),
            task_id: Some(Uuid::from_u128(3)),
            run_id: Some(Uuid::from_u128(4)),
            trace_id: Some(Uuid::from_u128(5)),
            decided_at: DateTime::from_timestamp_millis(1_700_000_000_000).unwrap(),
            decision_family: "trace_router.worker_path".into(),
            chosen_action: "thin_local".into(),
            effective_action: "thin_local".into(),
            candidates: vec![
                CandidateEvidenceInput {
                    action: "thin_local".into(),
                    eligible: true,
                    raw_score: 0.7,
                    probability: Some(0.6),
                    bias: 0.1,
                    factors: vec![FactorContributionInput {
                        name: "text_len".into(),
                        observed_value: 3.0,
                        coefficient: 0.2,
                        contribution: 0.6,
                    }],
                },
                CandidateEvidenceInput {
                    action: "substantive_rlm".into(),
                    eligible: true,
                    raw_score: 0.3,
                    probability: Some(0.4),
                    bias: 0.0,
                    factors: vec![FactorContributionInput {
                        name: "text_len".into(),
                        observed_value: 3.0,
                        coefficient: 0.1,
                        contribution: 0.3,
                    }],
                },
            ],
            fallback_reason_codes: Vec::new(),
            policy_digest: format!("sha256:{}", "a".repeat(64)),
            input_digest: format!("sha256:{}", "b".repeat(64)),
            evidence_refs: vec![EvidenceRefInput {
                kind: "trace_router_policy".into(),
                id: "router-v1".into(),
                digest: Some(format!("sha256:{}", "a".repeat(64))),
            }],
        }
    }

    #[test]
    fn constructs_valid_decision_evidence() {
        let evidence = DecisionEvidenceV1::try_new(valid_input());
        assert!(evidence.is_ok(), "valid evidence should be accepted");
    }

    fn assert_error(input: DecisionEvidenceInput, code: &str) {
        let error = DecisionEvidenceV1::try_new(input).unwrap_err();
        assert_eq!(error.code, code);
    }

    #[test]
    fn rejects_duplicate_missing_and_ineligible_chosen_candidates() {
        let mut duplicate = valid_input();
        duplicate.candidates[1].action = "thin_local".into();
        assert_error(duplicate, "duplicate_candidate_action");

        let mut missing = valid_input();
        missing.chosen_action = "unknown".into();
        missing.effective_action = "unknown".into();
        assert_error(missing, "chosen_candidate_missing");

        let mut ineligible = valid_input();
        ineligible.candidates[0].eligible = false;
        assert_error(ineligible, "chosen_candidate_ineligible");
    }

    #[test]
    fn rejects_partial_negative_and_unnormalized_probabilities() {
        let mut partial = valid_input();
        partial.candidates[1].probability = None;
        assert_error(partial, "partial_probability_distribution");

        let mut negative = valid_input();
        negative.candidates[0].probability = Some(-0.1);
        assert_error(negative, "invalid_probability");

        let mut unnormalized = valid_input();
        unnormalized.candidates[0].probability = Some(0.7);
        assert_error(unnormalized, "probability_sum_mismatch");
    }

    #[test]
    fn accepts_probability_and_linear_values_within_v1_tolerance() {
        let mut input = valid_input();
        input.candidates[0].probability = Some(0.600_000_000_5);
        input.candidates[0].raw_score += 5e-10;
        assert!(DecisionEvidenceV1::try_new(input).is_ok());
    }

    #[test]
    fn rejects_non_finite_and_non_recomposable_numbers() {
        let mut non_finite = valid_input();
        non_finite.candidates[0].factors[0].coefficient = f64::NAN;
        assert_error(non_finite, "non_finite_number");

        let mut factor = valid_input();
        factor.candidates[0].factors[0].contribution = 0.5;
        assert_error(factor, "factor_contribution_mismatch");

        let mut score = valid_input();
        score.candidates[0].raw_score = 0.8;
        assert_error(score, "raw_score_recomposition_mismatch");
    }

    #[test]
    fn enforces_requested_vs_effective_fallback_contract() {
        let mut missing_reason = valid_input();
        missing_reason.effective_action = "frontier".into();
        assert_error(missing_reason, "fallback_reasons_required");

        let mut unexpected_reason = valid_input();
        unexpected_reason.fallback_reason_codes = vec![FallbackReasonCode::RiskHigh];
        assert_error(unexpected_reason, "unexpected_fallback_reasons");

        let mut valid_fallback = valid_input();
        valid_fallback.effective_action = "frontier".into();
        valid_fallback.fallback_reason_codes = vec![
            FallbackReasonCode::RiskHigh,
            FallbackReasonCode::ConfidenceBelowThreshold,
        ];
        assert!(DecisionEvidenceV1::try_new(valid_fallback).is_ok());
    }

    #[test]
    fn rejects_duplicate_fallback_reasons_and_malformed_digests() {
        let mut duplicate = valid_input();
        duplicate.effective_action = "frontier".into();
        duplicate.fallback_reason_codes =
            vec![FallbackReasonCode::RiskHigh, FallbackReasonCode::RiskHigh];
        assert_error(duplicate, "duplicate_fallback_reason");

        let mut digest = valid_input();
        digest.policy_digest = "sha256:not-a-digest".into();
        assert_error(digest, "invalid_digest");
    }

    #[test]
    fn serialization_is_versioned_deterministic_and_omits_future_claims() {
        let evidence = DecisionEvidenceV1::try_new(valid_input()).unwrap();
        let value = serde_json::to_value(&evidence).unwrap();
        assert_eq!(value["schema_version"], SCHEMA_VERSION);
        assert_eq!(
            value["numeric_tolerance_version"],
            NUMERIC_TOLERANCE_VERSION
        );
        assert_eq!(value["candidates"][0]["action"], "substantive_rlm");
        assert_eq!(value["candidates"][1]["action"], "thin_local");
        assert!(value.get("fallback").is_none());
        assert!(value.get("calibration").is_none());
        assert!(value.get("expected_loss").is_none());
    }

    #[test]
    fn deserialization_revalidates_and_rejects_schema_drift() {
        let evidence = DecisionEvidenceV1::try_new(valid_input()).unwrap();
        let valid = serde_json::to_value(&evidence).unwrap();
        let round_trip: DecisionEvidenceV1 = serde_json::from_value(valid.clone()).unwrap();
        assert_eq!(round_trip, evidence);

        let mut drifted = valid;
        drifted["schema_version"] = Value::String("hsm.company_os.decision_evidence.v99".into());
        assert!(serde_json::from_value::<DecisionEvidenceV1>(drifted).is_err());
    }
}
