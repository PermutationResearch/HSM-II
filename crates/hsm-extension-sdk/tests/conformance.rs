use std::collections::HashMap;

use hsm_extension_sdk::{
    decode_frame, encode_frame, AttemptEvidence, ExtensionFeatureSet, ExtensionLifecycleMethod,
    ExtensionLifecycleRequest, ExtensionLifecycleResponse, ExtensionNegotiationResponse,
    OutcomeEvidence, ParetoVerdict, Session, EXTENSION_CONTRACT_VERSION,
    EXTENSION_LIFECYCLE_SCHEMA, EXTENSION_NEGOTIATION_SCHEMA, MAX_LIFECYCLE_FRAME_BYTES,
};
use serde::Deserialize;
use serde_json::json;

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Corpus {
    schema: String,
    cases: HashMap<String, String>,
    runner: String,
}

fn response(
    request: &ExtensionLifecycleRequest,
    accepted: bool,
    payload: serde_json::Value,
) -> ExtensionLifecycleResponse {
    ExtensionLifecycleResponse {
        schema: EXTENSION_LIFECYCLE_SCHEMA.into(),
        request_id: request.request_id,
        method: request.method,
        accepted,
        terminal: accepted
            && matches!(
                request.method,
                ExtensionLifecycleMethod::Cancel | ExtensionLifecycleMethod::Finalize
            ),
        invocation_id: request.invocation_id,
        payload,
        error: (!accepted).then(|| json!({"code": "test.rejected"})),
    }
}

fn negotiate(session: &mut Session, features: ExtensionFeatureSet) {
    let request = session.negotiate(Vec::new());
    let payload = serde_json::to_value(ExtensionNegotiationResponse {
        schema: EXTENSION_NEGOTIATION_SCHEMA.into(),
        extension_id: request.extension_id.clone(),
        extension_version: request.extension_version.clone(),
        protocol_version: EXTENSION_CONTRACT_VERSION.into(),
        accepted: true,
        capabilities: Vec::new(),
        features,
        rejection_reason: None,
    })
    .unwrap();
    session
        .apply_response(&request, &response(&request, true, payload))
        .unwrap();
}

#[test]
fn shared_corpus_covers_every_governed_lifecycle_boundary() {
    let corpus: Corpus = serde_json::from_str(include_str!(
        "../conformance/hsm-extension-sdk-conformance.v1.json"
    ))
    .unwrap();
    assert_eq!(corpus.schema, "hsm.extension.sdk_conformance.v1");
    assert_eq!(corpus.runner, "scripts/hsm-extension-full-conformance.sh");
    for required in [
        "negotiation",
        "cancellation",
        "resumability",
        "streaming",
        "tenant_isolation",
        "resource_isolation",
        "idempotency",
        "prepare_commit_verify",
        "reconciliation",
        "upgrade_invalidation",
        "rollback_invalidation",
        "typed_errors",
        "frame_bounds",
        "transport_parity",
        "outcome_evidence",
        "pareto_promotion",
    ] {
        assert!(corpus.cases.contains_key(required), "missing {required}");
    }
    assert!(corpus.cases.values().all(|suite| !suite.trim().is_empty()));
}

#[test]
fn session_builds_correlated_requests_without_authority_fields() {
    let mut session = Session::new("stdio", "acme.crm", "1.2.3");
    let negotiation = session.negotiate(vec!["crm.customer.read".into()]);
    assert_eq!(negotiation.method, ExtensionLifecycleMethod::Negotiate);
    assert!(negotiation.invocation_id.is_none());
    assert_eq!(negotiation.payload["transport"], "stdio");
    assert!(negotiation.payload.get("companyId").is_none());
    negotiate(
        &mut session,
        ExtensionFeatureSet {
            cancellation: true,
            ..Default::default()
        },
    );
    let invocation_id = uuid::Uuid::new_v4();
    let invoke = session
        .invoke(invocation_id, json!({"token": {"serverMinted": true}}))
        .unwrap();
    assert_eq!(invoke.invocation_id, Some(invocation_id));
    let invoke_response = response(&invoke, true, json!({}));
    session.apply_response(&invoke, &invoke_response).unwrap();
    assert!(session.cancel(invocation_id, json!({"token": {}})).is_ok());
}

#[test]
fn promotion_requires_a_measured_pareto_gain() {
    let baseline = OutcomeEvidence::new(900, 500, 800, 990, 2, 100);
    assert_eq!(
        baseline.compare(&OutcomeEvidence::new(910, 450, 700, 995, 1, 100)),
        ParetoVerdict::Promote
    );
    assert_eq!(
        baseline.compare(&OutcomeEvidence::new(890, 300, 600, 995, 1, 100)),
        ParetoVerdict::RejectRegression
    );
    assert_eq!(
        baseline.compare(&OutcomeEvidence::new(900, 500, 800, 990, 2, 100)),
        ParetoVerdict::NoGain
    );
    assert_eq!(
        baseline.compare(&OutcomeEvidence::new(900, 500, 800, 990, 2, 200)),
        ParetoVerdict::NoGain
    );
    assert_eq!(
        baseline.compare(&OutcomeEvidence::new(950, 400, 700, 995, 1, 9)),
        ParetoVerdict::InsufficientEvidence
    );
    assert_eq!(
        baseline.compare_with_minimum(&OutcomeEvidence::new(950, 400, 700, 995, 1, 100), 200),
        ParetoVerdict::InsufficientEvidence
    );
}

#[test]
fn negotiated_features_gate_stream_suspend_resume_and_finalize() {
    let mut session = Session::new("websocket", "acme.crm", "1.2.3");
    negotiate(
        &mut session,
        ExtensionFeatureSet {
            streaming: true,
            resumability: true,
            ..Default::default()
        },
    );
    let invocation_id = uuid::Uuid::new_v4();
    let invoke = session.invoke(invocation_id, json!({})).unwrap();
    session
        .apply_response(&invoke, &response(&invoke, true, json!({})))
        .unwrap();
    let event = session.event(invocation_id, json!({"chunk": 1})).unwrap();
    session
        .apply_response(&event, &response(&event, true, json!({})))
        .unwrap();
    let suspend = session.suspend(invocation_id).unwrap();
    assert!(session.event(invocation_id, json!({})).is_err());
    session
        .apply_response(&suspend, &response(&suspend, true, json!({})))
        .unwrap();
    let resume = session.resume(invocation_id).unwrap();
    session
        .apply_response(&resume, &response(&resume, true, json!({})))
        .unwrap();
    let finalize = session
        .finalize(invocation_id, json!({"verified": true}))
        .unwrap();
    session
        .apply_response(&finalize, &response(&finalize, true, json!({})))
        .unwrap();
    assert!(session.resume(invocation_id).is_err());
}

#[test]
fn attempt_evidence_is_digest_only_and_verifier_bound() {
    let attempt = AttemptEvidence::new(
        "sha256:aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa",
        "sha256:bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb",
        None,
        Some("sha256:cccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccc"),
        "sha256:dddddddddddddddddddddddddddddddddddddddddddddddddddddddddddddddd",
        250,
    )
    .unwrap();
    assert_eq!(attempt.spend_microunits(), 250);
    assert!(AttemptEvidence::new("raw context", "raw trajectory", None, None, "pass", 0).is_err());
}

#[test]
fn malformed_renegotiation_invalidates_stale_authority() {
    let mut session = Session::new("http", "acme.crm", "1.2.3");
    negotiate(
        &mut session,
        ExtensionFeatureSet {
            cancellation: true,
            ..Default::default()
        },
    );
    let request = session.negotiate(Vec::new());
    let malformed = response(&request, true, json!({"schema": "wrong"}));
    assert!(session.apply_response(&request, &malformed).is_err());
    assert!(session.invoke(uuid::Uuid::new_v4(), json!({})).is_err());
}

#[test]
fn responses_must_correlate_before_client_state_changes() {
    let mut session = Session::new("http", "acme.crm", "1.2.3");
    let invocation_id = uuid::Uuid::new_v4();
    negotiate(
        &mut session,
        ExtensionFeatureSet {
            resumability: true,
            ..Default::default()
        },
    );
    let invoke = session.invoke(invocation_id, json!({})).unwrap();
    let mut host_response = ExtensionLifecycleResponse {
        schema: EXTENSION_LIFECYCLE_SCHEMA.into(),
        request_id: uuid::Uuid::new_v4(),
        method: ExtensionLifecycleMethod::Invoke,
        accepted: true,
        terminal: false,
        invocation_id: Some(invocation_id),
        payload: json!({}),
        error: None,
    };
    assert!(session.apply_response(&invoke, &host_response).is_err());
    assert!(session.suspend(invocation_id).is_err());
    host_response.request_id = invoke.request_id;
    session.apply_response(&invoke, &host_response).unwrap();
    assert!(session.apply_response(&invoke, &host_response).is_err());
    let suspend = session.suspend(invocation_id).unwrap();
    session
        .apply_response(&suspend, &response(&suspend, false, json!(null)))
        .unwrap();
    assert!(session.event(invocation_id, json!({})).is_err());
    assert!(session.suspend(invocation_id).is_ok());
}

#[test]
fn frames_are_bounded_and_renegotiation_invalidates_old_invocations() {
    let mut session = Session::new("stdio", "acme.crm", "1.2.3");
    negotiate(
        &mut session,
        ExtensionFeatureSet {
            resumability: true,
            ..Default::default()
        },
    );
    let invocation_id = uuid::Uuid::new_v4();
    let invoke = session.invoke(invocation_id, json!({})).unwrap();
    let encoded = encode_frame(&invoke).unwrap();
    assert_eq!(decode_frame(&encoded).unwrap(), invoke);
    let oversized = session.negotiate(vec!["x".repeat(MAX_LIFECYCLE_FRAME_BYTES)]);
    assert!(encode_frame(&oversized).is_err());
    negotiate(
        &mut session,
        ExtensionFeatureSet {
            resumability: true,
            ..Default::default()
        },
    );
    assert!(session.suspend(invocation_id).is_err());
}
