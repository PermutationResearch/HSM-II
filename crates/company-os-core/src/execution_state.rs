//! Bounded state-first turn contract.
//!
//! Company OS and Beads authority are rebuilt outside this module.  The model
//! may mutate only the run-scoped `working` projection through this interface.

use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::collections::BTreeSet;

pub const EXECUTION_STATE_SCHEMA_V1: &str = "hsm.company_os.execution-state.v1";
pub const ENGINEERING_VERIFICATION_WORKFLOW_CLASS: &str = "engineering_verification";

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ExecutionContextMode {
    Current,
    Shadow,
    StateFirst,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct StateFirstFallbackPolicy {
    #[serde(default)]
    pub allowed: bool,
    #[serde(default)]
    pub max_per_run: u16,
    #[serde(default)]
    pub reason_codes: Vec<String>,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
pub struct ExecutionContextPolicy {
    pub mode: ExecutionContextMode,
    pub schema_ref: Option<String>,
    pub workflow_classes: Vec<String>,
    pub fallback: StateFirstFallbackPolicy,
}

impl Default for ExecutionContextPolicy {
    fn default() -> Self {
        Self {
            mode: ExecutionContextMode::Current,
            schema_ref: None,
            workflow_classes: Vec::new(),
            fallback: StateFirstFallbackPolicy {
                allowed: false,
                max_per_run: 0,
                reason_codes: Vec::new(),
            },
        }
    }
}

impl ExecutionContextPolicy {
    pub fn from_runtime_policy(policy: &Value) -> Result<Self, String> {
        let Some(document) = policy.get("execution_context") else {
            return Ok(Self::default());
        };
        #[derive(Deserialize)]
        #[serde(deny_unknown_fields)]
        struct PolicyDocument {
            mode: ExecutionContextMode,
            #[serde(default)]
            schema_ref: Option<String>,
            #[serde(default)]
            workflow_classes: Vec<String>,
            #[serde(default = "default_fallback_policy")]
            fallback: StateFirstFallbackPolicy,
        }
        let parsed: PolicyDocument = serde_json::from_value(document.clone())
            .map_err(|error| format!("invalid execution_context RuntimePolicy: {error}"))?;
        let schema_ref = parsed
            .schema_ref
            .map(|value| value.trim().to_owned())
            .filter(|value| !value.is_empty());
        if matches!(
            parsed.mode,
            ExecutionContextMode::Shadow | ExecutionContextMode::StateFirst
        ) && schema_ref.is_none()
        {
            return Err("shadow and state_first execution_context modes require schema_ref".into());
        }
        validate_machine_codes("workflow_classes", &parsed.workflow_classes, 16)?;
        if parsed.mode == ExecutionContextMode::StateFirst && parsed.workflow_classes.is_empty() {
            return Err("state_first execution_context requires workflow_classes".into());
        }
        if parsed.fallback.allowed
            && (parsed.fallback.max_per_run == 0 || parsed.fallback.reason_codes.is_empty())
        {
            return Err(
                "enabled state-first fallback requires max_per_run and reason_codes".into(),
            );
        }
        if !parsed.fallback.allowed
            && (parsed.fallback.max_per_run != 0 || !parsed.fallback.reason_codes.is_empty())
        {
            return Err(
                "disabled state-first fallback must have max_per_run=0 and no reason_codes".into(),
            );
        }
        validate_machine_codes("reason_codes", &parsed.fallback.reason_codes, 16)?;
        Ok(Self {
            mode: parsed.mode,
            schema_ref,
            workflow_classes: parsed.workflow_classes,
            fallback: parsed.fallback,
        })
    }

    #[must_use]
    pub fn admits_workflow_class(&self, workflow_class: &str) -> bool {
        self.workflow_classes
            .iter()
            .any(|allowed| allowed == workflow_class)
    }
}

/// Select the worker execution context from the frozen RuntimePolicy and the
/// task's required immutable workflow-definition bindings.
///
/// State-first is deliberately a two-key gate: the active policy must admit
/// the bounded workflow class and the task must carry that exact immutable
/// binding. Every other valid configuration preserves current execution.
pub fn select_worker_execution_context(
    runtime_policy: Option<&Value>,
    required_workflow_classes: &[String],
) -> Result<ExecutionContextPolicy, String> {
    let Some(runtime_policy) = runtime_policy else {
        return Ok(ExecutionContextPolicy::default());
    };
    let policy = ExecutionContextPolicy::from_runtime_policy(runtime_policy)?;
    let immutable_binding_present = required_workflow_classes
        .iter()
        .any(|workflow_class| workflow_class == ENGINEERING_VERIFICATION_WORKFLOW_CLASS);
    if policy.mode == ExecutionContextMode::StateFirst
        && policy.admits_workflow_class(ENGINEERING_VERIFICATION_WORKFLOW_CLASS)
        && immutable_binding_present
    {
        return Ok(policy);
    }
    Ok(ExecutionContextPolicy::default())
}

fn validate_machine_codes(field: &str, values: &[String], limit: usize) -> Result<(), String> {
    if values.len() > limit {
        return Err(format!(
            "state-first {field} are limited to {limit} entries"
        ));
    }
    let mut unique = BTreeSet::new();
    for value in values {
        if value.len() < 3
            || value.len() > 64
            || !value
                .bytes()
                .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'_')
            || !unique.insert(value)
        {
            return Err(format!(
                "state-first {field} must be unique 3-64 byte lowercase machine codes"
            ));
        }
    }
    Ok(())
}

fn default_fallback_policy() -> StateFirstFallbackPolicy {
    ExecutionContextPolicy::default().fallback
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum PatchKind {
    Test,
    Add,
    Replace,
    Remove,
}

#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct StatePatchOperation {
    pub op: PatchKind,
    pub path: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub value: Option<Value>,
}

#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct ExecutionActionIntent {
    pub tool: String,
    #[serde(default)]
    pub arguments: Value,
}

#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct StateTurnProposal {
    pub expected_state_version: u64,
    pub state_patch: Vec<StatePatchOperation>,
    #[serde(default)]
    pub action: Option<ExecutionActionIntent>,
    #[serde(default)]
    pub preconditions: Vec<Value>,
    #[serde(default)]
    pub evidence_refs: Vec<String>,
    #[serde(default)]
    pub operator_summary: String,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ExecutionStateLimits {
    pub max_state_bytes: usize,
    pub max_patch_operations: usize,
    pub max_evidence_refs: usize,
    pub max_summary_bytes: usize,
    pub max_preconditions: usize,
    pub max_action_bytes: usize,
}

impl Default for ExecutionStateLimits {
    fn default() -> Self {
        Self {
            max_state_bytes: 32 * 1024,
            max_patch_operations: 32,
            max_evidence_refs: 40,
            max_summary_bytes: 1_000,
            max_preconditions: 16,
            max_action_bytes: 16 * 1024,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct ValidatedStateTransition {
    pub schema: &'static str,
    pub from_version: u64,
    pub to_version: u64,
    pub previous_digest: String,
    pub next_digest: String,
    pub next_working_state: Value,
    pub proposal: StateTurnProposal,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum StateTransitionRefusal {
    VersionConflict { expected: u64, current: u64 },
    CurrentStateMustBeObject,
    TooManyPatchOperations { count: usize, limit: usize },
    TooManyEvidenceRefs { count: usize, limit: usize },
    OperatorSummaryTooLarge { bytes: usize, limit: usize },
    TooManyPreconditions { count: usize, limit: usize },
    InvalidAction(String),
    InvalidPatchPath(String),
    MissingPatchValue(String),
    PatchTargetMissing(String),
    PatchTestFailed(String),
    VersionExhausted,
    StateTooLarge { bytes: usize, limit: usize },
}

impl std::fmt::Display for StateTransitionRefusal {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::VersionConflict { expected, current } => write!(
                formatter,
                "state version conflict: proposal expected {expected}, current version is {current}"
            ),
            Self::CurrentStateMustBeObject => {
                formatter.write_str("working execution state must be a JSON object")
            }
            Self::TooManyPatchOperations { count, limit } => write!(
                formatter,
                "state patch has {count} operations; limit is {limit}"
            ),
            Self::TooManyEvidenceRefs { count, limit } => write!(
                formatter,
                "state proposal has {count} evidence references; limit is {limit}"
            ),
            Self::OperatorSummaryTooLarge { bytes, limit } => write!(
                formatter,
                "state proposal operator summary is {bytes} bytes; limit is {limit}"
            ),
            Self::TooManyPreconditions { count, limit } => write!(
                formatter,
                "state proposal has {count} preconditions; limit is {limit}"
            ),
            Self::InvalidAction(reason) => {
                write!(formatter, "state proposal action is invalid: {reason}")
            }
            Self::InvalidPatchPath(path) => write!(
                formatter,
                "state patch path `{path}` is outside model-owned /working state"
            ),
            Self::MissingPatchValue(path) => {
                write!(formatter, "state patch path `{path}` requires a value")
            }
            Self::PatchTargetMissing(path) => {
                write!(formatter, "state patch target `{path}` does not exist")
            }
            Self::PatchTestFailed(path) => {
                write!(formatter, "state patch test failed at `{path}`")
            }
            Self::VersionExhausted => formatter.write_str("execution state version is exhausted"),
            Self::StateTooLarge { bytes, limit } => write!(
                formatter,
                "working execution state is {bytes} bytes; limit is {limit}"
            ),
        }
    }
}

impl std::error::Error for StateTransitionRefusal {}

#[derive(Clone, Debug, Default)]
pub struct ExecutionStateEngine {
    limits: ExecutionStateLimits,
}

impl ExecutionStateEngine {
    #[must_use]
    pub fn new(limits: ExecutionStateLimits) -> Self {
        Self { limits }
    }

    #[allow(
        clippy::excessive_nesting,
        reason = "JSON patch transition state machine"
    )]
    pub fn prepare_transition(
        &self,
        current_version: u64,
        current_working_state: &Value,
        proposal: StateTurnProposal,
    ) -> Result<ValidatedStateTransition, StateTransitionRefusal> {
        if proposal.expected_state_version != current_version {
            return Err(StateTransitionRefusal::VersionConflict {
                expected: proposal.expected_state_version,
                current: current_version,
            });
        }
        if !current_working_state.is_object() {
            return Err(StateTransitionRefusal::CurrentStateMustBeObject);
        }
        if proposal.state_patch.len() > self.limits.max_patch_operations {
            return Err(StateTransitionRefusal::TooManyPatchOperations {
                count: proposal.state_patch.len(),
                limit: self.limits.max_patch_operations,
            });
        }
        if proposal.evidence_refs.len() > self.limits.max_evidence_refs {
            return Err(StateTransitionRefusal::TooManyEvidenceRefs {
                count: proposal.evidence_refs.len(),
                limit: self.limits.max_evidence_refs,
            });
        }
        if proposal.operator_summary.len() > self.limits.max_summary_bytes {
            return Err(StateTransitionRefusal::OperatorSummaryTooLarge {
                bytes: proposal.operator_summary.len(),
                limit: self.limits.max_summary_bytes,
            });
        }
        if proposal.preconditions.len() > self.limits.max_preconditions {
            return Err(StateTransitionRefusal::TooManyPreconditions {
                count: proposal.preconditions.len(),
                limit: self.limits.max_preconditions,
            });
        }
        if let Some(action) = &proposal.action {
            if action.tool.trim().is_empty() || action.tool.len() > 128 {
                return Err(StateTransitionRefusal::InvalidAction(
                    "tool must contain between 1 and 128 bytes".into(),
                ));
            }
            if !action.arguments.is_object() {
                return Err(StateTransitionRefusal::InvalidAction(
                    "arguments must be a JSON object".into(),
                ));
            }
            let action_bytes =
                serde_json::to_vec(action).expect("execution action values always serialize");
            if action_bytes.len() > self.limits.max_action_bytes {
                return Err(StateTransitionRefusal::InvalidAction(format!(
                    "serialized action is {} bytes; limit is {}",
                    action_bytes.len(),
                    self.limits.max_action_bytes
                )));
            }
        }

        let mut next = current_working_state.clone();
        for operation in &proposal.state_patch {
            let relative = operation
                .path
                .strip_prefix("/working")
                .filter(|suffix| suffix.starts_with('/'))
                .ok_or_else(|| StateTransitionRefusal::InvalidPatchPath(operation.path.clone()))?;
            match operation.op {
                PatchKind::Test => {
                    let expected = operation.value.as_ref().ok_or_else(|| {
                        StateTransitionRefusal::MissingPatchValue(operation.path.clone())
                    })?;
                    let actual = next.pointer(relative).ok_or_else(|| {
                        StateTransitionRefusal::PatchTargetMissing(operation.path.clone())
                    })?;
                    if actual != expected {
                        return Err(StateTransitionRefusal::PatchTestFailed(
                            operation.path.clone(),
                        ));
                    }
                }
                PatchKind::Replace => {
                    let replacement = operation.value.clone().ok_or_else(|| {
                        StateTransitionRefusal::MissingPatchValue(operation.path.clone())
                    })?;
                    let target = next.pointer_mut(relative).ok_or_else(|| {
                        StateTransitionRefusal::PatchTargetMissing(operation.path.clone())
                    })?;
                    *target = replacement;
                }
                PatchKind::Add => {
                    let addition = operation.value.clone().ok_or_else(|| {
                        StateTransitionRefusal::MissingPatchValue(operation.path.clone())
                    })?;
                    add_at_pointer(&mut next, relative, addition).map_err(|()| {
                        StateTransitionRefusal::PatchTargetMissing(operation.path.clone())
                    })?;
                }
                PatchKind::Remove => {
                    remove_at_pointer(&mut next, relative).map_err(|()| {
                        StateTransitionRefusal::PatchTargetMissing(operation.path.clone())
                    })?;
                }
            }
        }

        let next_bytes = serde_json::to_vec(&next).expect("JSON values always serialize");
        if next_bytes.len() > self.limits.max_state_bytes {
            return Err(StateTransitionRefusal::StateTooLarge {
                bytes: next_bytes.len(),
                limit: self.limits.max_state_bytes,
            });
        }
        let previous_digest = state_digest(current_working_state);
        let next_digest = format!("sha256:{:x}", Sha256::digest(&next_bytes));
        let to_version = current_version
            .checked_add(1)
            .ok_or(StateTransitionRefusal::VersionExhausted)?;
        Ok(ValidatedStateTransition {
            schema: EXECUTION_STATE_SCHEMA_V1,
            from_version: current_version,
            to_version,
            previous_digest,
            next_digest,
            next_working_state: next,
            proposal,
        })
    }
}

fn state_digest(state: &Value) -> String {
    let bytes = serde_json::to_vec(state).expect("JSON values always serialize");
    format!("sha256:{:x}", Sha256::digest(bytes))
}

fn split_pointer(pointer: &str) -> Option<(&str, String)> {
    let split = pointer.rfind('/')?;
    let (parent, token) = pointer.split_at(split);
    let token = token.strip_prefix('/')?;
    if token.is_empty() {
        return None;
    }
    Some((parent, decode_pointer_token(token)?))
}

fn decode_pointer_token(token: &str) -> Option<String> {
    let mut decoded = String::with_capacity(token.len());
    let mut chars = token.chars();
    while let Some(character) = chars.next() {
        if character != '~' {
            decoded.push(character);
            continue;
        }
        match chars.next()? {
            '0' => decoded.push('~'),
            '1' => decoded.push('/'),
            _ => return None,
        }
    }
    Some(decoded)
}

fn add_at_pointer(state: &mut Value, pointer: &str, value: Value) -> Result<(), ()> {
    let (parent_pointer, token) = split_pointer(pointer).ok_or(())?;
    let parent = if parent_pointer.is_empty() {
        state
    } else {
        state.pointer_mut(parent_pointer).ok_or(())?
    };
    match parent {
        Value::Object(object) => {
            object.insert(token, value);
            Ok(())
        }
        Value::Array(array) if token == "-" => {
            array.push(value);
            Ok(())
        }
        Value::Array(array) => {
            let index = token.parse::<usize>().map_err(|_| ())?;
            if index > array.len() {
                return Err(());
            }
            array.insert(index, value);
            Ok(())
        }
        _ => Err(()),
    }
}

fn remove_at_pointer(state: &mut Value, pointer: &str) -> Result<(), ()> {
    let (parent_pointer, token) = split_pointer(pointer).ok_or(())?;
    let parent = if parent_pointer.is_empty() {
        state
    } else {
        state.pointer_mut(parent_pointer).ok_or(())?
    };
    match parent {
        Value::Object(object) => object.remove(&token).map(|_| ()).ok_or(()),
        Value::Array(array) => {
            let index = token.parse::<usize>().map_err(|_| ())?;
            if index >= array.len() {
                return Err(());
            }
            array.remove(index);
            Ok(())
        }
        _ => Err(()),
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn prepare_transition_applies_a_versioned_patch_to_working_state() {
        let engine = ExecutionStateEngine::default();
        let current = json!({
            "phase": "implementation",
            "checks": {"focused_tests": "pending"}
        });
        let proposal = StateTurnProposal {
            expected_state_version: 7,
            state_patch: vec![
                StatePatchOperation {
                    op: PatchKind::Test,
                    path: "/working/phase".into(),
                    value: Some(json!("implementation")),
                },
                StatePatchOperation {
                    op: PatchKind::Replace,
                    path: "/working/phase".into(),
                    value: Some(json!("verification")),
                },
                StatePatchOperation {
                    op: PatchKind::Replace,
                    path: "/working/checks/focused_tests".into(),
                    value: Some(json!("running")),
                },
            ],
            action: Some(ExecutionActionIntent {
                tool: "run_shell".into(),
                arguments: json!({"command": "cargo test focused"}),
            }),
            preconditions: vec![],
            evidence_refs: vec!["workspace:src/company_os/worker.rs".into()],
            operator_summary: "Implementation is ready for focused verification.".into(),
        };

        let transition = engine
            .prepare_transition(7, &current, proposal)
            .expect("valid working-state patch");

        assert_eq!(transition.from_version, 7);
        assert_eq!(transition.to_version, 8);
        assert_eq!(transition.next_working_state["phase"], "verification");
        assert_eq!(
            transition.next_working_state["checks"]["focused_tests"],
            "running"
        );
        assert_eq!(transition.schema, EXECUTION_STATE_SCHEMA_V1);
        assert!(transition.previous_digest.starts_with("sha256:"));
        assert!(transition.next_digest.starts_with("sha256:"));
        assert_ne!(transition.previous_digest, transition.next_digest);
    }

    #[test]
    fn prepare_transition_supports_bounded_add_and_remove_without_replacing_state() {
        let engine = ExecutionStateEngine::default();
        let current = json!({
            "phase": "verification",
            "artifacts": [],
            "next_intent": "inspect"
        });
        let proposal = StateTurnProposal {
            expected_state_version: 3,
            state_patch: vec![
                StatePatchOperation {
                    op: PatchKind::Add,
                    path: "/working/artifacts/-".into(),
                    value: Some(json!({
                        "ref": "run-output:abc123",
                        "status": "failed"
                    })),
                },
                StatePatchOperation {
                    op: PatchKind::Remove,
                    path: "/working/next_intent".into(),
                    value: None,
                },
            ],
            action: None,
            preconditions: vec![],
            evidence_refs: vec!["run-output:abc123".into()],
            operator_summary: "Captured the failing verification output.".into(),
        };

        let transition = engine
            .prepare_transition(3, &current, proposal)
            .expect("add/remove working-state patch");

        assert_eq!(
            transition.next_working_state["artifacts"],
            json!([{"ref": "run-output:abc123", "status": "failed"}])
        );
        assert!(transition.next_working_state.get("next_intent").is_none());
        assert_eq!(transition.next_working_state["phase"], "verification");
    }

    #[test]
    fn prepare_transition_refuses_a_patch_over_the_operation_limit() {
        let engine = ExecutionStateEngine::new(ExecutionStateLimits {
            max_patch_operations: 1,
            ..ExecutionStateLimits::default()
        });
        let proposal = StateTurnProposal {
            expected_state_version: 1,
            state_patch: vec![
                StatePatchOperation {
                    op: PatchKind::Test,
                    path: "/working/phase".into(),
                    value: Some(json!("implementation")),
                },
                StatePatchOperation {
                    op: PatchKind::Replace,
                    path: "/working/phase".into(),
                    value: Some(json!("verification")),
                },
            ],
            action: None,
            preconditions: vec![],
            evidence_refs: vec![],
            operator_summary: String::new(),
        };

        let refusal = engine
            .prepare_transition(1, &json!({"phase": "implementation"}), proposal)
            .expect_err("oversized patch must be refused before it mutates state");

        assert_eq!(
            refusal,
            StateTransitionRefusal::TooManyPatchOperations { count: 2, limit: 1 }
        );
    }

    #[test]
    fn runtime_policy_enables_a_bounded_state_first_lane_explicitly() {
        let policy = ExecutionContextPolicy::from_runtime_policy(&json!({
            "execution_context": {
                "mode": "state_first",
                "schema_ref": "engineering-verification.v1",
                "workflow_classes": ["engineering_verification"],
                "fallback": {
                    "allowed": true,
                    "max_per_run": 2,
                    "reason_codes": [
                        "schema_missing_required_fact",
                        "historical_provenance_required"
                    ]
                }
            }
        }))
        .expect("valid state-first policy");

        assert_eq!(policy.mode, ExecutionContextMode::StateFirst);
        assert_eq!(
            policy.schema_ref.as_deref(),
            Some("engineering-verification.v1")
        );
        assert!(policy.fallback.allowed);
        assert_eq!(policy.fallback.max_per_run, 2);
        assert_eq!(policy.fallback.reason_codes.len(), 2);
    }

    #[test]
    fn prepare_transition_bounds_evidence_and_operator_summary() {
        let engine = ExecutionStateEngine::new(ExecutionStateLimits {
            max_evidence_refs: 1,
            max_summary_bytes: 8,
            ..ExecutionStateLimits::default()
        });
        let proposal = |evidence_refs: Vec<String>, operator_summary: &str| StateTurnProposal {
            expected_state_version: 1,
            state_patch: vec![],
            action: None,
            preconditions: vec![],
            evidence_refs,
            operator_summary: operator_summary.into(),
        };

        let evidence_refusal = engine
            .prepare_transition(
                1,
                &json!({}),
                proposal(vec!["artifact:a".into(), "artifact:b".into()], "short"),
            )
            .expect_err("evidence references are bounded");
        assert_eq!(
            evidence_refusal,
            StateTransitionRefusal::TooManyEvidenceRefs { count: 2, limit: 1 }
        );

        let summary_refusal = engine
            .prepare_transition(
                1,
                &json!({}),
                proposal(vec!["artifact:a".into()], "nine-byte"),
            )
            .expect_err("operator summary is bounded");
        assert_eq!(
            summary_refusal,
            StateTransitionRefusal::OperatorSummaryTooLarge { bytes: 9, limit: 8 }
        );
    }

    #[test]
    fn prepare_transition_refuses_an_action_without_object_arguments() {
        let proposal = StateTurnProposal {
            expected_state_version: 1,
            state_patch: vec![],
            action: Some(ExecutionActionIntent {
                tool: "run_shell".into(),
                arguments: json!("cargo test"),
            }),
            preconditions: vec![],
            evidence_refs: vec![],
            operator_summary: String::new(),
        };

        let refusal = ExecutionStateEngine::default()
            .prepare_transition(1, &json!({}), proposal)
            .expect_err("tool arguments must be a structured object");

        assert_eq!(
            refusal,
            StateTransitionRefusal::InvalidAction("arguments must be a JSON object".into())
        );
    }

    #[test]
    fn prepare_transition_refuses_authoritative_projection_paths() {
        let proposal = StateTurnProposal {
            expected_state_version: 1,
            state_patch: vec![StatePatchOperation {
                op: PatchKind::Replace,
                path: "/authority/task/status".into(),
                value: Some(json!("done")),
            }],
            action: None,
            preconditions: vec![],
            evidence_refs: vec![],
            operator_summary: String::new(),
        };

        let refusal = ExecutionStateEngine::default()
            .prepare_transition(1, &json!({"phase": "implementation"}), proposal)
            .expect_err("model patches cannot mutate authoritative projections");

        assert_eq!(
            refusal,
            StateTransitionRefusal::InvalidPatchPath("/authority/task/status".into())
        );
    }

    #[test]
    fn prepare_transition_refuses_version_overflow() {
        let proposal = StateTurnProposal {
            expected_state_version: u64::MAX,
            state_patch: vec![],
            action: None,
            preconditions: vec![],
            evidence_refs: vec![],
            operator_summary: String::new(),
        };

        let refusal = ExecutionStateEngine::default()
            .prepare_transition(u64::MAX, &json!({}), proposal)
            .expect_err("version exhaustion cannot silently reuse the current version");

        assert_eq!(refusal, StateTransitionRefusal::VersionExhausted);
    }

    #[test]
    fn runtime_policy_rejects_unbounded_or_unsafe_fallback_reason_codes() {
        let unsafe_reason = ExecutionContextPolicy::from_runtime_policy(&json!({
            "execution_context": {
                "mode": "state_first",
                "schema_ref": "engineering-verification.v1",
                "workflow_classes": ["engineering_verification"],
                "fallback": {
                    "allowed": true,
                    "max_per_run": 1,
                    "reason_codes": ["use transcript whenever convenient"]
                }
            }
        }))
        .expect_err("fallback reasons must be stable machine codes");
        assert!(unsafe_reason.contains("reason_codes"));

        let dormant_budget = ExecutionContextPolicy::from_runtime_policy(&json!({
            "execution_context": {
                "mode": "shadow",
                "schema_ref": "engineering-verification.v1",
                "fallback": {
                    "allowed": false,
                    "max_per_run": 2,
                    "reason_codes": ["state_validation_failed"]
                }
            }
        }))
        .expect_err("disabled fallback cannot retain a latent budget");
        assert!(dormant_budget.contains("disabled state-first fallback"));
    }

    #[test]
    fn state_first_policy_requires_an_explicit_bounded_workflow_class() {
        let missing = ExecutionContextPolicy::from_runtime_policy(&json!({
            "execution_context": {
                "mode": "state_first",
                "schema_ref": "engineering-verification.v1"
            }
        }))
        .expect_err("state-first cannot silently admit every workflow");
        assert!(missing.contains("workflow_classes"));

        let admitted = ExecutionContextPolicy::from_runtime_policy(&json!({
            "execution_context": {
                "mode": "state_first",
                "schema_ref": "engineering-verification.v1",
                "workflow_classes": ["engineering_verification"]
            }
        }))
        .expect("bounded workflow class");
        assert!(admitted.admits_workflow_class("engineering_verification"));
        assert!(!admitted.admits_workflow_class("external_financial_transfer"));
    }

    #[test]
    fn replaying_the_same_transition_is_digest_deterministic() {
        let proposal = StateTurnProposal {
            expected_state_version: 4,
            state_patch: vec![StatePatchOperation {
                op: PatchKind::Add,
                path: "/working/result".into(),
                value: Some(json!({"status": "green", "count": 3})),
            }],
            action: None,
            preconditions: vec![json!({"kind": "version", "equals": 4})],
            evidence_refs: vec!["run-output:focused-tests".into()],
            operator_summary: "Focused tests are green.".into(),
        };

        let engine = ExecutionStateEngine::default();
        let first = engine
            .prepare_transition(4, &json!({"phase": "verification"}), proposal.clone())
            .expect("first replay");
        let replay = engine
            .prepare_transition(4, &json!({"phase": "verification"}), proposal)
            .expect("second replay");

        assert_eq!(first, replay);
        assert_eq!(
            first.next_digest,
            "sha256:165689dd6ef6e79369879f2c33d561ca4f097e3a628614253ca570dacfef0fa4"
        );
    }

    #[test]
    fn worker_state_first_requires_policy_and_immutable_engineering_workflow_binding() {
        let policy = json!({
            "execution_context": {
                "mode": "state_first",
                "schema_ref": "engineering-verification.v1",
                "workflow_classes": ["engineering_verification"]
            }
        });

        let selected = select_worker_execution_context(
            Some(&policy),
            &["engineering_verification".to_string()],
        )
        .expect("valid bounded worker policy");
        assert_eq!(selected.mode, ExecutionContextMode::StateFirst);

        let unbound = select_worker_execution_context(Some(&policy), &[])
            .expect("an unbound task remains on current execution");
        assert_eq!(unbound.mode, ExecutionContextMode::Current);

        let different = select_worker_execution_context(
            Some(&policy),
            &["external_financial_transfer".to_string()],
        )
        .expect("a different workflow remains on current execution");
        assert_eq!(different.mode, ExecutionContextMode::Current);

        let default = select_worker_execution_context(None, &["engineering_verification".into()])
            .expect("missing RuntimePolicy preserves the current default");
        assert_eq!(default.mode, ExecutionContextMode::Current);
    }
}
