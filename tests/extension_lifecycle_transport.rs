use async_trait::async_trait;
use axum::body::{to_bytes, Body};
use axum::http::{Request, StatusCode};
use hsm_api_contract::extension::{
    canonical_input_digest, CapabilityGrant, CapabilityToken, EffectClass, ExtensionFeatureSet,
    ExtensionInvocation, ExtensionLifecycleMethod, ExtensionLifecycleRequest,
    ExtensionLifecycleResponse, ExtensionNegotiationRequest, ExtensionNegotiationResponse,
    ExtensionResourceScope, EXTENSION_CONTRACT_VERSION, EXTENSION_INVOCATION_SCHEMA,
    EXTENSION_LIFECYCLE_SCHEMA, EXTENSION_NEGOTIATION_SCHEMA, EXTENSION_TOKEN_SCHEMA,
};
use hyper_stigmergy::company_os::extension_transport::{
    company_os_lifecycle_router, decode_stdio_frame, encode_stdio_frame, http_lifecycle_router,
    run_stdio_transport, run_stdio_transport_io, websocket_lifecycle_router,
    CompanyOsLifecycleHost, ExtensionLifecycleDispatcher, ExtensionLifecycleSessions,
    LifecycleHost, LifecycleHostError, TransportKind, LIFECYCLE_SESSION_TTL,
    MAX_LIFECYCLE_FRAME_BYTES,
};
use hyper_stigmergy::console::ConsoleState;
use hyper_stigmergy::tools::ToolRegistry;
use serde_json::{json, Value};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::Instant;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio_tungstenite::tungstenite::client::IntoClientRequest;
use tokio_tungstenite::tungstenite::Message;
use tower::ServiceExt;
use uuid::Uuid;

#[derive(Clone, Default)]
struct RecordingHost {
    calls: Arc<Mutex<Vec<&'static str>>>,
}

#[derive(Clone, Default)]
struct BlockingHost {
    started: Arc<tokio::sync::Notify>,
    release: Arc<tokio::sync::Notify>,
    cancel_calls: Arc<Mutex<usize>>,
}

#[async_trait]
impl LifecycleHost for BlockingHost {
    async fn negotiate(
        &self,
        request: ExtensionNegotiationRequest,
        extension_id: &str,
        extension_version: &str,
    ) -> Result<ExtensionNegotiationResponse, String> {
        Ok(ExtensionNegotiationResponse {
            schema: EXTENSION_NEGOTIATION_SCHEMA.into(),
            extension_id: extension_id.into(),
            extension_version: extension_version.into(),
            protocol_version: EXTENSION_CONTRACT_VERSION.into(),
            accepted: true,
            capabilities: request.requested_capabilities,
            features: ExtensionFeatureSet {
                cancellation: true,
                ..ExtensionFeatureSet::default()
            },
            rejection_reason: None,
        })
    }

    async fn invoke(
        &self,
        _payload: Value,
        _expected_extension_id: &str,
        _expected_extension_version: &str,
    ) -> Result<Value, LifecycleHostError> {
        self.started.notify_one();
        self.release.notified().await;
        Err("invocation cancelled".to_string().into())
    }

    async fn cancel(
        &self,
        _invocation_id: Uuid,
        _payload: Value,
        _expected_extension_id: &str,
        _expected_extension_version: &str,
    ) -> Result<Value, String> {
        *self.cancel_calls.lock().unwrap() += 1;
        self.release.notify_one();
        Ok(json!({"cancelled": true}))
    }

    async fn health(&self) -> Result<Value, String> {
        Ok(json!({"status": "healthy"}))
    }
}

#[async_trait]
impl LifecycleHost for RecordingHost {
    async fn negotiate(
        &self,
        request: ExtensionNegotiationRequest,
        extension_id: &str,
        extension_version: &str,
    ) -> Result<ExtensionNegotiationResponse, String> {
        self.calls.lock().unwrap().push("negotiate");
        Ok(ExtensionNegotiationResponse {
            schema: EXTENSION_NEGOTIATION_SCHEMA.into(),
            extension_id: extension_id.into(),
            extension_version: extension_version.into(),
            protocol_version: EXTENSION_CONTRACT_VERSION.into(),
            accepted: true,
            capabilities: request.requested_capabilities,
            features: ExtensionFeatureSet {
                cancellation: true,
                resumability: true,
                streaming: true,
                ..ExtensionFeatureSet::default()
            },
            rejection_reason: None,
        })
    }

    async fn invoke(
        &self,
        _payload: Value,
        _expected_extension_id: &str,
        _expected_extension_version: &str,
    ) -> Result<Value, LifecycleHostError> {
        self.calls.lock().unwrap().push("invoke");
        Ok(json!({"result": "ok"}))
    }

    async fn cancel(
        &self,
        _invocation_id: Uuid,
        _payload: Value,
        _expected_extension_id: &str,
        _expected_extension_version: &str,
    ) -> Result<Value, String> {
        self.calls.lock().unwrap().push("cancel");
        Ok(json!({"cancelled": true}))
    }

    async fn health(&self) -> Result<Value, String> {
        Ok(json!({"status": "healthy"}))
    }
}

#[derive(Clone, Default)]
struct ApprovalRequiredHost;

#[async_trait]
impl LifecycleHost for ApprovalRequiredHost {
    async fn negotiate(
        &self,
        request: ExtensionNegotiationRequest,
        extension_id: &str,
        extension_version: &str,
    ) -> Result<ExtensionNegotiationResponse, String> {
        RecordingHost::default()
            .negotiate(request, extension_id, extension_version)
            .await
    }

    async fn invoke(
        &self,
        _payload: Value,
        _expected_extension_id: &str,
        _expected_extension_version: &str,
    ) -> Result<Value, LifecycleHostError> {
        Err(approval_required_host_error())
    }

    async fn cancel(
        &self,
        _invocation_id: Uuid,
        _payload: Value,
        _expected_extension_id: &str,
        _expected_extension_version: &str,
    ) -> Result<Value, String> {
        Ok(json!({"cancelled": true}))
    }

    async fn health(&self) -> Result<Value, String> {
        Ok(json!({"status": "healthy"}))
    }
}

fn request(
    method: ExtensionLifecycleMethod,
    invocation_id: Option<Uuid>,
    payload: Value,
) -> ExtensionLifecycleRequest {
    ExtensionLifecycleRequest {
        schema: EXTENSION_LIFECYCLE_SCHEMA.into(),
        request_id: Uuid::new_v4(),
        method,
        extension_id: "acme.salesforce".into(),
        extension_version: "2.1.0".into(),
        invocation_id,
        payload,
    }
}

fn token(extension_id: &str) -> CapabilityToken {
    CapabilityToken {
        schema: EXTENSION_TOKEN_SCHEMA.into(),
        token_id: format!("token-{extension_id}"),
        company_id: Uuid::new_v4(),
        principal_id: Uuid::new_v4(),
        task_id: None,
        run_id: Some(Uuid::new_v4()),
        extension_id: extension_id.into(),
        extension_version: "2.1.0".into(),
        grants: vec![CapabilityGrant {
            capability: "crm.customer.read".into(),
            effect: EffectClass::ReadOnly,
            resources: vec![ExtensionResourceScope::Invocation],
        }],
        audience: extension_id.into(),
        issued_at: chrono::Utc::now(),
        expires_at: chrono::Utc::now() + chrono::Duration::minutes(5),
        generation_epoch: 1,
        delegable: false,
    }
}

#[tokio::test]
async fn company_os_host_rejects_cross_extension_invoke_and_cancel_tokens() {
    let pool = sqlx::postgres::PgPoolOptions::new()
        .connect_lazy("postgres://unused:unused@127.0.0.1:1/unused")
        .unwrap();
    let extension_b_token = token("acme.extension-b");
    let company_id = extension_b_token.company_id;
    let host = CompanyOsLifecycleHost::new(
        pool,
        company_id,
        Arc::new(tokio::sync::Mutex::new(ToolRegistry::new())),
    );
    let input = json!({"operation": "effect_get", "operationId": Uuid::new_v4()});
    let invocation = ExtensionInvocation {
        schema: EXTENSION_INVOCATION_SCHEMA.into(),
        invocation_id: Uuid::new_v4(),
        capability: "crm.customer.read".into(),
        resource: ExtensionResourceScope::Invocation,
        token: extension_b_token.clone(),
        idempotency_key: "cross-extension-attack".into(),
        input_digest: canonical_input_digest(&input),
        input,
    };

    let invoke_error = host
        .invoke(
            serde_json::to_value(invocation).unwrap(),
            "acme.extension-a",
            "2.1.0",
        )
        .await
        .expect_err("extension A must not invoke with extension B's token");
    assert!(invoke_error.message.contains("negotiated session"));

    let cancel_error = host
        .cancel(
            Uuid::new_v4(),
            json!({"token": extension_b_token}),
            "acme.extension-a",
            "2.1.0",
        )
        .await
        .expect_err("extension A must not cancel with extension B's token");
    assert!(cancel_error.contains("negotiated session"));
}

#[tokio::test]
async fn invoke_requires_successful_transport_matched_negotiation() {
    let host = RecordingHost::default();
    let dispatcher = ExtensionLifecycleDispatcher::new(host.clone());
    let invocation_id = Uuid::new_v4();

    let rejected = dispatcher
        .handle(
            TransportKind::Http,
            request(
                ExtensionLifecycleMethod::Invoke,
                Some(invocation_id),
                json!({"schema": "hsm.extension.invocation.v1"}),
            ),
        )
        .await;
    assert!(!rejected.accepted);
    assert!(rejected.error.unwrap()["code"]
        .as_str()
        .unwrap()
        .contains("negotiation"));
    assert!(host.calls.lock().unwrap().is_empty());

    let mismatched = dispatcher
        .handle(
            TransportKind::Http,
            request(
                ExtensionLifecycleMethod::Negotiate,
                None,
                serde_json::to_value(ExtensionNegotiationRequest {
                    schema: EXTENSION_NEGOTIATION_SCHEMA.into(),
                    protocol_versions: vec![EXTENSION_CONTRACT_VERSION.into()],
                    transport: "websocket".into(),
                    requested_capabilities: vec!["crm.customer.read".into()],
                })
                .unwrap(),
            ),
        )
        .await;
    assert!(!mismatched.accepted);
    assert!(host.calls.lock().unwrap().is_empty());
}

#[tokio::test]
async fn lifecycle_and_invocation_ids_must_match_before_host_dispatch() {
    let host = RecordingHost::default();
    let dispatcher = ExtensionLifecycleDispatcher::new(host.clone());
    let negotiation = request(
        ExtensionLifecycleMethod::Negotiate,
        None,
        serde_json::to_value(ExtensionNegotiationRequest {
            schema: EXTENSION_NEGOTIATION_SCHEMA.into(),
            protocol_versions: vec![EXTENSION_CONTRACT_VERSION.into()],
            transport: "http".into(),
            requested_capabilities: vec!["crm.customer.read".into()],
        })
        .unwrap(),
    );
    assert!(
        dispatcher
            .handle(TransportKind::Http, negotiation)
            .await
            .accepted
    );
    let response = dispatcher
        .handle(
            TransportKind::Http,
            request(
                ExtensionLifecycleMethod::Invoke,
                Some(Uuid::new_v4()),
                json!({"invocationId": Uuid::new_v4()}),
            ),
        )
        .await;
    assert!(!response.accepted);
    assert_eq!(response.error.unwrap()["code"], "invocation.id_mismatch");
    assert_eq!(host.calls.lock().unwrap().as_slice(), ["negotiate"]);
}

#[tokio::test]
async fn cancellation_and_resume_are_feature_gated_by_the_shared_dispatcher() {
    let host = RecordingHost::default();
    let dispatcher = ExtensionLifecycleDispatcher::new(host.clone());
    let negotiation = request(
        ExtensionLifecycleMethod::Negotiate,
        None,
        serde_json::to_value(ExtensionNegotiationRequest {
            schema: EXTENSION_NEGOTIATION_SCHEMA.into(),
            protocol_versions: vec![EXTENSION_CONTRACT_VERSION.into()],
            transport: "stdio".into(),
            requested_capabilities: vec!["crm.customer.read".into()],
        })
        .unwrap(),
    );
    assert!(
        dispatcher
            .handle(TransportKind::Stdio, negotiation)
            .await
            .accepted
    );

    let invocation_id = Uuid::new_v4();
    assert!(
        dispatcher
            .handle(
                TransportKind::Stdio,
                request(
                    ExtensionLifecycleMethod::Invoke,
                    Some(invocation_id),
                    json!({"schema": "hsm.extension.invocation.v1"}),
                ),
            )
            .await
            .accepted
    );
    assert!(
        dispatcher
            .handle(
                TransportKind::Stdio,
                request(
                    ExtensionLifecycleMethod::Suspend,
                    Some(invocation_id),
                    Value::Null
                ),
            )
            .await
            .accepted
    );
    assert!(
        dispatcher
            .handle(
                TransportKind::Stdio,
                request(
                    ExtensionLifecycleMethod::Resume,
                    Some(invocation_id),
                    Value::Null
                ),
            )
            .await
            .accepted
    );
    assert!(
        dispatcher
            .handle(
                TransportKind::Stdio,
                request(
                    ExtensionLifecycleMethod::Cancel,
                    Some(invocation_id),
                    Value::Null
                ),
            )
            .await
            .accepted
    );
    assert_eq!(
        host.calls.lock().unwrap().as_slice(),
        ["negotiate", "invoke", "cancel"]
    );
}

#[tokio::test]
async fn cancellation_can_interrupt_an_in_flight_host_dispatch() {
    let host = BlockingHost::default();
    let dispatcher = ExtensionLifecycleDispatcher::new(host.clone());
    let negotiation = request(
        ExtensionLifecycleMethod::Negotiate,
        None,
        serde_json::to_value(ExtensionNegotiationRequest {
            schema: EXTENSION_NEGOTIATION_SCHEMA.into(),
            protocol_versions: vec![EXTENSION_CONTRACT_VERSION.into()],
            transport: "http".into(),
            requested_capabilities: vec!["crm.customer.read".into()],
        })
        .unwrap(),
    );
    assert!(
        dispatcher
            .handle(TransportKind::Http, negotiation)
            .await
            .accepted
    );
    let invocation_id = Uuid::new_v4();
    let invoke_dispatcher = dispatcher.clone();
    let invoke = tokio::spawn(async move {
        invoke_dispatcher
            .handle(
                TransportKind::Http,
                request(
                    ExtensionLifecycleMethod::Invoke,
                    Some(invocation_id),
                    Value::Null,
                ),
            )
            .await
    });
    host.started.notified().await;
    let cancelled = dispatcher
        .handle(
            TransportKind::Http,
            request(
                ExtensionLifecycleMethod::Cancel,
                Some(invocation_id),
                Value::Null,
            ),
        )
        .await;
    assert!(cancelled.accepted, "{cancelled:?}");
    assert_eq!(*host.cancel_calls.lock().unwrap(), 1);
    assert!(!invoke.await.unwrap().accepted);
}

#[test]
fn stdio_is_one_bounded_json_lifecycle_envelope_per_line() {
    let response = ExtensionLifecycleResponse {
        schema: EXTENSION_LIFECYCLE_SCHEMA.into(),
        request_id: Uuid::new_v4(),
        method: ExtensionLifecycleMethod::Health,
        accepted: true,
        terminal: false,
        invocation_id: None,
        payload: json!({"status": "healthy"}),
        error: None,
    };
    let encoded = encode_stdio_frame(&response).expect("encode stdio frame");
    assert!(encoded.ends_with('\n'));
    assert_eq!(encoded.matches('\n').count(), 1);
    assert_eq!(
        decode_stdio_frame(&encoded).expect("decode stdio frame"),
        response
    );
    assert!(decode_stdio_frame(&format!("{}{}", encoded, encoded)).is_err());
}

#[tokio::test]
async fn malformed_stdio_frames_return_valid_typed_rejections() {
    let host = RecordingHost::default();
    let (mut client, server) = tokio::io::duplex(64 * 1024);
    let server_task = tokio::spawn(run_stdio_transport(server, host));
    client.write_all(b"not-json\n").await.unwrap();
    let mut reader = BufReader::new(client);
    let mut response = String::new();
    reader.read_line(&mut response).await.unwrap();
    let response =
        decode_stdio_frame(&response).expect("malformed frame still gets a valid envelope");
    assert!(!response.accepted);
    assert_eq!(response.method, ExtensionLifecycleMethod::Initialize);
    assert_eq!(response.error.unwrap()["code"], "stdio.invalid_json");
    drop(reader);
    server_task.await.unwrap().unwrap();
}

#[tokio::test]
async fn oversized_stdio_frame_is_bounded_rejected_and_the_session_recovers() {
    let host = RecordingHost::default();
    let (mut client, server) = tokio::io::duplex(MAX_LIFECYCLE_FRAME_BYTES * 2);
    let server_task = tokio::spawn(run_stdio_transport(server, host.clone()));
    client
        .write_all(&vec![b'x'; MAX_LIFECYCLE_FRAME_BYTES + 1])
        .await
        .unwrap();
    client.write_all(b"\n").await.unwrap();
    let mut reader = BufReader::new(client);
    let mut response = String::new();
    reader.read_line(&mut response).await.unwrap();
    let response = decode_stdio_frame(&response).unwrap();
    assert_eq!(response.error.unwrap()["code"], "stdio.frame_too_large");
    assert!(host.calls.lock().unwrap().is_empty());

    let health = request(ExtensionLifecycleMethod::Health, None, Value::Null);
    reader
        .get_mut()
        .write_all(format!("{}\n", serde_json::to_string(&health).unwrap()).as_bytes())
        .await
        .unwrap();
    let mut response = String::new();
    reader.read_line(&mut response).await.unwrap();
    assert!(decode_stdio_frame(&response).unwrap().accepted);
    drop(reader);
    server_task.await.unwrap().unwrap();
}

#[tokio::test]
async fn http_codec_routes_the_same_envelope_and_preserves_typed_rejection() {
    let app = http_lifecycle_router(RecordingHost::default());
    let lifecycle = request(
        ExtensionLifecycleMethod::Invoke,
        Some(Uuid::new_v4()),
        json!({"schema": "hsm.extension.invocation.v1"}),
    );
    let response = app
        .oneshot(
            Request::post("/lifecycle")
                .header("content-type", "application/json")
                .header("x-hsm-extension-session-id", Uuid::new_v4().to_string())
                .body(Body::from(serde_json::to_vec(&lifecycle).unwrap()))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    let body = to_bytes(response.into_body(), 512 * 1024).await.unwrap();
    let response: ExtensionLifecycleResponse = serde_json::from_slice(&body).unwrap();
    assert!(!response.accepted);
    assert_eq!(response.error.unwrap()["code"], "negotiation.required");
}

fn approval_required_host_error() -> LifecycleHostError {
    LifecycleHostError::from(
        hyper_stigmergy::company_os::extension_host_dispatch::ExtensionDispatchError::Policy(
            hyper_stigmergy::company_os::extension_policy::ExtensionPolicyProjectionError::ApprovalRequired(
                hsm_api_contract::extension_policy::ExtensionPolicyApprovalRequired {
                    code: "approval_required".into(),
                    challenge_id: Uuid::nil(),
                    input_digest: format!("sha256:{}", "a".repeat(64)),
                    advice_digest: format!("sha256:{}", "b".repeat(64)),
                    expires_at: chrono::Utc::now(),
                },
            ),
        ),
    )
}

#[test]
fn approval_required_is_a_structured_transport_error() {
    let error = approval_required_host_error();
    assert_eq!(error.code, "approval_required");
    assert_eq!(
        error.message,
        "exact human approval is required before final authorization"
    );
    assert_eq!(error.details["code"], "approval_required");
    assert_eq!(error.details["challengeId"], Uuid::nil().to_string());
    assert!(error.details["inputDigest"]
        .as_str()
        .unwrap()
        .starts_with("sha256:"));
    assert!(error.details["adviceDigest"]
        .as_str()
        .unwrap()
        .starts_with("sha256:"));
}

async fn approval_required_response(
    dispatcher: &ExtensionLifecycleDispatcher<ApprovalRequiredHost>,
    transport: TransportKind,
) -> ExtensionLifecycleResponse {
    let negotiation = request(
        ExtensionLifecycleMethod::Negotiate,
        None,
        serde_json::to_value(ExtensionNegotiationRequest {
            schema: EXTENSION_NEGOTIATION_SCHEMA.into(),
            protocol_versions: vec![EXTENSION_CONTRACT_VERSION.into()],
            transport: match transport {
                TransportKind::Http => "http",
                TransportKind::WebSocket => "websocket",
                TransportKind::Stdio => "stdio",
            }
            .into(),
            requested_capabilities: vec!["crm.customer.read".into()],
        })
        .unwrap(),
    );
    assert!(dispatcher.handle(transport, negotiation).await.accepted);
    dispatcher
        .handle(
            transport,
            request(
                ExtensionLifecycleMethod::Invoke,
                Some(Uuid::new_v4()),
                json!({"schema": "hsm.extension.invocation.v1"}),
            ),
        )
        .await
}

#[tokio::test]
async fn approval_required_survives_http_websocket_and_stdio_envelopes() {
    for transport in [
        TransportKind::Http,
        TransportKind::WebSocket,
        TransportKind::Stdio,
    ] {
        let response = approval_required_response(
            &ExtensionLifecycleDispatcher::new(ApprovalRequiredHost),
            transport,
        )
        .await;
        assert!(!response.accepted);
        let error = response.error.as_ref().expect("typed approval refusal");
        assert_eq!(error["code"], "approval_required");
        assert_eq!(error["details"]["challengeId"], Uuid::nil().to_string());
        let encoded = serde_json::to_vec(&response).unwrap();
        let decoded: ExtensionLifecycleResponse = serde_json::from_slice(&encoded).unwrap();
        assert_eq!(decoded.error.unwrap()["code"], "approval_required");
    }
}

#[tokio::test]
async fn http_rejects_oversized_body_before_json_or_host_dispatch() {
    let host = RecordingHost::default();
    let app = http_lifecycle_router(host.clone());
    let response = app
        .oneshot(
            Request::post("/lifecycle")
                .header("content-type", "application/json")
                .header("x-hsm-extension-session-id", Uuid::new_v4().to_string())
                .body(Body::from(vec![b'{'; MAX_LIFECYCLE_FRAME_BYTES + 1]))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::PAYLOAD_TOO_LARGE);
    assert!(host.calls.lock().unwrap().is_empty());
}

#[tokio::test]
async fn http_negotiation_is_isolated_by_explicit_session_id() {
    let app = http_lifecycle_router(RecordingHost::default());
    let session_a = Uuid::new_v4().to_string();
    let session_b = Uuid::new_v4().to_string();
    let negotiation = request(
        ExtensionLifecycleMethod::Negotiate,
        None,
        serde_json::to_value(ExtensionNegotiationRequest {
            schema: EXTENSION_NEGOTIATION_SCHEMA.into(),
            protocol_versions: vec![EXTENSION_CONTRACT_VERSION.into()],
            transport: "http".into(),
            requested_capabilities: vec!["crm.customer.read".into()],
        })
        .unwrap(),
    );
    let response = app
        .clone()
        .oneshot(
            Request::post("/lifecycle")
                .header("content-type", "application/json")
                .header("x-hsm-extension-session-id", &session_a)
                .body(Body::from(serde_json::to_vec(&negotiation).unwrap()))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);

    let invocation = request(
        ExtensionLifecycleMethod::Invoke,
        Some(Uuid::new_v4()),
        json!({"schema": "hsm.extension.invocation.v1"}),
    );
    let response = app
        .clone()
        .oneshot(
            Request::post("/lifecycle")
                .header("content-type", "application/json")
                .header("x-hsm-extension-session-id", &session_b)
                .body(Body::from(serde_json::to_vec(&invocation).unwrap()))
                .unwrap(),
        )
        .await
        .unwrap();
    let body = to_bytes(response.into_body(), 512 * 1024).await.unwrap();
    let response: ExtensionLifecycleResponse = serde_json::from_slice(&body).unwrap();
    assert_eq!(response.error.unwrap()["code"], "negotiation.required");

    let response = app
        .oneshot(
            Request::post("/lifecycle")
                .header("content-type", "application/json")
                .header("x-hsm-extension-session-id", &session_a)
                .body(Body::from(serde_json::to_vec(&invocation).unwrap()))
                .unwrap(),
        )
        .await
        .unwrap();
    let body = to_bytes(response.into_body(), 512 * 1024).await.unwrap();
    let response: ExtensionLifecycleResponse = serde_json::from_slice(&body).unwrap();
    assert!(response.accepted);
}

#[tokio::test]
async fn stdio_codec_processes_multiple_envelopes_in_one_connection_session() {
    let host = RecordingHost::default();
    let (mut client, server) = tokio::io::duplex(64 * 1024);
    let server_task = tokio::spawn(run_stdio_transport(server, host));
    let negotiation = request(
        ExtensionLifecycleMethod::Negotiate,
        None,
        serde_json::to_value(ExtensionNegotiationRequest {
            schema: EXTENSION_NEGOTIATION_SCHEMA.into(),
            protocol_versions: vec![EXTENSION_CONTRACT_VERSION.into()],
            transport: "stdio".into(),
            requested_capabilities: vec!["crm.customer.read".into()],
        })
        .unwrap(),
    );
    client
        .write_all(format!("{}\n", serde_json::to_string(&negotiation).unwrap()).as_bytes())
        .await
        .unwrap();
    let mut reader = BufReader::new(client);
    let mut response = String::new();
    reader.read_line(&mut response).await.unwrap();
    let response: ExtensionLifecycleResponse = decode_stdio_frame(&response).unwrap();
    assert!(response.accepted);
    drop(reader);
    server_task.await.unwrap().unwrap();
}

#[tokio::test]
async fn stdio_runner_supports_separate_process_input_and_output() {
    let (mut input_writer, input_reader) = tokio::io::duplex(64 * 1024);
    let (output_writer, output_reader) = tokio::io::duplex(64 * 1024);
    let server = tokio::spawn(run_stdio_transport_io(
        input_reader,
        output_writer,
        RecordingHost::default(),
    ));
    let health = request(ExtensionLifecycleMethod::Health, None, Value::Null);
    input_writer
        .write_all(format!("{}\n", serde_json::to_string(&health).unwrap()).as_bytes())
        .await
        .unwrap();
    drop(input_writer);
    let mut output = BufReader::new(output_reader);
    let mut response = String::new();
    output.read_line(&mut response).await.unwrap();
    let response = decode_stdio_frame(&response).unwrap();
    assert!(response.accepted);
    server.await.unwrap().unwrap();
}

#[tokio::test]
async fn websocket_codec_requires_an_explicit_connection_session_id() {
    let app = websocket_lifecycle_router(RecordingHost::default());
    let response = app
        .oneshot(Request::get("/lifecycle/ws").body(Body::empty()).unwrap())
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::BAD_REQUEST);
}

#[tokio::test]
async fn websocket_codec_roundtrips_negotiation_in_one_connection_session() {
    use futures_util::{SinkExt, StreamExt};

    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let server = tokio::spawn(async move {
        axum::serve(
            listener,
            websocket_lifecycle_router(RecordingHost::default()),
        )
        .await
        .unwrap();
    });
    let mut upgrade = format!("ws://{address}/lifecycle/ws")
        .into_client_request()
        .unwrap();
    upgrade.headers_mut().insert(
        "x-hsm-extension-session-id",
        Uuid::new_v4().to_string().parse().unwrap(),
    );
    let (mut socket, _) = tokio_tungstenite::connect_async(upgrade).await.unwrap();
    let negotiation = request(
        ExtensionLifecycleMethod::Negotiate,
        None,
        serde_json::to_value(ExtensionNegotiationRequest {
            schema: EXTENSION_NEGOTIATION_SCHEMA.into(),
            protocol_versions: vec![EXTENSION_CONTRACT_VERSION.into()],
            transport: "websocket".into(),
            requested_capabilities: vec!["crm.customer.read".into()],
        })
        .unwrap(),
    );
    socket
        .send(Message::Text(serde_json::to_string(&negotiation).unwrap()))
        .await
        .unwrap();
    let response = socket.next().await.unwrap().unwrap().into_text().unwrap();
    let response: ExtensionLifecycleResponse = serde_json::from_str(&response).unwrap();
    assert!(response.accepted);
    socket.close(None).await.unwrap();
    server.abort();
}

#[tokio::test]
async fn websocket_rejects_oversized_frame_before_host_dispatch() {
    use futures_util::{SinkExt, StreamExt};

    let host = RecordingHost::default();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let server_host = host.clone();
    let server = tokio::spawn(async move {
        axum::serve(listener, websocket_lifecycle_router(server_host))
            .await
            .unwrap();
    });
    let mut upgrade = format!("ws://{address}/lifecycle/ws")
        .into_client_request()
        .unwrap();
    upgrade.headers_mut().insert(
        "x-hsm-extension-session-id",
        Uuid::new_v4().to_string().parse().unwrap(),
    );
    let (mut socket, _) = tokio_tungstenite::connect_async(upgrade).await.unwrap();
    socket
        .send(Message::Text("x".repeat(MAX_LIFECYCLE_FRAME_BYTES + 1)))
        .await
        .unwrap();
    let rejected = tokio::time::timeout(std::time::Duration::from_secs(2), socket.next())
        .await
        .expect("server closes an oversized websocket promptly");
    assert!(rejected.is_none() || rejected.is_some_and(|message| message.is_err()));
    assert!(host.calls.lock().unwrap().is_empty());
    server.abort();
}

#[tokio::test]
async fn websocket_rejects_oversized_fragmented_message_before_host_dispatch() {
    use futures_util::{SinkExt, StreamExt};
    use tokio_tungstenite::tungstenite::protocol::frame::{
        coding::{Data, OpCode},
        Frame,
    };

    let host = RecordingHost::default();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let server_host = host.clone();
    let server = tokio::spawn(async move {
        axum::serve(listener, websocket_lifecycle_router(server_host))
            .await
            .unwrap();
    });
    let mut upgrade = format!("ws://{address}/lifecycle/ws")
        .into_client_request()
        .unwrap();
    upgrade.headers_mut().insert(
        "x-hsm-extension-session-id",
        Uuid::new_v4().to_string().parse().unwrap(),
    );
    let (mut socket, _) = tokio_tungstenite::connect_async(upgrade).await.unwrap();
    socket
        .send(Message::Frame(Frame::message(
            vec![b'x'; MAX_LIFECYCLE_FRAME_BYTES / 2 + 1],
            OpCode::Data(Data::Text),
            false,
        )))
        .await
        .unwrap();
    socket
        .send(Message::Frame(Frame::message(
            vec![b'x'; MAX_LIFECYCLE_FRAME_BYTES / 2 + 1],
            OpCode::Data(Data::Continue),
            true,
        )))
        .await
        .unwrap();
    let rejected = tokio::time::timeout(std::time::Duration::from_secs(2), socket.next())
        .await
        .expect("server closes an oversized fragmented websocket promptly");
    assert!(rejected.is_none() || rejected.is_some_and(|message| message.is_err()));
    assert!(host.calls.lock().unwrap().is_empty());
    server.abort();
}

#[tokio::test]
async fn stale_sessions_expire_and_terminal_invocations_release_capacity() {
    let host = RecordingHost::default();
    let sessions = ExtensionLifecycleSessions::default();
    let dispatcher =
        ExtensionLifecycleDispatcher::with_sessions(host, sessions.clone(), "ttl-session");
    let negotiation = request(
        ExtensionLifecycleMethod::Negotiate,
        None,
        serde_json::to_value(ExtensionNegotiationRequest {
            schema: EXTENSION_NEGOTIATION_SCHEMA.into(),
            protocol_versions: vec![EXTENSION_CONTRACT_VERSION.into()],
            transport: "http".into(),
            requested_capabilities: vec!["crm.customer.read".into()],
        })
        .unwrap(),
    );
    assert!(
        dispatcher
            .handle(TransportKind::Http, negotiation)
            .await
            .accepted
    );
    let invocation_id = Uuid::new_v4();
    assert!(
        dispatcher
            .handle(
                TransportKind::Http,
                request(
                    ExtensionLifecycleMethod::Invoke,
                    Some(invocation_id),
                    Value::Null
                ),
            )
            .await
            .accepted
    );
    assert!(
        dispatcher
            .handle(
                TransportKind::Http,
                request(
                    ExtensionLifecycleMethod::Finalize,
                    Some(invocation_id),
                    Value::Null
                ),
            )
            .await
            .accepted
    );
    assert_eq!(sessions.invocation_count(), 0);

    sessions.prune_expired_at(Instant::now());
    assert_eq!(sessions.session_count(), 1);
    sessions.prune_expired_at(Instant::now() + LIFECYCLE_SESSION_TTL);
    assert_eq!(sessions.session_count(), 0);
    let expired = dispatcher
        .handle(
            TransportKind::Http,
            request(
                ExtensionLifecycleMethod::Invoke,
                Some(Uuid::new_v4()),
                Value::Null,
            ),
        )
        .await;
    assert_eq!(expired.error.unwrap()["code"], "negotiation.required");
}

#[tokio::test]
async fn active_invocations_survive_idle_ttl_and_remain_cancellable() {
    let host = RecordingHost::default();
    let sessions = ExtensionLifecycleSessions::default();
    let dispatcher = ExtensionLifecycleDispatcher::with_sessions(
        host.clone(),
        sessions.clone(),
        "active-ttl-session",
    );
    let negotiation = request(
        ExtensionLifecycleMethod::Negotiate,
        None,
        serde_json::to_value(ExtensionNegotiationRequest {
            schema: EXTENSION_NEGOTIATION_SCHEMA.into(),
            protocol_versions: vec![EXTENSION_CONTRACT_VERSION.into()],
            transport: "http".into(),
            requested_capabilities: vec!["crm.customer.read".into()],
        })
        .unwrap(),
    );
    assert!(
        dispatcher
            .handle(TransportKind::Http, negotiation)
            .await
            .accepted
    );
    let invocation_id = Uuid::new_v4();
    assert!(
        dispatcher
            .handle(
                TransportKind::Http,
                request(
                    ExtensionLifecycleMethod::Invoke,
                    Some(invocation_id),
                    Value::Null,
                ),
            )
            .await
            .accepted
    );

    sessions.prune_expired_at(Instant::now() + LIFECYCLE_SESSION_TTL);
    assert_eq!(sessions.session_count(), 1);
    assert_eq!(sessions.invocation_count(), 1);
    let cancelled = dispatcher
        .handle(
            TransportKind::Http,
            request(
                ExtensionLifecycleMethod::Cancel,
                Some(invocation_id),
                Value::Null,
            ),
        )
        .await;
    assert!(cancelled.accepted, "{cancelled:?}");
    assert_eq!(sessions.invocation_count(), 0);
    assert_eq!(host.calls.lock().unwrap().last(), Some(&"cancel"));

    // The cancelled id cannot run again in this session.
    let reused = dispatcher
        .handle(
            TransportKind::Http,
            request(
                ExtensionLifecycleMethod::Invoke,
                Some(invocation_id),
                Value::Null,
            ),
        )
        .await;
    assert_eq!(reused.error.unwrap()["code"], "invocation.duplicate");
    // Remembering that id must not keep an idle session alive.
    sessions.prune_expired_at(Instant::now() + LIFECYCLE_SESSION_TTL);
    assert_eq!(sessions.session_count(), 0);
}

#[tokio::test]
async fn company_os_router_exposes_tenant_scoped_lifecycle_path() {
    let company_id = Uuid::new_v4();
    let app = company_os_lifecycle_router().with_state(ConsoleState::new(PathBuf::new(), None));
    let response = app
        .oneshot(
            Request::post(format!(
                "/api/company/companies/{company_id}/extensions/lifecycle"
            ))
            .header("content-type", "application/json")
            .header("x-hsm-extension-session-id", Uuid::new_v4().to_string())
            .body(Body::from(
                serde_json::to_vec(&request(
                    ExtensionLifecycleMethod::Health,
                    None,
                    Value::Null,
                ))
                .unwrap(),
            ))
            .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::SERVICE_UNAVAILABLE);
}
