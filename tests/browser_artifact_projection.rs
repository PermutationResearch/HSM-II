use axum::{
    body::{to_bytes, Body},
    extract::State,
    http::{Request, StatusCode},
    response::{IntoResponse, Response},
    routing::{any, post},
    Json, Router,
};
use hyper_stigmergy::tools::{
    BrowserClickTool, BrowserCloseTool, BrowserNavigateTool, BrowserScreenshotTool, Tool,
};
use serde_json::{json, Value};
use std::sync::{Arc, Mutex};
use tokio::net::TcpListener;

const SCREENSHOT_B64: &str = "aHNtLWZpeHR1cmUtc2NyZWVuc2hvdA==";

#[derive(Clone, Default)]
struct FakeBrowserState {
    close_fail: Arc<Mutex<bool>>,
    blob_requests: Arc<Mutex<Vec<Value>>>,
}

struct EnvGuard {
    values: Vec<(&'static str, Option<String>)>,
}

impl EnvGuard {
    fn set(values: &[(&'static str, &str)]) -> Self {
        let previous = values
            .iter()
            .map(|(key, value)| {
                let old = std::env::var(key).ok();
                std::env::set_var(key, value);
                (*key, old)
            })
            .collect();
        Self { values: previous }
    }

    fn remove(key: &'static str) -> Self {
        let old = std::env::var(key).ok();
        std::env::remove_var(key);
        Self {
            values: vec![(key, old)],
        }
    }
}

impl Drop for EnvGuard {
    fn drop(&mut self) {
        for (key, value) in &self.values {
            if let Some(value) = value {
                std::env::set_var(key, value);
            } else {
                std::env::remove_var(key);
            }
        }
    }
}

async fn fake_browser_http(
    State(state): State<FakeBrowserState>,
    request: Request<Body>,
) -> Response {
    let path = request.uri().path().to_string();
    let method = request.method().clone();
    let bytes = to_bytes(request.into_body(), 4 * 1024 * 1024)
        .await
        .expect("fake request body");
    let body = serde_json::from_slice::<Value>(&bytes).unwrap_or(Value::Null);

    if method == axum::http::Method::POST && path == "/v1/sessions" {
        return Json(json!({ "id": "fixture-session", "ws_url": "ws://fixture" })).into_response();
    }
    if method == axum::http::Method::POST && path.ends_with("/cdp") {
        return match body
            .get("method")
            .and_then(Value::as_str)
            .unwrap_or_default()
        {
            "Page.captureScreenshot" => Json(json!({ "data": SCREENSHOT_B64 })).into_response(),
            "Runtime.evaluate" => {
                let expression = body
                    .pointer("/params/expression")
                    .and_then(Value::as_str)
                    .unwrap_or_default();
                let value = if expression == "document.readyState" {
                    json!("complete")
                } else if expression == "document.title" {
                    json!("Fixture page")
                } else {
                    json!(true)
                };
                Json(json!({ "result": { "value": value } })).into_response()
            }
            _ => Json(json!({})).into_response(),
        };
    }
    if method == axum::http::Method::DELETE && path.starts_with("/v1/sessions/") {
        if *state.close_fail.lock().expect("close flag") {
            return (
                StatusCode::BAD_GATEWAY,
                Json(json!({ "error": "fixture close failure" })),
            )
                .into_response();
        }
        return StatusCode::NO_CONTENT.into_response();
    }
    if method == axum::http::Method::POST && path == "/api/company/blob-store" {
        state
            .blob_requests
            .lock()
            .expect("blob requests")
            .push(body.clone());
        let encoded = body
            .get("body_base64")
            .and_then(Value::as_str)
            .unwrap_or_default();
        assert_eq!(
            encoded, SCREENSHOT_B64,
            "browser screenshot must reach the blob boundary byte-for-byte"
        );
        assert_eq!(
            body.get("company_id").and_then(Value::as_str),
            Some("00000000-0000-0000-0000-000000000001")
        );
        assert_eq!(
            body.get("task_id").and_then(Value::as_str),
            Some("00000000-0000-0000-0000-000000000002")
        );
        assert_eq!(
            body.get("run_id").and_then(Value::as_str),
            Some("00000000-0000-0000-0000-000000000003")
        );
        return Json(json!({
            "ok": true,
            "artifact_id": "00000000-0000-0000-0000-000000000004",
            "bytes": 24,
            "artifact_type": "browser_screenshot"
        }))
        .into_response();
    }
    (
        StatusCode::NOT_FOUND,
        Json(json!({ "error": "fixture route not found" })),
    )
        .into_response()
}

#[tokio::test]
async fn browser_artifact_projection_is_run_scoped_and_close_failures_are_visible() {
    let state = FakeBrowserState::default();
    let app = Router::new()
        .route("/v1/sessions", post(fake_browser_http))
        .route("/v1/sessions/:session_id/cdp", post(fake_browser_http))
        .route("/v1/sessions/:session_id", any(fake_browser_http))
        .route("/api/company/blob-store", post(fake_browser_http))
        .with_state(state.clone());
    let listener = TcpListener::bind("127.0.0.1:0")
        .await
        .expect("fixture listener");
    let address = listener.local_addr().expect("fixture address");
    let server =
        tokio::spawn(async move { axum::serve(listener, app).await.expect("fixture server") });
    let base = format!("http://{address}");
    let company_api_base = base.clone();
    let browserbase_api_base = format!("{base}/v1");
    let _env = EnvGuard::set(&[
        ("BROWSERBASE_API_KEY", "fixture-browserbase-key"),
        ("HSM_BROWSERBASE_API_BASE", browserbase_api_base.as_str()),
        ("HSM_COMPANY_API_BASE", company_api_base.as_str()),
        ("HSM_COMPANY_API_BEARER_TOKEN", "fixture-company-bearer"),
    ]);
    let _no_implicit_reuse = EnvGuard::remove("HSM_BROWSER_ALLOW_PROCESS_SESSION_REUSE");

    let navigate = BrowserNavigateTool::new()
        .execute(json!({ "url": "https://fixture.example/" }))
        .await;
    assert!(
        navigate.success,
        "navigation fixture failed: {:?}",
        navigate.error
    );
    let navigation: Value = serde_json::from_str(&navigate.result).expect("navigation JSON");
    let session_id = navigation
        .get("session_id")
        .and_then(Value::as_str)
        .expect("session id");

    let implicit_click = BrowserClickTool::new()
        .execute(json!({ "selector": "#button" }))
        .await;
    assert!(
        !implicit_click.success,
        "session reuse must be explicit for an isolated run"
    );

    let screenshot = BrowserScreenshotTool::new()
        .execute(json!({
            "session_id": session_id,
            "persist_artifact": true,
            "company_id": "00000000-0000-0000-0000-000000000001",
            "task_id": "00000000-0000-0000-0000-000000000002",
            "run_id": "00000000-0000-0000-0000-000000000003",
            "attempt_id": "attempt-fixture"
        }))
        .await;
    assert!(
        screenshot.success,
        "screenshot fixture failed: {:?}",
        screenshot.error
    );
    let metadata = screenshot.metadata.expect("screenshot metadata");
    assert_eq!(
        metadata
            .pointer("/artifact_projection/persisted")
            .and_then(Value::as_bool),
        Some(true)
    );
    assert_eq!(
        metadata
            .pointer("/artifact_projection/artifact_id")
            .and_then(Value::as_str),
        Some("00000000-0000-0000-0000-000000000004")
    );
    assert_eq!(state.blob_requests.lock().expect("blob requests").len(), 1);

    let close = BrowserCloseTool::new()
        .execute(json!({ "session_id": session_id }))
        .await;
    assert!(close.success, "close fixture failed: {:?}", close.error);
    *state.close_fail.lock().expect("close flag") = true;
    let close_failure = BrowserCloseTool::new()
        .execute(json!({ "session_id": session_id }))
        .await;
    assert!(!close_failure.success);
    assert!(close_failure
        .error
        .unwrap_or_default()
        .contains("fixture close failure"));

    server.abort();
}
