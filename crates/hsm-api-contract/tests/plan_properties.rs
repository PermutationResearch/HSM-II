//! Check the plan contract without a database. A history ends between atomic
//! settlements, before the enclosing loop writes its own result or terminal.
//! Run with `bash scripts/cargo-reliable.sh test -p hsm-api-contract --test plan_properties`.
//! The corresponding SQLx tests use the root library filter `plan_properties`.
use hsm_api_contract::{
    canonical_input_digest, evaluate_plan_expression, replay_plan_events, CompanyOpStatus,
    EffectClass, ExecutablePlanCall, ExecutablePlanNode, ExecutablePlanV1, PlanEvaluationLimits,
    PlanEvidenceArtifactKind, PlanEvidenceArtifactRef, PlanExpression as Expr, PlanReplayEvent,
    PlanStepEffectRef, PlanStepEvidenceV1, WorkspacePublishSemantics, PLAN_STEP_EVIDENCE_SCHEMA_V1,
};
use proptest::prelude::*;
use serde_json::{json, Value};
use std::collections::BTreeMap;
use uuid::Uuid;

const TASK: Uuid = Uuid::from_u128(1);
const RUN: Uuid = Uuid::from_u128(2);

fn call(arguments: Expr) -> ExecutablePlanCall {
    ExecutablePlanCall {
        op_id: Uuid::from_u128(3),
        capability: "github.issue.get".into(),
        effect: EffectClass::ReadOnly,
        arguments,
        result_binding: None,
        retry: None,
    }
}

fn field(name: &str, key: &str) -> Expr {
    Expr::Get {
        value: Box::new(Expr::Ref { name: name.into() }),
        key: key.into(),
    }
}

proptest! {
    #[test]
    fn execution_filters_the_bounded_prefix_before_materializing_the_call(
        rows in prop::collection::vec((any::<bool>(), any::<u16>()), 0..21),
        scan in 1u8..=10, limit in 1u8..=10,
    ) {
        let issues: Vec<_> = rows.iter().map(|(open, id)| json!({"open":open,"id":id})).collect();
        let bindings = BTreeMap::from([("inputs".into(), json!({"issues":issues}))]);
        let ids = Expr::Map {
            collection: Box::new(Expr::Filter {
                collection: Box::new(field("inputs", "issues")),
                binder: "issue".into(),
                predicate: Box::new(field("issue", "open")),
                max_items: scan,
            }),
            binder: "selected".into(),
            body: Box::new(field("selected", "id")),
            max_items: limit,
        };
        let leaf = call(Expr::Object { fields: BTreeMap::from([("ids".into(), ids)]) });
        let args = evaluate_plan_expression(
            &leaf.arguments, &bindings, PlanEvaluationLimits::default(),
        ).unwrap();
        let op = leaf.materialize_company_op(args, vec![]).unwrap();
        let expected: Vec<_> = rows.iter().take(usize::from(scan))
            .filter_map(|(open, id)| open.then_some(*id)).take(usize::from(limit)).collect();
        prop_assert_eq!(op.input, json!({"ids":expected}));
        prop_assert_eq!(op.effect, EffectClass::ReadOnly);
        prop_assert_eq!(op.op_id, leaf.op_id);
        prop_assert_eq!(op.capability, leaf.capability);
    }
}

fn plan(values: &[u16]) -> ExecutablePlanV1 {
    ExecutablePlanV1::new(
        Uuid::from_u128(4),
        Uuid::from_u128(5),
        Some(TASK),
        json!({"ids":values}),
        ExecutablePlanNode::ForEach {
            node_id: "batch".into(),
            items: field("inputs", "ids"),
            binder: "id".into(),
            body: Box::new(ExecutablePlanNode::Call {
                node_id: "read".into(),
                call: call(Expr::Object {
                    fields: BTreeMap::from([("id".into(), Expr::Ref { name: "id".into() })]),
                }),
            }),
            max_items: 10,
            max_concurrency: 10,
            result_binding: None,
        },
        WorkspacePublishSemantics::ExplicitlyPartial,
    )
    .unwrap()
}

fn event(seq: u64, kind: &str, payload: Value) -> PlanReplayEvent {
    PlanReplayEvent {
        id: Uuid::from_u128(100 + u128::from(seq)),
        seq,
        event_type: format!("executable_plan_{kind}"),
        payload,
    }
}

fn admission(plan: &ExecutablePlanV1) -> PlanReplayEvent {
    event(
        1,
        "effect_started",
        json!({
            "kind":"runtime", "protocol":1, "runId":RUN,
            "planDigest":plan.plan_digest, "inputDigest":plan.input_digest,
        }),
    )
}

// Leave sequence gaps for checkpoints. Each occurrence has a separate identity
// even when two items happen to have the same value.
fn settlement(
    plan: &ExecutablePlanV1,
    seq: u64,
    index: usize,
    status: CompanyOpStatus,
) -> [PlanReplayEvent; 2] {
    let key = format!("read-{index}");
    let op_id = Uuid::from_u128(1000 + index as u128);
    let effect = PlanStepEffectRef::CompanyOp { op_id };
    let evidence_id = Uuid::from_u128(2000 + u128::from(seq));
    let value = &plan.frozen_inputs["ids"][index];
    let receipt = json!({"opId":op_id, "status":status, "output":value});
    let result = event(
        seq,
        "step_result",
        json!({
            "schema":"hsm.company_os.plan_step_result.v1", "planDigest":plan.plan_digest,
            "inputDigest":plan.input_digest, "runId":RUN, "invocationKey":key, "nodeId":"read",
            "evidenceId":evidence_id, "effect":effect, "nodeOutput":value,
            "output":{"receipt":receipt,"output":value},
        }),
    );
    let evidence = PlanStepEvidenceV1 {
        schema: PLAN_STEP_EVIDENCE_SCHEMA_V1.into(),
        evidence_id,
        company_id: plan.company_id,
        task_id: Some(TASK),
        run_id: RUN,
        plan_digest: plan.plan_digest.clone(),
        input_digest: plan.input_digest.clone(),
        invocation_key: key,
        node_id: "read".into(),
        sequence: seq,
        effect,
        artifact: PlanEvidenceArtifactRef {
            kind: PlanEvidenceArtifactKind::ToolResult,
            artifact_id: format!("task_event:{}", result.id),
            content_digest: canonical_input_digest(&result.payload),
            media_type: Some("application/json".into()),
        },
        settled_receipt_digest: Some(canonical_input_digest(&receipt)),
        evidence_digest: String::new(),
    }
    .seal()
    .unwrap();
    [result, event(seq + 1, "step_evidence", json!(evidence))]
}

fn outcomes() -> impl Strategy<Value = CompanyOpStatus> {
    prop_oneof![
        Just(CompanyOpStatus::Succeeded),
        Just(CompanyOpStatus::Failed),
        Just(CompanyOpStatus::VerificationFailed),
        Just(CompanyOpStatus::ReconciliationRequired),
    ]
}

proptest! {
    #[test]
    fn replay_tracks_each_committed_prefix_despite_reordering_and_stale_checkpoints(
        items in prop::collection::vec((any::<u16>(), any::<u8>(), any::<bool>(), outcomes()), 1..=10),
    ) {
        let values: Vec<_> = items.iter().map(|item| item.0).collect();
        let plan = plan(&values);
        let mut order: Vec<_> = (0..items.len()).collect();
        order.sort_by_key(|&i| items[i].1);
        let mut events = vec![admission(&plan)];
        let mut expected = BTreeMap::new();
        let mut failed = false;
        let mut uncertain = false;
        for (position, index) in order.into_iter().enumerate() {
            let (value, _, checkpoint, outcome) = items[index];
            let seq = 3 + 3 * position as u64;
            if checkpoint {
                events.push(event(seq - 1, "checkpoint", json!({
                    "status":"succeeded", "completedNodeIds":["fabricated"], "bindings":{}
                })));
            }
            events.extend(settlement(&plan, seq, index, outcome));
            expected.insert(format!("read-{index}"), json!(value));
            failed |= matches!(outcome, CompanyOpStatus::Failed | CompanyOpStatus::VerificationFailed);
            uncertain |= outcome == CompanyOpStatus::ReconciliationRequired;
            let status = if uncertain {
                "reconciliation_required"
            } else if failed {
                "failed"
            } else {
                "running"
            };
            let replay = replay_plan_events(&plan, TASK, RUN, &events).unwrap().unwrap();
            prop_assert_eq!(&replay.completed_outputs, &expected);
            prop_assert_eq!(replay.status, status);
            prop_assert_eq!(&replay.bindings["inputs"], &plan.frozen_inputs);
        }
        let with_caches = replay_plan_events(&plan, TASK, RUN, &events).unwrap();
        events.retain(|e| e.event_type != "executable_plan_checkpoint");
        prop_assert_eq!(replay_plan_events(&plan, TASK, RUN, &events).unwrap(), with_caches);
    }

    #[test]
    fn settlement_requires_exactly_one_matching_result_and_evidence(
        values in prop::collection::vec(any::<u16>(), 1..=10),
        pick in any::<prop::sample::Index>(), outcome in outcomes(),
    ) {
        let plan = plan(&values);
        let index = pick.index(values.len());
        let mut events = vec![admission(&plan)];
        events.extend(settlement(&plan, 3, index, outcome));
        let replay = |history: &[PlanReplayEvent]| replay_plan_events(&plan, TASK, RUN, history);
        prop_assert!(replay(&events).unwrap().is_some());
        prop_assert!(replay(&events[..2]).is_err());
        let mut missing_result = events.clone();
        missing_result.remove(1);
        prop_assert!(replay(&missing_result).is_err());
        let mut changed = events.clone();
        changed[1].payload["nodeOutput"] = json!(values[index] ^ 1);
        prop_assert!(replay(&changed).is_err());
        prop_assert!(replay_plan_events(&plan, TASK, Uuid::from_u128(99), &events).is_err());
        // A valid seal from a different company must not be sufficient.
        let mut foreign = events.clone();
        let mut evidence: PlanStepEvidenceV1 = serde_json::from_value(foreign[2].payload.clone()).unwrap();
        evidence.company_id = Uuid::from_u128(77);
        foreign[2].payload = json!(evidence.seal().unwrap());
        prop_assert!(replay(&foreign).is_err());
        // New event and evidence IDs rule out rejection by sequence or row identity alone.
        events.extend(settlement(&plan, 6, index, outcome));
        prop_assert!(replay(&events).is_err());
    }
}
