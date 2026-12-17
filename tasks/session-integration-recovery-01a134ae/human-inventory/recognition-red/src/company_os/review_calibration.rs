//! Explicit finding outcomes and deterministic review-policy calibration gates.
//!
//! Advisory focus progress (including `ignored`) is intentionally absent from
//! this module. Only explicit, evidence-bound finding outcomes may contribute
//! labels to a candidate policy delta.

use std::collections::BTreeSet;

use serde::{Deserialize, Serialize};
use uuid::Uuid;

const MAX_REASON_BYTES: usize = 4_096;
const MAX_EVIDENCE_REFS: usize = 64;

#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum FindingOutcomeKind {
    Accepted,
    Fixed,
    FalsePositive,
    LowValue,
    Duplicate,
    Disputed,
}

impl FindingOutcomeKind {
    pub fn is_negative_label(self) -> bool {
        matches!(self, Self::FalsePositive | Self::LowValue | Self::Duplicate)
    }

    pub fn is_counterexample(self) -> bool {
        matches!(self, Self::Accepted | Self::Fixed | Self::Disputed)
    }
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct ExplicitFindingOutcome {
    pub id: Uuid,
    pub annotation_id: Uuid,
    pub review_artifact_id: Uuid,
    pub patch_digest: String,
    pub pattern_fingerprint: String,
    pub outcome: FindingOutcomeKind,
    pub reason: String,
    pub evidence_refs: Vec<String>,
}

impl ExplicitFindingOutcome {
    pub fn validate(&self) -> Result<(), String> {
        digest("patch digest", &self.patch_digest)?;
        digest("pattern fingerprint", &self.pattern_fingerprint)?;
        bounded("outcome reason", &self.reason, MAX_REASON_BYTES)?;
        if self.evidence_refs.is_empty() || self.evidence_refs.len() > MAX_EVIDENCE_REFS {
            return Err("explicit finding outcomes require 1..=64 evidence references".into());
        }
        let mut refs = BTreeSet::new();
        for evidence in &self.evidence_refs {
            bounded("evidence reference", evidence, 512)?;
            if !refs.insert(evidence.as_str()) {
                return Err("explicit finding outcome repeats an evidence reference".into());
            }
        }
        Ok(())
    }
}

#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum ReviewPolicyAction {
    SuppressExactPattern,
    RequireHigherRisk,
    RequireDeterministicEvidence,
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct BoundedReviewPolicyDelta {
    pub pattern_fingerprint: String,
    pub action: ReviewPolicyAction,
    pub rationale: String,
}

impl BoundedReviewPolicyDelta {
    pub fn validate(&self) -> Result<(), String> {
        digest("policy pattern fingerprint", &self.pattern_fingerprint)?;
        bounded("policy rationale", &self.rationale, MAX_REASON_BYTES)
    }
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct HeldOutReviewEval {
    pub pack_digest: String,
    pub artifact_count: u32,
    pub semantic_anchors: u32,
    pub retained_semantic_anchors: u32,
    pub forbidden_omissions: u32,
    pub baseline_false_positives: u32,
    pub candidate_false_positives: u32,
    pub baseline_accepted_yield: u32,
    pub candidate_accepted_yield: u32,
}

impl HeldOutReviewEval {
    pub fn validate(&self) -> Result<(), String> {
        digest("held-out pack digest", &self.pack_digest)?;
        if self.artifact_count < 5 || self.semantic_anchors == 0 {
            return Err(
                "held-out review eval requires at least five artifacts and one anchor".into(),
            );
        }
        if self.retained_semantic_anchors > self.semantic_anchors {
            return Err("held-out retained anchors exceed the anchor population".into());
        }
        Ok(())
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct CalibrationDecision {
    pub eligible_for_human_promotion: bool,
    pub support_outcome_ids: Vec<Uuid>,
    pub counterexample_outcome_ids: Vec<Uuid>,
    pub refusal_reasons: Vec<String>,
    pub authority: &'static str,
    pub human_approval_required: bool,
}

pub fn evaluate_calibration_candidate(
    delta: &BoundedReviewPolicyDelta,
    outcomes: &[ExplicitFindingOutcome],
    held_out: &HeldOutReviewEval,
    minimum_support: usize,
) -> Result<CalibrationDecision, String> {
    delta.validate()?;
    held_out.validate()?;
    if !(3..=100).contains(&minimum_support) {
        return Err("minimum support must be in 3..=100".into());
    }
    let mut ids = BTreeSet::new();
    let mut support = Vec::new();
    let mut counterexamples = Vec::new();
    for outcome in outcomes {
        outcome.validate()?;
        if !ids.insert(outcome.id) {
            return Err("calibration input repeats an outcome id".into());
        }
        if outcome.pattern_fingerprint != delta.pattern_fingerprint {
            return Err("calibration outcomes are not comparable to the exact pattern".into());
        }
        if outcome.outcome.is_negative_label() {
            support.push(outcome.id);
        } else if outcome.outcome.is_counterexample() {
            counterexamples.push(outcome.id);
        }
    }
    support.sort();
    counterexamples.sort();
    let mut refusals = Vec::new();
    if support.len() < minimum_support {
        refusals.push("minimum_explicit_support_not_met".into());
    }
    if counterexamples.is_empty() {
        refusals.push("counterexample_set_missing".into());
    }
    if !support.is_empty() && counterexamples.len() * 2 >= support.len() {
        refusals.push("counterexample_conflict_too_high".into());
    }
    if held_out.forbidden_omissions > 0 {
        refusals.push("held_out_forbidden_omission".into());
    }
    let recall_bps =
        held_out.retained_semantic_anchors.saturating_mul(10_000) / held_out.semantic_anchors;
    if recall_bps < 9_800 {
        refusals.push("held_out_semantic_anchor_recall_below_98_percent".into());
    }
    if held_out.candidate_false_positives > held_out.baseline_false_positives {
        refusals.push("held_out_false_positives_regressed".into());
    }
    if held_out.candidate_accepted_yield < held_out.baseline_accepted_yield {
        refusals.push("held_out_accepted_finding_yield_regressed".into());
    }
    refusals.sort();
    Ok(CalibrationDecision {
        eligible_for_human_promotion: refusals.is_empty(),
        support_outcome_ids: support,
        counterexample_outcome_ids: counterexamples,
        refusal_reasons: refusals,
        authority: "intelligence_only",
        human_approval_required: true,
    })
}

fn bounded(label: &str, value: &str, max: usize) -> Result<(), String> {
    let value = value.trim();
    if value.is_empty() || value.len() > max || value.chars().any(char::is_control) {
        return Err(format!("{label} must be 1..={max} printable bytes"));
    }
    Ok(())
}

fn digest(label: &str, value: &str) -> Result<(), String> {
    if value.len() != 64
        || !value
            .bytes()
            .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
    {
        return Err(format!("{label} must be lowercase SHA-256 hex"));
    }
    Ok(())
}

#[cfg(test)]
#[path = "review_calibration/tests.rs"]
mod tests;
