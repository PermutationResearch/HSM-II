//! Rebuild the scheduler frontier from settled events. Checkpoints are ignored.
//! The caller supplies one tenant/task stream in database sequence order.

use super::{
    plan_attempt_invocation_key, ExecutablePlanCall, ExecutablePlanNode, ExecutablePlanV1,
    PlanRetryableFailure, PlanStepEffectRef, PlanStepEvidenceV1,
};
use crate::canonical_input_digest;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::{BTreeMap, BTreeSet};
use uuid::Uuid;

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct PlanReplayEvent {
    pub id: Uuid,
    pub seq: u64,
    pub event_type: String,
    pub payload: Value,
}

#[derive(Clone, Debug, PartialEq)]
pub struct PlanReplayState {
    pub status: String,
    pub completed_outputs: BTreeMap<String, Value>,
    pub bindings: Value,
    pub suspension: Option<Value>,
}

/// The fold is pure: no model, database, wall clock, or checkpoint lookup.
/// A result is accepted only together with its matching, hash-verified evidence.
pub fn replay_plan_events(
    plan: &ExecutablePlanV1,
    task_id: Uuid,
    run_id: Uuid,
    events: &[PlanReplayEvent],
) -> Result<Option<PlanReplayState>, String> {
    plan.validate().map_err(|error| error.to_string())?;
    if task_id.is_nil() || run_id.is_nil() || plan.task_id.is_some_and(|id| id != task_id) {
        return Err("plan replay task/run scope is invalid".into());
    }
    let mut state = PlanReplayState {
        status: "running".into(),
        completed_outputs: BTreeMap::new(),
        bindings: json!({"inputs": plan.frozen_inputs}),
        suspension: None,
    };
    let mut admitted = false;
    let mut results = BTreeMap::new();
    let mut consumed = BTreeSet::new();
    // Settled failed/uncertain receipts by invocation key. A failed attempt
    // leaves this map only through a validated retry-scheduled event.
    let mut failures: BTreeMap<String, &'static str> = BTreeMap::new();
    let mut failed_attempts: BTreeMap<String, (Uuid, String)> = BTreeMap::new();
    let mut retried_attempts = BTreeSet::new();
    let mut last_retried_attempt: BTreeMap<String, u32> = BTreeMap::new();
    let mut prior_seq = 0;
    for event in events {
        if event.seq <= prior_seq || event.id.is_nil() {
            return Err("plan replay events must have unique increasing sequence numbers".into());
        }
        prior_seq = event.seq;
        // Derived checkpoints have no say in either identity or recovered state.
        if event.event_type == "executable_plan_checkpoint" {
            continue;
        }
        let payload = &event.payload;
        if event.event_type == "executable_plan_suspended"
            && ["planDigest", "inputDigest", "runId", "invocationKey"]
                .iter()
                .any(|key| payload[*key].as_str().is_none_or(str::is_empty))
        {
            return Err(
                "legacy plan suspension lacks run/occurrence identity; reconciliation required"
                    .into(),
            );
        }
        if payload["planDigest"].as_str() != Some(&plan.plan_digest)
            || payload["inputDigest"].as_str() != Some(&plan.input_digest)
            || payload["runId"].as_str() != Some(run_id.to_string().as_str())
        {
            return Err("plan replay event does not bind the frozen plan/input/run".into());
        }
        if matches!(
            state.status.as_str(),
            "succeeded" | "failed" | "reconciliation_required"
        ) {
            return Err("plan history continues after a terminal event".into());
        }
        match event.event_type.as_str() {
            "executable_plan_effect_started" => {
                if payload["kind"] == "runtime" {
                    if admitted || payload["protocol"] != 1 {
                        return Err("plan replay has duplicate or unsupported admission".into());
                    }
                    admitted = true;
                } else if !admitted {
                    return Err("plan effect precedes runtime admission".into());
                }
            }
            "executable_plan_step_result" => {
                if !admitted || results.insert(event.id, event).is_some() {
                    return Err("plan result is unadmitted or duplicated".into());
                }
            }
            "executable_plan_step_evidence" => {
                let evidence: PlanStepEvidenceV1 = serde_json::from_value(payload.clone())
                    .map_err(|error| format!("invalid plan evidence: {error}"))?;
                evidence.validate().map_err(|error| error.to_string())?;
                if evidence.company_id != plan.company_id || evidence.task_id != Some(task_id) {
                    return Err("plan evidence crosses the tenant/task boundary".into());
                }
                let result_id = evidence
                    .artifact
                    .artifact_id
                    .strip_prefix("task_event:")
                    .and_then(|id| Uuid::parse_str(id).ok())
                    .ok_or("plan evidence must reference its retained result event")?;
                let result = results
                    .get(&result_id)
                    .ok_or("plan evidence has no preceding result")?;
                let artifact = &result.payload;
                if !consumed.insert(result_id)
                    || result.seq != evidence.sequence
                    || canonical_input_digest(artifact) != evidence.artifact.content_digest
                    || artifact["evidenceId"] != json!(evidence.evidence_id)
                    || artifact["nodeId"] != evidence.node_id
                    || artifact["invocationKey"] != evidence.invocation_key
                    || artifact["effect"]
                        != serde_json::to_value(&evidence.effect).map_err(|e| e.to_string())?
                {
                    return Err("plan result/evidence identity or content digest mismatch".into());
                }
                let output = artifact
                    .get("nodeOutput")
                    .ok_or("settled node output is missing")?;
                let receipt_status = match &evidence.effect {
                    PlanStepEffectRef::CompanyOp { op_id } => {
                        let receipt = artifact
                            .pointer("/output/receipt")
                            .ok_or("settled CompanyOp receipt is missing")?;
                        if receipt["opId"] != json!(op_id)
                            || evidence.settled_receipt_digest.as_deref()
                                != Some(canonical_input_digest(receipt).as_str())
                        {
                            return Err(
                                "settled CompanyOp receipt identity or digest mismatch".into()
                            );
                        }
                        receipt.get("status")
                    }
                    PlanStepEffectRef::WorkspaceEffect { effect_id } => {
                        let receipt = artifact
                            .get("output")
                            .ok_or("settled workspace receipt is missing")?;
                        if receipt["effect_id"] != json!(effect_id)
                            || receipt["receipt_digest"].as_str()
                                != evidence.settled_receipt_digest.as_deref()
                        {
                            return Err(
                                "settled workspace receipt identity or digest mismatch".into()
                            );
                        }
                        receipt.get("status")
                    }
                    PlanStepEffectRef::Control => None,
                };
                if retried_attempts.contains(&evidence.invocation_key) {
                    return Err("a superseded plan attempt settled again".into());
                }
                if !matches!(evidence.effect, PlanStepEffectRef::Control) {
                    match receipt_status.and_then(Value::as_str) {
                        Some("succeeded" | "published") => {}
                        Some(status @ ("failed" | "refused" | "verification_failed")) => {
                            failures.insert(evidence.invocation_key.clone(), "failed");
                            // Only a CompanyOp that settled plainly `failed`
                            // can be superseded by a retry: a verification
                            // failure means the effect landed.
                            if status == "failed"
                                && matches!(evidence.effect, PlanStepEffectRef::CompanyOp { .. })
                            {
                                failed_attempts.insert(
                                    evidence.invocation_key.clone(),
                                    (evidence.evidence_id, evidence.node_id.clone()),
                                );
                            }
                        }
                        Some("reconciliation_required") => {
                            failures
                                .insert(evidence.invocation_key.clone(), "reconciliation_required");
                        }
                        _ => return Err("settled effect has no recognized receipt outcome".into()),
                    }
                }
                if state
                    .completed_outputs
                    .insert(evidence.invocation_key.clone(), output.clone())
                    .is_some()
                {
                    return Err("plan invocation settled more than once".into());
                }
                if state
                    .suspension
                    .as_ref()
                    .is_some_and(|s| s["invocationKey"] == evidence.invocation_key)
                {
                    state.suspension = None;
                    state.status = "running".into();
                }
            }
            "executable_plan_step_retry_scheduled" => {
                if !admitted {
                    return Err("plan retry precedes runtime admission".into());
                }
                let (node_key, attempt_key, attempt) = validate_retry_scheduled(
                    plan,
                    payload,
                    &failed_attempts,
                    &last_retried_attempt,
                    &state.completed_outputs,
                )?;
                failures.remove(&attempt_key);
                failed_attempts.remove(&attempt_key);
                state.completed_outputs.remove(&attempt_key);
                retried_attempts.insert(attempt_key);
                last_retried_attempt.insert(node_key, attempt);
            }
            "executable_plan_suspended" => {
                if !admitted
                    || ["nodeId", "invocationKey", "approvalKey", "prompt"]
                        .iter()
                        .any(|key| {
                            payload[*key]
                                .as_str()
                                .is_none_or(|value| value.trim().is_empty())
                        })
                {
                    return Err("plan suspension is unadmitted or incomplete".into());
                }
                state.status = "suspended".into();
                state.suspension = Some(payload.clone());
            }
            "executable_plan_terminal" => {
                let status = payload["status"]
                    .as_str()
                    .ok_or("missing terminal status")?;
                if !admitted
                    || !matches!(status, "succeeded" | "failed" | "reconciliation_required")
                {
                    return Err("invalid plan terminal event".into());
                }
                if status == "succeeded" && !failures.is_empty() {
                    return Err("terminal success contradicts a failed settled receipt".into());
                }
                let recorded: BTreeSet<String> =
                    serde_json::from_value(payload["completedNodeIds"].clone())
                        .map_err(|e| format!("invalid terminal frontier: {e}"))?;
                if recorded != state.completed_outputs.keys().cloned().collect() {
                    return Err("terminal frontier does not match settled evidence".into());
                }
                if let Some(bindings) = payload.get("bindings") {
                    if !bindings.is_object() || bindings["inputs"] != plan.frozen_inputs {
                        return Err("invalid terminal bindings".into());
                    }
                    state.bindings = bindings.clone();
                }
                state.bindings["__plan_output"] = payload
                    .get("output")
                    .ok_or("terminal output is missing")?
                    .clone();
                state.status = status.into();
                state.suspension = None;
            }
            _ => return Err("unsupported plan replay event".into()),
        }
    }
    if consumed.len() != results.len() {
        return Err("plan history contains a result without settled evidence".into());
    }
    // A crash between effect settlement and terminal append cannot turn a
    // failed effect into a successful cached node on the next invocation.
    let settled_failure = if failures.values().any(|s| *s == "reconciliation_required") {
        Some("reconciliation_required")
    } else if failures.is_empty() {
        None
    } else {
        Some("failed")
    };
    if let Some(status) = settled_failure {
        if matches!(state.status.as_str(), "running" | "suspended") {
            state.status = status.into();
            state.suspension = None;
            state.bindings["__plan_output"] =
                json!({"error":"a settled effect failed before terminal recording"});
        }
    }
    Ok(admitted.then_some(state))
}

/// Check that a retry-scheduled event supersedes exactly the failed attempt it
/// names, under a retry policy the sealed plan actually declares. Returns the
/// node occurrence key, the superseded attempt key, and its attempt number.
fn validate_retry_scheduled(
    plan: &ExecutablePlanV1,
    payload: &Value,
    failed_attempts: &BTreeMap<String, (Uuid, String)>,
    last_retried_attempt: &BTreeMap<String, u32>,
    completed_outputs: &BTreeMap<String, Value>,
) -> Result<(String, String, u32), String> {
    let text = |key: &str| {
        payload[key]
            .as_str()
            .filter(|value| !value.trim().is_empty())
            .ok_or_else(|| format!("plan retry is missing {key}"))
    };
    let node_id = text("nodeId")?;
    let node_key = text("invocationKey")?;
    let attempt_key = text("attemptInvocationKey")?;
    let evidence_id = Uuid::parse_str(text("evidenceId")?)
        .map_err(|_| "plan retry evidenceId is not a UUID".to_string())?;
    let attempt = payload["attempt"]
        .as_u64()
        .and_then(|value| u32::try_from(value).ok())
        .filter(|value| *value >= 1)
        .ok_or("plan retry attempt must be a positive integer")?;
    let policy = find_call(&plan.root, node_id)
        .and_then(|call| call.retry.as_ref())
        .ok_or("plan retry names a node without a declared retry policy")?;
    if attempt >= u32::from(policy.max_attempts)
        || payload["maxAttempts"].as_u64() != Some(u64::from(policy.max_attempts))
    {
        return Err("plan retry exceeds the declared attempt ceiling".into());
    }
    let class: PlanRetryableFailure = serde_json::from_value(payload["failureClass"].clone())
        .map_err(|_| "plan retry failure class is not retryable".to_string())?;
    if !policy.allows(class) {
        return Err("plan retry failure class is not declared retryable".into());
    }
    if payload["backoffMs"]
        .as_u64()
        .is_none_or(|backoff| backoff > u64::from(policy.max_backoff_ms))
    {
        return Err("plan retry backoff exceeds the declared ceiling".into());
    }
    if attempt_key != plan_attempt_invocation_key(node_key, attempt) {
        return Err("plan retry attempt key is not derived from its occurrence".into());
    }
    if last_retried_attempt.get(node_key).copied().unwrap_or(0) + 1 != attempt
        || completed_outputs.contains_key(node_key)
    {
        return Err("plan retry attempts are out of order or follow a settled node".into());
    }
    match failed_attempts.get(attempt_key) {
        Some((settled_evidence, settled_node))
            if *settled_evidence == evidence_id && settled_node == node_id =>
        {
            Ok((node_key.to_owned(), attempt_key.to_owned(), attempt))
        }
        _ => Err("plan retry does not supersede a settled failed CompanyOp attempt".into()),
    }
}

fn find_call<'a>(node: &'a ExecutablePlanNode, node_id: &str) -> Option<&'a ExecutablePlanCall> {
    match node {
        ExecutablePlanNode::Call { node_id: id, call } => (id == node_id).then_some(call),
        ExecutablePlanNode::Sequence { steps, .. } => {
            steps.iter().find_map(|step| find_call(step, node_id))
        }
        ExecutablePlanNode::Parallel { branches, .. } => branches
            .iter()
            .find_map(|branch| find_call(branch, node_id)),
        ExecutablePlanNode::ForEach { body, .. } => find_call(body, node_id),
        ExecutablePlanNode::Let { .. }
        | ExecutablePlanNode::WorkspaceEffect { .. }
        | ExecutablePlanNode::Suspend { .. }
        | ExecutablePlanNode::ChildPlan { .. } => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        ExecutablePlanNode, PlanEvidenceArtifactKind, PlanEvidenceArtifactRef, PlanExpression,
        PlanStepEffectRef, WorkspacePublishSemantics, PLAN_STEP_EVIDENCE_SCHEMA_V1,
    };

    fn fixture() -> (ExecutablePlanV1, Uuid, Uuid, Vec<PlanReplayEvent>) {
        let task = Uuid::new_v4();
        let run = Uuid::new_v4();
        let plan = ExecutablePlanV1::new(
            Uuid::new_v4(),
            Uuid::new_v4(),
            Some(task),
            json!({}),
            ExecutablePlanNode::Let {
                node_id: "read".into(),
                binding: "value".into(),
                value: PlanExpression::Literal { value: json!(42) },
            },
            WorkspacePublishSemantics::ExplicitlyPartial,
        )
        .unwrap();
        let evidence_id = Uuid::new_v4();
        let result_id = Uuid::new_v4();
        let artifact = json!({"schema":"hsm.company_os.plan_step_result.v1",
            "planDigest":plan.plan_digest,"inputDigest":plan.input_digest,"runId":run,
            "nodeId":"read","invocationKey":"read-0","effect":{"kind":"control"},
            "nodeOutput":42,"output":42,"evidenceId":evidence_id});
        let evidence = PlanStepEvidenceV1 {
            schema: PLAN_STEP_EVIDENCE_SCHEMA_V1.into(),
            evidence_id,
            company_id: plan.company_id,
            task_id: Some(task),
            run_id: run,
            plan_digest: plan.plan_digest.clone(),
            input_digest: plan.input_digest.clone(),
            invocation_key: "read-0".into(),
            node_id: "read".into(),
            sequence: 2,
            effect: PlanStepEffectRef::Control,
            artifact: PlanEvidenceArtifactRef {
                kind: PlanEvidenceArtifactKind::ToolResult,
                artifact_id: format!("task_event:{result_id}"),
                content_digest: canonical_input_digest(&artifact),
                media_type: Some("application/json".into()),
            },
            settled_receipt_digest: None,
            evidence_digest: String::new(),
        }
        .seal()
        .unwrap();
        let events = vec![
            PlanReplayEvent {
                id: Uuid::new_v4(),
                seq: 1,
                event_type: "executable_plan_effect_started".into(),
                payload: json!({"kind":"runtime","protocol":1,"planDigest":plan.plan_digest,
                    "inputDigest":plan.input_digest,"runId":run}),
            },
            PlanReplayEvent {
                id: result_id,
                seq: 2,
                event_type: "executable_plan_step_result".into(),
                payload: artifact,
            },
            PlanReplayEvent {
                id: Uuid::new_v4(),
                seq: 3,
                event_type: "executable_plan_step_evidence".into(),
                payload: serde_json::to_value(evidence).unwrap(),
            },
        ];
        (plan, task, run, events)
    }

    #[test]
    fn dropping_or_corrupting_checkpoints_preserves_settled_frontier() {
        let (plan, task, run, mut events) = fixture();
        let rebuilt = replay_plan_events(&plan, task, run, &events)
            .unwrap()
            .unwrap();
        assert_eq!(rebuilt.completed_outputs["read-0"], 42);
        events.push(PlanReplayEvent {
            id: Uuid::new_v4(),
            seq: 4,
            event_type: "executable_plan_checkpoint".into(),
            payload: json!({"fabricated":true}),
        });
        assert_eq!(
            Some(rebuilt),
            replay_plan_events(&plan, task, run, &events).unwrap()
        );
    }

    #[test]
    fn replay_refuses_changed_retained_bytes_or_missing_evidence() {
        let (plan, task, run, mut events) = fixture();
        events[1].payload["nodeOutput"] = json!(43);
        assert!(replay_plan_events(&plan, task, run, &events).is_err());
        events.pop();
        assert!(replay_plan_events(&plan, task, run, &events).is_err());
    }

    fn effect_fixture(
        effect: PlanStepEffectRef,
        receipt: Value,
    ) -> (ExecutablePlanV1, Uuid, Uuid, Vec<PlanReplayEvent>) {
        let (plan, task, run, mut events) = fixture();
        events[1].payload["effect"] = serde_json::to_value(&effect).unwrap();
        let receipt_digest = match effect {
            PlanStepEffectRef::CompanyOp { .. } => canonical_input_digest(&receipt),
            PlanStepEffectRef::WorkspaceEffect { .. } => {
                receipt["receipt_digest"].as_str().unwrap().into()
            }
            PlanStepEffectRef::Control => panic!("fixture requires an effect"),
        };
        events[1].payload["output"] = match effect {
            PlanStepEffectRef::CompanyOp { .. } => json!({"receipt": receipt}),
            _ => receipt,
        };
        let mut evidence: PlanStepEvidenceV1 =
            serde_json::from_value(events[2].payload.clone()).unwrap();
        evidence.effect = effect;
        evidence.artifact.content_digest = canonical_input_digest(&events[1].payload);
        evidence.settled_receipt_digest = Some(receipt_digest);
        events[2].payload = serde_json::to_value(evidence.seal().unwrap()).unwrap();
        (plan, task, run, events)
    }

    #[test]
    fn replay_binds_company_receipt_digest_and_operation_identity() {
        let op_id = Uuid::new_v4();
        let receipt = json!({"opId":op_id,"status":"succeeded","output":42});
        let (plan, task, run, events) =
            effect_fixture(PlanStepEffectRef::CompanyOp { op_id }, receipt.clone());
        assert!(replay_plan_events(&plan, task, run, &events).is_ok());

        let mut changed_digest = events.clone();
        let mut evidence: PlanStepEvidenceV1 =
            serde_json::from_value(changed_digest[2].payload.clone()).unwrap();
        evidence.settled_receipt_digest = Some(canonical_input_digest(&json!("different receipt")));
        changed_digest[2].payload = serde_json::to_value(evidence.seal().unwrap()).unwrap();
        assert!(
            replay_plan_events(&plan, task, run, &changed_digest).is_err(),
            "a valid artifact hash cannot substitute for the named CompanyOp receipt"
        );

        let (plan, task, run, wrong_op) = effect_fixture(
            PlanStepEffectRef::CompanyOp {
                op_id: Uuid::new_v4(),
            },
            receipt,
        );
        assert!(
            replay_plan_events(&plan, task, run, &wrong_op).is_err(),
            "a self-consistent artifact cannot settle another operation's receipt"
        );
    }

    #[test]
    fn replay_binds_workspace_receipt_digest_and_effect_identity() {
        let effect_id = Uuid::new_v4();
        let receipt = json!({"effect_id":effect_id,"status":"published",
            "receipt_digest":canonical_input_digest(&json!("workspace receipt"))});
        let (plan, task, run, events) = effect_fixture(
            PlanStepEffectRef::WorkspaceEffect { effect_id },
            receipt.clone(),
        );
        assert!(replay_plan_events(&plan, task, run, &events).is_ok());

        let mut changed_digest = events.clone();
        let mut evidence: PlanStepEvidenceV1 =
            serde_json::from_value(changed_digest[2].payload.clone()).unwrap();
        evidence.settled_receipt_digest = Some(canonical_input_digest(&json!("different receipt")));
        changed_digest[2].payload = serde_json::to_value(evidence.seal().unwrap()).unwrap();
        assert!(
            replay_plan_events(&plan, task, run, &changed_digest).is_err(),
            "a valid artifact hash cannot substitute for the named workspace receipt"
        );

        let (plan, task, run, wrong_effect) = effect_fixture(
            PlanStepEffectRef::WorkspaceEffect {
                effect_id: Uuid::new_v4(),
            },
            receipt,
        );
        assert!(
            replay_plan_events(&plan, task, run, &wrong_effect).is_err(),
            "a self-consistent artifact cannot settle another workspace effect's receipt"
        );
    }

    #[test]
    fn a_settled_refusal_cannot_resume_as_a_successful_cached_step() {
        let (plan, task, run, mut events) = fixture();
        let effect = PlanStepEffectRef::WorkspaceEffect {
            effect_id: Uuid::new_v4(),
        };
        events[1].payload["effect"] = serde_json::to_value(&effect).unwrap();
        events[1].payload["output"] = json!({"status":"refused",
            "effect_id": match effect { PlanStepEffectRef::WorkspaceEffect { effect_id } => effect_id, _ => unreachable!() },
            "receipt_digest":canonical_input_digest(&json!("refusal receipt"))});
        let mut evidence: PlanStepEvidenceV1 =
            serde_json::from_value(events[2].payload.clone()).unwrap();
        evidence.effect = effect;
        evidence.artifact.content_digest = canonical_input_digest(&events[1].payload);
        evidence.settled_receipt_digest = Some(
            events[1].payload["output"]["receipt_digest"]
                .as_str()
                .unwrap()
                .into(),
        );
        events[2].payload = serde_json::to_value(evidence.seal().unwrap()).unwrap();
        let rebuilt = replay_plan_events(&plan, task, run, &events)
            .unwrap()
            .unwrap();
        assert_eq!(
            rebuilt.status, "failed",
            "settled refusals must stop recovery before the next effect"
        );
    }

    #[test]
    fn suspension_is_rebuilt_without_a_checkpoint() {
        let (plan, task, run, mut events) = fixture();
        events.push(PlanReplayEvent {
            id: Uuid::new_v4(),
            seq: 4,
            event_type: "executable_plan_suspended".into(),
            payload: json!({
                "planDigest":plan.plan_digest,"inputDigest":plan.input_digest,"runId":run,
                "nodeId":"approval","invocationKey":"approval-0","approvalKey":"owner","prompt":"Approve this step"}),
        });
        let rebuilt = replay_plan_events(&plan, task, run, &events)
            .unwrap()
            .unwrap();
        assert_eq!(rebuilt.status, "suspended");
        assert_eq!(rebuilt.suspension.unwrap()["approvalKey"], "owner");
    }

    #[test]
    fn settling_another_occurrence_does_not_consume_the_suspension() {
        let (plan, task, run, mut events) = fixture();
        events[1].seq = 3;
        events[2].seq = 4;
        let mut evidence: PlanStepEvidenceV1 =
            serde_json::from_value(events[2].payload.clone()).unwrap();
        evidence.sequence = 3;
        events[2].payload = serde_json::to_value(evidence.seal().unwrap()).unwrap();
        events.insert(1, PlanReplayEvent {
            id: Uuid::new_v4(), seq: 2,
            event_type: "executable_plan_suspended".into(),
            payload: json!({"planDigest":plan.plan_digest,"inputDigest":plan.input_digest,"runId":run,
                "nodeId":"read","invocationKey":"read-1","approvalKey":"owner","prompt":"Approve this item"}),
        });
        let rebuilt = replay_plan_events(&plan, task, run, &events)
            .unwrap()
            .unwrap();
        assert_eq!(
            rebuilt.status, "suspended",
            "the other loop item still requires its own approval"
        );
        assert_eq!(rebuilt.suspension.unwrap()["invocationKey"], "read-1");

        events[1].payload["invocationKey"] = json!("read-0");
        let rebuilt = replay_plan_events(&plan, task, run, &events)
            .unwrap()
            .unwrap();
        assert_eq!(rebuilt.status, "running");
        assert!(rebuilt.suspension.is_none());
    }

    #[test]
    fn legacy_suspension_cannot_authorize_an_ambiguous_occurrence() {
        let (plan, task, run, mut events) = fixture();
        events.push(PlanReplayEvent {
            id: Uuid::new_v4(), seq: 4,
            event_type: "executable_plan_suspended".into(),
            payload: json!({"planDigest":plan.plan_digest,"inputDigest":plan.input_digest,"runId":run,
                "nodeId":"approval","approvalKey":"owner","prompt":"Approve this step"}),
        });
        assert!(replay_plan_events(&plan, task, run, &events)
            .unwrap_err()
            .contains("reconciliation required"));
        events.last_mut().unwrap().payload = json!({"nodeId":"approval","approvalKey":"owner",
            "prompt":"Approve this step","checkpointDigest":canonical_input_digest(&json!({}))});
        assert!(replay_plan_events(&plan, task, run, &events)
            .unwrap_err()
            .contains("reconciliation required"));
    }

    fn retrying_plan(
        retry: Option<crate::ExecutablePlanRetryPolicy>,
    ) -> (ExecutablePlanV1, Uuid, Uuid) {
        let task = Uuid::new_v4();
        let plan = ExecutablePlanV1::new(
            Uuid::new_v4(),
            Uuid::new_v4(),
            Some(task),
            json!({}),
            ExecutablePlanNode::Call {
                node_id: "send".into(),
                call: crate::ExecutablePlanCall {
                    op_id: Uuid::new_v4(),
                    capability: "crm.note.create".into(),
                    effect: crate::EffectClass::ExternalMutation,
                    arguments: PlanExpression::Object {
                        fields: Default::default(),
                    },
                    result_binding: None,
                    retry,
                },
            },
            WorkspacePublishSemantics::ExplicitlyPartial,
        )
        .unwrap();
        (plan, task, Uuid::new_v4())
    }

    fn three_attempts() -> Option<crate::ExecutablePlanRetryPolicy> {
        Some(crate::ExecutablePlanRetryPolicy {
            max_attempts: 3,
            initial_backoff_ms: 10,
            max_backoff_ms: 40,
            backoff_multiplier: 2,
            retryable: None,
        })
    }

    /// One settled CompanyOp attempt: its result row and matching evidence.
    fn company_op_settlement(
        plan: &ExecutablePlanV1,
        task: Uuid,
        run: Uuid,
        invocation_key: &str,
        status: &str,
        seq: u64,
    ) -> (Uuid, [PlanReplayEvent; 2]) {
        let op_id = Uuid::new_v4();
        let evidence_id = Uuid::new_v4();
        let result_id = Uuid::new_v4();
        let receipt = json!({"opId": op_id, "status": status, "output": {}});
        let effect = serde_json::to_value(PlanStepEffectRef::CompanyOp { op_id }).unwrap();
        let artifact = json!({"schema":"hsm.company_os.plan_step_result.v1",
            "planDigest":plan.plan_digest,"inputDigest":plan.input_digest,"runId":run,
            "nodeId":"send","invocationKey":invocation_key,
            "effect":effect,
            "nodeOutput":{},"output":{"receipt":receipt},"evidenceId":evidence_id});
        let evidence = PlanStepEvidenceV1 {
            schema: PLAN_STEP_EVIDENCE_SCHEMA_V1.into(),
            evidence_id,
            company_id: plan.company_id,
            task_id: Some(task),
            run_id: run,
            plan_digest: plan.plan_digest.clone(),
            input_digest: plan.input_digest.clone(),
            invocation_key: invocation_key.into(),
            node_id: "send".into(),
            sequence: seq,
            effect: PlanStepEffectRef::CompanyOp { op_id },
            artifact: PlanEvidenceArtifactRef {
                kind: PlanEvidenceArtifactKind::ToolResult,
                artifact_id: format!("task_event:{result_id}"),
                content_digest: canonical_input_digest(&artifact),
                media_type: Some("application/json".into()),
            },
            settled_receipt_digest: Some(canonical_input_digest(&receipt)),
            evidence_digest: String::new(),
        }
        .seal()
        .unwrap();
        (
            evidence_id,
            [
                PlanReplayEvent {
                    id: result_id,
                    seq,
                    event_type: "executable_plan_step_result".into(),
                    payload: artifact,
                },
                PlanReplayEvent {
                    id: Uuid::new_v4(),
                    seq: seq + 1,
                    event_type: "executable_plan_step_evidence".into(),
                    payload: serde_json::to_value(evidence).unwrap(),
                },
            ],
        )
    }

    /// Admission, a failed first attempt, its retry record, then a successful
    /// final settlement under the node occurrence key and a success terminal.
    fn retried_history(
        plan: &ExecutablePlanV1,
        task: Uuid,
        run: Uuid,
        first_status: &str,
    ) -> Vec<PlanReplayEvent> {
        let node_key = "send-0";
        let attempt_key = plan_attempt_invocation_key(node_key, 1);
        let mut events = vec![PlanReplayEvent {
            id: Uuid::new_v4(),
            seq: 1,
            event_type: "executable_plan_effect_started".into(),
            payload: json!({"kind":"runtime","protocol":1,"planDigest":plan.plan_digest,
                "inputDigest":plan.input_digest,"runId":run}),
        }];
        let (failed_evidence, failed) =
            company_op_settlement(plan, task, run, &attempt_key, first_status, 2);
        events.extend(failed);
        events.push(PlanReplayEvent {
            id: Uuid::new_v4(),
            seq: 4,
            event_type: "executable_plan_step_retry_scheduled".into(),
            payload: json!({"planDigest":plan.plan_digest,"inputDigest":plan.input_digest,
                "runId":run,"nodeId":"send","invocationKey":node_key,
                "attemptInvocationKey":attempt_key,"attempt":1,"maxAttempts":3,
                "failureClass":"transient","backoffMs":10,
                "notBefore":"2026-10-13T00:00:00Z","evidenceId":failed_evidence}),
        });
        let (_, settled) = company_op_settlement(plan, task, run, node_key, "succeeded", 5);
        events.extend(settled);
        events.push(PlanReplayEvent {
            id: Uuid::new_v4(),
            seq: 7,
            event_type: "executable_plan_terminal".into(),
            payload: json!({"planDigest":plan.plan_digest,"inputDigest":plan.input_digest,
                "runId":run,"status":"succeeded","output":{},"completedNodeIds":[node_key]}),
        });
        events
    }

    #[test]
    fn a_declared_retry_supersedes_its_failed_attempt() {
        let (plan, task, run) = retrying_plan(three_attempts());
        let events = retried_history(&plan, task, run, "failed");
        let rebuilt = replay_plan_events(&plan, task, run, &events)
            .unwrap()
            .unwrap();
        assert_eq!(rebuilt.status, "succeeded");
        assert_eq!(
            rebuilt.completed_outputs.keys().collect::<Vec<_>>(),
            vec!["send-0"],
            "the superseded attempt is not a completed node"
        );

        // Without the retry record, the same failed receipt still stops recovery.
        let mut unretried = events.clone();
        unretried.retain(|event| event.event_type != "executable_plan_step_retry_scheduled");
        assert!(replay_plan_events(&plan, task, run, &unretried).is_err());
    }

    #[test]
    fn a_retry_record_cannot_hide_an_undeclared_or_landed_failure() {
        let (plan, task, run) = retrying_plan(None);
        let events = retried_history(&plan, task, run, "failed");
        assert!(
            replay_plan_events(&plan, task, run, &events)
                .unwrap_err()
                .contains("without a declared retry policy"),
            "a plan that declares no retry cannot be given one by its event stream"
        );

        let (plan, task, run) = retrying_plan(three_attempts());
        for landed in ["verification_failed", "reconciliation_required"] {
            let events = retried_history(&plan, task, run, landed);
            assert!(
                replay_plan_events(&plan, task, run, &events)
                    .unwrap_err()
                    .contains("does not supersede"),
                "a {landed} receipt may have landed and must never be retried"
            );
        }

        let mut forged_class = retried_history(&plan, task, run, "failed");
        forged_class[3].payload["failureClass"] = json!("permanent");
        assert!(replay_plan_events(&plan, task, run, &forged_class).is_err());

        let mut past_ceiling = retried_history(&plan, task, run, "failed");
        past_ceiling[3].payload["attempt"] = json!(3);
        assert!(replay_plan_events(&plan, task, run, &past_ceiling).is_err());
    }

    #[test]
    fn replay_rejects_a_different_tenant_and_an_unsettled_terminal_claim() {
        let (plan, task, run, mut events) = fixture();
        let mut wrong_tenant = plan.clone();
        wrong_tenant.company_id = Uuid::new_v4();
        assert!(replay_plan_events(&wrong_tenant, task, run, &events).is_err());
        events.push(PlanReplayEvent {
            id: Uuid::new_v4(),
            seq: 4,
            event_type: "executable_plan_terminal".into(),
            payload: json!({
                "planDigest":plan.plan_digest,"inputDigest":plan.input_digest,"runId":run,
                "status":"succeeded","output":42,"completedNodeIds":["invented"]}),
        });
        assert!(replay_plan_events(&plan, task, run, &events).is_err());
    }
}
