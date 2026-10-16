use super::*;

use axum::http::Request;
use std::sync::Mutex as StdMutex;
use tower::ServiceExt as _;

const ROOT_KEY: &str = "sk-ant-root-company-key";

/// What the fake provider saw on its last request.
#[derive(Clone, Default)]
struct Seen {
    requests: Arc<StdMutex<Vec<(String, Option<String>, Option<String>)>>>,
}

/// A fake provider on loopback. Every response reports 7 input and 5 output
/// tokens, the way Anthropic and OpenAI report usage.
async fn fake_provider() -> (String, Seen) {
    let seen = Seen::default();
    let recorder = seen.clone();
    let app = Router::new().fallback(move |request: Request<Body>| {
        let recorder = recorder.clone();
        async move {
            let header = |name: &str| {
                request
                    .headers()
                    .get(name)
                    .and_then(|value| value.to_str().ok())
                    .map(str::to_owned)
            };
            recorder.requests.lock().unwrap().push((
                request.uri().path().to_owned(),
                header("x-api-key"),
                header("authorization"),
            ));
            Json(json!({
                "id": "msg_1",
                "usage": { "input_tokens": 7, "output_tokens": 5 }
            }))
        }
    });
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    (format!("http://{addr}"), seen)
}

fn issuer_for(base: &str) -> &'static SessionCredentialIssuer {
    let base = base.to_owned();
    Box::leak(Box::new(SessionCredentialIssuer::from_lookup(
        move |name| {
            name.starts_with("HSM_SESSION_GATEWAY_")
                .then(|| base.clone())
        },
    )))
}

fn issue(
    issuer: &SessionCredentialIssuer,
    run_id: Uuid,
    upstream: Upstream,
    ttl: Duration,
    budget: Option<u64>,
) -> IssuedSessionCredential {
    issuer.issue(
        Uuid::new_v4(),
        run_id,
        upstream,
        ROOT_KEY.to_owned(),
        ttl,
        budget,
        "http://127.0.0.1:3847",
    )
}

async fn call(
    issuer: &'static SessionCredentialIssuer,
    method: &str,
    path: &str,
    token: Option<&str>,
) -> (StatusCode, serde_json::Value) {
    let mut request = Request::builder()
        .method(method)
        .uri(path)
        .header("content-type", "application/json");
    if let Some(token) = token {
        request = request.header("x-api-key", token);
    }
    let response = router_with(issuer)
        .oneshot(request.body(Body::from("{\"model\":\"m\"}")).unwrap())
        .await
        .unwrap();
    let status = response.status();
    let bytes = axum::body::to_bytes(response.into_body(), 1 << 20)
        .await
        .unwrap();
    (
        status,
        serde_json::from_slice(&bytes).unwrap_or(json!(null)),
    )
}

const MESSAGES: &str = "/api/session-gateway/anthropic/v1/messages";

#[tokio::test]
async fn session_token_reaches_the_provider_only_as_the_root_key() {
    let (base, seen) = fake_provider().await;
    let issuer = issuer_for(&base);
    let credential = issue(
        issuer,
        Uuid::new_v4(),
        Upstream::Anthropic,
        Duration::from_secs(60),
        None,
    );

    assert!(credential.token.starts_with(TOKEN_PREFIX));
    assert_ne!(credential.token, ROOT_KEY);
    assert_eq!(
        credential.base_url,
        "http://127.0.0.1:3847/api/session-gateway/anthropic"
    );

    let (status, body) = call(issuer, "POST", MESSAGES, Some(&credential.token)).await;

    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["id"], "msg_1");
    let requests = seen.requests.lock().unwrap();
    assert_eq!(requests.len(), 1);
    assert_eq!(requests[0].0, "/v1/messages");
    assert_eq!(
        requests[0].1.as_deref(),
        Some(ROOT_KEY),
        "upstream gets the root key"
    );
    assert_eq!(requests[0].2, None, "the session token is not forwarded");
}

#[tokio::test]
async fn revoked_and_expired_tokens_are_refused_before_the_provider() {
    let (base, seen) = fake_provider().await;
    let issuer = issuer_for(&base);
    let run = Uuid::new_v4();
    let revoked = issue(
        issuer,
        run,
        Upstream::Anthropic,
        Duration::from_secs(60),
        None,
    );
    let expired = issue(
        issuer,
        Uuid::new_v4(),
        Upstream::Anthropic,
        Duration::ZERO,
        None,
    );

    assert_eq!(issuer.revoke_run(run), 1);

    for token in [&revoked.token, &expired.token] {
        let (status, body) = call(issuer, "POST", MESSAGES, Some(token)).await;
        assert_eq!(status, StatusCode::UNAUTHORIZED);
        assert_eq!(body["error"]["type"], "session_token_invalid_or_expired");
    }
    let (status, _) = call(issuer, "POST", MESSAGES, None).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    assert!(seen.requests.lock().unwrap().is_empty());
}

#[tokio::test]
async fn a_token_cannot_reach_another_upstream_or_path() {
    let (base, seen) = fake_provider().await;
    let issuer = issuer_for(&base);
    let credential = issue(
        issuer,
        Uuid::new_v4(),
        Upstream::Anthropic,
        Duration::from_secs(60),
        None,
    );

    let (status, _) = call(
        issuer,
        "POST",
        "/api/session-gateway/openrouter/v1/chat/completions",
        Some(&credential.token),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::UNAUTHORIZED,
        "x-api-key is not read for openrouter"
    );

    let mut request = Request::builder()
        .method("POST")
        .uri("/api/session-gateway/openrouter/v1/chat/completions")
        .header("authorization", format!("Bearer {}", credential.token));
    request = request.header("content-type", "application/json");
    let response = router_with(issuer)
        .oneshot(request.body(Body::from("{}")).unwrap())
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::FORBIDDEN);

    let (status, _) = call(
        issuer,
        "POST",
        "/api/session-gateway/anthropic/v1/files",
        Some(&credential.token),
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    assert!(seen.requests.lock().unwrap().is_empty());
}

#[tokio::test]
async fn a_spent_budget_stops_only_that_session() {
    let (base, _seen) = fake_provider().await;
    let issuer = issuer_for(&base);
    let limited = issue(
        issuer,
        Uuid::new_v4(),
        Upstream::Anthropic,
        Duration::from_secs(60),
        Some(10),
    );
    let other = issue(
        issuer,
        Uuid::new_v4(),
        Upstream::Anthropic,
        Duration::from_secs(60),
        Some(10),
    );

    let (first, _) = call(issuer, "POST", MESSAGES, Some(&limited.token)).await;
    assert_eq!(
        first,
        StatusCode::OK,
        "under budget before the first response"
    );

    let (second, body) = call(issuer, "POST", MESSAGES, Some(&limited.token)).await;
    assert_eq!(
        second,
        StatusCode::TOO_MANY_REQUESTS,
        "7 + 5 tokens spent a budget of 10"
    );
    assert_eq!(body["error"]["type"], "session_token_budget_spent");

    let (status, _) = call(issuer, "POST", MESSAGES, Some(&other.token)).await;
    assert_eq!(
        status,
        StatusCode::OK,
        "another session keeps its own budget"
    );
}

#[test]
fn usage_is_read_across_chunk_boundaries_and_cumulative_events() {
    let mut scan = UsageScan::default();
    scan.feed(b"event: message_start\ndata: {\"usage\":{\"input_tok");
    scan.feed(b"ens\": 12,\"output_tokens\":1}}\n\n");
    scan.feed(b"event: message_delta\ndata: {\"usage\":{\"output_tokens\":40}}\n\n");
    scan.feed(b"event: message_delta\ndata: {\"usage\":{\"output_tokens\":45}}\n\n");
    assert_eq!(scan.total(), 12 + 45);

    let mut openai = UsageScan::default();
    openai.feed(b"data: {\"usage\":{\"prompt_tokens\":20,\"completion_tokens\":8}}\n\n");
    assert_eq!(openai.total(), 28);
}

#[test]
fn ttl_is_capped() {
    let issuer = SessionCredentialIssuer::from_lookup(|_| None);
    let credential = issue(
        &issuer,
        Uuid::new_v4(),
        Upstream::Anthropic,
        Duration::from_secs(24 * 60 * 60),
        None,
    );
    assert_eq!(credential.expires_in, MAX_SESSION_TTL);
}
