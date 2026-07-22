//! Headless streaming-JSON adapter over the canonical agent lifecycle.

use std::{
    future::Future,
    io::Write,
    pin::Pin,
    sync::Arc,
    task::{Context, Poll},
    time::Duration,
};

use hsm_agent_core::{Agent, AgentEvent, AgentEventKind};
use hsm_agent_transport::{
    tower::Service, ChatResponse, ProviderAttempt, ProviderTurnExecutor, RecoveryCapability,
    TransportError,
};
use serde_json::json;

#[derive(Clone, Debug)]
pub struct HeadlessConfig {
    pub provider_base_url: String,
    pub api_key: Option<String>,
    pub model: String,
    pub request_timeout: Duration,
    pub max_attempts: u32,
    pub system_prompt: Option<String>,
}

struct Inner {
    http: reqwest::Client,
    config: HeadlessConfig,
}

/// Single-attempt OpenAI-compatible provider adapter. Retry and ambiguous
/// outcome policy remain owned by `hsm-agent-transport`.
#[derive(Clone)]
struct HttpChatService {
    inner: Arc<Inner>,
}

impl HttpChatService {
    fn new(config: HeadlessConfig) -> Self {
        Self {
            inner: Arc::new(Inner {
                http: reqwest::Client::new(),
                config,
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
        "messages": attempt.messages.iter().map(|message| {
            json!({
                "role": match message.role {
                    hsm_agent_transport::ChatRole::System => "system",
                    hsm_agent_transport::ChatRole::User => "user",
                    hsm_agent_transport::ChatRole::Assistant => "assistant",
                },
                "content": message.content,
            })
        }).collect::<Vec<_>>(),
        "stream": false,
    });
    let url = format!(
        "{}/chat/completions",
        inner.config.provider_base_url.trim_end_matches('/')
    );
    let mut request = inner
        .http
        .post(url)
        .timeout(inner.config.request_timeout)
        .header("Idempotency-Key", &attempt.idempotency_key)
        .json(&body);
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
        let parsed: serde_json::Value = response.json().await.map_err(|error| {
            TransportError::ambiguous(format!(
                "provider accepted the request but the response was unreadable: {error}"
            ))
        })?;
        let message = parsed["choices"][0]["message"]["content"]
            .as_str()
            .ok_or_else(|| {
                TransportError::ambiguous(
                    "provider accepted the request but returned no message content",
                )
            })?;
        return Ok(ChatResponse {
            message: message.to_owned(),
            total_tokens: parsed["usage"]["total_tokens"].as_u64(),
        });
    }

    let retry_after = response
        .headers()
        .get("retry-after")
        .and_then(|value| value.to_str().ok())
        .and_then(|value| value.parse::<u64>().ok())
        .map(Duration::from_secs);
    let preview: String = response
        .text()
        .await
        .unwrap_or_default()
        .chars()
        .take(512)
        .collect();
    let transient = status.as_u16() == 408 || status.as_u16() == 429 || status.is_server_error();
    let mut error = TransportError::provider_rejected(
        format!("provider rejected request: {status}: {preview}"),
        !transient,
    );
    if let Some(delay) = retry_after {
        error = error.with_server_delay(delay);
    }
    Err(error)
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
    let service = HttpChatService::new(config);
    let mut executor = ProviderTurnExecutor::new(service, RecoveryCapability::ReconcileOnly)
        .max_attempts(max_attempts);
    if let Some(system_prompt) = system_prompt {
        executor = executor.system_prompt(system_prompt);
    }
    let (agent, mut events) = Agent::builder(executor).session_id(&session_id).build()?;
    let turn = agent.prompt(prompt).await?;
    let mut terminal = None;
    let mut last_seq = 0;

    while let Some(event) = events.recv().await {
        last_seq = event.seq;
        let kind = event.kind;
        write_event(writer, &event)?;
        if kind.is_terminal() {
            terminal = Some(kind);
            break;
        }
    }

    // The driver emits the terminal event before resolving the typed result,
    // so no helper task is needed and no join failure can create a second
    // adapter-owned terminal after the kernel terminal was already written.
    let outcome = turn.result().await;
    let Some(terminal) = terminal else {
        write_synthetic_failure_at(
            writer,
            &session_id,
            last_seq.saturating_add(1),
            &format!("event stream ended before a terminal event after sequence {last_seq}"),
        )?;
        return Ok(false);
    };
    Ok(outcome.is_ok() && terminal == AgentEventKind::RunCompleted)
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
