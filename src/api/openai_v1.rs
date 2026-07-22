//! OpenAI-compatible passthrough endpoints.
//!
//! Exposes the standard OpenAI wire format so any client that speaks
//! `POST /v1/chat/completions` or `GET /v1/models` becomes a valid client of
//! Company OS — without us having to write a new adapter per provider.
//!
//! Internally each request flows through `LlmClient`, which already routes to
//! whichever provider chain `HSM_LLM_PROVIDER_ORDER` selects (OpenAI, Anthropic,
//! Gemini, xAI, OpenRouter, Ollama). So this module is a *shape adapter*, not
//! a provider implementation.
//!
//! # Routes
//!
//! ```text
//! POST /api/llm/v1/chat/completions   — OpenAI chat (non-streaming + streaming via "stream":true)
//! GET  /api/llm/v1/models             — list discoverable models
//! ```
//!
//! # Why this lives separately from `llm_stream`
//!
//! `llm_stream` is our own minimal SSE shape used by the company-console UI.
//! This module emits the **exact** OpenAI shape so external clients
//! (OpenAI SDK, LiteLLM, LangChain, Ollama, custom corporate proxies) just work.

use std::convert::Infallible;
use std::pin::Pin;
use std::time::{SystemTime, UNIX_EPOCH};

use axum::{
    extract::State,
    http::{HeaderMap, StatusCode},
    response::sse::{Event, KeepAlive, Sse},
    response::IntoResponse,
    routing::{get, post},
    Json, Router,
};
use futures_util::{Stream, StreamExt};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use crate::llm::{LlmClient, LlmRequest, LlmStreamEvent, Message};

use super::ApiState;

// ── Request shape — subset of OpenAI's chat.completion request ───────────────

#[derive(Deserialize, Debug)]
pub struct OpenAiChatRequest {
    pub model: Option<String>,
    pub messages: Vec<OpenAiMessage>,
    #[serde(default)]
    pub temperature: Option<f64>,
    #[serde(default)]
    pub max_tokens: Option<usize>,
    #[serde(default)]
    pub top_p: Option<f64>,
    #[serde(default)]
    pub stream: bool,
    // Additional fields we accept but ignore (clients commonly send them):
    #[serde(default)]
    #[serde(rename = "user")]
    pub _user: Option<String>,
    #[serde(default)]
    #[serde(rename = "n")]
    pub _n: Option<u32>,
    #[serde(default)]
    #[serde(rename = "presence_penalty")]
    pub _presence_penalty: Option<f64>,
    #[serde(default)]
    #[serde(rename = "frequency_penalty")]
    pub _frequency_penalty: Option<f64>,
}

#[derive(Deserialize, Debug)]
pub struct OpenAiMessage {
    pub role: String,
    /// Standard form: `{ "content": "hi" }`. Vision/multi-part content is not yet
    /// supported and any non-string content collapses to an empty string.
    pub content: Option<Value>,
}

fn content_to_string(v: &Option<Value>) -> String {
    match v {
        Some(Value::String(s)) => s.clone(),
        Some(Value::Array(parts)) => parts
            .iter()
            .filter_map(|p| p.get("text").and_then(|t| t.as_str()))
            .collect::<Vec<_>>()
            .join("\n"),
        _ => String::new(),
    }
}

// ── Helpers ──────────────────────────────────────────────────────────────────

fn epoch_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

fn new_completion_id() -> String {
    format!("chatcmpl-{:016x}", rand_u64())
}

fn rand_u64() -> u64 {
    use std::time::Instant;
    // Combine system time + process address entropy so test runs don't collide
    // without dragging in a heavy RNG dependency for this one purpose.
    let t = Instant::now();
    let ptr = &t as *const _ as usize as u64;
    (epoch_secs().wrapping_mul(2_654_435_761)) ^ ptr ^ 0x9e3779b97f4a7c15
}

fn err_json(status: StatusCode, message: &str, ty: &str) -> (StatusCode, Json<Value>) {
    (
        status,
        Json(json!({
            "error": {
                "message": message,
                "type": ty,
                "code": null,
            }
        })),
    )
}

/// Bearer-token gate for the OpenAI v1 passthrough.
///
/// Three modes — chosen in this priority order:
///
/// 1. `HSM_OPENAI_PASSTHROUGH_TOKENS=tok1,tok2,…` — comma-separated allow-list.
///    Every request must present `Authorization: Bearer <token>` matching one of
///    these. Constant-time compare per token to avoid timing oracles.
///
/// 2. `HSM_OPENAI_PASSTHROUGH_OPEN=1` — explicit opt-in to **no auth**. Intended
///    for trusted internal networks only; logged as a warning on startup.
///
/// 3. Default (no env set) — **deny all requests** with a 403 explaining how to
///    enable the endpoint. This prevents the "unintentionally public free LLM
///    proxy" failure mode for any operator who mounts the route without reading
///    the docs.
///
/// Full per-workspace token-to-`company_id` mapping (with DB-backed quotas and
/// spend accounting) is a follow-up; the env-list mode here is the minimum
/// viable defense for v1.
fn check_auth(headers: &HeaderMap) -> Result<(), (StatusCode, Json<Value>)> {
    if std::env::var("HSM_OPENAI_PASSTHROUGH_OPEN")
        .map(|v| v == "1" || v.eq_ignore_ascii_case("true"))
        .unwrap_or(false)
    {
        return Ok(());
    }

    let allow_list = std::env::var("HSM_OPENAI_PASSTHROUGH_TOKENS").unwrap_or_default();
    let allow_list = allow_list.trim();

    if allow_list.is_empty() {
        return Err(err_json(
            StatusCode::FORBIDDEN,
            "OpenAI passthrough is locked. Set HSM_OPENAI_PASSTHROUGH_TOKENS=tok1,tok2 \
             (recommended) or HSM_OPENAI_PASSTHROUGH_OPEN=1 (trusted networks only).",
            "passthrough_disabled",
        ));
    }

    let presented = headers
        .get(axum::http::header::AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
        .and_then(|s| s.strip_prefix("Bearer "))
        .map(str::trim)
        .unwrap_or("");

    if presented.is_empty() {
        return Err(err_json(
            StatusCode::UNAUTHORIZED,
            "Missing Authorization: Bearer <token> header.",
            "missing_authorization",
        ));
    }

    // Constant-time comparison per allowed token to blunt timing attacks.
    let presented_bytes = presented.as_bytes();
    let mut any_match = false;
    for token in allow_list
        .split(',')
        .map(|t| t.trim())
        .filter(|t| !t.is_empty())
    {
        let tb = token.as_bytes();
        if constant_time_eq(presented_bytes, tb) {
            any_match = true;
        }
    }
    if !any_match {
        return Err(err_json(
            StatusCode::UNAUTHORIZED,
            "Invalid bearer token.",
            "invalid_token",
        ));
    }
    Ok(())
}

fn constant_time_eq(a: &[u8], b: &[u8]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    let mut diff: u8 = 0;
    for (x, y) in a.iter().zip(b.iter()) {
        diff |= x ^ y;
    }
    diff == 0
}

// ── POST /v1/chat/completions ────────────────────────────────────────────────

pub async fn chat_completions(
    State(_state): State<ApiState>,
    headers: HeaderMap,
    Json(body): Json<OpenAiChatRequest>,
) -> Result<axum::response::Response, (StatusCode, Json<Value>)> {
    check_auth(&headers)?;
    if body.messages.is_empty() {
        return Err(err_json(
            StatusCode::BAD_REQUEST,
            "messages must be non-empty",
            "invalid_request_error",
        ));
    }

    let client = LlmClient::new().map_err(|e| {
        err_json(
            StatusCode::SERVICE_UNAVAILABLE,
            &e.to_string(),
            "server_error",
        )
    })?;

    let model = body
        .model
        .clone()
        .unwrap_or_else(|| client.default_model().to_string());

    let messages: Vec<Message> = body
        .messages
        .iter()
        .map(|m| Message {
            role: m.role.clone(),
            content: content_to_string(&m.content),
        })
        .collect();

    let req = LlmRequest {
        model: model.clone(),
        messages,
        temperature: body.temperature.unwrap_or(0.7),
        max_tokens: body.max_tokens.or(Some(2000)),
        top_p: body.top_p.or(Some(0.9)),
        stream: body.stream,
    };

    if body.stream {
        Ok(stream_response(client, req, model).await.into_response())
    } else {
        non_stream_response(client, req, model).await
    }
}

async fn non_stream_response(
    client: LlmClient,
    req: LlmRequest,
    requested_model: String,
) -> Result<axum::response::Response, (StatusCode, Json<Value>)> {
    let resp = client
        .chat(req)
        .await
        .map_err(|e| err_json(StatusCode::BAD_GATEWAY, &e.to_string(), "upstream_error"))?;

    let body = json!({
        "id": new_completion_id(),
        "object": "chat.completion",
        "created": epoch_secs(),
        "model": resp.model.clone(),
        "system_fingerprint": null,
        "choices": [{
            "index": 0,
            "message": {
                "role": "assistant",
                "content": resp.content,
            },
            "finish_reason": "stop",
            "logprobs": null,
        }],
        "usage": {
            "prompt_tokens": resp.usage.prompt_tokens,
            "completion_tokens": resp.usage.completion_tokens,
            "total_tokens": resp.usage.total_tokens,
        },
        // Non-standard but useful extension fields — clients ignore unknown keys.
        "_hsm": {
            "requested_model": requested_model,
            "latency_ms": resp.latency_ms,
            "provider": crate::llm::eval_cache_provider_label(&resp.provider),
        },
    });

    Ok((StatusCode::OK, Json(body)).into_response())
}

type BoxedEventStream = Pin<Box<dyn Stream<Item = Result<Event, Infallible>> + Send>>;

async fn stream_response(
    client: LlmClient,
    req: LlmRequest,
    requested_model: String,
) -> Sse<BoxedEventStream> {
    let completion_id = new_completion_id();
    let created = epoch_secs();
    let model_for_stream = requested_model.clone();

    // Make sure stream:true even if the caller didn't set it (LlmClient routes on this).
    let mut req = req;
    req.stream = true;

    let upstream = match client.chat_stream(req).await {
        Ok(s) => s,
        Err(e) => {
            // Emit a single error chunk in OpenAI's SSE error shape, then [DONE].
            let err_chunk = serde_json::to_string(&json!({
                "error": { "message": e.to_string(), "type": "upstream_error" }
            }))
            .unwrap_or_default();
            let s: BoxedEventStream = Box::pin(futures_util::stream::iter(vec![
                Ok::<_, Infallible>(Event::default().data(err_chunk)),
                Ok(Event::default().data("[DONE]")),
            ]));
            return Sse::new(s).keep_alive(KeepAlive::default());
        }
    };

    // OpenAI chat.completion.chunk shape per delta. Closes with `data: [DONE]\n\n`.
    let stream: BoxedEventStream = Box::pin(upstream.flat_map(move |item| {
        let id = completion_id.clone();
        let model = model_for_stream.clone();
        let events: Vec<Result<Event, Infallible>> = match item {
            Ok(LlmStreamEvent::Delta { text }) => {
                let chunk = json!({
                    "id": id,
                    "object": "chat.completion.chunk",
                    "created": created,
                    "model": model,
                    "choices": [{
                        "index": 0,
                        "delta": { "content": text },
                        "finish_reason": null,
                    }],
                });
                vec![Ok(Event::default().data(chunk.to_string()))]
            }
            Ok(LlmStreamEvent::Done {
                model: m, usage, ..
            }) => {
                let final_chunk = json!({
                    "id": id,
                    "object": "chat.completion.chunk",
                    "created": created,
                    "model": m,
                    "choices": [{
                        "index": 0,
                        "delta": {},
                        "finish_reason": "stop",
                    }],
                    "usage": usage,
                });
                vec![
                    Ok(Event::default().data(final_chunk.to_string())),
                    Ok(Event::default().data("[DONE]")),
                ]
            }
            Ok(LlmStreamEvent::ToolCallDelta {
                index,
                id: call_id,
                name,
                arguments_fragment,
            }) => {
                // Relay in OpenAI tool_calls chunk shape; id/name appear only
                // on the fragment that opens the call, matching upstream.
                let mut function = serde_json::Map::new();
                if let Some(name) = name {
                    function.insert("name".into(), json!(name));
                }
                function.insert("arguments".into(), json!(arguments_fragment));
                let mut tool_call = serde_json::Map::new();
                tool_call.insert("index".into(), json!(index));
                if let Some(call_id) = call_id {
                    tool_call.insert("id".into(), json!(call_id));
                    tool_call.insert("type".into(), json!("function"));
                }
                tool_call.insert("function".into(), Value::Object(function));
                let chunk = json!({
                    "id": id,
                    "object": "chat.completion.chunk",
                    "created": created,
                    "model": model,
                    "choices": [{
                        "index": 0,
                        "delta": { "tool_calls": [Value::Object(tool_call)] },
                        "finish_reason": null,
                    }],
                });
                vec![Ok(Event::default().data(chunk.to_string()))]
            }
            // The OpenAI-compat surface has no reasoning channel; thinking is
            // deliberately not relayed as answer content.
            Ok(LlmStreamEvent::Thinking { .. }) => Vec::new(),
            Err(e) => {
                let err_chunk = json!({
                    "error": { "message": e.to_string(), "type": "upstream_error" }
                });
                vec![
                    Ok(Event::default().data(err_chunk.to_string())),
                    Ok(Event::default().data("[DONE]")),
                ]
            }
        };
        futures_util::stream::iter(events)
    }));

    Sse::new(stream).keep_alive(KeepAlive::default())
}

// ── GET /v1/models ───────────────────────────────────────────────────────────

#[derive(Serialize)]
struct ModelEntry {
    id: String,
    object: &'static str,
    created: u64,
    owned_by: &'static str,
}

pub async fn list_models(
    State(_state): State<ApiState>,
    headers: HeaderMap,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    check_auth(&headers)?;
    let client = LlmClient::new().map_err(|e| {
        err_json(
            StatusCode::SERVICE_UNAVAILABLE,
            &e.to_string(),
            "server_error",
        )
    })?;

    // The model list is a deliberately tiny enumeration:
    //   1. The current default model (whatever LlmClient resolves)
    //   2. Any model id present in HSM_MODEL_ROUTING_JSON (low|medium|high bands)
    //
    // We don't claim to enumerate "all models the upstream provider supports" —
    // that's a per-provider concern. Clients that need vendor-specific model
    // discovery should call the upstream provider directly.
    let now = epoch_secs();
    let mut ids: Vec<String> = vec![client.default_model().to_string()];

    if let Ok(raw) = std::env::var("HSM_MODEL_ROUTING_JSON") {
        if let Ok(v) = serde_json::from_str::<Value>(&raw) {
            if let Some(obj) = v.as_object() {
                for k in ["low", "medium", "high"] {
                    if let Some(s) = obj.get(k).and_then(|x| x.as_str()) {
                        if !s.trim().is_empty() {
                            ids.push(s.trim().to_string());
                        }
                    }
                }
            }
        }
    }

    // De-dupe while preserving order.
    let mut seen = std::collections::HashSet::new();
    ids.retain(|m| seen.insert(m.clone()));

    let data: Vec<ModelEntry> = ids
        .into_iter()
        .map(|id| ModelEntry {
            id,
            object: "model",
            created: now,
            owned_by: "company-os",
        })
        .collect();

    Ok(Json(json!({
        "object": "list",
        "data": data,
    })))
}

// ── Router ───────────────────────────────────────────────────────────────────

/// Router fragment to be merged into the parent `api_router` — the parent
/// attaches `ApiState` at the top level, so we leave it state-generic here.
pub fn router() -> Router<ApiState> {
    Router::new()
        .route("/api/llm/v1/chat/completions", post(chat_completions))
        .route("/api/llm/v1/models", get(list_models))
}
