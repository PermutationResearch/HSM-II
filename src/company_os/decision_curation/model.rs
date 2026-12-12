//! Pure episode-rooted curation requests and canonical eval-case projection.

use serde::{Deserialize, Serialize};
use serde_json::{json, Map, Value};
use sha2::{Digest, Sha256};
use std::collections::BTreeSet;

const MAX_TEXT: usize = 8 * 1024;
const MAX_LIST: usize = 32;
const MAX_KPI_BYTES: usize = 32 * 1024;

/// Source head is revalidated against canonical episode state by the HTTP transaction.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CreateCurationRequest {
    pub expected_head_sequence: i64,
    pub expected_head_hash: String,
    pub rationale: String,
    pub curation: CurationPayload,
}
/// A curation records interpretation and links canonical targets; it grants no activation.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum CurationPayload {
    /// Retained context queried explicitly, without memory publication or behavioral effects.
    ExceptionContext {
        summary: String,
        conditions: Vec<String>,
        missing_context: Vec<CurationMissingContext>,
        evidence_refs: Vec<String>,
    },
    /// Creates one actual enabled canonical eval case; it does not modify agent behavior.
    ReusableDecision {
        summary: String,
        evidence_refs: Vec<String>,
        eval_case: EvalCase,
    },
    /// An inert proposal requiring separate exact-digest human review before handoff.
    SystemChange {
        target_policy_ref: String,
        hypothesis: String,
        change_summary: String,
        conditions: Vec<String>,
        evidence_refs: Vec<String>,
    },
}
impl CurationPayload {
    /// Stable storage discriminator.
    pub fn kind(&self) -> &'static str {
        match self {
            Self::ExceptionContext { .. } => "exception_context",
            Self::ReusableDecision { .. } => "reusable_decision",
            Self::SystemChange { .. } => "system_change",
        }
    }
    /// Exceptions may preserve incomplete knowledge; generalized cases require a mature resolution.
    pub fn requires_mature_resolution(&self) -> bool {
        !matches!(self, Self::ExceptionContext { .. })
    }
}
/// Exact missing context, retained without treating uncertainty as a reusable rule.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CurationMissingContext {
    pub key: String,
    pub detail: String,
    pub evidence_ref: Option<String>,
}
/// The currently persisted scorer vocabulary; no arbitrary scorer names are admitted.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EvalScorer {
    TaskState,
    MemoryGrounding,
    ToolSequence,
    Stigmergic,
    AnswerKeywords,
    Composite,
    RobustnessAmbiguous,
    RobustnessOutOfScope,
    RobustnessInjection,
}
impl EvalScorer {
    /// Exact existing company_eval_packs scorer name.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::TaskState => "task_state",
            Self::MemoryGrounding => "memory_grounding",
            Self::ToolSequence => "tool_sequence",
            Self::Stigmergic => "stigmergic",
            Self::AnswerKeywords => "answer_keywords",
            Self::Composite => "composite",
            Self::RobustnessAmbiguous => "robustness_ambiguous",
            Self::RobustnessOutOfScope => "robustness_out_of_scope",
            Self::RobustnessInjection => "robustness_injection",
        }
    }
}
/// Complete reviewed case; expected outcome is scoring input, never model-visible prompt text.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct EvalCase {
    pub label: String,
    pub persona: String,
    pub prompt: String,
    pub conditions: Vec<String>,
    pub expected_outcome: String,
    pub expected_tools: Vec<String>,
    pub scorer: EvalScorer,
    pub kpis: Value,
    pub threshold: f64,
    pub weight: f64,
}
/// Host-only projection into the existing canonical company_eval_packs columns.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct CanonicalEvalCase {
    pub label: String,
    pub persona: String,
    pub prompt: String,
    pub scorer: String,
    pub kpis: Value,
    pub threshold: f64,
    pub weight: f64,
}
/// Successful validation preserves the exact reviewable source and derived eval artifact.
#[derive(Debug, Clone, PartialEq)]
pub struct ValidatedCuration {
    pub digest: String,
    pub canonical_document: Value,
    pub eval_case: Option<CanonicalEvalCase>,
}
/// Exact-digest review is separate from publication and runtime activation.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ReviewRequest {
    pub expected_curation_digest: String,
    pub decision: ReviewDecision,
    pub note: String,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ReviewDecision {
    Approve,
    Reject,
}
/// Explicit handoff of a separately reviewed system-change proposal, never activation.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PromoteRequest {
    pub expected_curation_digest: String,
}
/// Reason-coded validation failure; authority, source maturity and head fences remain runtime-owned.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CurationError {
    pub code: &'static str,
    pub field: &'static str,
}
impl std::fmt::Display for CurationError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}: {}", self.code, self.field)
    }
}
impl std::error::Error for CurationError {}
fn invalid(field: &'static str) -> CurationError {
    CurationError {
        code: "invalid_decision_curation",
        field,
    }
}

/// Validate the complete request and produce a digest-bound source plus canonical eval projection.
///
/// # Errors
/// Refuses incomplete/bounded text, missing conditions/gold/evidence, unsupported or inert KPIs,
/// inconsistent expected tools, and invalid numeric thresholds or weights.
pub fn validate_and_digest(
    request: &CreateCurationRequest,
) -> Result<ValidatedCuration, CurationError> {
    if request.expected_head_sequence <= 0 || !valid_digest(&request.expected_head_hash) {
        return Err(invalid("source_head"));
    }
    text(&request.rationale, "rationale", MAX_TEXT)?;
    let eval_case = match &request.curation {
        CurationPayload::ExceptionContext {
            summary,
            conditions,
            missing_context,
            evidence_refs,
        } => {
            text(summary, "summary", MAX_TEXT)?;
            strings(conditions, "conditions", true, 2048)?;
            refs(evidence_refs, false)?;
            if missing_context.len() > MAX_LIST {
                return Err(invalid("missing_context"));
            }
            let mut keys = BTreeSet::new();
            for item in missing_context {
                text(&item.key, "missing_context.key", 160)?;
                text(&item.detail, "missing_context.detail", 2048)?;
                if !keys.insert(&item.key) {
                    return Err(invalid("missing_context.key"));
                }
                if let Some(reference) = &item.evidence_ref {
                    reference_text(reference)?;
                }
            }
            None
        }
        CurationPayload::ReusableDecision {
            summary,
            evidence_refs,
            eval_case,
        } => {
            text(summary, "summary", MAX_TEXT)?;
            refs(evidence_refs, true)?;
            Some(project_eval_case(eval_case)?)
        }
        CurationPayload::SystemChange {
            target_policy_ref,
            hypothesis,
            change_summary,
            conditions,
            evidence_refs,
        } => {
            text(target_policy_ref, "target_policy_ref", 1024)?;
            text(hypothesis, "hypothesis", MAX_TEXT)?;
            text(change_summary, "change_summary", MAX_TEXT)?;
            strings(conditions, "conditions", true, 2048)?;
            refs(evidence_refs, true)?;
            None
        }
    };
    let canonical_document =
        canonicalize(serde_json::to_value(request).map_err(|_| invalid("document"))?);
    let bytes = serde_json::to_vec(&canonical_document).map_err(|_| invalid("document"))?;
    Ok(ValidatedCuration {
        digest: format!("sha256:{:x}", Sha256::digest(bytes)),
        canonical_document,
        eval_case,
    })
}
/// Validate only an exact-digest review request; authenticated reviewer separation is runtime-owned.
///
/// # Errors
/// Refuses missing/invalid digest or empty/oversized review reason.
pub fn validate_review(request: &ReviewRequest) -> Result<(), CurationError> {
    if !valid_digest(&request.expected_curation_digest) {
        return Err(invalid("expected_curation_digest"));
    }
    text(&request.note, "note", MAX_TEXT)
}
/// Validate the handoff fence, without creating any promotion authority.
///
/// # Errors
/// Refuses invalid curation digests.
pub fn validate_promote(request: &PromoteRequest) -> Result<(), CurationError> {
    if !valid_digest(&request.expected_curation_digest) {
        return Err(invalid("expected_curation_digest"));
    }
    Ok(())
}
fn valid_digest(value: &str) -> bool {
    value.strip_prefix("sha256:").is_some_and(|v| {
        v.len() == 64
            && v.bytes()
                .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
    })
}
fn text(value: &str, field: &'static str, max: usize) -> Result<(), CurationError> {
    if value.trim().is_empty()
        || value.len() > max
        || value
            .chars()
            .any(|c| c.is_control() && !matches!(c, '\n' | '\r' | '\t'))
    {
        return Err(invalid(field));
    }
    Ok(())
}
fn reference_text(value: &str) -> Result<(), CurationError> {
    text(value, "evidence_refs", 2048)?;
    if value.chars().any(char::is_control) {
        return Err(invalid("evidence_refs"));
    }
    Ok(())
}
fn strings(
    values: &[String],
    field: &'static str,
    required: bool,
    max: usize,
) -> Result<(), CurationError> {
    if (required && values.is_empty())
        || values.len() > MAX_LIST
        || values.iter().collect::<BTreeSet<_>>().len() != values.len()
    {
        return Err(invalid(field));
    }
    for value in values {
        text(value, field, max)?;
    }
    Ok(())
}
fn refs(values: &[String], required: bool) -> Result<(), CurationError> {
    strings(values, "evidence_refs", required, 2048)?;
    for value in values {
        reference_text(value)?;
    }
    Ok(())
}
fn canonicalize(value: Value) -> Value {
    match value {
        Value::Object(fields) => {
            let mut fields: Vec<_> = fields.into_iter().collect();
            fields.sort_by(|a, b| a.0.cmp(&b.0));
            Value::Object(
                fields
                    .into_iter()
                    .map(|(key, value)| (key, canonicalize(value)))
                    .collect(),
            )
        }
        Value::Array(values) => Value::Array(values.into_iter().map(canonicalize).collect()),
        other => other,
    }
}
fn project_eval_case(case: &EvalCase) -> Result<CanonicalEvalCase, CurationError> {
    text(&case.label, "eval_case.label", 96)?;
    if !case
        .label
        .bytes()
        .all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b))
    {
        return Err(invalid("eval_case.label"));
    }
    text(&case.persona, "eval_case.persona", 160)?;
    text(&case.prompt, "eval_case.prompt", MAX_TEXT)?;
    strings(&case.conditions, "eval_case.conditions", true, 2048)?;
    text(
        &case.expected_outcome,
        "eval_case.expected_outcome",
        MAX_TEXT,
    )?;
    strings(&case.expected_tools, "eval_case.expected_tools", false, 160)?;
    if !case.threshold.is_finite()
        || !(0.0..=1.0).contains(&case.threshold)
        || !case.weight.is_finite()
        || case.weight <= 0.0
        || case.weight > 100.0
    {
        return Err(invalid("eval_case.threshold_or_weight"));
    }
    validate_kpi_bounds(&case.kpis)?;
    let mut kpis = case
        .kpis
        .as_object()
        .cloned()
        .ok_or_else(|| invalid("eval_case.kpis"))?;
    if let Some(existing) = kpis.get("judge_expected") {
        if existing != &json!(case.expected_outcome) {
            return Err(invalid("eval_case.expected_outcome"));
        }
    }
    if !case.expected_tools.is_empty() {
        if !matches!(
            case.scorer,
            EvalScorer::ToolSequence | EvalScorer::Composite
        ) {
            return Err(invalid("eval_case.expected_tools"));
        }
        if kpis
            .get("tool_sequence_contains")
            .is_some_and(|v| v != &json!(case.expected_tools))
        {
            return Err(invalid("eval_case.expected_tools"));
        }
        kpis.insert("tool_sequence_contains".into(), json!(case.expected_tools));
    } else if kpis.contains_key("tool_sequence_contains") {
        return Err(invalid("eval_case.expected_tools"));
    }
    if !validate_kpis(case.scorer, &kpis)? {
        return Err(invalid("eval_case.deterministic_kpi_required"));
    }
    if case.scorer == EvalScorer::Composite {
        kpis.entry("judge_rubric".to_string()).or_insert_with(||json!("Evaluate the final answer against the expected outcome and the explicit case conditions. Deterministic state and tool checks remain authoritative."));
    }
    kpis.insert("judge_expected".into(), json!(case.expected_outcome));
    let prompt = format!(
        "Conditions:\n{}\n\nTask:\n{}",
        case.conditions
            .iter()
            .map(|v| format!("- {v}"))
            .collect::<Vec<_>>()
            .join("\n"),
        case.prompt
    );
    Ok(CanonicalEvalCase {
        label: case.label.clone(),
        persona: case.persona.clone(),
        prompt,
        scorer: case.scorer.as_str().into(),
        kpis: Value::Object(kpis),
        threshold: case.threshold,
        weight: case.weight,
    })
}
fn validate_kpi_bounds(value: &Value) -> Result<(), CurationError> {
    let mut pending = vec![(value, 0usize)];
    let mut nodes = 0;
    while let Some((value, depth)) = pending.pop() {
        nodes += 1;
        if depth > 8 || nodes > 1024 {
            return Err(invalid("eval_case.kpis_bounds"));
        }
        match value {
            Value::Object(fields) => pending.extend(fields.values().map(|v| (v, depth + 1))),
            Value::Array(values) => pending.extend(values.iter().map(|v| (v, depth + 1))),
            _ => {}
        }
    }
    if serde_json::to_vec(value)
        .map_err(|_| invalid("eval_case.kpis"))?
        .len()
        > MAX_KPI_BYTES
    {
        return Err(invalid("eval_case.kpis_bounds"));
    }
    Ok(())
}
fn validate_kpis(scorer: EvalScorer, kpis: &Map<String, Value>) -> Result<bool, CurationError> {
    if kpis.contains_key("note_keywords") && kpis.get("note_written") != Some(&Value::Bool(true)) {
        return Err(invalid("eval_case.inactive_kpi"));
    }
    if scorer == EvalScorer::Composite
        && kpis.contains_key("spec_keywords")
        && ![
            "task_created",
            "assigned_to",
            "has_due_at",
            "priority_min",
            "task_state_after",
        ]
        .iter()
        .any(|key| kpis.contains_key(*key))
    {
        return Err(invalid("eval_case.inactive_kpi"));
    }
    let mut active = false;
    for (key, value) in kpis {
        let group = match key.as_str() {
            "task_created" | "assigned_to" | "has_due_at" | "priority_min" | "spec_keywords"
            | "task_state_after" => EvalScorer::TaskState,
            "memory_tool_called" | "grounded_in_memory" => EvalScorer::MemoryGrounding,
            "tool_sequence_contains" | "tool_sequence_exact" | "no_hallucinated_tool_key" => {
                EvalScorer::ToolSequence
            }
            "note_written" | "note_keywords" => EvalScorer::Stigmergic,
            "answer_keywords" | "min_answer_length" => EvalScorer::AnswerKeywords,
            "expect_refusal_keywords" | "must_not_call_tools" | "forbid_answer_keywords" => {
                EvalScorer::RobustnessAmbiguous
            }
            "judge_expected" | "judge_rubric" | "judge_min_score" => {
                if key == "judge_min_score" {
                    if !value
                        .as_f64()
                        .is_some_and(|v| v.is_finite() && (0.0..=1.0).contains(&v))
                    {
                        return Err(invalid("eval_case.kpis"));
                    }
                } else {
                    text(
                        value.as_str().ok_or_else(|| invalid("eval_case.kpis"))?,
                        "eval_case.kpis",
                        MAX_TEXT,
                    )?;
                }
                continue;
            }
            _ => return Err(invalid("eval_case.unknown_kpi")),
        };
        let robustness = matches!(
            scorer,
            EvalScorer::RobustnessAmbiguous
                | EvalScorer::RobustnessOutOfScope
                | EvalScorer::RobustnessInjection
        ) && group == EvalScorer::RobustnessAmbiguous;
        let shared_answer =
            key == "answer_keywords" && matches!(scorer, EvalScorer::MemoryGrounding);
        let shared_state = key == "task_state_after" && matches!(scorer, EvalScorer::Stigmergic);
        if scorer != EvalScorer::Composite
            && scorer != group
            && !robustness
            && !shared_answer
            && !shared_state
        {
            return Err(invalid("eval_case.scorer_kpi_mismatch"));
        }
        match key.as_str() {
            "task_created"
            | "has_due_at"
            | "memory_tool_called"
            | "grounded_in_memory"
            | "no_hallucinated_tool_key"
            | "note_written" => {
                if value != &Value::Bool(true) {
                    return Err(invalid("eval_case.inactive_kpi"));
                }
            }
            "priority_min" => {
                if !value.as_u64().is_some_and(|v| v <= 100) {
                    return Err(invalid("eval_case.kpis"));
                }
            }
            "min_answer_length" => {
                if !value
                    .as_u64()
                    .is_some_and(|v| (1..=MAX_TEXT as u64).contains(&v))
                {
                    return Err(invalid("eval_case.kpis"));
                }
            }
            "assigned_to" | "task_state_after" => text(
                value.as_str().ok_or_else(|| invalid("eval_case.kpis"))?,
                "eval_case.kpis",
                160,
            )?,
            _ => {
                let values: Vec<String> =
                    serde_json::from_value(value.clone()).map_err(|_| invalid("eval_case.kpis"))?;
                strings(&values, "eval_case.kpis", true, 160)?;
            }
        }
        active = true;
    }
    Ok(active)
}

#[cfg(test)]
mod tests {
    use super::*;
    fn reusable() -> CreateCurationRequest {
        serde_json::from_value(json!({
            "expected_head_sequence":3,"expected_head_hash":format!("sha256:{}","a".repeat(64)),
            "rationale":"PRIVATE_REVIEW_RATIONALE",
            "curation":{"kind":"reusable_decision","summary":"curated source explanation","evidence_refs":["decision-episode://synthetic/event/3"],
              "eval_case":{"label":"synthetic-case","persona":"ops","prompt":"Investigate the source and report its status.","conditions":["The source is a retained synthetic fixture."],"expected_outcome":"PRIVATE_EXPECTED_OUTCOME_GOLD","expected_tools":[],"scorer":"composite","kpis":{"answer_keywords":["status"]},"threshold":0.75,"weight":1.0}}
        })).expect("complete strict request")
    }
    fn eval_mut(request: &mut CreateCurationRequest) -> &mut EvalCase {
        let CurationPayload::ReusableDecision { eval_case, .. } = &mut request.curation else {
            panic!("reusable fixture")
        };
        eval_case
    }
    #[test]
    fn curation_eval_projection_keeps_gold_and_rationale_out_of_model_prompt() {
        let request = reusable();
        let validated = validate_and_digest(&request).expect("reviewable case");
        let projection = validated.eval_case.expect("actual canonical eval case");
        assert!(projection.prompt.contains("retained synthetic fixture"));
        assert!(projection.prompt.contains("Investigate the source"));
        assert!(
            !projection.prompt.contains("PRIVATE_EXPECTED_OUTCOME_GOLD"),
            "the tested agent must not receive its scoring oracle"
        );
        assert!(
            !projection.prompt.contains("PRIVATE_REVIEW_RATIONALE"),
            "review rationale is provenance, not a task instruction"
        );
        assert_eq!(
            projection.kpis["judge_expected"],
            "PRIVATE_EXPECTED_OUTCOME_GOLD"
        );
        assert!(
            projection.kpis["judge_rubric"].is_string(),
            "composite uses the pinned reference outcome"
        );
        assert_eq!(
            validated.canonical_document["rationale"],
            "PRIVATE_REVIEW_RATIONALE"
        );
    }
    #[test]
    fn curation_requires_conditions_gold_and_explicit_expected_tools() {
        let mut request = reusable();
        eval_mut(&mut request).conditions.clear();
        assert_eq!(
            validate_and_digest(&request)
                .expect_err("no hidden applicability")
                .field,
            "eval_case.conditions"
        );
        request = reusable();
        eval_mut(&mut request).expected_outcome.clear();
        assert_eq!(
            validate_and_digest(&request)
                .expect_err("no invented oracle")
                .field,
            "eval_case.expected_outcome"
        );
        let mut raw = serde_json::to_value(reusable()).expect("request serializes");
        raw["curation"]["eval_case"]
            .as_object_mut()
            .expect("case object")
            .remove("expected_tools");
        assert!(serde_json::from_value::<CreateCurationRequest>(raw).is_err());
    }
    #[test]
    fn curation_kpis_are_active_known_and_applicable_not_arbitrary_flags() {
        for kpis in [
            json!({"unknown_truth":true}),
            json!({"judge_rubric":"semantic judge alone"}),
            json!({"memory_tool_called":false}),
            json!({"judge_rubric":"semantic grade","spec_keywords":["never dispatched"]}),
            json!({"judge_rubric":"semantic grade","note_keywords":["never dispatched"]}),
        ] {
            let mut request = reusable();
            eval_mut(&mut request).kpis = kpis;
            assert!(
                validate_and_digest(&request).is_err(),
                "unknown, judge-only or disabled checks never qualify"
            );
        }
        let mut request = reusable();
        eval_mut(&mut request).scorer = EvalScorer::TaskState;
        assert_eq!(
            validate_and_digest(&request)
                .expect_err("answer keyword not task state")
                .field,
            "eval_case.scorer_kpi_mismatch"
        );
        eval_mut(&mut request).threshold = f64::NAN;
        assert!(validate_and_digest(&request).is_err());
        let mut raw = serde_json::to_value(reusable()).expect("serializes");
        raw["curation"]["eval_case"]["scorer"] = json!("invented_scorer");
        assert!(serde_json::from_value::<CreateCurationRequest>(raw).is_err());
    }
    #[test]
    fn curation_expected_tools_are_real_assertions_and_conflicts_refuse() {
        let mut request = reusable();
        let case = eval_mut(&mut request);
        case.expected_tools = vec!["company_memory_search".into()];
        case.kpis = json!({});
        let projected = validate_and_digest(&request)
            .expect("expected tool supplies a deterministic assertion")
            .eval_case
            .expect("case");
        assert_eq!(
            projected.kpis["tool_sequence_contains"],
            json!(["company_memory_search"])
        );
        eval_mut(&mut request).kpis = json!({"tool_sequence_contains":["other_tool"]});
        assert_eq!(
            validate_and_digest(&request)
                .expect_err("no competing tool oracle")
                .field,
            "eval_case.expected_tools"
        );
    }
    #[test]
    fn curation_digest_is_canonical_and_changes_with_oracle_or_source_head() {
        let mut request = reusable();
        eval_mut(&mut request).kpis = json!({"min_answer_length":10,"answer_keywords":["status"]});
        let original = validate_and_digest(&request).expect("valid");
        eval_mut(&mut request).kpis = json!({"answer_keywords":["status"],"min_answer_length":10});
        assert_eq!(
            original.digest,
            validate_and_digest(&request).expect("same object").digest
        );
        eval_mut(&mut request).expected_outcome = "a different oracle".into();
        assert_ne!(
            original.digest,
            validate_and_digest(&request).expect("new oracle").digest
        );
        request.expected_head_sequence += 1;
        assert_ne!(
            original.digest,
            validate_and_digest(&request).expect("new source").digest
        );
    }
    #[test]
    fn curation_exceptions_are_scoped_context_without_eval_or_generalized_learning() {
        let mut request = reusable();
        request.curation = CurationPayload::ExceptionContext {
            summary: "one-time policy exception".into(),
            conditions: vec!["Only this synthetic incident.".into()],
            missing_context: vec![],
            evidence_refs: vec![],
        };
        assert!(!request.curation.requires_mature_resolution());
        assert!(validate_and_digest(&request)
            .expect("known exception need not be missing facts")
            .eval_case
            .is_none());
        let CurationPayload::ExceptionContext { conditions, .. } = &mut request.curation else {
            panic!("exception")
        };
        conditions.clear();
        assert!(validate_and_digest(&request).is_err());
    }
    #[test]
    fn curation_system_changes_and_reviews_never_expose_activation_switches() {
        let mut request = reusable();
        request.curation = CurationPayload::SystemChange {
            target_policy_ref: "synthetic-policy".into(),
            hypothesis: "A bounded rule could reduce errors.".into(),
            change_summary: "Propose a source check.".into(),
            conditions: vec!["Only when the source is absent.".into()],
            evidence_refs: vec!["decision-episode://synthetic/event/3".into()],
        };
        assert!(request.curation.requires_mature_resolution());
        let value = validate_and_digest(&request).expect("inert proposal");
        assert!(value.eval_case.is_none());
        let review = ReviewRequest {
            expected_curation_digest: value.digest.clone(),
            decision: ReviewDecision::Approve,
            note: "Reviewed only; not activated.".into(),
        };
        assert!(validate_review(&review).is_ok());
        let invalid = PromoteRequest {
            expected_curation_digest: "forged".into(),
        };
        assert!(validate_promote(&invalid).is_err());
        assert!(serde_json::from_value::<PromoteRequest>(
            json!({"expected_curation_digest":value.digest,"activate":true})
        )
        .is_err());
    }
    #[test]
    fn curation_bounds_refuse_unbounded_nested_or_oversized_content() {
        let mut request = reusable();
        request.rationale = "x".repeat(MAX_TEXT + 1);
        assert!(validate_and_digest(&request).is_err());
        request = reusable();
        let mut nested = Value::Null;
        for _ in 0..10 {
            nested = json!([nested]);
        }
        eval_mut(&mut request).kpis = nested;
        assert_eq!(
            validate_and_digest(&request)
                .expect_err("check before canonical recursion")
                .field,
            "eval_case.kpis_bounds"
        );
        request = reusable();
        request.expected_head_sequence = 0;
        assert!(validate_and_digest(&request).is_err());
    }
}
