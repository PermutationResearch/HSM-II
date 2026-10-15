//! `GET /api/company/host-proof`: a client verifies the host holds the run
//! capability signing key before it sends any credential. The route answers
//! without a bearer (the client has not trusted the base yet) while every
//! other company route still refuses one.

use axum::body::Body;
use axum::http::{Request, StatusCode};
use company_os_run_capability::host_proof::{self, HostProof};
use std::path::PathBuf;
use tower::ServiceExt;

use hyper_stigmergy::console::{console_router, ConsoleState};

const TRANSPORT_TOKEN: &str = "host-proof-transport-token";
const SIGNING_KEY: [u8; 32] = *b"0123456789abcdef0123456789abcdef";

async fn get(path: &str) -> (StatusCode, Option<String>, serde_json::Value) {
    std::env::set_var("HSM_COMPANY_API_BEARER_TOKEN", TRANSPORT_TOKEN);
    std::env::set_var(
        "HSM_RUN_CAPABILITY_SIGNING_KEY",
        format!(
            "base64:{}",
            company_os_run_capability::encode_base64_key_material(&SIGNING_KEY)
                .trim_start_matches("base64:")
        ),
    );
    let app = console_router(ConsoleState::new(PathBuf::from("/tmp/hsm-test"), None));
    let resp = app
        .oneshot(Request::get(path).body(Body::empty()).unwrap())
        .await
        .unwrap();
    let status = resp.status();
    let cache = resp
        .headers()
        .get(axum::http::header::CACHE_CONTROL)
        .and_then(|v| v.to_str().ok())
        .map(str::to_owned);
    let bytes = axum::body::to_bytes(resp.into_body(), 64 * 1024)
        .await
        .unwrap();
    (
        status,
        cache,
        serde_json::from_slice(&bytes).unwrap_or(serde_json::Value::Null),
    )
}

#[tokio::test]
async fn host_proof_answers_without_a_bearer_and_verifies() {
    let nonce = [42u8; host_proof::NONCE_BYTES];
    let (status, cache, body) = get(&format!(
        "/api/company/host-proof?nonce={}",
        host_proof::encode_nonce(&nonce)
    ))
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(cache.as_deref(), Some("no-store"));
    let proof: HostProof = serde_json::from_value(body).expect("host proof body");
    let trusted = company_os_run_capability::verifying_key_from_signing_key(&SIGNING_KEY).unwrap();
    host_proof::verify(&trusted, &nonce, &proof, chrono::Utc::now().timestamp())
        .expect("the proof verifies under the host's run capability key");

    // The exemption is this route only.
    let (status, _, _) = get("/api/company/companies").await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
}

#[tokio::test]
async fn host_proof_refuses_a_malformed_nonce() {
    for query in ["nonce=short", "nonce=", ""] {
        let (status, _, body) = get(&format!("/api/company/host-proof?{query}")).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{query}: {body}");
    }
}
