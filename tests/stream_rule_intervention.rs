use hyper_stigmergy::company_os::run_steer::{
    deliver_rule_intervention, register, RuleInterventionError,
};
use hyper_stigmergy::company_os::runtime_control_protocol::{
    ControlAuthentication, ControlOperation, ControlPrincipal, ControlRequest,
    StreamRuleIntervention, StreamRuleMode, RUNTIME_CONTROL_SCHEMA_V1,
    STREAM_RULE_INTERVENTION_SCHEMA_V1,
};
use serde_json::json;
use uuid::Uuid;

fn control_request(run_id: Uuid, intervention: &StreamRuleIntervention) -> ControlRequest {
    let mut request = ControlRequest {
        schema: RUNTIME_CONTROL_SCHEMA_V1.into(),
        request_id: Uuid::new_v4(),
        run_id,
        operation: ControlOperation::InterveneRules,
        idempotency_key: "stream-rule-1".into(),
        principal: ControlPrincipal {
            subject: "operator".into(),
            authority: "company_os".into(),
            capability: "run:rule_intervention".into(),
        },
        authentication: ControlAuthentication {
            scheme: "verified_mutation_admission".into(),
            key_id: "operator-key".into(),
            proof: "proof".into(),
            request_digest: None,
            issued_at_ms: 100,
            expires_at_ms: 200,
        },
        payload: serde_json::to_value(intervention).expect("serialize intervention"),
    };
    request.authentication.request_digest = Some(request.request_digest());
    request
}

#[tokio::test(flavor = "current_thread")]
async fn active_stream_rules_are_ordered_and_revision_fenced() {
    let run_id = Uuid::new_v4();
    let (_session, mut worker_input) = register(run_id, true);
    let append = StreamRuleIntervention {
        schema: STREAM_RULE_INTERVENTION_SCHEMA_V1.into(),
        mode: StreamRuleMode::Append,
        expected_revision: 0,
        rules: vec!["Do not call network tools.".into()],
        reason: "The operator revoked network access during the run.".into(),
    };

    control_request(run_id, &append)
        .validate(150)
        .expect("the typed runtime-control envelope accepts the rule intervention");
    let first_delivery = tokio::spawn(deliver_rule_intervention(run_id, append.clone()));
    let delivered = worker_input.recv().await.expect("worker receives rule");
    assert!(delivered.contains("stream-time rule intervention"));
    assert!(delivered.contains("revision: 1"));
    assert!(delivered.contains("Do not call network tools."));
    assert!(
        !first_delivery.is_finished(),
        "queue insertion is not worker delivery"
    );
    delivered.acknowledge(Ok(()));
    let applied = first_delivery
        .await
        .expect("delivery task joins")
        .expect("the worker confirms the first rule revision");
    assert_eq!(applied.revision, 1);

    let stale = deliver_rule_intervention(run_id, append).await;
    assert_eq!(
        stale,
        Err(RuleInterventionError::RevisionConflict {
            expected: 1,
            received: 0,
        })
    );

    let replacement = StreamRuleIntervention {
        schema: STREAM_RULE_INTERVENTION_SCHEMA_V1.into(),
        mode: StreamRuleMode::Replace,
        expected_revision: 1,
        rules: vec!["Stop after reporting the current checkpoint.".into()],
        reason: "The incident commander narrowed the run.".into(),
    };
    let replacement_delivery = tokio::spawn(deliver_rule_intervention(run_id, replacement));
    let delivered = worker_input
        .recv()
        .await
        .expect("worker receives replacement rule");
    assert!(delivered.contains("mode: replace"));
    assert!(delivered.contains("Replace prior stream-time rules"));
    delivered.acknowledge(Ok(()));
    let applied = replacement_delivery
        .await
        .expect("replacement task joins")
        .expect("the worker confirms the replacement rule");
    assert_eq!(applied.revision, 2);
    assert!(matches!(
        worker_input.try_recv(),
        Err(tokio::sync::mpsc::error::TryRecvError::Empty)
    ));
}

#[test]
fn malformed_stream_rule_controls_fail_closed() {
    let run_id = Uuid::new_v4();
    let mut intervention = StreamRuleIntervention {
        schema: STREAM_RULE_INTERVENTION_SCHEMA_V1.into(),
        mode: StreamRuleMode::Append,
        expected_revision: 0,
        rules: Vec::new(),
        reason: "No rule was supplied.".into(),
    };
    let request = control_request(run_id, &intervention);
    assert!(
        request.validate(150).is_err(),
        "an empty rule set must fail"
    );

    intervention.rules = vec!["No secrets in output.".into()];
    intervention.reason.clear();
    let request = control_request(run_id, &intervention);
    assert!(
        request.validate(150).is_err(),
        "an unaudited rule must fail"
    );

    let mut request = control_request(
        run_id,
        &StreamRuleIntervention {
            schema: STREAM_RULE_INTERVENTION_SCHEMA_V1.into(),
            mode: StreamRuleMode::Append,
            expected_revision: 0,
            rules: vec!["No secrets in output.".into()],
            reason: "Prevent disclosure.".into(),
        },
    );
    request.payload = json!({"mode": "append", "rules": ["No secrets in output."]});
    request.authentication.request_digest = Some(request.request_digest());
    assert!(
        request.validate(150).is_err(),
        "the versioned schema is required"
    );
}
