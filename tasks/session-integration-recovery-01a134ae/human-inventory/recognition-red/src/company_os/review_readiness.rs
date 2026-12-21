//! Typed, exact-scope review evidence and advisory decision readiness.
//!
//! This module deliberately produces categorical dimensions and blocking
//! reasons rather than a model confidence score. Its output has no authority
//! to approve, settle, verify, or mutate a task.

use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::company_os::review_manifest::{
    DiffManifest, EvidenceBasis, ReviewRisk, ValidatedReviewMap,
};

const AUTHORITY: &str = "intelligence_only";
const MAX_EVIDENCE: usize = 4_096;
const MAX_RULES: usize = 1_024;

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct ReviewScopeBinding {
    pub company_id: Uuid,
    pub task_id: Uuid,
    pub run_id: Uuid,
    pub review_artifact_id: Uuid,
    pub projection_id: Uuid,
    pub review_map_id: Uuid,
    pub patch_digest: String,
    pub manifest_digest: String,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq, PartialOrd, Ord)]
#[serde(rename_all = "snake_case")]
pub enum ReviewEvidenceKind {
    TaskIntent,
    AcceptanceCriterion,
    Test,
    Trace,
    Gate,
    Policy,
    IndependentVerification,
    Rollback,
    Finding,
    SensitivePath,
    ExternalDelivery,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq, PartialOrd, Ord)]
#[serde(rename_all = "snake_case")]
pub enum ReviewEvidenceState {
    Passed,
    Failed,
    Pending,
    Skipped,
    Stale,
    Missing,
    Informational,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq, PartialOrd, Ord)]
#[serde(rename_all = "snake_case")]
pub enum ReviewVerifierKind {
    Deterministic,
    Agent,
    Human,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct TypedReviewEvidence {
    pub id: String,
    pub scope: ReviewScopeBinding,
    pub kind: ReviewEvidenceKind,
    pub basis: EvidenceBasis,
    pub state: ReviewEvidenceState,
    pub verifier: Option<ReviewVerifierKind>,
    pub summary: String,
    pub source_ref: Option<String>,
    pub focus_refs: Vec<String>,
    pub blocking: bool,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct ReviewRuleRequirement {
    pub rule_id: String,
    pub rule_version: String,
    pub required_verifier: ReviewVerifierKind,
    pub required: bool,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum ReviewRuleStatus {
    Found,
    NotFound,
    NotApplicable,
    Skipped,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct ReviewRuleResult {
    pub scope: ReviewScopeBinding,
    pub rule_id: String,
    pub rule_version: String,
    pub status: ReviewRuleStatus,
    pub verifier: ReviewVerifierKind,
    pub explanation: String,
    pub evidence_refs: Vec<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct ReviewFocusProgressInput {
    pub focus_id: String,
    pub status: String,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct ReadinessDimension {
    pub state: String,
    pub passed: usize,
    pub failed: usize,
    pub pending: usize,
    pub skipped: usize,
    pub stale: usize,
    pub missing: usize,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct DecisionReadinessVector {
    pub schema: String,
    pub scope: ReviewScopeBinding,
    pub artifact_proof: String,
    pub high_risk_focuses_reviewed: bool,
    pub unreviewed_high_risk_focuses: Vec<String>,
    pub unresolved_blocking_findings: Vec<String>,
    pub rule_requirements_satisfied: bool,
    pub unsatisfied_rules: Vec<String>,
    pub acceptance_criteria: ReadinessDimension,
    pub tests_and_gates: ReadinessDimension,
    pub traces: ReadinessDimension,
    pub independent_verification: String,
    pub rollback_evidence: String,
    pub sensitive_paths: Vec<String>,
    pub external_delivery: ReadinessDimension,
    pub unresolved_evidence_refs: Vec<String>,
    pub blocking_reasons: Vec<String>,
    pub no_known_blockers: bool,
    pub scalar_confidence: Option<u8>,
    pub authority: &'static str,
    pub approval_authority: bool,
    pub task_mutation_authority: bool,
    pub full_diff_authoritative: bool,
}

fn bounded(label: &str, value: &str, max: usize) -> Result<(), String> {
    if value.trim().is_empty() || value.len() > max || value.chars().any(char::is_control) {
        return Err(format!("{label} must be 1..={max} printable bytes"));
    }
    Ok(())
}

fn exact_scope(expected: &ReviewScopeBinding, actual: &ReviewScopeBinding) -> Result<(), String> {
    if expected != actual {
        return Err(
            "review evidence belongs to a different company/task/run/artifact/projection/map proof"
                .into(),
        );
    }
    Ok(())
}

fn verifier_satisfies(required: &ReviewVerifierKind, actual: &ReviewVerifierKind) -> bool {
    match required {
        ReviewVerifierKind::Agent => true,
        ReviewVerifierKind::Deterministic => actual == &ReviewVerifierKind::Deterministic,
        ReviewVerifierKind::Human => actual == &ReviewVerifierKind::Human,
    }
}

fn dimension<'a>(items: impl Iterator<Item = &'a TypedReviewEvidence>) -> ReadinessDimension {
    let mut output = ReadinessDimension {
        state: "missing".into(),
        passed: 0,
        failed: 0,
        pending: 0,
        skipped: 0,
        stale: 0,
        missing: 0,
    };
    for item in items {
        match item.state {
            ReviewEvidenceState::Passed => output.passed += 1,
            ReviewEvidenceState::Failed => output.failed += 1,
            ReviewEvidenceState::Pending => output.pending += 1,
            ReviewEvidenceState::Skipped => output.skipped += 1,
            ReviewEvidenceState::Stale => output.stale += 1,
            ReviewEvidenceState::Missing => output.missing += 1,
            ReviewEvidenceState::Informational => output.pending += 1,
        }
    }
    output.state = if output.failed > 0 {
        "failed"
    } else if output.stale > 0 {
        "stale"
    } else if output.missing > 0 || output.passed + output.pending + output.skipped == 0 {
        "missing"
    } else if output.skipped > 0 {
        "skipped"
    } else if output.pending > 0 {
        "pending"
    } else {
        "passed"
    }
    .into();
    output
}

fn evidence_state(items: &[&TypedReviewEvidence]) -> String {
    if items.is_empty() {
        return "missing".into();
    }
    dimension(items.iter().copied()).state
}

pub fn derive_decision_readiness(
    scope: ReviewScopeBinding,
    manifest: &DiffManifest,
    review_map: &ValidatedReviewMap,
    progress: &[ReviewFocusProgressInput],
    evidence: &[TypedReviewEvidence],
    requirements: &[ReviewRuleRequirement],
    rule_results: &[ReviewRuleResult],
) -> Result<DecisionReadinessVector, String> {
    if scope.review_artifact_id != review_map.review_artifact_id
        || scope.projection_id != review_map.projection_id
        || scope.patch_digest != manifest.patch_digest
        || scope.patch_digest != review_map.patch_digest
        || scope.manifest_digest != manifest.manifest_digest
        || scope.manifest_digest != review_map.manifest_digest
    {
        return Err(
            "readiness inputs do not share one exact artifact/projection/manifest proof".into(),
        );
    }
    if evidence.len() > MAX_EVIDENCE
        || requirements.len() > MAX_RULES
        || rule_results.len() > MAX_RULES
    {
        return Err("review readiness input exceeds its bounded evidence or rule count".into());
    }
    let focus_ids = review_map
        .focuses
        .iter()
        .map(|focus| focus.id.as_str())
        .collect::<BTreeSet<_>>();
    let mut evidence_ids = BTreeSet::new();
    for item in evidence {
        exact_scope(&scope, &item.scope)?;
        bounded("evidence id", &item.id, 128)?;
        bounded("evidence summary", &item.summary, 4096)?;
        if !evidence_ids.insert(item.id.as_str()) {
            return Err(format!("duplicate review evidence id {}", item.id));
        }
        if item
            .focus_refs
            .iter()
            .any(|focus| !focus_ids.contains(focus.as_str()))
        {
            return Err(format!("evidence {} references an invented focus", item.id));
        }
        if item.basis == EvidenceBasis::Observed
            && matches!(item.state, ReviewEvidenceState::Missing)
        {
            return Err(format!("observed evidence {} cannot be missing", item.id));
        }
    }
    let progress_by_focus = progress
        .iter()
        .try_fold(BTreeMap::new(), |mut output, item| {
            if !focus_ids.contains(item.focus_id.as_str()) {
                return Err(format!(
                    "progress references invented focus {}",
                    item.focus_id
                ));
            }
            if output
                .insert(item.focus_id.as_str(), item.status.as_str())
                .is_some()
            {
                return Err(format!("duplicate progress for focus {}", item.focus_id));
            }
            Ok(output)
        })?;
    let unreviewed_high_risk_focuses = review_map
        .focuses
        .iter()
        .filter(|focus| matches!(focus.risk, ReviewRisk::High | ReviewRisk::Critical))
        .filter(|focus| progress_by_focus.get(focus.id.as_str()) != Some(&"reviewed"))
        .map(|focus| focus.id.clone())
        .collect::<Vec<_>>();
    let unresolved_evidence_refs = review_map
        .focuses
        .iter()
        .flat_map(|focus| focus.evidence.iter().map(|item| item.id.clone()))
        .filter(|id| !evidence_ids.contains(id.as_str()))
        .collect::<BTreeSet<_>>()
        .into_iter()
        .collect::<Vec<_>>();
    let unresolved_blocking_findings = evidence
        .iter()
        .filter(|item| {
            item.kind == ReviewEvidenceKind::Finding
                && item.blocking
                && !matches!(
                    item.state,
                    ReviewEvidenceState::Passed | ReviewEvidenceState::Informational
                )
        })
        .map(|item| item.id.clone())
        .collect::<Vec<_>>();

    let mut requirement_keys = BTreeSet::new();
    for requirement in requirements {
        bounded("rule id", &requirement.rule_id, 128)?;
        bounded("rule version", &requirement.rule_version, 128)?;
        if !requirement_keys.insert((
            requirement.rule_id.as_str(),
            requirement.rule_version.as_str(),
        )) {
            return Err(format!(
                "duplicate rule requirement {}@{}",
                requirement.rule_id, requirement.rule_version
            ));
        }
    }
    let mut result_by_key = BTreeMap::new();
    for result in rule_results {
        exact_scope(&scope, &result.scope)?;
        let key = (result.rule_id.as_str(), result.rule_version.as_str());
        if result_by_key.insert(key, result).is_some() {
            return Err(format!(
                "duplicate rule result {}@{}",
                result.rule_id, result.rule_version
            ));
        }
        if result
            .evidence_refs
            .iter()
            .any(|id| !evidence_ids.contains(id.as_str()))
        {
            return Err(format!(
                "rule {} references unknown evidence",
                result.rule_id
            ));
        }
    }
    let unsatisfied_rules = requirements
        .iter()
        .filter(|requirement| requirement.required)
        .filter_map(|requirement| {
            let result = result_by_key.get(&(
                requirement.rule_id.as_str(),
                requirement.rule_version.as_str(),
            ));
            let satisfied = result.is_some_and(|result| {
                result.status != ReviewRuleStatus::Skipped
                    && verifier_satisfies(&requirement.required_verifier, &result.verifier)
            });
            (!satisfied).then(|| format!("{}@{}", requirement.rule_id, requirement.rule_version))
        })
        .collect::<Vec<_>>();

    let acceptance_criteria = dimension(
        evidence
            .iter()
            .filter(|item| item.kind == ReviewEvidenceKind::AcceptanceCriterion),
    );
    let tests_and_gates = dimension(evidence.iter().filter(|item| {
        matches!(
            item.kind,
            ReviewEvidenceKind::Test | ReviewEvidenceKind::Gate
        )
    }));
    let traces = dimension(
        evidence
            .iter()
            .filter(|item| item.kind == ReviewEvidenceKind::Trace),
    );
    let external_delivery = dimension(
        evidence
            .iter()
            .filter(|item| item.kind == ReviewEvidenceKind::ExternalDelivery),
    );
    let independent = evidence
        .iter()
        .filter(|item| item.kind == ReviewEvidenceKind::IndependentVerification)
        .collect::<Vec<_>>();
    let rollback = evidence
        .iter()
        .filter(|item| item.kind == ReviewEvidenceKind::Rollback)
        .collect::<Vec<_>>();
    let sensitive_paths = manifest
        .files
        .iter()
        .filter(|file| file.sensitive)
        .map(|file| file.display_path.clone())
        .collect::<Vec<_>>();

    let mut blocking_reasons = Vec::new();
    if !unreviewed_high_risk_focuses.is_empty() {
        blocking_reasons.push("high_or_critical_focus_unreviewed".into());
    }
    if !unresolved_blocking_findings.is_empty() {
        blocking_reasons.push("blocking_finding_unresolved".into());
    }
    if !unsatisfied_rules.is_empty() {
        blocking_reasons.push("required_rule_unsatisfied".into());
    }
    if !unresolved_evidence_refs.is_empty() {
        blocking_reasons.push("focus_evidence_reference_unresolved".into());
    }
    for (name, value) in [
        ("acceptance_criteria", &acceptance_criteria),
        ("tests_or_gates", &tests_and_gates),
    ] {
        if value.state != "passed" {
            blocking_reasons.push(format!("{name}_{}", value.state));
        }
    }
    if evidence_state(&independent) != "passed" {
        blocking_reasons.push("independent_verification_not_passed".into());
    }
    if !sensitive_paths.is_empty() && evidence_state(&rollback) != "passed" {
        blocking_reasons.push("sensitive_change_without_rollback_evidence".into());
    }
    blocking_reasons.sort();
    blocking_reasons.dedup();

    Ok(DecisionReadinessVector {
        schema: "company-os.review-readiness/v1".into(),
        scope,
        artifact_proof: "fresh".into(),
        high_risk_focuses_reviewed: unreviewed_high_risk_focuses.is_empty(),
        unreviewed_high_risk_focuses,
        unresolved_blocking_findings,
        rule_requirements_satisfied: unsatisfied_rules.is_empty(),
        unsatisfied_rules,
        acceptance_criteria,
        tests_and_gates,
        traces,
        independent_verification: evidence_state(&independent),
        rollback_evidence: evidence_state(&rollback),
        sensitive_paths,
        external_delivery,
        unresolved_evidence_refs,
        no_known_blockers: blocking_reasons.is_empty(),
        blocking_reasons,
        scalar_confidence: None,
        authority: AUTHORITY,
        approval_authority: false,
        task_mutation_authority: false,
        full_diff_authoritative: true,
    })
}

#[cfg(test)]
#[path = "review_readiness/tests.rs"]
mod tests;
