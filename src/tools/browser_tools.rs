//! Browser automation tools via Browserbase or Cloudflare Browser Run (Kitesurf)
//!
//! Full browser automation: navigation, clicking, form filling, screenshots,
//! waits, session management, and structured JSON for reliable agent loops.
//!
//! **Session flow (Hermes-style):** `browser_navigate` creates or reuses a session and returns
//! `session_id` in metadata and JSON. Company OS callers pass it explicitly so
//! sessions cannot bleed across concurrent runs. Legacy process-wide reuse is
//! available only with `HSM_BROWSER_ALLOW_PROCESS_SESSION_REUSE=1`.

use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

use anyhow::{anyhow, Result};
use base64::Engine as _;
use futures_util::{SinkExt, StreamExt};
use reqwest::Client;
use serde::Deserialize;
use serde_json::Value;
use sha2::{Digest, Sha256};
use tokio::net::TcpStream;
use tokio::sync::Mutex as AsyncMutex;
use tokio_tungstenite::{
    connect_async,
    tungstenite::{client::IntoClientRequest, http::header::AUTHORIZATION, Message},
    MaybeTlsStream, WebSocketStream,
};
use tracing::{error, info};

use super::{object_schema, Tool, ToolOutput};
use crate::tools::security::validate_outbound_url;

// ── Last session (reuse when models omit session_id) ───────────────────────

static LAST_BROWSER_SESSION: OnceLock<Mutex<Option<String>>> = OnceLock::new();

fn last_session_cell() -> &'static Mutex<Option<String>> {
    LAST_BROWSER_SESSION.get_or_init(|| Mutex::new(None))
}

fn remember_browser_session(id: impl Into<String>) {
    let id = id.into();
    if let Ok(mut g) = last_session_cell().lock() {
        *g = Some(id);
    }
}

fn take_browser_session_if_matches(session_id: &str) {
    if let Ok(mut g) = last_session_cell().lock() {
        if g.as_deref() == Some(session_id) {
            *g = None;
        }
    }
}

fn resolve_browser_session(params: &Value) -> Result<String, ToolOutput> {
    let from_param = params
        .get("session_id")
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty());
    if let Some(s) = from_param {
        return Ok(s.to_string());
    }
    if std::env::var("HSM_BROWSER_ALLOW_PROCESS_SESSION_REUSE")
        .ok()
        .as_deref()
        == Some("1")
    {
        if let Ok(g) = last_session_cell().lock() {
            if let Some(ref id) = *g {
                return Ok(id.clone());
            }
        }
    }
    Err(ToolOutput::error(
        "session_id is required; use the id returned by browser_navigate for this run",
    ))
}

fn require_explicit_browser_session(params: &Value) -> Result<String, ToolOutput> {
    params
        .get("session_id")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|session_id| !session_id.is_empty())
        .map(str::to_string)
        .ok_or_else(|| {
            ToolOutput::error(
                "session_id is required; use the id returned by browser_navigate for this run",
            )
        })
}

/// Browserbase wraps CDP; unwrap nested `result.value` shapes.
fn bb_eval_return_value(response: &Value) -> Option<Value> {
    response
        .pointer("/result/value")
        .cloned()
        .or_else(|| response.pointer("/result/result/value").cloned())
}

fn bb_screenshot_data(response: &Value) -> Option<String> {
    response
        .get("data")
        .and_then(|d| d.as_str())
        .map(|s| s.to_string())
        .or_else(|| {
            response
                .pointer("/result/data")
                .and_then(|d| d.as_str())
                .map(|s| s.to_string())
        })
        .or_else(|| {
            response
                .pointer("/result/result/data")
                .and_then(|d| d.as_str())
                .map(|s| s.to_string())
        })
}

async fn wait_document_ready(client: &BrowserClient, session_id: &str, max_wait: Duration) {
    let deadline = Instant::now() + max_wait;
    while Instant::now() < deadline {
        let Ok(resp) = client
            .execute_cdp(
                session_id,
                "Runtime.evaluate",
                serde_json::json!({
                    "expression": "document.readyState",
                    "returnByValue": true,
                }),
            )
            .await
        else {
            tokio::time::sleep(Duration::from_millis(120)).await;
            continue;
        };
        let ready = bb_eval_return_value(&resp)
            .and_then(|v| v.as_str().map(|s| s == "complete"))
            .unwrap_or(false);
        if ready {
            break;
        }
        tokio::time::sleep(Duration::from_millis(120)).await;
    }
}

fn json_string_for_js(s: &str) -> String {
    serde_json::to_string(s).unwrap_or_else(|_| "\"\"".to_string())
}

const MAX_BROWSER_ARTIFACT_BYTES: usize = 16 * 1024 * 1024;
const MAX_BROWSER_ARTIFACT_RESPONSE_BYTES: usize = 64 * 1024;

fn browser_bool(params: &Value, key: &str) -> bool {
    params
        .get(key)
        .and_then(|value| {
            value.as_bool().or_else(|| {
                value.as_str().map(|text| {
                    matches!(
                        text.trim().to_ascii_lowercase().as_str(),
                        "1" | "true" | "yes" | "on"
                    )
                })
            })
        })
        .unwrap_or(false)
}

/// Project a bounded browser payload into the governed Company OS blob index.
///
/// Browser tools remain usable without a Company OS runtime for compatibility,
/// but an explicit `persist_artifact=true` request is fail-closed: a screenshot
/// or extracted page body is not reported as durable until the authenticated
/// blob-store route accepts it and returns its indexed artifact identity.
async fn persist_browser_artifact(
    params: &Value,
    session_id: &str,
    artifact_type: &str,
    content_type: &str,
    body: Option<&str>,
    body_base64: Option<&str>,
) -> Result<Value, String> {
    if !browser_bool(params, "persist_artifact") {
        return Ok(serde_json::json!({ "requested": false }));
    }

    let company_id =
        crate::tools::company_os_tools::resolve_company_id_param(params).ok_or_else(|| {
            "persist_artifact=true requires company_id or a bound Company OS scope".to_string()
        })?;
    let (payload, bytes) = if let Some(encoded) = body_base64 {
        let decoded = base64::engine::general_purpose::STANDARD
            .decode(encoded)
            .map_err(|error| format!("browser artifact screenshot base64 is invalid: {error}"))?;
        (
            serde_json::json!({ "body": "", "body_base64": encoded }),
            decoded,
        )
    } else {
        let text = body.unwrap_or_default();
        (
            serde_json::json!({ "body": text }),
            text.as_bytes().to_vec(),
        )
    };
    if bytes.len() > MAX_BROWSER_ARTIFACT_BYTES {
        return Err(format!(
            "browser artifact exceeds {MAX_BROWSER_ARTIFACT_BYTES} bytes"
        ));
    }
    let digest = format!("sha256:{:x}", Sha256::digest(&bytes));
    let base = crate::tools::company_os_tools::company_api_base();
    let request = serde_json::json!({
        "company_id": company_id,
        "task_id": params.get("task_id").cloned().unwrap_or(Value::Null),
        "run_id": params.get("run_id").cloned().unwrap_or(Value::Null),
        "trace_id": params.get("trace_id").cloned().unwrap_or(Value::Null),
        "attempt_id": params.get("attempt_id").cloned().unwrap_or(Value::Null),
        "label": params.get("artifact_label").cloned().unwrap_or_else(|| Value::String(artifact_type.to_string())),
        "artifact_type": artifact_type,
        "content_type": content_type,
        "metadata": {
            "source_tool": format!("browser_{artifact_type}"),
            "browser_session_id": session_id,
            "content_sha256": digest,
            "bytes": bytes.len(),
            "attempt_id": params.get("attempt_id").cloned().unwrap_or(Value::Null),
        },
        "persisted_by": "hsm_browser_tool_bridge",
        "payload": payload,
    });
    let payload_object = request
        .get("payload")
        .and_then(Value::as_object)
        .cloned()
        .ok_or_else(|| "browser artifact payload construction failed".to_string())?;
    let mut request_object = request
        .as_object()
        .cloned()
        .ok_or_else(|| "browser artifact request construction failed".to_string())?;
    request_object.remove("payload");
    request_object.extend(payload_object);

    let client = Client::builder()
        .timeout(Duration::from_secs(45))
        .build()
        .map_err(|error| format!("browser artifact client: {error}"))?;
    let response = crate::tools::company_os_tools::apply_company_bearer(
        client
            .post(format!("{base}/api/company/blob-store"))
            .json(&Value::Object(request_object)),
    )
    .send()
    .await
    .map_err(|error| format!("browser artifact upload: {error}"))?;
    let status = response.status();
    let text = response
        .text()
        .await
        .map_err(|error| format!("browser artifact response: {error}"))?;
    let bounded = if text.len() > MAX_BROWSER_ARTIFACT_RESPONSE_BYTES {
        format!(
            "{}\n[truncated]",
            &text[..MAX_BROWSER_ARTIFACT_RESPONSE_BYTES]
        )
    } else {
        text
    };
    let parsed = serde_json::from_str::<Value>(&bounded)
        .unwrap_or_else(|_| serde_json::json!({ "body": bounded }));
    if !status.is_success() {
        return Err(format!(
            "Company OS blob-store returned HTTP {}: {}",
            status.as_u16(),
            parsed
        ));
    }
    Ok(serde_json::json!({
        "requested": true,
        "persisted": true,
        "artifact_id": parsed.get("artifact_id").cloned().unwrap_or(Value::Null),
        "artifact_type": artifact_type,
        "bytes": bytes.len(),
        "content_sha256": digest,
        "response": parsed,
    }))
}

/// Browserbase API client
pub struct BrowserbaseClient {
    client: Client,
    api_key: String,
    base_url: String,
}

type KitesurfSocket = AsyncMutex<WebSocketStream<MaybeTlsStream<TcpStream>>>;
static KITESURF_SESSIONS: OnceLock<Mutex<HashMap<String, Arc<KitesurfSocket>>>> = OnceLock::new();
static KITESURF_CDP_ID: AtomicU64 = AtomicU64::new(1);

fn kitesurf_sessions() -> &'static Mutex<HashMap<String, Arc<KitesurfSocket>>> {
    KITESURF_SESSIONS.get_or_init(|| Mutex::new(HashMap::new()))
}

#[derive(Clone)]
struct KitesurfClient {
    endpoint: String,
    token: String,
}

enum BrowserClient {
    Browserbase(BrowserbaseClient),
    Kitesurf(KitesurfClient),
}

/// Provider-neutral handle returned when a worker acquires its browser resource.
/// The handle is an opaque session key; provider credentials stay in server env.
#[derive(Debug, Clone)]
pub struct BrowserResource {
    pub provider: String,
    pub session_handle: String,
    pub capability_profile: Value,
}

impl BrowserClient {
    fn configured() -> Option<Self> {
        let provider = std::env::var("HSM_BROWSER_PROVIDER").unwrap_or_default();
        let provider = match provider.trim().to_ascii_lowercase().as_str() {
            "" | "browserbase" => "browserbase",
            "kitesurf" => "cloudflare_kitesurf",
            _ => return None,
        };
        Self::for_provider(provider)
    }

    fn for_provider(provider: &str) -> Option<Self> {
        match provider {
            "cloudflare_kitesurf" => {
                let token = std::env::var("CLOUDFLARE_API_TOKEN")
                    .ok()
                    .filter(|s| !s.trim().is_empty())?;
                let account = std::env::var("CLOUDFLARE_ACCOUNT_ID")
                    .ok()
                    .filter(|s| !s.trim().is_empty())?;
                if !account
                    .chars()
                    .all(|ch| ch.is_ascii_alphanumeric() || ch == '-')
                {
                    return None;
                }
                let endpoint = format!(
                    "wss://api.cloudflare.com/client/v4/accounts/{account}/browser-run/devtools/browser?browser=kitesurf"
                );
                Some(Self::Kitesurf(KitesurfClient { endpoint, token }))
            }
            "browserbase" => std::env::var("BROWSERBASE_API_KEY")
                .ok()
                .map(|key| Self::Browserbase(BrowserbaseClient::new(key))),
            _ => None,
        }
    }

    async fn create_session(&self) -> Result<BrowserSession> {
        match self {
            Self::Browserbase(client) => client.create_session().await,
            Self::Kitesurf(client) => client.create_session().await,
        }
    }

    async fn execute_cdp(&self, session_id: &str, method: &str, params: Value) -> Result<Value> {
        match self {
            Self::Browserbase(client) => client.execute_cdp(session_id, method, params).await,
            Self::Kitesurf(client) => client.execute_cdp(session_id, method, params).await,
        }
    }

    async fn close_session(&self, session_id: &str) -> Result<()> {
        match self {
            Self::Browserbase(client) => client.close_session(session_id).await,
            Self::Kitesurf(client) => client.close_session(session_id).await,
        }
    }

    fn provider_name(&self) -> &'static str {
        match self {
            Self::Browserbase(_) => "browserbase",
            Self::Kitesurf(_) => "cloudflare_kitesurf",
        }
    }
}

impl KitesurfClient {
    async fn create_session(&self) -> Result<BrowserSession> {
        let mut request = self.endpoint.clone().into_client_request()?;
        let auth = format!("Bearer {}", self.token)
            .parse()
            .map_err(|_| anyhow!("invalid Cloudflare authorization header"))?;
        request.headers_mut().insert(AUTHORIZATION, auth);
        let (socket, _) = tokio::time::timeout(Duration::from_secs(20), connect_async(request))
            .await
            .map_err(|_| anyhow!("Cloudflare Kitesurf CDP connection timed out"))?
            .map_err(|_| anyhow!("Cloudflare Kitesurf CDP connection failed"))?;
        let session_id = format!("kitesurf:{}", uuid::Uuid::new_v4());
        let sessions = kitesurf_sessions();
        sessions
            .lock()
            .map_err(|_| anyhow!("Kitesurf session registry unavailable"))?
            .insert(session_id.clone(), Arc::new(AsyncMutex::new(socket)));
        Ok(BrowserSession {
            id: session_id,
            ws_url: self.endpoint.clone(),
        })
    }

    async fn execute_cdp(&self, session_id: &str, method: &str, params: Value) -> Result<Value> {
        let socket = kitesurf_sessions()
            .lock()
            .map_err(|_| anyhow!("Kitesurf session registry unavailable"))?
            .get(session_id)
            .cloned()
            .ok_or_else(|| anyhow!("unknown or expired Kitesurf session"))?;
        let mut socket = socket.lock().await;
        let id = KITESURF_CDP_ID.fetch_add(1, Ordering::Relaxed);
        let request = serde_json::json!({ "id": id, "method": method, "params": params });
        tokio::time::timeout(
            Duration::from_secs(15),
            socket.send(Message::Text(request.to_string())),
        )
        .await
        .map_err(|_| anyhow!("Kitesurf CDP send timed out"))?
        .map_err(|_| anyhow!("Kitesurf CDP send failed"))?;
        loop {
            let message = tokio::time::timeout(Duration::from_secs(45), socket.next())
                .await
                .map_err(|_| anyhow!("Kitesurf CDP command timed out"))?
                .ok_or_else(|| anyhow!("Kitesurf CDP connection closed"))?
                .map_err(|_| anyhow!("Kitesurf CDP receive failed"))?;
            let text = match message {
                Message::Text(text) => text,
                Message::Close(_) => return Err(anyhow!("Kitesurf CDP connection closed")),
                _ => continue,
            };
            let response: Value = serde_json::from_str(&text)
                .map_err(|_| anyhow!("Kitesurf returned invalid CDP JSON"))?;
            if response.get("id").and_then(Value::as_u64) != Some(id) {
                continue;
            }
            if let Some(error) = response.get("error") {
                return Err(anyhow!(
                    "Kitesurf CDP command failed: {}",
                    error
                        .get("message")
                        .and_then(Value::as_str)
                        .unwrap_or("provider error")
                ));
            }
            return Ok(response);
        }
    }

    async fn close_session(&self, session_id: &str) -> Result<()> {
        let Some(id) = session_id.strip_prefix("kitesurf:") else {
            return Err(anyhow!("invalid Kitesurf session handle"));
        };
        uuid::Uuid::parse_str(id).map_err(|_| anyhow!("invalid Kitesurf session handle"))?;
        let socket = kitesurf_sessions()
            .lock()
            .map_err(|_| anyhow!("Kitesurf session registry unavailable"))?
            .get(session_id)
            .cloned();
        let Some(socket) = socket else {
            // A validated persisted handle with no process-local socket means
            // the prior host process has already dropped the ephemeral CDP
            // connection, or this exact handle was successfully closed before.
            return Ok(());
        };
        socket
            .lock()
            .await
            .close(None)
            .await
            .map_err(|_| anyhow!("Kitesurf CDP socket close failed"))?;
        kitesurf_sessions()
            .lock()
            .map_err(|_| anyhow!("Kitesurf session registry unavailable"))?
            .remove(session_id);
        Ok(())
    }
}

/// Capabilities Kitesurf cannot provide. A caller may explicitly opt into
/// Browserbase fallback with HSM_BROWSER_KITESURF_FALLBACK=browserbase.
fn kitesurf_incompatibility(params: &Value) -> Option<&'static str> {
    for (key, label) in [
        ("video", "video capture"),
        ("webgl", "WebGL"),
        ("bot_challenge", "bot-challenge TLS handshakes"),
        (
            "long_lived_authenticated_state",
            "long-lived authenticated state",
        ),
    ] {
        let required_alias = match key {
            "video" => "requires_video",
            "webgl" => "requires_webgl",
            "bot_challenge" => "requires_bot_challenge",
            _ => "requires_long_lived_authenticated_state",
        };
        if browser_bool(params, key)
            || browser_bool(params, required_alias)
            || params
                .pointer(&format!("/browser_capabilities/{key}"))
                .and_then(Value::as_bool)
                .unwrap_or(false)
            || params
                .pointer(&format!("/browser_capability_profile/{key}"))
                .and_then(Value::as_bool)
                .unwrap_or(false)
        {
            return Some(label);
        }
    }
    None
}

fn configured_browser_client(params: &Value) -> Option<BrowserClient> {
    if let Some(provider) = params
        .get("__lease_browser_provider")
        .and_then(Value::as_str)
    {
        return BrowserClient::for_provider(provider);
    }
    if let Some(session_id) = params.get("session_id").and_then(Value::as_str) {
        if !session_id.starts_with("kitesurf:") {
            return std::env::var("BROWSERBASE_API_KEY")
                .ok()
                .map(|key| BrowserClient::Browserbase(BrowserbaseClient::new(key)));
        }
    }
    let mut client = BrowserClient::configured()?;
    if matches!(client, BrowserClient::Kitesurf(_))
        && kitesurf_incompatibility(params).is_some()
        && std::env::var("HSM_BROWSER_KITESURF_FALLBACK")
            .ok()
            .as_deref()
            == Some("browserbase")
    {
        client = BrowserClient::Browserbase(BrowserbaseClient::new(
            std::env::var("BROWSERBASE_API_KEY").ok()?,
        ));
    }
    Some(client)
}

async fn bind_active_worker_browser(mut params: Value) -> Result<Value, String> {
    let Some(context) = crate::company_os::worker_environment_lease::current_context() else {
        if let Some(object) = params.as_object_mut() {
            object.remove("__lease_browser_provider");
        }
        return Ok(params);
    };
    context.validate_active().await?;
    let lease_id = context
        .owner
        .lease_id
        .ok_or_else(|| "worker environment lease id is required".to_string())?;
    let mut tx = company_os_core::database::begin_tenant_transaction(
        &context.pool,
        context.owner.company_id,
    )
    .await
    .map_err(|error| format!("browser lease binding transaction failed: {error}"))?;
    let attached = sqlx::query_as::<_, (Option<String>, Option<String>)>(
        r#"SELECT browser_provider, browser_ref_envelope
             FROM public.company_worker_environment_leases
            WHERE lease_id=$1 AND company_id=$2 AND company_agent_id=$3
              AND task_id=$4 AND run_id=$5 AND dispatch_generation=$6
              AND state='active'"#,
    )
    .bind(lease_id)
    .bind(context.owner.company_id)
    .bind(context.owner.company_agent_id)
    .bind(context.owner.task_id)
    .bind(context.owner.run_id)
    .bind(context.owner.dispatch_generation)
    .fetch_optional(&mut *tx)
    .await
    .map_err(|error| format!("browser lease binding lookup failed: {error}"))?
    .ok_or_else(|| "active browser resource is not attached to this exact lease".to_string())?;
    tx.commit()
        .await
        .map_err(|error| format!("browser lease binding commit failed: {error}"))?;
    let (provider, envelope) = attached;
    let provider = provider.ok_or_else(|| "active lease has no browser provider".to_string())?;
    let envelope = envelope.ok_or_else(|| "active lease has no browser handle".to_string())?;
    let aad = format!(
        "worker-environment-lease:{}:{}:browser",
        context.owner.company_id, lease_id
    );
    let handle = crate::company_os::decrypt_company_secret_stored_for(&aad, &envelope)?;
    if provider == "cloudflare_kitesurf" {
        if let Some(capability) = kitesurf_incompatibility(&params) {
            return Err(format!(
                "the active Kitesurf lease does not support {capability}; use a new lease with an explicitly configured compatible browser provider"
            ));
        }
    }
    if let Some(supplied) = params
        .get("session_id")
        .and_then(Value::as_str)
        .filter(|value| !value.trim().is_empty())
    {
        if supplied != handle {
            return Err("browser session_id does not match the active worker lease".to_string());
        }
    }
    let object = params
        .as_object_mut()
        .ok_or_else(|| "browser tool parameters must be a JSON object".to_string())?;
    object.insert("session_id".to_string(), Value::String(handle));
    object.insert(
        "__lease_browser_provider".to_string(),
        Value::String(provider),
    );
    Ok(params)
}

/// Acquire one provider session for a worker lease. Kitesurf's browser is
/// ephemeral and its WebSocket lifetime is the only supported close signal.
pub async fn acquire_browser_resource(params: &Value) -> Result<BrowserResource, String> {
    let mut client = BrowserClient::configured()
        .ok_or_else(|| "browser provider is not configured".to_string())?;
    if matches!(client, BrowserClient::Kitesurf(_)) {
        if let Some(capability) = kitesurf_incompatibility(params) {
            if std::env::var("HSM_BROWSER_KITESURF_FALLBACK")
                .ok()
                .as_deref()
                == Some("browserbase")
            {
                client = BrowserClient::for_provider("browserbase").ok_or_else(|| {
                    "Cloudflare Kitesurf does not support the requested capability and the configured Browserbase fallback is unavailable".to_string()
                })?;
            } else {
                return Err(format!(
                    "Cloudflare Kitesurf does not support {capability}; configure HSM_BROWSER_KITESURF_FALLBACK=browserbase and BROWSERBASE_API_KEY to use the compatible fallback"
                ));
            }
        }
    }
    let provider = client.provider_name().to_string();
    let session = client
        .create_session()
        .await
        .map_err(|error| format!("{provider} browser session creation failed: {error}"))?;
    let capability_profile = match provider.as_str() {
        "cloudflare_kitesurf" => serde_json::json!({
            "ephemeral": true,
            "long_lived_authenticated_state": false,
            "video": false,
            "webgl": false,
            "bot_challenge_tls": false,
        }),
        _ => serde_json::json!({ "provider": provider }),
    };
    Ok(BrowserResource {
        provider,
        session_handle: session.id,
        capability_profile,
    })
}

/// Release a browser resource attached to a worker lease. Kitesurf release
/// closes the CDP WebSocket; an absent valid ephemeral handle is already
/// released (including after host restart). Browserbase uses its session API.
pub async fn close_browser_resource(provider: &str, session_handle: &str) -> Result<(), String> {
    match provider {
        "cloudflare_kitesurf" => {
            let client = KitesurfClient {
                endpoint: String::new(),
                token: String::new(),
            };
            client
                .close_session(session_handle)
                .await
                .map_err(|error| error.to_string())
        }
        "browserbase" => {
            let key = std::env::var("BROWSERBASE_API_KEY")
                .map_err(|_| "Browserbase credentials are not configured".to_string())?;
            BrowserbaseClient::new(key)
                .close_session(session_handle)
                .await
                .map_err(|error| error.to_string())
        }
        _ => Err(format!("unsupported browser provider {provider}")),
    }
}

impl BrowserbaseClient {
    pub fn new(api_key: impl Into<String>) -> Self {
        Self {
            client: Client::builder()
                .timeout(std::time::Duration::from_secs(120))
                .build()
                .unwrap_or_else(|e| {
                    eprintln!("[HSM-II] BrowserbaseClient fallback client init: {}", e);
                    Client::new()
                }),
            api_key: api_key.into(),
            base_url: std::env::var("HSM_BROWSERBASE_API_BASE")
                .unwrap_or_else(|_| "https://www.browserbase.com/v1".to_string())
                .trim_end_matches('/')
                .to_string(),
        }
    }

    async fn create_session(&self) -> Result<BrowserSession> {
        let url = format!("{}/sessions", self.base_url);

        let mut body_map: serde_json::Map<String, Value> = serde_json::Map::new();
        body_map.insert(
            "projectId".to_string(),
            serde_json::to_value(std::env::var("BROWSERBASE_PROJECT_ID").ok())
                .unwrap_or(Value::Null),
        );

        let mut browser_settings = serde_json::Map::new();
        if std::env::var("BROWSERBASE_SOLVE_CAPTCHAS").ok().as_deref() == Some("1") {
            browser_settings.insert("solveCaptchas".to_string(), Value::Bool(true));
        }
        if let Ok(vp) = std::env::var("BROWSERBASE_VIEWPORT") {
            let parts: Vec<&str> = vp.split('x').collect();
            if parts.len() == 2 {
                let w: u32 = parts[0].parse().unwrap_or(1280);
                let h: u32 = parts[1].parse().unwrap_or(720);
                browser_settings.insert(
                    "viewport".to_string(),
                    serde_json::json!({ "width": w, "height": h }),
                );
            }
        }
        if !browser_settings.is_empty() {
            body_map.insert(
                "browserSettings".to_string(),
                Value::Object(browser_settings),
            );
        }

        let mut body = Value::Object(body_map);
        if let Ok(extra) = std::env::var("BROWSERBASE_SESSION_JSON") {
            if let Ok(v) = serde_json::from_str::<Value>(&extra) {
                if let (Some(bo), Some(eo)) = (body.as_object_mut(), v.as_object()) {
                    for (k, val) in eo {
                        if k == "browserSettings" {
                            if let (Some(lhs), Some(rhs)) = (
                                bo.get_mut("browserSettings")
                                    .and_then(|x| x.as_object_mut()),
                                val.as_object(),
                            ) {
                                for (ik, iv) in rhs {
                                    lhs.insert(ik.clone(), iv.clone());
                                }
                            } else {
                                bo.insert(k.clone(), val.clone());
                            }
                        } else {
                            bo.insert(k.clone(), val.clone());
                        }
                    }
                }
            }
        }

        let response = self
            .client
            .post(&url)
            .header("Authorization", format!("Bearer {}", self.api_key))
            .header("Content-Type", "application/json")
            .json(&body)
            .send()
            .await?;

        if !response.status().is_success() {
            let error_text = response.text().await.unwrap_or_default();
            return Err(anyhow!("Failed to create browser session: {}", error_text));
        }

        let session: BrowserSession = response.json().await?;
        Ok(session)
    }

    async fn execute_cdp(&self, session_id: &str, method: &str, params: Value) -> Result<Value> {
        let url = format!("{}/sessions/{}/cdp", self.base_url, session_id);

        let body = serde_json::json!({
            "method": method,
            "params": params,
        });

        let response = self
            .client
            .post(&url)
            .header("Authorization", format!("Bearer {}", self.api_key))
            .header("Content-Type", "application/json")
            .json(&body)
            .send()
            .await?;

        if !response.status().is_success() {
            let error_text = response.text().await.unwrap_or_default();
            return Err(anyhow!("CDP command failed: {}", error_text));
        }

        let result: Value = response.json().await?;
        Ok(result)
    }

    async fn close_session(&self, session_id: &str) -> Result<()> {
        let url = format!("{}/sessions/{}", self.base_url, session_id);

        let response = self
            .client
            .delete(&url)
            .header("Authorization", format!("Bearer {}", self.api_key))
            .send()
            .await?;

        // A session that is gone is closed. Cleanup can run twice, from two workers
        // or after a crash, and an error here would keep the lease pending forever.
        if !response.status().is_success() && response.status() != reqwest::StatusCode::NOT_FOUND {
            let error_text = response.text().await.unwrap_or_default();
            return Err(anyhow!("Failed to close browser session: {}", error_text));
        }

        Ok(())
    }
}

#[derive(Debug, Deserialize)]
#[allow(dead_code)]
struct BrowserSession {
    id: String,
    ws_url: String,
}

// ============================================================================
// Browser Navigate Tool
// ============================================================================

pub struct BrowserNavigateTool {}

impl BrowserNavigateTool {
    pub fn new() -> Self {
        Self {}
    }
}

#[async_trait::async_trait]
impl Tool for BrowserNavigateTool {
    fn name(&self) -> &str {
        "browser_navigate"
    }

    fn description(&self) -> &str {
        "Navigate to a URL using the configured browser provider. Supports Browserbase and Cloudflare Kitesurf; returns the provider and session_id."
    }

    fn parameters_schema(&self) -> Value {
        object_schema(vec![
            ("url", "The URL to navigate to", true),
            (
                "session_id",
                "Reuse an existing session from the configured provider (optional). Omit to create a new session.",
                false,
            ),
            (
                "wait_ms",
                "Max milliseconds to wait for document.readyState complete after navigation (default 30000)",
                false,
            ),
        ])
    }

    async fn execute(&self, params: Value) -> ToolOutput {
        let params = match bind_active_worker_browser(params).await {
            Ok(params) => params,
            Err(error) => return ToolOutput::error(error),
        };
        let url = params.get("url").and_then(|v| v.as_str()).unwrap_or("");

        if url.is_empty() {
            return ToolOutput::error("URL parameter is required");
        }
        let url = match validate_outbound_url(url) {
            Ok(u) => u,
            Err(e) => return ToolOutput::error(format!("Blocked by SSRF guard: {e}")),
        };
        let url = url.to_string();

        let Some(client) = configured_browser_client(&params) else {
            return ToolOutput::error(
                "browser provider is not configured; set HSM_BROWSER_PROVIDER=browserbase with BROWSERBASE_API_KEY, or HSM_BROWSER_PROVIDER=kitesurf with CLOUDFLARE_ACCOUNT_ID and CLOUDFLARE_API_TOKEN",
            );
        };
        if matches!(client, BrowserClient::Kitesurf(_)) {
            if let Some(capability) = kitesurf_incompatibility(&params) {
                return ToolOutput::error(format!(
                    "Cloudflare Kitesurf does not support {capability}; configure HSM_BROWSER_KITESURF_FALLBACK=browserbase and BROWSERBASE_API_KEY to use the compatible fallback"
                ));
            }
        }

        let session_id = if let Some(id) = params.get("session_id").and_then(|v| v.as_str()) {
            let t = id.trim();
            if t.is_empty() {
                match client.create_session().await {
                    Ok(session) => {
                        info!(provider = client.provider_name(), "Created browser session");
                        session.id
                    }
                    Err(e) => {
                        error!("Failed to create browser session: {}", e);
                        return ToolOutput::error(format!("Session creation failed: {}", e));
                    }
                }
            } else {
                t.to_string()
            }
        } else {
            match client.create_session().await {
                Ok(session) => {
                    info!(provider = client.provider_name(), "Created browser session");
                    session.id
                }
                Err(e) => {
                    error!("Failed to create browser session: {}", e);
                    return ToolOutput::error(format!("Session creation failed: {}", e));
                }
            }
        };

        let wait_ms = params
            .get("wait_ms")
            .and_then(|v| v.as_u64())
            .or_else(|| params.get("wait_ms").and_then(|v| v.as_str()?.parse().ok()))
            .unwrap_or(30_000)
            .clamp(1_000, 120_000);

        let result = client
            .execute_cdp(
                &session_id,
                "Page.navigate",
                serde_json::json!({
                    "url": url,
                }),
            )
            .await;

        match result {
            Ok(_) => {
                wait_document_ready(&client, &session_id, Duration::from_millis(wait_ms)).await;

                let title_result = client
                    .execute_cdp(
                        &session_id,
                        "Runtime.evaluate",
                        serde_json::json!({
                            "expression": "document.title",
                            "returnByValue": true,
                        }),
                    )
                    .await;

                let title = title_result
                    .ok()
                    .as_ref()
                    .and_then(bb_eval_return_value)
                    .and_then(|v| v.as_str().map(str::to_string))
                    .unwrap_or_else(|| "Unknown".to_string());

                remember_browser_session(&session_id);

                let payload = serde_json::json!({
                    "ok": true,
                    "session_id": session_id,
                    "provider": client.provider_name(),
                    "url": url,
                    "title": title,
                    "hint": "Reuse session_id for browser_click, browser_type, browser_get_text, browser_screenshot, browser_wait, browser_close — or omit session_id to use this session by default."
                });

                ToolOutput::success(payload.to_string()).with_metadata(serde_json::json!({
                    "session_id": session_id,
                    "provider": client.provider_name(),
                    "url": url,
                    "title": title,
                }))
            }
            Err(e) => {
                error!("Navigation failed: {}", e);
                ToolOutput::error(format!("Navigation failed: {}", e))
            }
        }
    }
}

impl Default for BrowserNavigateTool {
    fn default() -> Self {
        Self::new()
    }
}

// ============================================================================
// Browser Click Tool
// ============================================================================

pub struct BrowserClickTool {}

impl BrowserClickTool {
    pub fn new() -> Self {
        Self {}
    }
}

#[async_trait::async_trait]
impl Tool for BrowserClickTool {
    fn name(&self) -> &str {
        "browser_click"
    }

    fn description(&self) -> &str {
        "Click an element by CSS selector or visible text. session_id optional if browser_navigate ran in this process."
    }

    fn parameters_schema(&self) -> Value {
        object_schema(vec![
            (
                "session_id",
                "Browser session ID (optional if default session set)",
                false,
            ),
            ("selector", "CSS selector for the element", false),
            ("text", "Text to find and click (if no selector)", false),
        ])
    }

    async fn execute(&self, params: Value) -> ToolOutput {
        let params = match bind_active_worker_browser(params).await {
            Ok(params) => params,
            Err(error) => return ToolOutput::error(error),
        };
        let session_id = match resolve_browser_session(&params) {
            Ok(s) => s,
            Err(out) => return out,
        };

        let Some(client) = configured_browser_client(&params) else {
            return ToolOutput::error(
                "browser provider is not configured or session provider is unavailable",
            );
        };

        let js = if let Some(selector) = params.get("selector").and_then(|v| v.as_str()) {
            if selector.trim().is_empty() {
                return ToolOutput::error("selector must not be empty");
            }
            let q = json_string_for_js(selector);
            format!(
                "(function() {{
                    const el = document.querySelector({q});
                    if (!el) return {{success: false, error: 'Element not found'}};
                    el.click();
                    return {{success: true, element: el.tagName}};
                }})()",
                q = q
            )
        } else if let Some(text) = params.get("text").and_then(|v| v.as_str()) {
            if text.trim().is_empty() {
                return ToolOutput::error("text must not be empty");
            }
            let lit = json_string_for_js(text);
            format!(
                r#"(function() {{
                    const needle = {lit};
                    const snap = document.evaluate(
                        "//*[not(self::script)][not(self::style)][not(self::noscript)]",
                        document,
                        null,
                        XPathResult.ORDERED_NODE_SNAPSHOT_TYPE,
                        null
                    );
                    for (let i = 0; i < snap.snapshotLength; i++) {{
                        const el = snap.snapshotItem(i);
                        if (!el || !el.textContent) continue;
                        if (el.textContent.includes(needle)) {{
                            el.click();
                            return {{ success: true, element: el.tagName }};
                        }}
                    }}
                    return {{ success: false, error: 'Element with text not found' }};
                }})()"#,
                lit = lit
            )
        } else {
            return ToolOutput::error("Either selector or text parameter is required");
        };

        let result = client
            .execute_cdp(
                &session_id,
                "Runtime.evaluate",
                serde_json::json!({
                    "expression": js,
                    "returnByValue": true,
                }),
            )
            .await;

        match result {
            Ok(response) => {
                let result_value = bb_eval_return_value(&response).unwrap_or(Value::Null);

                let success = result_value
                    .get("success")
                    .and_then(|v| v.as_bool())
                    .unwrap_or(false);

                if success {
                    let element = result_value
                        .get("element")
                        .and_then(|v| v.as_str())
                        .unwrap_or("Unknown");
                    let out = serde_json::json!({
                        "ok": true,
                        "session_id": session_id,
                        "clicked": element
                    });
                    ToolOutput::success(out.to_string()).with_metadata(serde_json::json!({
                        "session_id": session_id,
                    }))
                } else {
                    let error = result_value
                        .get("error")
                        .and_then(|v| v.as_str())
                        .unwrap_or("Unknown error");
                    ToolOutput::error(format!("Click failed: {}", error))
                }
            }
            Err(e) => ToolOutput::error(format!("Click failed: {}", e)),
        }
    }
}

impl Default for BrowserClickTool {
    fn default() -> Self {
        Self::new()
    }
}

// ============================================================================
// Browser Type Tool (Fill Form)
// ============================================================================

pub struct BrowserTypeTool {}

impl BrowserTypeTool {
    pub fn new() -> Self {
        Self {}
    }
}

#[async_trait::async_trait]
impl Tool for BrowserTypeTool {
    fn name(&self) -> &str {
        "browser_type"
    }

    fn description(&self) -> &str {
        "Type into an input/textarea/select. session_id optional if a default session exists."
    }

    fn parameters_schema(&self) -> Value {
        object_schema(vec![
            (
                "session_id",
                "Browser session (optional if default session set)",
                false,
            ),
            ("selector", "CSS selector for input field", true),
            ("text", "Text to type", true),
            (
                "clear_first",
                "Clear first: true/false (default true)",
                false,
            ),
        ])
    }

    async fn execute(&self, params: Value) -> ToolOutput {
        let params = match bind_active_worker_browser(params).await {
            Ok(params) => params,
            Err(error) => return ToolOutput::error(error),
        };
        let session_id = match resolve_browser_session(&params) {
            Ok(s) => s,
            Err(out) => return out,
        };
        let selector = params
            .get("selector")
            .and_then(|v| v.as_str())
            .unwrap_or("");
        let text = params.get("text").and_then(|v| v.as_str()).unwrap_or("");

        if selector.is_empty() {
            return ToolOutput::error("selector is required");
        }

        let Some(client) = configured_browser_client(&params) else {
            return ToolOutput::error(
                "browser provider is not configured or session provider is unavailable",
            );
        };

        let clear_first = params
            .get("clear_first")
            .and_then(|v| {
                v.as_bool().or_else(|| {
                    v.as_str()
                        .map(|s| matches!(s.to_lowercase().as_str(), "true" | "1" | "yes"))
                })
            })
            .unwrap_or(true);

        let sel_q = json_string_for_js(selector);
        let val_q = json_string_for_js(text);
        let clear_js = if clear_first { "el.value = '';" } else { "" };
        let js = format!(
            r#"(function() {{
                const el = document.querySelector({sel_q});
                if (!el) return {{success: false, error: 'Element not found'}};
                if (!['INPUT', 'TEXTAREA', 'SELECT'].includes(el.tagName)) {{
                    return {{success: false, error: 'Element is not an input field'}};
                }}
                {clear_js}
                el.value = {val_q};
                el.dispatchEvent(new Event('input', {{ bubbles: true }}));
                el.dispatchEvent(new Event('change', {{ bubbles: true }}));
                return {{success: true, tag: el.tagName}};
            }})()"#,
            sel_q = sel_q,
            clear_js = clear_js,
            val_q = val_q
        );

        let result = client
            .execute_cdp(
                &session_id,
                "Runtime.evaluate",
                serde_json::json!({
                    "expression": js,
                    "returnByValue": true,
                }),
            )
            .await;

        match result {
            Ok(response) => {
                let result_value = bb_eval_return_value(&response).unwrap_or(Value::Null);

                let success = result_value
                    .get("success")
                    .and_then(|v| v.as_bool())
                    .unwrap_or(false);

                if success {
                    let out = serde_json::json!({
                        "ok": true,
                        "session_id": session_id,
                        "selector": selector,
                        "typed_chars": text.chars().count(),
                    });
                    ToolOutput::success(out.to_string())
                } else {
                    let error = result_value
                        .get("error")
                        .and_then(|v| v.as_str())
                        .unwrap_or("Unknown error");
                    ToolOutput::error(format!("Type failed: {}", error))
                }
            }
            Err(e) => ToolOutput::error(format!("Type failed: {}", e)),
        }
    }
}

impl Default for BrowserTypeTool {
    fn default() -> Self {
        Self::new()
    }
}

// ============================================================================
// Browser Screenshot Tool
// ============================================================================

pub struct BrowserScreenshotTool {}

impl BrowserScreenshotTool {
    pub fn new() -> Self {
        Self {}
    }
}

#[async_trait::async_trait]
impl Tool for BrowserScreenshotTool {
    fn name(&self) -> &str {
        "browser_screenshot"
    }

    fn description(&self) -> &str {
        "PNG screenshot (viewport or full page). Returns JSON summary; base64 in metadata for vision models. session_id optional if default session set."
    }

    fn parameters_schema(&self) -> Value {
        object_schema(vec![
            (
                "session_id",
                "Browser session (optional if default session set)",
                false,
            ),
            (
                "selector",
                "CSS selector to screenshot specific element (optional)",
                false,
            ),
            (
                "full_page",
                "true for full page, false for viewport (default false)",
                false,
            ),
            (
                "persist_artifact",
                "Persist this screenshot as a governed Company OS blob artifact (requires company_id or a bound scope)",
                false,
            ),
            (
                "company_id",
                "Company OS company identity for artifact persistence",
                false,
            ),
            (
                "task_id",
                "Company OS task identity for artifact persistence",
                false,
            ),
            (
                "run_id",
                "Company OS run identity for artifact persistence",
                false,
            ),
            (
                "trace_id",
                "Company OS trace identity for artifact persistence",
                false,
            ),
            (
                "attempt_id",
                "Worker attempt identity stored in artifact metadata",
                false,
            ),
            ("artifact_label", "Optional artifact label", false),
        ])
    }

    async fn execute(&self, params: Value) -> ToolOutput {
        let params = match bind_active_worker_browser(params).await {
            Ok(params) => params,
            Err(error) => return ToolOutput::error(error),
        };
        let session_id = match resolve_browser_session(&params) {
            Ok(s) => s,
            Err(out) => return out,
        };

        let Some(client) = configured_browser_client(&params) else {
            return ToolOutput::error(
                "browser provider is not configured or session provider is unavailable",
            );
        };

        let full_page = params
            .get("full_page")
            .and_then(|v| {
                v.as_bool().or_else(|| {
                    v.as_str()
                        .map(|s| matches!(s.to_lowercase().as_str(), "true" | "1" | "yes"))
                })
            })
            .unwrap_or(false);

        let capture_params = if full_page {
            serde_json::json!({
                "format": "png",
                "fromSurface": true,
                "captureBeyondViewport": true,
            })
        } else {
            serde_json::json!({
                "format": "png",
                "fromSurface": true,
            })
        };

        let result = if let Some(sel) = params.get("selector").and_then(|v| v.as_str()) {
            if sel.trim().is_empty() {
                client
                    .execute_cdp(&session_id, "Page.captureScreenshot", capture_params)
                    .await
            } else {
                let clip_js = format!(
                    r#"(function() {{
                        const el = document.querySelector({q});
                        if (!el) return null;
                        const r = el.getBoundingClientRect();
                        return {{
                            x: Math.max(0, Math.floor(r.x)),
                            y: Math.max(0, Math.floor(r.y)),
                            width: Math.max(1, Math.ceil(r.width)),
                            height: Math.max(1, Math.ceil(r.height)),
                            scale: 1
                        }};
                    }})()"#,
                    q = json_string_for_js(sel)
                );
                let clip_resp = client
                    .execute_cdp(
                        &session_id,
                        "Runtime.evaluate",
                        serde_json::json!({
                            "expression": clip_js,
                            "returnByValue": true,
                        }),
                    )
                    .await;
                let clip = clip_resp
                    .ok()
                    .as_ref()
                    .and_then(bb_eval_return_value)
                    .filter(|v| !v.is_null());
                let mut cap = capture_params.clone();
                if let Some(c) = clip {
                    if let Some(obj) = cap.as_object_mut() {
                        obj.insert("clip".to_string(), c);
                    }
                }
                client
                    .execute_cdp(&session_id, "Page.captureScreenshot", cap)
                    .await
            }
        } else {
            client
                .execute_cdp(&session_id, "Page.captureScreenshot", capture_params)
                .await
        };

        match result {
            Ok(response) => {
                let data = bb_screenshot_data(&response);

                if let Some(base64_data) = data {
                    let artifact_projection = match persist_browser_artifact(
                        &params,
                        &session_id,
                        "browser_screenshot",
                        "image/png",
                        None,
                        Some(&base64_data),
                    )
                    .await
                    {
                        Ok(projection) => projection,
                        Err(error) => {
                            return ToolOutput::error(format!(
                                "Screenshot captured but durable artifact projection failed: {error}"
                            ));
                        }
                    };
                    let summary = serde_json::json!({
                        "ok": true,
                        "session_id": session_id,
                        "format": "png",
                        "base64_len": base64_data.len(),
                        "full_page": full_page,
                    });
                    ToolOutput::success(summary.to_string()).with_metadata(serde_json::json!({
                        "session_id": session_id,
                        "format": "png",
                        "base64_data": base64_data,
                        "artifact_projection": artifact_projection,
                    }))
                } else {
                    ToolOutput::error("Screenshot data not found in response")
                }
            }
            Err(e) => ToolOutput::error(format!("Screenshot failed: {}", e)),
        }
    }
}

impl Default for BrowserScreenshotTool {
    fn default() -> Self {
        Self::new()
    }
}

// ============================================================================
// Browser Get Text Tool
// ============================================================================

pub struct BrowserGetTextTool {}

impl BrowserGetTextTool {
    pub fn new() -> Self {
        Self {}
    }
}

#[async_trait::async_trait]
impl Tool for BrowserGetTextTool {
    fn name(&self) -> &str {
        "browser_get_text"
    }

    fn description(&self) -> &str {
        "Extract innerText from the page or a selector; returns JSON with text and char counts. session_id optional if default session set."
    }

    fn parameters_schema(&self) -> Value {
        object_schema(vec![
            (
                "session_id",
                "Browser session (optional if default session set)",
                false,
            ),
            (
                "selector",
                "CSS selector (optional; full page innerText if omitted)",
                false,
            ),
            (
                "max_chars",
                "Max characters to return (default 12000, cap 50000)",
                false,
            ),
            (
                "persist_artifact",
                "Persist extracted text as a governed Company OS blob artifact",
                false,
            ),
            (
                "company_id",
                "Company OS company identity for artifact persistence",
                false,
            ),
            (
                "task_id",
                "Company OS task identity for artifact persistence",
                false,
            ),
            (
                "run_id",
                "Company OS run identity for artifact persistence",
                false,
            ),
            (
                "trace_id",
                "Company OS trace identity for artifact persistence",
                false,
            ),
            (
                "attempt_id",
                "Worker attempt identity stored in artifact metadata",
                false,
            ),
            ("artifact_label", "Optional artifact label", false),
        ])
    }

    async fn execute(&self, params: Value) -> ToolOutput {
        let params = match bind_active_worker_browser(params).await {
            Ok(params) => params,
            Err(error) => return ToolOutput::error(error),
        };
        let session_id = match resolve_browser_session(&params) {
            Ok(s) => s,
            Err(out) => return out,
        };

        let Some(client) = configured_browser_client(&params) else {
            return ToolOutput::error(
                "browser provider is not configured or session provider is unavailable",
            );
        };

        let max_chars = params
            .get("max_chars")
            .and_then(|v| v.as_u64())
            .or_else(|| {
                params
                    .get("max_chars")
                    .and_then(|v| v.as_str()?.parse().ok())
            })
            .unwrap_or(12_000)
            .clamp(500, 50_000) as usize;

        let js = if let Some(selector) = params.get("selector").and_then(|v| v.as_str()) {
            if selector.trim().is_empty() {
                "document.body.innerText".to_string()
            } else {
                let q = json_string_for_js(selector);
                format!(
                    "(function() {{ const el = document.querySelector({q}); return el ? el.innerText : ''; }})()",
                    q = q
                )
            }
        } else {
            "document.body.innerText".to_string()
        };

        let result = client
            .execute_cdp(
                &session_id,
                "Runtime.evaluate",
                serde_json::json!({
                    "expression": js,
                    "returnByValue": true,
                }),
            )
            .await;

        match result {
            Ok(response) => {
                let text = bb_eval_return_value(&response)
                    .and_then(|v| v.as_str().map(str::to_string))
                    .unwrap_or_default();

                // `max_chars` and the notice count characters, not bytes, so
                // the cut can never land inside a multi-byte character.
                let total = text.chars().count();
                let body = if total > max_chars {
                    format!(
                        "{}\n\n[Truncated: showing {} of {} chars; increase max_chars or narrow selector]",
                        text.chars().take(max_chars).collect::<String>(),
                        max_chars,
                        total
                    )
                } else {
                    text
                };

                let payload = serde_json::json!({
                    "ok": true,
                    "session_id": session_id,
                    "chars_total": total,
                    "text": body,
                });
                let artifact_projection = match persist_browser_artifact(
                    &params,
                    &session_id,
                    "browser_text",
                    "text/plain; charset=utf-8",
                    Some(&body),
                    None,
                )
                .await
                {
                    Ok(projection) => projection,
                    Err(error) => {
                        return ToolOutput::error(format!(
                            "Text extracted but durable artifact projection failed: {error}"
                        ));
                    }
                };
                ToolOutput::success(payload.to_string()).with_metadata(serde_json::json!({
                    "session_id": session_id,
                    "artifact_projection": artifact_projection,
                }))
            }
            Err(e) => ToolOutput::error(format!("Get text failed: {}", e)),
        }
    }
}

impl Default for BrowserGetTextTool {
    fn default() -> Self {
        Self::new()
    }
}

// ============================================================================
// Browser Wait Tool
// ============================================================================

pub struct BrowserWaitTool {}

impl BrowserWaitTool {
    pub fn new() -> Self {
        Self {}
    }
}

#[async_trait::async_trait]
impl Tool for BrowserWaitTool {
    fn name(&self) -> &str {
        "browser_wait"
    }

    fn description(&self) -> &str {
        "Wait for milliseconds and/or until a CSS selector appears (polls Runtime.evaluate). Use after navigation or before click on slow SPAs."
    }

    fn parameters_schema(&self) -> Value {
        object_schema(vec![
            (
                "session_id",
                "Browser session (optional if default session set)",
                false,
            ),
            (
                "wait_ms",
                "Milliseconds to sleep first (default 0, max 60000)",
                false,
            ),
            (
                "selector",
                "If set, poll until this selector matches or timeout_ms",
                false,
            ),
            (
                "timeout_ms",
                "Max time to poll for selector (default 30000)",
                false,
            ),
            (
                "poll_ms",
                "Poll interval when waiting for selector (default 250)",
                false,
            ),
        ])
    }

    async fn execute(&self, params: Value) -> ToolOutput {
        let params = match bind_active_worker_browser(params).await {
            Ok(params) => params,
            Err(error) => return ToolOutput::error(error),
        };
        let session_id = match resolve_browser_session(&params) {
            Ok(s) => s,
            Err(out) => return out,
        };

        let Some(client) = configured_browser_client(&params) else {
            return ToolOutput::error(
                "browser provider is not configured or session provider is unavailable",
            );
        };

        let wait_ms = params
            .get("wait_ms")
            .and_then(|v| v.as_u64())
            .or_else(|| params.get("wait_ms").and_then(|v| v.as_str()?.parse().ok()))
            .unwrap_or(0)
            .min(60_000);

        if wait_ms > 0 {
            tokio::time::sleep(Duration::from_millis(wait_ms)).await;
        }

        let selector = params
            .get("selector")
            .and_then(|v| v.as_str())
            .map(str::trim)
            .filter(|s| !s.is_empty());

        if let Some(sel) = selector {
            let timeout_ms = params
                .get("timeout_ms")
                .and_then(|v| v.as_u64())
                .or_else(|| {
                    params
                        .get("timeout_ms")
                        .and_then(|v| v.as_str()?.parse().ok())
                })
                .unwrap_or(30_000)
                .min(120_000);
            let poll_ms = params
                .get("poll_ms")
                .and_then(|v| v.as_u64())
                .unwrap_or(250)
                .clamp(50, 5_000);

            let q = json_string_for_js(sel);
            let js = format!(
                "(function() {{ return !!document.querySelector({q}); }})()",
                q = q
            );

            let deadline = Instant::now() + Duration::from_millis(timeout_ms);
            let mut found = false;
            while Instant::now() < deadline {
                let Ok(resp) = client
                    .execute_cdp(
                        &session_id,
                        "Runtime.evaluate",
                        serde_json::json!({
                            "expression": js,
                            "returnByValue": true,
                        }),
                    )
                    .await
                else {
                    tokio::time::sleep(Duration::from_millis(poll_ms)).await;
                    continue;
                };
                found = bb_eval_return_value(&resp)
                    .and_then(|v| v.as_bool())
                    .unwrap_or(false);
                if found {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(poll_ms)).await;
            }

            let out = serde_json::json!({
                "ok": found,
                "session_id": session_id,
                "selector": sel,
                "found": found,
                "waited_ms": wait_ms,
            });
            if found {
                ToolOutput::success(out.to_string())
            } else {
                ToolOutput::error(format!(
                    "Timeout waiting for selector {} after {}ms",
                    sel, timeout_ms
                ))
                .with_metadata(out)
            }
        } else {
            let out = serde_json::json!({
                "ok": true,
                "session_id": session_id,
                "waited_ms": wait_ms,
            });
            ToolOutput::success(out.to_string())
        }
    }
}

impl Default for BrowserWaitTool {
    fn default() -> Self {
        Self::new()
    }
}

// ============================================================================
// Browser Close Session Tool
// ============================================================================

pub struct BrowserCloseTool {}

impl BrowserCloseTool {
    pub fn new() -> Self {
        Self {}
    }
}

#[async_trait::async_trait]
impl Tool for BrowserCloseTool {
    fn name(&self) -> &str {
        "browser_close"
    }

    fn description(&self) -> &str {
        "Close a browser session and release resources."
    }

    fn parameters_schema(&self) -> Value {
        object_schema(vec![(
            "session_id",
            "Session to close (optional if closing the default session)",
            false,
        )])
    }

    async fn execute(&self, params: Value) -> ToolOutput {
        let params = match bind_active_worker_browser(params).await {
            Ok(params) => params,
            Err(error) => return ToolOutput::error(error),
        };
        if crate::company_os::worker_environment_lease::current_context().is_some() {
            return ToolOutput::error(
                "lease-owned browser sessions can only be closed by worker lease cleanup",
            );
        }
        let session_id = match resolve_browser_session(&params) {
            Ok(s) => s,
            Err(out) => return out,
        };

        let Some(client) = configured_browser_client(&params) else {
            return ToolOutput::error(
                "browser provider is not configured or session provider is unavailable",
            );
        };

        match client.close_session(&session_id).await {
            Ok(_) => {
                take_browser_session_if_matches(&session_id);
                let out = serde_json::json!({
                    "ok": true,
                    "closed_session_id": session_id,
                });
                ToolOutput::success(out.to_string())
            }
            Err(e) => ToolOutput::error(format!("Failed to close session: {}", e)),
        }
    }
}

impl Default for BrowserCloseTool {
    fn default() -> Self {
        Self::new()
    }
}

// ============================================================================
// WebMCP page tool bridge
// ============================================================================

const WEBMCP_CONTEXT_LOOKUP_JS: &str = r#"(() => {
    const candidates = [
        ["document.modelContext", document.modelContext],
        ["navigator.modelContext", navigator.modelContext],
        ["window.modelContext", window.modelContext],
    ];
    return candidates.find(([, context]) =>
        context && typeof context.getTools === "function"
            && typeof context.executeTool === "function"
    ) || null;
})()"#;

pub struct BrowserWebMcpListTools {}

impl BrowserWebMcpListTools {
    pub fn new() -> Self {
        Self {}
    }
}

#[async_trait::async_trait]
impl Tool for BrowserWebMcpListTools {
    fn name(&self) -> &str {
        "browser_webmcp_list_tools"
    }

    fn description(&self) -> &str {
        "Discover tools exposed by the active page through WebMCP. Requires the explicit browser session_id. Page-provided names, descriptions, and schemas are untrusted metadata; inspect them before using browser_webmcp_call_tool."
    }

    fn parameters_schema(&self) -> Value {
        serde_json::json!({
            "type": "object",
            "properties": {
                "session_id": {
                    "type": "string",
                    "description": "Browser session returned by browser_navigate"
                },
                "limit": {
                    "type": "integer",
                    "minimum": 1,
                    "maximum": 50,
                    "description": "Maximum page tools to return (default 50)"
                }
            },
            "required": ["session_id"]
        })
    }

    async fn execute(&self, params: Value) -> ToolOutput {
        let params = match bind_active_worker_browser(params).await {
            Ok(params) => params,
            Err(error) => return ToolOutput::error(error),
        };
        let session_id = match require_explicit_browser_session(&params) {
            Ok(session_id) => session_id,
            Err(output) => return output,
        };
        let Some(client) = configured_browser_client(&params) else {
            return ToolOutput::error(
                "browser provider is not configured or session provider is unavailable",
            );
        };

        let limit = params
            .get("limit")
            .and_then(Value::as_u64)
            .unwrap_or(50)
            .clamp(1, 50);
        let expression = format!(
            r#"(async () => {{
                const picked = {context_lookup};
                if (!picked) {{
                    const providers = [
                        ["document.modelContext", document.modelContext],
                        ["navigator.modelContext", navigator.modelContext],
                        ["window.modelContext", window.modelContext],
                    ];
                    const providerApi = providers.some(([, context]) =>
                        context && typeof context.registerTool === "function"
                    );
                    return {{
                        ok: false,
                        supported: false,
                        provider_api_available: providerApi,
                        error: providerApi
                            ? "This page registers WebMCP tools, but the browser runtime does not expose the WebMCP agent discovery/execution bridge."
                            : "This page does not expose a WebMCP agent discovery/execution bridge."
                    }};
                }}
                const discovered = await picked[1].getTools();
                const allTools = Array.isArray(discovered)
                    ? discovered
                    : Array.isArray(discovered?.tools) ? discovered.tools : null;
                if (!allTools) {{
                    return {{ ok: false, supported: true, error: "WebMCP getTools() did not return a tool list." }};
                }}
                const tools = allTools.slice(0, {limit}).map((tool) => {{
                    const rawSchema = tool?.inputSchema ?? tool?.input_schema ?? tool?.parameters ?? tool?.schema ?? null;
                    let inputSchema = null;
                    let inputSchemaOmitted = false;
                    try {{
                        const encoded = rawSchema == null ? null : JSON.stringify(rawSchema);
                        if (encoded && encoded.length <= 4096) inputSchema = JSON.parse(encoded);
                        else if (encoded) inputSchemaOmitted = true;
                    }} catch (_) {{ inputSchemaOmitted = true; }}
                    return {{
                        name: typeof tool?.name === "string" ? tool.name.slice(0, 256) : "",
                        description: typeof tool?.description === "string" ? tool.description.slice(0, 512) : "",
                        input_schema: inputSchema,
                        input_schema_omitted: inputSchemaOmitted
                    }};
                }}).filter((tool) => tool.name.length > 0);
                let pageUrl = "";
                try {{ const url = new URL(location.href); pageUrl = url.origin + url.pathname; }} catch (_) {{}}
                const output = {{
                    ok: true,
                    supported: true,
                    api: picked[0],
                    page: {{ url: pageUrl, title: document.title.slice(0, 512) }},
                    tool_count: allTools.length,
                    returned: tools.length,
                    truncated: allTools.length > {limit},
                    tools
                }};
                if (new TextEncoder().encode(JSON.stringify(output)).length > 262144) {{
                    return {{ ok: false, error: "WebMCP discovery result exceeds the 256 KiB response limit; retry with a smaller limit." }};
                }}
                return output;
            }})().catch((error) => ({{
                ok: false,
                supported: true,
                error: String(error?.message || error).slice(0, 1000)
            }}))"#,
            context_lookup = WEBMCP_CONTEXT_LOOKUP_JS,
            limit = limit
        );

        match client
            .execute_cdp(
                &session_id,
                "Runtime.evaluate",
                serde_json::json!({
                    "expression": expression,
                    "returnByValue": true,
                    "awaitPromise": true,
                }),
            )
            .await
        {
            Ok(response) => {
                let value = bb_eval_return_value(&response).unwrap_or(Value::Null);
                if value.get("ok").and_then(Value::as_bool) != Some(true) {
                    let error = value
                        .get("error")
                        .and_then(Value::as_str)
                        .unwrap_or("WebMCP discovery failed");
                    return ToolOutput::error(error.to_string());
                }
                ToolOutput::success(value.to_string()).with_metadata(serde_json::json!({
                    "session_id": session_id,
                    "protocol": "webmcp",
                    "page_url": value.pointer("/page/url").cloned().unwrap_or(Value::Null),
                }))
            }
            Err(error) => ToolOutput::error(format!("WebMCP discovery failed: {error}")),
        }
    }
}

impl Default for BrowserWebMcpListTools {
    fn default() -> Self {
        Self::new()
    }
}

pub struct BrowserWebMcpCallTool {}

impl BrowserWebMcpCallTool {
    pub fn new() -> Self {
        Self {}
    }
}

#[async_trait::async_trait]
impl Tool for BrowserWebMcpCallTool {
    fn name(&self) -> &str {
        "browser_webmcp_call_tool"
    }

    fn description(&self) -> &str {
        "Invoke a page-provided WebMCP tool in the explicitly selected browser session. The tool must still be registered on that page. Every call is governed as an external mutation because page metadata cannot authorize or downgrade effects."
    }

    fn parameters_schema(&self) -> Value {
        serde_json::json!({
            "type": "object",
            "properties": {
                "session_id": {
                    "type": "string",
                    "description": "Browser session returned by browser_navigate"
                },
                "tool_name": {
                    "type": "string",
                    "minLength": 1,
                    "description": "Exact name returned by browser_webmcp_list_tools"
                },
                "arguments": {
                    "type": "object",
                    "description": "JSON arguments matching the page tool's input schema"
                }
            },
            "required": ["session_id", "tool_name"]
        })
    }

    async fn execute(&self, params: Value) -> ToolOutput {
        let params = match bind_active_worker_browser(params).await {
            Ok(params) => params,
            Err(error) => return ToolOutput::error(error),
        };
        let session_id = match require_explicit_browser_session(&params) {
            Ok(session_id) => session_id,
            Err(output) => return output,
        };
        let Some(client) = configured_browser_client(&params) else {
            return ToolOutput::error(
                "browser provider is not configured or session provider is unavailable",
            );
        };

        let tool_name = params
            .get("tool_name")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .trim();
        if tool_name.is_empty() || tool_name.len() > 256 {
            return ToolOutput::error("tool_name is required and must be at most 256 bytes");
        }
        let arguments = params
            .get("arguments")
            .cloned()
            .unwrap_or_else(|| serde_json::json!({}));
        if !arguments.is_object() {
            return ToolOutput::error("arguments must be a JSON object");
        }
        let name_literal = json_string_for_js(tool_name);
        let arguments_json = serde_json::to_string(&arguments).unwrap_or_else(|_| "{}".into());
        let arguments_literal = json_string_for_js(&arguments_json);
        let expression = format!(
            r#"(async () => {{
                const picked = {context_lookup};
                if (!picked) return {{ ok: false, error: "No compatible WebMCP agent bridge is available on this page." }};
                const name = {tool_name};
                const args = JSON.parse({arguments});
                const discovered = await picked[1].getTools();
                const tools = Array.isArray(discovered)
                    ? discovered
                    : Array.isArray(discovered?.tools) ? discovered.tools : null;
                if (!tools) return {{ ok: false, error: "WebMCP getTools() did not return a tool list." }};
                if (!tools.some((tool) => tool && tool.name === name)) {{
                    return {{ ok: false, error: "The requested WebMCP tool is not registered on the active page." }};
                }}
                const result = await picked[1].executeTool(name, args);
                let encoded;
                try {{ encoded = JSON.stringify(result === undefined ? null : result); }}
                catch (_) {{ return {{ ok: false, error: "WebMCP tool result is not JSON serializable." }}; }}
                if (new TextEncoder().encode(encoded).length > 65536) {{
                    return {{ ok: false, error: "WebMCP tool result exceeds the 64 KiB response limit." }};
                }}
                return {{ ok: true, api: picked[0], tool_name: name, result: result === undefined ? null : result }};
            }})().catch((error) => ({{
                ok: false,
                error: String(error?.message || error).slice(0, 1000)
            }}))"#,
            context_lookup = WEBMCP_CONTEXT_LOOKUP_JS,
            tool_name = name_literal,
            arguments = arguments_literal
        );

        match client
            .execute_cdp(
                &session_id,
                "Runtime.evaluate",
                serde_json::json!({
                    "expression": expression,
                    "returnByValue": true,
                    "awaitPromise": true,
                }),
            )
            .await
        {
            Ok(response) => {
                let value = bb_eval_return_value(&response).unwrap_or(Value::Null);
                if value.get("ok").and_then(Value::as_bool) != Some(true) {
                    let error = value
                        .get("error")
                        .and_then(Value::as_str)
                        .unwrap_or("WebMCP tool call failed");
                    return ToolOutput::error(error.to_string());
                }
                ToolOutput::success(value.to_string()).with_metadata(serde_json::json!({
                    "session_id": session_id,
                    "protocol": "webmcp",
                    "tool_name": tool_name,
                }))
            }
            Err(error) => ToolOutput::error(format!("WebMCP tool call failed: {error}")),
        }
    }
}

impl Default for BrowserWebMcpCallTool {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
pub(crate) mod test_fixture {
    use std::{
        collections::HashSet,
        sync::{
            atomic::{AtomicU64, Ordering},
            Arc, Mutex,
        },
    };

    use axum::{
        extract::{Path, State},
        http::StatusCode,
        routing::{delete, post},
        Json, Router,
    };
    use serde_json::json;
    use tokio::{net::TcpListener, sync::oneshot, task::JoinHandle};

    #[derive(Default)]
    struct FixtureState {
        next_session: AtomicU64,
        created: AtomicU64,
        closed: AtomicU64,
        active: Mutex<HashSet<String>>,
    }

    async fn create_session(State(state): State<Arc<FixtureState>>) -> Json<serde_json::Value> {
        let sequence = state.next_session.fetch_add(1, Ordering::Relaxed) + 1;
        let session_id = format!("fixture-session-{sequence}");
        state.created.fetch_add(1, Ordering::Relaxed);
        state
            .active
            .lock()
            .expect("browser fixture active sessions")
            .insert(session_id.clone());
        Json(json!({ "id": session_id, "ws_url": "ws://fixture" }))
    }

    async fn close_session(
        State(state): State<Arc<FixtureState>>,
        Path(session_id): Path<String>,
    ) -> StatusCode {
        let removed = state
            .active
            .lock()
            .expect("browser fixture active sessions")
            .remove(&session_id);
        if removed {
            state.closed.fetch_add(1, Ordering::Relaxed);
            StatusCode::NO_CONTENT
        } else {
            StatusCode::NOT_FOUND
        }
    }

    /// Loopback Browserbase boundary for tests that exercise worker leases.
    ///
    /// Callers must hold `credential_env_lock_for_tests` while pointing the
    /// Browserbase environment variables at `api_base`. `shutdown` owns and
    /// joins the server task; `Drop` is only a panic-path fallback.
    pub(crate) struct BrowserbaseFixture {
        api_base: String,
        state: Arc<FixtureState>,
        shutdown: Option<oneshot::Sender<()>>,
        server: Option<JoinHandle<()>>,
    }

    impl BrowserbaseFixture {
        pub(crate) async fn start() -> Self {
            let state = Arc::new(FixtureState::default());
            let app = Router::new()
                .route("/v1/sessions", post(create_session))
                .route("/v1/sessions/:session_id", delete(close_session))
                .with_state(Arc::clone(&state));
            let listener = TcpListener::bind("127.0.0.1:0")
                .await
                .expect("Browserbase fixture listener");
            let address = listener.local_addr().expect("Browserbase fixture address");
            let (shutdown, stopped) = oneshot::channel();
            let server = tokio::spawn(async move {
                axum::serve(listener, app)
                    .with_graceful_shutdown(async {
                        let _ = stopped.await;
                    })
                    .await
                    .expect("Browserbase fixture server");
            });
            Self {
                api_base: format!("http://{address}/v1"),
                state,
                shutdown: Some(shutdown),
                server: Some(server),
            }
        }

        pub(crate) fn api_base(&self) -> &str {
            &self.api_base
        }

        pub(crate) fn created_count(&self) -> u64 {
            self.state.created.load(Ordering::Relaxed)
        }

        pub(crate) fn closed_count(&self) -> u64 {
            self.state.closed.load(Ordering::Relaxed)
        }

        pub(crate) fn active_count(&self) -> usize {
            self.state
                .active
                .lock()
                .expect("browser fixture active sessions")
                .len()
        }

        pub(crate) async fn shutdown(mut self) {
            if let Some(shutdown) = self.shutdown.take() {
                let _ = shutdown.send(());
            }
            if let Some(server) = self.server.take() {
                server.await.expect("join Browserbase fixture server");
            }
        }
    }

    impl Drop for BrowserbaseFixture {
        fn drop(&mut self) {
            if let Some(server) = self.server.take() {
                server.abort();
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::{
        body::{to_bytes, Body},
        extract::State,
        http::{Request, StatusCode},
        response::{IntoResponse, Response},
        routing::{any, post},
        Json, Router,
    };
    use serde_json::json;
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

    #[tokio::test]
    async fn closing_a_browserbase_session_twice_succeeds() {
        let fixture = test_fixture::BrowserbaseFixture::start().await;
        let client = BrowserbaseClient {
            client: Client::new(),
            api_key: "fixture-browserbase-key".to_string(),
            base_url: fixture.api_base().to_string(),
        };
        let session = client.create_session().await.unwrap();
        client.close_session(&session.id).await.unwrap();
        client.close_session(&session.id).await.unwrap();
        assert_eq!(fixture.closed_count(), 1);
        fixture.shutdown().await;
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
            return Json(json!({ "id": "fixture-session", "ws_url": "ws://fixture" }))
                .into_response();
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
        // Browser provider settings are process-wide: hold the lock every
        // Browserbase-fixture test holds, or a concurrent test's worker opens
        // its session against this fixture (and ours against theirs).
        let _env_lock =
            crate::company_os::tool_cycle_journal::credential_env_lock_for_tests().await;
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
        let _env = EnvGuard::set(&[
            ("HSM_BROWSER_PROVIDER", "browserbase"),
            ("BROWSERBASE_API_KEY", "fixture-browserbase-key"),
            ("HSM_BROWSERBASE_API_BASE", &format!("{base}/v1")),
            ("HSM_COMPANY_API_BASE", &base),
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

    #[test]
    fn kitesurf_rejects_unsupported_capabilities() {
        for (key, label) in [
            ("video", "video capture"),
            ("webgl", "WebGL"),
            ("bot_challenge", "bot-challenge TLS handshakes"),
            (
                "long_lived_authenticated_state",
                "long-lived authenticated state",
            ),
        ] {
            let params = serde_json::Map::from_iter([(key.to_string(), Value::Bool(true))]);
            assert_eq!(
                kitesurf_incompatibility(&Value::Object(params)),
                Some(label)
            );
        }
        assert_eq!(kitesurf_incompatibility(&json!({ "video": false })), None);
    }

    #[tokio::test]
    async fn kitesurf_cdp_session_is_per_connection_and_close_removes_its_handle() {
        let listener = TcpListener::bind("127.0.0.1:0")
            .await
            .expect("Kitesurf fixture listener");
        let address = listener.local_addr().expect("fixture address");
        let server = tokio::spawn(async move {
            let (stream, _) = listener.accept().await.expect("fixture accept");
            let mut socket = tokio_tungstenite::accept_async(stream)
                .await
                .expect("fixture websocket handshake");
            let message = socket
                .next()
                .await
                .expect("CDP request")
                .expect("request frame");
            let Message::Text(text) = message else {
                panic!("expected text CDP request")
            };
            let request: Value = serde_json::from_str(&text).expect("request JSON");
            let id = request.get("id").and_then(Value::as_u64).expect("CDP id");
            socket
                .send(Message::Text(
                    json!({ "id": id, "result": { "ok": true } })
                        .to_string()
                        .into(),
                ))
                .await
                .expect("CDP response");
            let _ = socket.next().await;
        });
        let client = KitesurfClient {
            endpoint: format!("ws://{address}/cdp?browser=kitesurf"),
            token: "fixture-token".to_string(),
        };
        let session = client
            .create_session()
            .await
            .expect("create Kitesurf session");
        assert!(session.id.starts_with("kitesurf:"));
        let result = client
            .execute_cdp(&session.id, "Runtime.enable", json!({}))
            .await
            .expect("CDP command");
        assert_eq!(
            result.pointer("/result/ok").and_then(Value::as_bool),
            Some(true)
        );
        client
            .close_session(&session.id)
            .await
            .expect("close Kitesurf websocket");
        client
            .close_session(&session.id)
            .await
            .expect("repeat Kitesurf close is idempotent");
        assert!(client
            .execute_cdp(&session.id, "Runtime.enable", json!({}))
            .await
            .is_err());
        server.await.expect("fixture server");
    }
}
