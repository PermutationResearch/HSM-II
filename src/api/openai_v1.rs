//! OpenAI-compatible passthrough endpoints.
//!
//! Exposes the standard OpenAI wire format so any client that speaks
//! `POST /v1/chat/completions` or `GET /v1/models` becomes a valid client of
//! Company OS — without us having to write a new adapter per provider.
//!
//! Internally each request enters a surface-tagged `RuntimeSession`; its thin
//! executor delegates the model call to `LlmClient`, which routes to whichever
//! provider chain `HSM_LLM_PROVIDER_ORDER` selects (OpenAI, Anthropic, Gemini,
//! xAI, OpenRouter, Ollama). This module owns wire-shape translation, not a
//! parallel provider lifecycle.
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
use std::sync::{Arc, Mutex};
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
use hsm_agent_core::{
    AgentError, AgentEventKind, EventSink, Prompt, TurnCancellation, TurnExecutor,
};
use hsm_agent_runtime::{RuntimeSession, RuntimeSurface, RuntimeTerminal};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use uuid::Uuid;

use crate::company_os::host_model_binding::HostModelBinding;
use crate::company_os::model_gateway::{self, ActiveLlmGateway};
use crate::llm::{LlmClient, LlmRequest, LlmResponse, LlmStreamEvent, Message, Usage};

use super::ApiState;

// ── Request shape — subset of OpenAI's chat.completion request ───────────────

#[derive(Deserialize, Debug)]
pub struct OpenAiChatRequest {
    pub model: Option<String>,
    pub messages: Vec<OpenAiMessage>,
    /// Immutable host authority. A raw model name is only a consistency
    /// check; Company Runtime requests refuse to execute without this object.
    #[serde(default, alias = "hostModelBinding")]
    pub host_model_binding: Option<Value>,
    /// Company chat thread this completion belongs to, when the caller has
    /// one. Company Runtime callers that carry it get the gateway's per-thread
    /// turn ceiling and thread-attributed `llm_gateway_events`.
    #[serde(default, alias = "threadId")]
    pub thread_id: Option<Uuid>,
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
    /// Server-authored receipt for an internally rewritten governed prompt.
    /// It is never accepted from the OpenAI-compatible wire request.
    #[serde(skip)]
    pub(crate) effective_prompt_receipt:
        Option<crate::company_os::prompt_receipts::EffectivePromptReceipt>,
}

#[derive(Deserialize, Debug)]
pub struct OpenAiMessage {
    pub role: String,
    /// Standard form: `{ "content": "hi" }`. Multi-part array content is
    /// flattened by joining each part's `text` field; any other non-string,
    /// non-array content collapses to an empty string.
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
    // `Uuid` is already a direct dependency of this module (see request-shape
    // fields above), so generating a collision-resistant id costs nothing
    // extra and avoids the previous scheme's same-second, same-stack-depth
    // collisions under concurrent requests.
    format!("chatcmpl-{}", Uuid::new_v4().simple())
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
///    for trusted internal networks only. Not currently logged anywhere;
///    operators enabling it must track its use themselves.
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

#[derive(Clone)]
struct StreamCompletion {
    model: String,
    usage: Option<Usage>,
}

#[derive(Default)]
struct RuntimeExchange {
    response: Mutex<Option<LlmResponse>>,
    stream_completion: Mutex<Option<StreamCompletion>>,
}

/// An admitted Company LLM gateway scope travelling through the runtime
/// chat-completions path.
///
/// The agent runtime drives the executor on a SPAWNED task, so a task-local
/// gateway wrapped around `run_turn` by the HTTP handler never reaches
/// `execute`. The handler performs admission (`enter_company_llm_scope`) and
/// hands the result here; the executor re-enters the scope on its own task so
/// provider capacity, run budgets, token caps, and `llm_gateway_events` all
/// apply, then settles the governed run it executed under.
pub(crate) struct CompanyRuntimeChatScope {
    pub(crate) gateway: ActiveLlmGateway,
    /// Concurrency permit for the company gateway, released once the provider
    /// turn settles rather than when the handler returns (streams outlive it).
    pub(crate) llm_permit: tokio::sync::OwnedSemaphorePermit,
}

struct OpenAiRuntimeExecutor {
    client: LlmClient,
    request: Option<LlmRequest>,
    exchange: Arc<RuntimeExchange>,
    host_model_binding: Option<HostModelBinding>,
    effective_prompt_receipt: Option<crate::company_os::prompt_receipts::EffectivePromptReceipt>,
    company_scope: Option<CompanyRuntimeChatScope>,
}

impl TurnExecutor for OpenAiRuntimeExecutor {
    async fn execute(
        &mut self,
        prompt: Prompt,
        events: &EventSink,
        cancellation: TurnCancellation,
    ) -> Result<String, AgentError> {
        let request = self
            .request
            .take()
            .ok_or_else(|| AgentError::Turn("runtime received no queued chat request".into()))?;
        let last_user = request
            .messages
            .iter()
            .rev()
            .find(|message| message.role == "user")
            .map(|message| message.content.as_str());
        if last_user != Some(prompt.instruction.as_str()) {
            return Err(AgentError::Turn(
                "runtime prompt does not match the queued chat request".into(),
            ));
        }
        let Some(scope) = self.company_scope.take() else {
            return self.execute_request(request, events, cancellation).await;
        };
        let outcome = model_gateway::with_company_llm_scope(
            scope.gateway.clone(),
            self.execute_request(request, events, cancellation),
        )
        .await;
        let status = match &outcome {
            Ok(_) => "success",
            Err(AgentError::Cancelled) => "cancelled",
            Err(_) => "error",
        };
        let settled = crate::company_os::prompt_receipts::settle_runtime_chat_run(
            &scope.gateway.pool,
            scope.gateway.company_id,
            scope.gateway.run_id,
            status,
        )
        .await;
        drop(scope.llm_permit);
        match settled {
            Ok(_) => outcome,
            Err(error) => Err(AgentError::Turn(format!(
                "company runtime chat run {status} receipt failed: {error}"
            ))),
        }
    }
}

impl OpenAiRuntimeExecutor {
    async fn execute_request(
        &self,
        request: LlmRequest,
        events: &EventSink,
        cancellation: TurnCancellation,
    ) -> Result<String, AgentError> {
        let model = request.model.clone();
        let input_messages = request.messages.clone();
        drop(events.emit(
            AgentEventKind::ModelCallStarted,
            json!({
                "surface": "openai_v1",
                "model": model,
                "effective_prompt_receipt": self.effective_prompt_receipt,
                "input": {"messages": input_messages, "tools": []}
            }),
        ));
        if request.stream {
            self.execute_stream(request, events, cancellation).await
        } else {
            let binding = self.host_model_binding.clone();
            let client = &self.client;
            let response = tokio::select! {
                biased;
                () = cancellation.cancelled() => return Err(AgentError::Cancelled),
                response = async {
                    if let Some(binding) = binding {
                        crate::company_os::model_gateway::with_host_model_binding(
                            binding,
                            client.chat(request),
                        ).await
                    } else {
                        client.chat(request).await
                    }
                } => response,
            };
            match response {
                Ok(response) => {
                    account_company_gateway_response(
                        &response.model,
                        response.latency_ms,
                        &response.usage,
                    )?;
                    let content = response.content.clone();
                    drop(events.emit(
                        AgentEventKind::ModelCallCompleted,
                        json!({
                            "surface": "openai_v1",
                            "model": response.model,
                            "usage": response.usage,
                        }),
                    ));
                    drop(events.emit(
                        AgentEventKind::AssistantMessage,
                        json!({ "content": content }),
                    ));
                    *self
                        .exchange
                        .response
                        .lock()
                        .map_err(|_| AgentError::Turn("runtime response lock poisoned".into()))? =
                        Some(response);
                    Ok(content)
                }
                Err(error) => {
                    drop(events.emit(
                        AgentEventKind::ModelCallFailed,
                        json!({ "surface": "openai_v1", "model": model, "error": error.to_string() }),
                    ));
                    Err(AgentError::Turn(error.to_string()))
                }
            }
        }
    }

    async fn execute_stream(
        &self,
        request: LlmRequest,
        events: &EventSink,
        cancellation: TurnCancellation,
    ) -> Result<String, AgentError> {
        let started = std::time::Instant::now();
        let model = request.model.clone();
        let binding = self.host_model_binding.clone();
        let client = &self.client;
        let mut upstream = tokio::select! {
            biased;
            () = cancellation.cancelled() => return Err(AgentError::Cancelled),
            stream = async {
                if let Some(binding) = binding {
                    crate::company_os::model_gateway::with_host_model_binding(
                        binding,
                        client.chat_stream(request),
                    ).await
                } else {
                    client.chat_stream(request).await
                }
            } => stream,
        }
        .map_err(|error| AgentError::Turn(error.to_string()))?;
        let mut content = String::new();
        loop {
            let item = tokio::select! {
                biased;
                () = cancellation.cancelled() => return Err(AgentError::Cancelled),
                item = upstream.next() => item,
            };
            let Some(item) = item else {
                drop(events.emit(
                    AgentEventKind::ModelCallFailed,
                    json!({ "surface": "openai_v1", "model": model, "error": "stream ended without terminal" }),
                ));
                return Err(AgentError::Turn(
                    "provider stream ended without terminal".into(),
                ));
            };
            match item {
                Ok(LlmStreamEvent::Delta { text }) => {
                    content.push_str(&text);
                    events
                        .emit(AgentEventKind::AssistantDelta, json!({ "content": text }))
                        .map_err(|error| AgentError::Turn(error.to_string()))?;
                }
                Ok(LlmStreamEvent::Thinking { text }) => {
                    events
                        .emit(
                            AgentEventKind::ReasoningSummaryDelta,
                            json!({ "content": text }),
                        )
                        .map_err(|error| AgentError::Turn(error.to_string()))?;
                }
                Ok(LlmStreamEvent::ToolCallDelta {
                    index,
                    id,
                    name,
                    arguments_fragment,
                }) => {
                    events
                        .emit(
                            AgentEventKind::ToolCall,
                            json!({
                                "index": index,
                                "call_id": id,
                                "tool_name": name,
                                "arguments_fragment": arguments_fragment,
                                "fragment": true,
                            }),
                        )
                        .map_err(|error| AgentError::Turn(error.to_string()))?;
                }
                Ok(LlmStreamEvent::Done {
                    model,
                    usage,
                    provider,
                }) => {
                    account_company_gateway_response(
                        &model,
                        started.elapsed().as_millis() as u64,
                        &usage.clone().unwrap_or_default(),
                    )?;
                    *self.exchange.stream_completion.lock().map_err(|_| {
                        AgentError::Turn("runtime stream completion lock poisoned".into())
                    })? = Some(StreamCompletion {
                        model: model.clone(),
                        usage: usage.clone(),
                    });
                    drop(events.emit(
                        AgentEventKind::ModelCallCompleted,
                        json!({
                            "surface": "openai_v1",
                            "model": model,
                            "usage": usage,
                            "provider": crate::llm::eval_cache_provider_label(&provider),
                        }),
                    ));
                    drop(events.emit(
                        AgentEventKind::AssistantMessage,
                        json!({ "content": content }),
                    ));
                    return Ok(content);
                }
                Err(error) => {
                    drop(events.emit(
                        AgentEventKind::ModelCallFailed,
                        json!({ "surface": "openai_v1", "model": model, "error": error.to_string() }),
                    ));
                    return Err(AgentError::Turn(error.to_string()));
                }
            }
        }
    }
}

/// Charge a completed provider response to the active Company gateway, when
/// one is scoped: the per-run completion-token ceiling and the
/// `llm_gateway_events` receipt that daily/monthly spend caps are summed from.
/// Outside a gateway scope both are no-ops, so the personal passthrough keeps
/// its own explicit authorities.
fn account_company_gateway_response(
    model: &str,
    latency_ms: u64,
    usage: &Usage,
) -> Result<(), AgentError> {
    model_gateway::note_completion_tokens_for_run(usage.completion_tokens).map_err(|error| {
        AgentError::Turn(format!(
            "provider response exceeded the admitted run token cap: {error}"
        ))
    })?;
    model_gateway::log_from_active_response(model, latency_ms, &json!(usage), None);
    Ok(())
}

// ── POST /v1/chat/completions ────────────────────────────────────────────────

pub async fn chat_completions(
    State(_state): State<ApiState>,
    headers: HeaderMap,
    Json(body): Json<OpenAiChatRequest>,
) -> Result<axum::response::Response, (StatusCode, Json<Value>)> {
    check_auth(&headers)?;
    chat_completions_authorized(body, RuntimeSurface::ProtocolAdapter).await
}

fn parse_request_host_model_binding(
    raw: Option<&Value>,
    active_company_model: Option<&str>,
) -> Result<Option<HostModelBinding>, (StatusCode, Json<Value>)> {
    raw.map(|value| {
        HostModelBinding::parse(value, active_company_model).map_err(|error| {
            err_json(
                StatusCode::BAD_REQUEST,
                &format!("host_model_binding is invalid: {error}"),
                "host_model_binding_invalid",
            )
        })
    })
    .transpose()
}

pub(crate) async fn chat_completions_authorized(
    body: OpenAiChatRequest,
    surface: RuntimeSurface,
) -> Result<axum::response::Response, (StatusCode, Json<Value>)> {
    chat_completions_authorized_for_company(body, surface, None, None).await
}

/// Resolve the immutable host model authority a request carries, without
/// executing it. Company Runtime callers need the binding before they can
/// open the governed run the gateway admission is anchored to.
pub(crate) fn resolve_request_host_model_binding(
    body: &OpenAiChatRequest,
    surface: RuntimeSurface,
    active_company_model: Option<&str>,
) -> Result<Option<HostModelBinding>, (StatusCode, Json<Value>)> {
    let binding =
        parse_request_host_model_binding(body.host_model_binding.as_ref(), active_company_model)?;
    if matches!(surface, RuntimeSurface::Console) && binding.is_none() {
        return Err(err_json(
            StatusCode::BAD_REQUEST,
            "Company Runtime requires an immutable host_model_binding; a raw model name is not authority",
            "host_model_binding_required",
        ));
    }
    if let Some(binding) = binding.as_ref() {
        if body
            .model
            .as_deref()
            .is_some_and(|model| model.trim() != binding.effective_model)
        {
            return Err(err_json(
                StatusCode::BAD_REQUEST,
                "model contradicts host_model_binding.effective_model",
                "host_model_binding_model_mismatch",
            ));
        }
    }
    Ok(binding)
}

/// One `LlmClient` per process for the OpenAI-compatible routes. The client's
/// circuit breaker and per-provider concurrency permits live in `Arc`s that a
/// clone shares, so constructing a fresh client per request (the previous
/// behaviour) reset the breaker to closed and the permits to full on every
/// call — neither ever limited anything. A construction failure (no provider
/// configured) is returned but not cached, so fixing the environment does
/// not require a restart to be noticed.
fn shared_llm_client() -> anyhow::Result<LlmClient> {
    static SHARED: std::sync::OnceLock<LlmClient> = std::sync::OnceLock::new();
    if let Some(client) = SHARED.get() {
        return Ok(client.clone());
    }
    let client = LlmClient::new()?;
    Ok(SHARED.get_or_init(|| client).clone())
}

/// Execute a chat completion whose authority has already been established.
///
/// `company_scope` is the admitted Company gateway for a `runtime/v1` call; it
/// travels inside the executor (see [`CompanyRuntimeChatScope`]) so every
/// provider call the turn makes runs under the company's ceilings.
pub(crate) async fn chat_completions_authorized_for_company(
    body: OpenAiChatRequest,
    surface: RuntimeSurface,
    active_company_model: Option<&str>,
    company_scope: Option<CompanyRuntimeChatScope>,
) -> Result<axum::response::Response, (StatusCode, Json<Value>)> {
    let binding = resolve_request_host_model_binding(&body, surface, active_company_model)?;
    if let Some(binding) = binding {
        return model_gateway::with_host_model_binding(
            binding.clone(),
            chat_completions_authorized_inner(body, surface, Some(binding), company_scope),
        )
        .await;
    }
    chat_completions_authorized_inner(body, surface, None, company_scope).await
}

async fn chat_completions_authorized_inner(
    body: OpenAiChatRequest,
    surface: RuntimeSurface,
    host_model_binding: Option<HostModelBinding>,
    company_scope: Option<CompanyRuntimeChatScope>,
) -> Result<axum::response::Response, (StatusCode, Json<Value>)> {
    if body.messages.is_empty() {
        return Err(err_json(
            StatusCode::BAD_REQUEST,
            "messages must be non-empty",
            "invalid_request_error",
        ));
    }

    let client = shared_llm_client().map_err(|e| {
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
            external_source: None,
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
    let prompt = req
        .messages
        .iter()
        .rev()
        .find(|message| message.role == "user")
        .map(|message| message.content.clone())
        .filter(|message| !message.is_empty())
        .ok_or_else(|| {
            err_json(
                StatusCode::BAD_REQUEST,
                "messages must contain a non-empty user message",
                "invalid_request_error",
            )
        })?;
    let exchange = Arc::new(RuntimeExchange::default());
    let executor = OpenAiRuntimeExecutor {
        client,
        request: Some(req),
        exchange: Arc::clone(&exchange),
        host_model_binding,
        effective_prompt_receipt: body.effective_prompt_receipt.clone(),
        company_scope,
    };
    let session_id = format!("openai-v1:{}", new_completion_id());
    let runtime = RuntimeSession::new(surface, session_id, executor).map_err(|error| {
        err_json(
            StatusCode::SERVICE_UNAVAILABLE,
            &error.to_string(),
            "runtime_error",
        )
    })?;

    if body.stream {
        Ok(stream_response(runtime, prompt, model, exchange)
            .await
            .into_response())
    } else {
        non_stream_response(runtime, prompt, model, exchange).await
    }
}

async fn non_stream_response(
    mut runtime: RuntimeSession,
    prompt: String,
    requested_model: String,
    exchange: Arc<RuntimeExchange>,
) -> Result<axum::response::Response, (StatusCode, Json<Value>)> {
    let terminal = runtime
        .run_turn(prompt, |_| Ok(()))
        .await
        .map_err(|error| err_json(StatusCode::BAD_GATEWAY, &error.to_string(), "runtime_error"))?;
    let final_message = match terminal {
        RuntimeTerminal::Completed(result) => result.final_message,
        RuntimeTerminal::Failed(error) => {
            return Err(err_json(
                StatusCode::BAD_GATEWAY,
                &error.to_string(),
                "upstream_error",
            ));
        }
    };
    let resp = exchange
        .response
        .lock()
        .map_err(|_| {
            err_json(
                StatusCode::INTERNAL_SERVER_ERROR,
                "runtime response lock poisoned",
                "runtime_error",
            )
        })?
        .take()
        .filter(|response| response.content == final_message)
        .ok_or_else(|| {
            err_json(
                StatusCode::BAD_GATEWAY,
                "runtime terminal disagreed with provider response",
                "runtime_error",
            )
        })?;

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
    mut runtime: RuntimeSession,
    prompt: String,
    requested_model: String,
    exchange: Arc<RuntimeExchange>,
) -> Sse<BoxedEventStream> {
    let completion_id = new_completion_id();
    let created = epoch_secs();
    let (sender, receiver) = tokio::sync::mpsc::unbounded_channel();
    tokio::spawn(async move {
        let event_sender = sender.clone();
        // Cancel the turn once the SSE receiver is gone (client disconnected
        // or dropped the stream) instead of letting a detached run continue
        // to spend provider tokens with nowhere for the output to go.
        let cancel_on_disconnect = sender.clone();
        let cancel = async move { cancel_on_disconnect.closed().await };
        let observed = runtime
            .run_turn_with_cancel(prompt, move |event| {
                let payload: Value = event.decode_payload()?;
                let emitted = match event.kind {
                    AgentEventKind::AssistantDelta => Some(json!({
                        "id": completion_id,
                        "object": "chat.completion.chunk",
                        "created": created,
                        "model": requested_model,
                        "choices": [{
                            "index": 0,
                            "delta": { "content": payload["content"] },
                            "finish_reason": null,
                        }],
                    })),
                    AgentEventKind::ToolCall => {
                        let mut function = serde_json::Map::new();
                        if !payload["tool_name"].is_null() {
                            function.insert("name".into(), payload["tool_name"].clone());
                        }
                        function.insert("arguments".into(), payload["arguments_fragment"].clone());
                        let mut tool_call = serde_json::Map::new();
                        tool_call.insert("index".into(), payload["index"].clone());
                        if !payload["call_id"].is_null() {
                            tool_call.insert("id".into(), payload["call_id"].clone());
                            tool_call.insert("type".into(), json!("function"));
                        }
                        tool_call.insert("function".into(), Value::Object(function));
                        Some(json!({
                            "id": completion_id,
                            "object": "chat.completion.chunk",
                            "created": created,
                            "model": requested_model,
                            "choices": [{
                                "index": 0,
                                "delta": { "tool_calls": [Value::Object(tool_call)] },
                                "finish_reason": null,
                            }],
                        }))
                    }
                    AgentEventKind::ModelCallCompleted => {
                        let completion = exchange
                            .stream_completion
                            .lock()
                            .map_err(|_| {
                                anyhow::anyhow!("runtime stream completion lock poisoned")
                            })?
                            .clone();
                        completion.map(|completion| {
                            json!({
                                "id": completion_id,
                                "object": "chat.completion.chunk",
                                "created": created,
                                "model": completion.model,
                                "choices": [{
                                    "index": 0,
                                    "delta": {},
                                    "finish_reason": "stop",
                                }],
                                "usage": completion.usage,
                            })
                        })
                    }
                    AgentEventKind::RunCompleted => Some(json!("[DONE]")),
                    AgentEventKind::RunFailed => Some(json!({
                        "error": { "message": payload["error"], "type": "upstream_error" }
                    })),
                    _ => None,
                };
                if let Some(value) = emitted {
                    let data = if value == json!("[DONE]") {
                        "[DONE]".to_string()
                    } else {
                        value.to_string()
                    };
                    drop(event_sender.send(Ok::<_, Infallible>(Event::default().data(data))));
                }
                Ok(())
            }, cancel)
            .await;
        if let Ok(RuntimeTerminal::Failed(_)) = observed {
            drop(sender.send(Ok(Event::default().data("[DONE]"))));
        } else if let Err(error) = observed {
            let payload = json!({
                "error": { "message": error.to_string(), "type": "runtime_error" }
            });
            drop(sender.send(Ok(Event::default().data(payload.to_string()))));
            drop(sender.send(Ok(Event::default().data("[DONE]"))));
        }
    });
    let stream: BoxedEventStream = Box::pin(tokio_stream::wrappers::UnboundedReceiverStream::new(
        receiver,
    ));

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
    let client = shared_llm_client().map_err(|e| {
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn company_runtime_accepts_its_matching_adopted_model_binding() {
        let model = "openrouter/stealth/ox-alpha";
        let binding = HostModelBinding::company_adopted_fallback(model)
            .expect("fixture binding should be valid");

        let parsed = parse_request_host_model_binding(Some(&json!(binding)), Some(model))
            .expect("matching company-adopted binding should pass runtime admission")
            .expect("binding should remain present");

        assert_eq!(parsed.effective_model, model);
    }
}
