//! Headless streaming-JSON adapter over the canonical agent lifecycle.

use std::{
    fs::{File, OpenOptions},
    future::Future,
    io::{Read, Seek, SeekFrom, Write},
    path::{Path, PathBuf},
    pin::Pin,
    sync::Arc,
    task::{Context, Poll},
    time::Duration,
};

use hsm_agent_core::AgentEvent;
use hsm_agent_runtime::{RuntimeSession, RuntimeSurface};
use hsm_agent_transport::{
    tower::Service, ChatResponse, ChatRole, DurableTurnCursor, ProviderAttempt, ProviderToolCall,
    ProviderTurnExecutor, RecoveryCapability, TransportError,
};
use serde_json::json;
use sha2::{Digest, Sha256};

const MAX_PROVIDER_REQUEST_BODY_BYTES: usize = 4 * 1024 * 1024;
const MAX_PROVIDER_RESPONSE_BODY_BYTES: usize = 4 * 1024 * 1024;
const MAX_PROVIDER_ERROR_PREVIEW_BYTES: usize = 2 * 1024;

#[derive(Clone, Debug)]
pub struct HeadlessConfig {
    pub provider_base_url: String,
    pub api_key: Option<String>,
    pub model: String,
    pub request_timeout: Duration,
    pub max_attempts: u32,
    pub system_prompt: Option<String>,
    /// Caller-owned append-only provider evidence journal. Required so a
    /// repeated session id restores its turn high-water mark instead of
    /// reusing an earlier provider operation key.
    pub journal_path: PathBuf,
}

struct Inner {
    http: reqwest::Client,
    config: HeadlessConfig,
    journal: Arc<File>,
}

/// Single-attempt OpenAI-compatible provider adapter. Retry and ambiguous
/// outcome policy remain owned by `hsm-agent-transport`.
#[derive(Clone)]
struct HttpChatService {
    inner: Arc<Inner>,
}

impl HttpChatService {
    fn new(config: HeadlessConfig, journal: Arc<File>) -> Self {
        Self {
            inner: Arc::new(Inner {
                http: reqwest::Client::builder()
                    .redirect(reqwest::redirect::Policy::none())
                    .build()
                    .expect("static provider HTTP client configuration must build"),
                config,
                journal,
            }),
        }
    }
}

async fn dispatch(
    inner: Arc<Inner>,
    attempt: ProviderAttempt,
) -> Result<ChatResponse, TransportError> {
    let body = json!({
        "model": inner.config.model,
        "messages": attempt.messages.iter().map(openai_message).collect::<Vec<_>>(),
        "tools": attempt.tools.iter().map(|tool| json!({
            "type": "function",
            "function": {
                "name": tool.name,
                "description": tool.description,
                "parameters": tool.parameters,
            }
        })).collect::<Vec<_>>(),
        "stream": false,
    });
    let url = format!(
        "{}/chat/completions",
        inner.config.provider_base_url.trim_end_matches('/')
    );
    let payload = serde_json::to_vec(&body).map_err(|error| {
        TransportError::not_dispatched(format!("provider request could not be encoded: {error}"))
    })?;
    if payload.len() > MAX_PROVIDER_REQUEST_BODY_BYTES {
        return Err(TransportError::not_dispatched(format!(
            "provider request body exceeds {MAX_PROVIDER_REQUEST_BODY_BYTES} bytes"
        )));
    }
    let (session_id, turn) = split_cycle_key(&attempt.idempotency_key)?;
    append_journal(
        &inner.journal,
        &json!({
            "schema": "hsm.headless-provider-journal.v1",
            "kind": "provider_intent",
            "session_id": session_id,
            "turn": turn,
            "idempotency_key": attempt.idempotency_key,
            "attempt": attempt.attempt,
            "request_sha256": digest_bytes(&payload),
        }),
    )
    .map_err(|error| {
        TransportError::not_dispatched(format!(
            "provider intent could not be durably journaled: {error:#}"
        ))
    })?;
    let mut request = inner
        .http
        .post(url)
        .timeout(inner.config.request_timeout)
        .header("Idempotency-Key", &attempt.idempotency_key)
        .header(reqwest::header::CONTENT_TYPE, "application/json")
        .body(payload);
    if let Some(api_key) = &inner.config.api_key {
        request = request.bearer_auth(api_key);
    }
    let response = request.send().await.map_err(|error| {
        if error.is_connect() {
            TransportError::not_dispatched(format!("connect failed: {error}"))
        } else {
            TransportError::ambiguous(format!("request outcome unknown: {error}"))
        }
    })?;
    let status = response.status();
    if status.is_success() {
        let bytes = read_response_limited(response, MAX_PROVIDER_RESPONSE_BODY_BYTES)
            .await
            .map_err(|error| {
                TransportError::ambiguous(format!(
                    "provider accepted the request but the response was unreadable: {error}"
                ))
            })?;
        let parsed: serde_json::Value = serde_json::from_slice(&bytes).map_err(|error| {
            TransportError::ambiguous(format!(
                "provider accepted the request but the response was unreadable: {error}"
            ))
        })?;
        let message = parsed["choices"][0]["message"]["content"]
            .as_str()
            .unwrap_or_default()
            .to_owned();
        let tool_calls = parse_provider_tool_calls(&parsed)?;
        if message.is_empty() && tool_calls.is_empty() {
            return Err(TransportError::ambiguous(
                "provider accepted the request but returned neither message content nor tool calls",
            ));
        }
        append_journal(
            &inner.journal,
            &json!({
                "schema": "hsm.headless-provider-journal.v1",
                "kind": "provider_accepted",
                "session_id": session_id,
                "turn": turn,
                "idempotency_key": attempt.idempotency_key,
                "attempt": attempt.attempt,
                "response_sha256": digest_bytes(&bytes),
            }),
        )
        .and_then(|_| {
            append_journal(
                &inner.journal,
                &json!({
                    "schema": "hsm.headless-provider-journal.v1",
                    "kind": "provider_finish",
                    "session_id": session_id,
                    "turn": turn,
                    "idempotency_key": attempt.idempotency_key,
                    "attempt": attempt.attempt,
                }),
            )
        })
        .map_err(|error| {
            TransportError::ambiguous(format!(
                "provider response was accepted but durable completion evidence failed: {error:#}"
            ))
        })?;
        return Ok(ChatResponse {
            message,
            tool_calls,
            total_tokens: parsed["usage"]["total_tokens"].as_u64(),
        });
    }

    let retry_after = response
        .headers()
        .get("retry-after")
        .and_then(|value| value.to_str().ok())
        .and_then(|value| value.parse::<u64>().ok())
        .map(Duration::from_secs);
    let preview = read_response_preview(response, MAX_PROVIDER_ERROR_PREVIEW_BYTES).await;
    let message = format!("provider rejected request: {status}: {preview}");
    let mut error = if status.as_u16() == 429 {
        TransportError::provider_rejected(message, false)
    } else if status.is_client_error() && status.as_u16() != 408 {
        TransportError::provider_rejected(message, true)
    } else {
        TransportError::ambiguous(message)
    };
    if let Some(delay) = retry_after {
        error = error.with_server_delay(delay);
    }
    Err(error)
}

fn digest_bytes(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
}

fn split_cycle_key(key: &str) -> Result<(&str, u64), TransportError> {
    let (session_id, turn) = key.rsplit_once(':').ok_or_else(|| {
        TransportError::not_dispatched("provider key is not in session:turn format")
    })?;
    if session_id.is_empty() {
        return Err(TransportError::not_dispatched(
            "provider key has an empty session id",
        ));
    }
    let turn = turn
        .parse::<u64>()
        .map_err(|_| TransportError::not_dispatched("provider key turn is not numeric"))?;
    Ok((session_id, turn))
}

fn open_locked_journal(path: &Path) -> anyhow::Result<File> {
    let file = OpenOptions::new()
        .create(true)
        .read(true)
        .append(true)
        .open(path)?;
    file.lock()?;
    Ok(file)
}

fn append_journal(file: &File, record: &serde_json::Value) -> anyhow::Result<()> {
    // Serialize before touching the append-only file so each record is written
    // as one buffer while the process-wide journal lock is held. The lock is
    // retained for the full canonical turn, coupling high-water allocation to
    // every intent/accepted/finish append and preventing duplicate turn keys.
    let mut encoded = serde_json::to_vec(record)?;
    encoded.push(b'\n');
    let mut writer = file;
    writer.write_all(&encoded)?;
    file.sync_all()?;
    Ok(())
}

fn load_durable_cursor(file: &File, session_id: &str) -> anyhow::Result<DurableTurnCursor> {
    let mut reader = file;
    reader.seek(SeekFrom::Start(0))?;
    let mut content = String::new();
    reader.read_to_string(&mut content)?;
    let mut last = 0_u64;
    for (index, line) in content.lines().enumerate() {
        let record: serde_json::Value = serde_json::from_str(line).map_err(|error| {
            anyhow::anyhow!("invalid provider journal line {}: {error}", index + 1)
        })?;
        if record["schema"] != "hsm.headless-provider-journal.v1" {
            anyhow::bail!("unrecognized provider journal schema at line {}", index + 1);
        }
        if record["session_id"].as_str() == Some(session_id) {
            let turn = record["turn"].as_u64().ok_or_else(|| {
                anyhow::anyhow!("provider journal line {} lacks a numeric turn", index + 1)
            })?;
            last = last.max(turn);
        }
    }
    Ok(DurableTurnCursor::from_last_allocated(last))
}

async fn read_response_limited(
    mut response: reqwest::Response,
    max_bytes: usize,
) -> Result<Vec<u8>, String> {
    if response
        .content_length()
        .is_some_and(|length| length > max_bytes as u64)
    {
        return Err(format!("response exceeds {max_bytes} bytes"));
    }
    let mut bytes = Vec::new();
    while let Some(chunk) = response.chunk().await.map_err(|error| error.to_string())? {
        if bytes.len().saturating_add(chunk.len()) > max_bytes {
            return Err(format!("response exceeds {max_bytes} bytes"));
        }
        bytes.extend_from_slice(&chunk);
    }
    Ok(bytes)
}

async fn read_response_preview(mut response: reqwest::Response, max_bytes: usize) -> String {
    let mut bytes = Vec::new();
    while bytes.len() < max_bytes {
        let Ok(Some(chunk)) = response.chunk().await else {
            break;
        };
        let remaining = max_bytes - bytes.len();
        bytes.extend_from_slice(&chunk[..chunk.len().min(remaining)]);
        if chunk.len() > remaining {
            bytes.extend_from_slice(b"\n[truncated]");
            break;
        }
    }
    String::from_utf8_lossy(&bytes).into_owned()
}

fn openai_message(message: &hsm_agent_transport::ChatMessage) -> serde_json::Value {
    if message.role == ChatRole::Tool {
        return json!({
            "role": "tool",
            "tool_call_id": message.tool_call_id,
            "content": message.content,
        });
    }
    if !message.tool_calls.is_empty() {
        return json!({
            "role": "assistant",
            "content": if message.content.is_empty() {
                serde_json::Value::Null
            } else {
                serde_json::Value::String(message.content.clone())
            },
            "tool_calls": message.tool_calls.iter().map(|call| json!({
                "id": call.id,
                "type": "function",
                "function": { "name": call.name, "arguments": call.arguments }
            })).collect::<Vec<_>>(),
        });
    }
    json!({
        "role": match message.role {
            ChatRole::System => "system",
            ChatRole::User => "user",
            ChatRole::Assistant => "assistant",
            ChatRole::Tool => unreachable!("tool handled above"),
        },
        "content": message.content,
    })
}

fn parse_provider_tool_calls(
    parsed: &serde_json::Value,
) -> Result<Vec<ProviderToolCall>, TransportError> {
    let Some(calls) = parsed["choices"][0]["message"]["tool_calls"].as_array() else {
        return Ok(Vec::new());
    };
    calls
        .iter()
        .map(|call| {
            match (
                call["id"].as_str(),
                call["function"]["name"].as_str(),
                call["function"]["arguments"].as_str(),
            ) {
                (Some(id), Some(name), Some(arguments)) if !id.is_empty() && !name.is_empty() => {
                    Ok(ProviderToolCall {
                        id: id.to_owned(),
                        name: name.to_owned(),
                        arguments: arguments.to_owned(),
                    })
                }
                _ => Err(TransportError::ambiguous(
                    "provider accepted the request but returned a malformed tool call",
                )),
            }
        })
        .collect()
}

impl Service<ProviderAttempt> for HttpChatService {
    type Response = ChatResponse;
    type Error = TransportError;
    type Future =
        Pin<Box<dyn Future<Output = Result<ChatResponse, TransportError>> + Send + 'static>>;

    fn poll_ready(&mut self, _: &mut Context<'_>) -> Poll<Result<(), Self::Error>> {
        Poll::Ready(Ok(()))
    }

    fn call(&mut self, attempt: ProviderAttempt) -> Self::Future {
        Box::pin(dispatch(Arc::clone(&self.inner), attempt))
    }
}

/// Runs one canonical turn and writes each ordered event as one JSON line.
///
/// Returns `true` only when both the typed turn result and terminal event are
/// successful. Provider failures still return `Ok(false)` after their
/// `run.failed` event is written.
pub async fn run_streaming_json(
    config: HeadlessConfig,
    prompt: String,
    session_id: String,
    writer: &mut impl Write,
) -> anyhow::Result<bool> {
    let max_attempts = config.max_attempts.max(1);
    let system_prompt = config.system_prompt.clone();
    let journal_path = config.journal_path.clone();
    let journal = tokio::task::spawn_blocking(move || open_locked_journal(&journal_path))
        .await
        .map_err(|error| anyhow::anyhow!("provider journal lock task failed: {error}"))??;
    let durable_cursor = load_durable_cursor(&journal, &session_id)?;
    let service = HttpChatService::new(config, Arc::new(journal));
    let mut executor =
        ProviderTurnExecutor::new(service, RecoveryCapability::ReconcileOnly, durable_cursor)
            .max_attempts(max_attempts);
    if let Some(system_prompt) = system_prompt {
        executor = executor.system_prompt(system_prompt);
    }
    let mut runtime = RuntimeSession::new(RuntimeSurface::HeadlessCli, &session_id, executor)?;
    let terminal = runtime
        .run_turn(prompt, |event| write_event(writer, event))
        .await?;
    Ok(terminal.is_success())
}

fn write_event(writer: &mut impl Write, event: &AgentEvent) -> anyhow::Result<()> {
    serde_json::to_writer(&mut *writer, event)?;
    writer.write_all(b"\n")?;
    writer.flush()?;
    Ok(())
}

pub fn write_synthetic_failure(
    writer: &mut impl Write,
    session_id: &str,
    error: &str,
) -> anyhow::Result<()> {
    write_synthetic_failure_at(writer, session_id, 1, error)
}

fn write_synthetic_failure_at(
    writer: &mut impl Write,
    session_id: &str,
    seq: u64,
    error: &str,
) -> anyhow::Result<()> {
    serde_json::to_writer(
        &mut *writer,
        &json!({
            "protocol_version": 1,
            "session_id": session_id,
            "seq": seq,
            "type": "run.failed",
            "payload": { "turn": 0, "error": error, "source": "headless.adapter" }
        }),
    )?;
    writer.write_all(b"\n")?;
    writer.flush()?;
    Ok(())
}

/// Sans-IO Agent Client Protocol agent-side core (bead hsm-acp-server-mode-4we).
pub mod acp;

// The blocking facade moved to `crates/hsm-agent-bindings` when the language
// shells landed (bead hsm-nanocodex-bindings-e5n). It lived here only because
// no bindings crate existed yet, and keeping it here would have put this
// crate's CLI dependencies (clap, reqwest) on the path of every Python
// extension and WASM artifact that wraps it.
