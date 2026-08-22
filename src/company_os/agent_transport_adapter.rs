//! Base provider service for the embeddable agent transport stack.
//!
//! Implements `hsm_agent_transport`'s base `Service<ProviderAttempt>` over an
//! OpenAI-compatible chat-completions endpoint (OpenRouter and Ollama both
//! speak it), with `ProviderDispatchIntent` journal persistence BEFORE every
//! boundary crossing. This is the monolith side of adoption-plan Phase 2: the
//! crate stack (executor → capability-gated retry → this service) stays
//! Postgres-free; this module supplies the provider specifics and the
//! durability binding.
//!
//! Fail-closed rules, in order:
//! 1. Journal-before-dispatch: if the dispatch intent cannot be persisted the
//!    request NEVER leaves the process ([`BoundaryOutcome::NotDispatched`] —
//!    safe for any capability to retry).
//! 2. Single-attempt semantics: no internal retry, no provider fallback, no
//!    circuit breaker — the Tower stack owns retry and must see every
//!    failure raw. (`LlmClient::chat` is deliberately NOT reused here: its
//!    internal retry chain would nest retries and erase the boundary
//!    classification the capability gate depends on.)
//! 3. Honest classification: connect failures are `NotDispatched`; a
//!    received provider error status is `ProviderRejected` (permanent for
//!    4xx, transient for 408/429/5xx, honouring `Retry-After`); everything
//!    after the request may have left — timeouts, broken streams, unreadable
//!    200 bodies — is `Ambiguous`, which a `ReconcileOnly` capability
//!    surfaces as `ReconciliationRequired` rather than retrying.

use std::{
    future::Future,
    pin::Pin,
    sync::Arc,
    task::{Context, Poll},
    time::Duration,
};

use async_trait::async_trait;
use hsm_agent_transport::{
    tower::Service, ChatResponse, ChatRole, ProviderAttempt, ProviderToolCall, RecoveryCapability,
    SpillStore, TransportError,
};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use uuid::Uuid;

use crate::company_os::{
    provider_recovery::persist_provider_dispatch_intent,
    tool_cycle_journal::ToolCycleJournalRunScope,
    tool_cycle_resume::{CheckpointRecord, ProviderRecoveryCapability},
};

const MAX_PROVIDER_REQUEST_BODY_BYTES: usize = 4 * 1024 * 1024;
const MAX_PROVIDER_RESPONSE_BODY_BYTES: usize = 4 * 1024 * 1024;
const MAX_PROVIDER_ERROR_PREVIEW_BYTES: usize = 2 * 1024;

/// Company OS adapter for the transport crate's oversized tool-result spill
/// seam. It uploads the complete result to the configured object store, then
/// records the tenant-scoped pointer and governance receipt in one Postgres
/// transaction. A failed index/receipt never returns a locator to the model.
pub struct CompanyOsSpillStore {
    pool: sqlx::PgPool,
    company_id: Uuid,
    run_id: Uuid,
    task_id: Option<Uuid>,
    trace_id: Option<Uuid>,
    actor: String,
    governance: Value,
}

impl CompanyOsSpillStore {
    pub fn new(
        pool: sqlx::PgPool,
        company_id: Uuid,
        run_id: Uuid,
        task_id: Option<Uuid>,
        trace_id: Option<Uuid>,
        actor: impl Into<String>,
        governance: Value,
    ) -> anyhow::Result<Self> {
        let actor = actor.into();
        if actor.trim().is_empty() || !governance.is_object() {
            anyhow::bail!(
                "governed spill store requires a non-empty actor and object governance context"
            );
        }
        Ok(Self {
            pool,
            company_id,
            run_id,
            task_id,
            trace_id,
            actor,
            governance,
        })
    }
}

/// Install the governed oversized-result sink on an already-admitted tool
/// registry.  The helper deliberately accepts the immutable Company OS
/// identity and governance envelope at the call site so an interactive or
/// pre-admission registry cannot accidentally acquire artifact authority.
pub fn install_governed_spill_store(
    registry: &mut crate::tools::ToolRegistry,
    pool: sqlx::PgPool,
    company_id: Uuid,
    run_id: Uuid,
    task_id: Option<Uuid>,
    trace_id: Option<Uuid>,
    actor: impl Into<String>,
    governance: Value,
    session_id: impl Into<String>,
) -> anyhow::Result<()> {
    let preview_bytes = std::env::var("HSM_TOOL_SPILL_PREVIEW_BYTES")
        .ok()
        .and_then(|value| value.parse::<usize>().ok())
        .unwrap_or(12 * 1024)
        .clamp(256, 256 * 1024);
    let store = CompanyOsSpillStore::new(
        pool, company_id, run_id, task_id, trace_id, actor, governance,
    )?;
    registry.set_governed_spill_store(Arc::new(store), session_id, preview_bytes);
    Ok(())
}

#[async_trait]
impl SpillStore for CompanyOsSpillStore {
    async fn put(
        &self,
        locator: &str,
        session_id: &str,
        call_id: &str,
        content: &str,
    ) -> Result<(), String> {
        let bytes = content.as_bytes();
        let content_digest = format!("sha256:{:x}", Sha256::digest(bytes));
        let mut tx =
            company_os_core::database::begin_tenant_transaction(&self.pool, self.company_id)
                .await
                .map_err(|error| format!("begin governed spill transaction: {error}"))?;
        // Serialize retries and concurrent workers for the deterministic
        // locator. This makes a repeated put idempotent before touching the
        // object store, and prevents a changed result from overwriting an
        // already-governed artifact under the same session/call identity.
        let lock_key = format!("agent-tool-result-spill:{}:{}", self.company_id, locator);
        sqlx::query("SELECT pg_advisory_xact_lock(hashtextextended($1,0))")
            .bind(&lock_key)
            .execute(&mut *tx)
            .await
            .map_err(|error| format!("lock governed spill locator: {error}"))?;
        let existing: Option<(Uuid, Option<String>, i32)> = sqlx::query_as(
            r#"SELECT id, metadata->>'content_digest', byte_size
                 FROM company_blob_artifacts
                WHERE company_id=$1
                  AND artifact_type='agent_tool_result_spill'
                  AND metadata->>'locator'=$2
                LIMIT 1"#,
        )
        .bind(self.company_id)
        .bind(locator)
        .fetch_optional(&mut *tx)
        .await
        .map_err(|error| format!("check governed spill idempotency: {error}"))?;
        if let Some((artifact_id, Some(existing_digest), existing_size)) = existing {
            if existing_digest != content_digest || existing_size != bytes.len() as i32 {
                return Err(format!(
                    "governed spill locator already owns different content: {locator}"
                ));
            }
            tx.commit()
                .await
                .map_err(|error| format!("commit governed spill idempotency check: {error}"))?;
            tracing::debug!(
                %artifact_id,
                %locator,
                "reused existing governed tool-result spill"
            );
            return Ok(());
        }

        let object =
            match crate::object_storage::put_spill_blob(self.company_id, locator, bytes).await {
                Ok(object) => object,
                Err(error) => {
                    // No object was accepted, so the open transaction can simply
                    // roll back without a compensating delete.
                    return Err(format!("governed spill object upload failed: {error}"));
                }
            };
        let metadata = json!({
            "schema": "company_os.agent_tool_result_spill.v1",
            "locator": locator,
            "session_id": session_id,
            "call_id": call_id,
            "run_id": self.run_id,
            "content_digest": content_digest,
        });
        let artifact_id = match super::blob_artifacts::record_blob_index_tx(
            &mut tx,
            self.company_id,
            "agent_tool_result_spill",
            &object.bucket,
            &object.key,
            object.bytes,
            Some("text/plain; charset=utf-8"),
            self.task_id,
            Some(self.run_id),
            self.trace_id,
            None,
            Some(session_id),
            Some(&metadata),
        )
        .await
        {
            Ok(artifact_id) => artifact_id,
            Err(error) => {
                let cleanup =
                    crate::object_storage::delete_object(&object.bucket, &object.key).await;
                return Err(format!(
                    "index governed spill artifact: {error}; uploaded object cleanup: {}",
                    cleanup.err().unwrap_or_else(|| "ok".to_string())
                ));
            }
        };
        if let Err((_, body)) = super::tool_catalog::record_governed_receipt_idempotent_tx(
            &mut tx,
            self.company_id,
            &self.actor,
            "agent_tool_result_spilled",
            "blob_artifact",
            &artifact_id.to_string(),
            metadata,
            &self.governance,
        )
        .await
        {
            let cleanup = crate::object_storage::delete_object(&object.bucket, &object.key).await;
            return Err(format!(
                "record governed spill receipt: {body:?}; uploaded object cleanup: {}",
                cleanup.err().unwrap_or_else(|| "ok".to_string())
            ));
        }
        if let Err(error) = tx.commit().await {
            // A commit error is ambiguous: PostgreSQL may have committed even
            // though the client lost the acknowledgement. Deleting here could
            // destroy an artifact whose index/receipt is already durable. Keep
            // the object for the reconciliation collector, which can converge
            // the orphan/index pair using the deterministic locator and digest.
            return Err(format!(
                "commit governed spill transaction is ambiguous; object retained for reconciliation (bucket={}, key={}): {error}",
                object.bucket, object.key
            ));
        }
        Ok(())
    }
}

/// Maps the transport crate's capability to the journal contract's. The two
/// enums are deliberately duplicated (crate deps point monolith → crates);
/// this is the single place they meet.
pub fn to_journal_capability(capability: RecoveryCapability) -> ProviderRecoveryCapability {
    match capability {
        RecoveryCapability::ReconcileOnly => ProviderRecoveryCapability::ReconcileOnly,
        RecoveryCapability::IdempotencyAndRetrieval => {
            ProviderRecoveryCapability::IdempotencyAndRetrieval
        }
    }
}

/// Durable sink for dispatch intents, bound per (session, turn).
///
/// Trait-shaped so the service is testable without Postgres; the production
/// implementation below forwards to the encrypted tool-cycle journal.
#[async_trait]
pub trait DispatchIntentJournal: Send + Sync {
    async fn persist_intent(
        &self,
        session_id: &str,
        turn: u64,
        operation_id: &str,
        idempotency_key: &str,
        recovery_payload: &str,
        capability: RecoveryCapability,
    ) -> anyhow::Result<()>;

    async fn persist_accepted_response(
        &self,
        session_id: &str,
        turn: u64,
        operation_id: &str,
        response: &str,
    ) -> anyhow::Result<()>;

    async fn persist_finish(&self, session_id: &str, turn: u64) -> anyhow::Result<()>;
}

/// Production journal binding: persists through the run scope's encrypted
/// `ProviderDispatchIntent` records. Capability arrives on the trusted
/// executor attempt so retry authority and journal evidence cannot diverge.
pub struct RunScopeDispatchJournal {
    run: ToolCycleJournalRunScope,
}

impl RunScopeDispatchJournal {
    pub fn new(run: ToolCycleJournalRunScope) -> Self {
        Self { run }
    }
}

#[async_trait]
impl DispatchIntentJournal for RunScopeDispatchJournal {
    async fn persist_intent(
        &self,
        session_id: &str,
        turn: u64,
        operation_id: &str,
        idempotency_key: &str,
        recovery_payload: &str,
        capability: RecoveryCapability,
    ) -> anyhow::Result<()> {
        let scope = self.run.call(turn);
        if scope.key().session_id != session_id {
            anyhow::bail!(
                "dispatch intent session mismatch: attempt is for a different session than this journal scope"
            );
        }
        persist_provider_dispatch_intent(
            &scope,
            operation_id,
            idempotency_key,
            recovery_payload,
            to_journal_capability(capability),
        )
        .await
    }

    async fn persist_accepted_response(
        &self,
        session_id: &str,
        turn: u64,
        operation_id: &str,
        response: &str,
    ) -> anyhow::Result<()> {
        let scope = self.run.call(turn);
        if scope.key().session_id != session_id {
            anyhow::bail!("accepted response session mismatch");
        }
        scope
            .append(&CheckpointRecord::ProviderAcceptedResponse {
                key: scope.key().clone(),
                operation_id: operation_id.to_owned(),
                response: response.to_owned(),
            })
            .await
            .map(|_| ())
    }

    async fn persist_finish(&self, session_id: &str, turn: u64) -> anyhow::Result<()> {
        let scope = self.run.call(turn);
        if scope.key().session_id != session_id {
            anyhow::bail!("provider finish session mismatch");
        }
        scope
            .append(&CheckpointRecord::ProviderFinish {
                key: scope.key().clone(),
            })
            .await
            .map(|_| ())
    }
}

/// Configuration for one chat transport target.
#[derive(Clone, Debug)]
pub struct ChatTransportConfig {
    /// OpenAI-compatible base URL, e.g. `https://openrouter.ai/api/v1` or
    /// `http://127.0.0.1:11434/v1`.
    pub base_url: String,
    pub api_key: Option<String>,
    pub model: String,
    pub request_timeout: Duration,
}

impl ChatTransportConfig {
    /// Resolves from the same environment contract `LlmClient` uses:
    /// OpenRouter when `OPENROUTER_API_KEY` is set, else Ollama via
    /// `OLLAMA_URL`. Fail-closed: no provider configured is an error, not a
    /// silent default.
    pub fn from_env(model: impl Into<String>) -> anyhow::Result<Self> {
        let model = model.into();
        if let Ok(api_key) = std::env::var("OPENROUTER_API_KEY") {
            let base_url = std::env::var("OPENROUTER_BASE_URL")
                .unwrap_or_else(|_| "https://openrouter.ai/api/v1".to_owned());
            return Ok(Self {
                base_url,
                api_key: Some(api_key),
                model,
                request_timeout: Duration::from_secs(120),
            });
        }
        if let Ok(url) = std::env::var("OLLAMA_URL") {
            return Ok(Self {
                base_url: format!("{}/v1", url.trim_end_matches('/')),
                api_key: None,
                model,
                request_timeout: Duration::from_secs(120),
            });
        }
        anyhow::bail!("no chat transport configured: set OPENROUTER_API_KEY or OLLAMA_URL")
    }
}

struct Inner {
    http: reqwest::Client,
    config: ChatTransportConfig,
    journal: Option<Arc<dyn DispatchIntentJournal>>,
}

/// Single-attempt OpenAI-compatible chat service. Cloneable (shared inner)
/// as `tower::retry::Retry` requires.
#[derive(Clone)]
pub struct HttpChatService {
    inner: Arc<Inner>,
}

impl HttpChatService {
    /// `journal: None` is for tests and non-governed development only;
    /// production construction goes through [`Self::with_journal`].
    #[cfg(test)]
    pub fn new(config: ChatTransportConfig) -> Self {
        Self {
            inner: Arc::new(Inner {
                http: provider_http_client(),
                config,
                journal: None,
            }),
        }
    }

    pub fn with_journal(
        config: ChatTransportConfig,
        journal: Arc<dyn DispatchIntentJournal>,
    ) -> Self {
        Self {
            inner: Arc::new(Inner {
                http: provider_http_client(),
                config,
                journal: Some(journal),
            }),
        }
    }
}

fn provider_http_client() -> reqwest::Client {
    reqwest::Client::builder()
        // A redirect after journal-before-dispatch creates a second boundary
        // crossing with different authority and can forward request material.
        .redirect(reqwest::redirect::Policy::none())
        .build()
        .expect("static provider HTTP client configuration must build")
}

/// Splits a `{session_id}:{turn}` idempotency key (CycleKey format). The
/// session id may itself contain colons; the turn is the final segment.
fn split_cycle_key(idempotency_key: &str) -> Result<(&str, u64), TransportError> {
    let Some((session_id, turn)) = idempotency_key.rsplit_once(':') else {
        return Err(TransportError::not_dispatched(format!(
            "idempotency key {idempotency_key:?} is not in session:turn format"
        )));
    };
    let turn = turn.parse::<u64>().map_err(|_| {
        TransportError::not_dispatched(format!(
            "idempotency key {idempotency_key:?} has a non-numeric turn"
        ))
    })?;
    if session_id.is_empty() {
        return Err(TransportError::not_dispatched(
            "idempotency key has an empty session id",
        ));
    }
    Ok((session_id, turn))
}

async fn dispatch(
    inner: Arc<Inner>,
    attempt: ProviderAttempt,
) -> Result<ChatResponse, TransportError> {
    let body = json!({
        "model": inner.config.model,
        "messages": attempt
            .messages
            .iter()
            .map(openai_message)
            .collect::<Vec<_>>(),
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

    // 1. Journal-before-dispatch. A failure here means the request never
    //    left: NotDispatched, safely retryable by any capability.
    let payload = serde_json::to_vec(&body).map_err(|error| {
        TransportError::not_dispatched(format!("provider request could not be encoded: {error}"))
    })?;
    if payload.len() > MAX_PROVIDER_REQUEST_BODY_BYTES {
        return Err(TransportError::not_dispatched(format!(
            "provider request body exceeds {MAX_PROVIDER_REQUEST_BODY_BYTES} bytes"
        )));
    }
    let cycle = split_cycle_key(&attempt.idempotency_key)?;
    let operation_id = format!("chat:{}:a{}", attempt.idempotency_key, attempt.attempt);
    if let Some(journal) = &inner.journal {
        let (session_id, turn) = cycle;
        let recovery_payload = String::from_utf8_lossy(&payload);
        journal
            .persist_intent(
                session_id,
                turn,
                &operation_id,
                &attempt.idempotency_key,
                &recovery_payload,
                attempt.recovery_capability,
            )
            .await
            .map_err(|error| {
                TransportError::not_dispatched(format!(
                    "dispatch intent could not be journaled; refusing to cross the provider boundary: {error:#}"
                ))
            })?;
    }

    // 2. Single network attempt.
    let url = format!(
        "{}/chat/completions",
        inner.config.base_url.trim_end_matches('/')
    );
    let mut request = inner
        .http
        .post(&url)
        .timeout(inner.config.request_timeout)
        .header("Idempotency-Key", &attempt.idempotency_key)
        .header(reqwest::header::CONTENT_TYPE, "application/json")
        .body(payload);
    if let Some(api_key) = &inner.config.api_key {
        request = request.bearer_auth(api_key);
    }
    let response = request.send().await.map_err(|error| {
        if error.is_connect() {
            // The TCP/TLS connection never came up: provably not dispatched.
            TransportError::not_dispatched(format!("connect failed: {error}"))
        } else {
            // Timeout, interrupted send, or anything else once bytes may
            // have left: unknowable outcome, fail toward reconciliation.
            TransportError::ambiguous(format!("request outcome unknown: {error}"))
        }
    })?;

    // 3. Classify the provider's answer.
    let status = response.status();
    if status.is_success() {
        let bytes = read_response_limited(response, MAX_PROVIDER_RESPONSE_BODY_BYTES)
            .await
            .map_err(|error| {
                // The provider ACCEPTED and answered; we just cannot read it.
                // Retrying would re-run an operation that already succeeded.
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
        if let Some(journal) = &inner.journal {
            let (session_id, turn) = cycle;
            let response_payload = String::from_utf8_lossy(&bytes);
            journal
                .persist_accepted_response(session_id, turn, &operation_id, &response_payload)
                .await
                .map_err(|error| {
                    TransportError::ambiguous(format!(
                        "provider response was accepted but durable response evidence failed: {error:#}"
                    ))
                })?;
            journal
                .persist_finish(session_id, turn)
                .await
                .map_err(|error| {
                    TransportError::ambiguous(format!(
                        "provider response was accepted but durable finish evidence failed: {error:#}"
                    ))
                })?;
        }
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
    // Only a rate-limit response proves a retryable rejection generically.
    // A timeout or 5xx may have been emitted by a proxy after the provider
    // accepted the turn, so classify it Ambiguous and let recovery capability
    // decide whether replay is allowed.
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
                "function": {
                    "name": call.name,
                    "arguments": call.arguments,
                }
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
            let id = call["id"].as_str();
            let name = call["function"]["name"].as_str();
            let arguments = call["function"]["arguments"].as_str();
            match (id, name, arguments) {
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

#[cfg(test)]
mod tests {
    use std::sync::Mutex;

    use axum::{http::StatusCode, response::IntoResponse, routing::post, Router};
    use hsm_agent_core::{Agent, AgentError, EventSink};
    use hsm_agent_runtime::{spawn_agent, TokioRuntime};
    use hsm_agent_transport::{BoundaryOutcome, ChatMessage, ChatRole, ProviderTurnExecutor};
    use tokio::net::TcpListener;

    use super::*;

    /// Records journal/http ordering and can be told to fail.
    struct FakeJournal {
        log: Arc<Mutex<Vec<String>>>,
        fail: bool,
        fail_completion: bool,
    }

    #[async_trait]
    impl DispatchIntentJournal for FakeJournal {
        async fn persist_intent(
            &self,
            session_id: &str,
            turn: u64,
            operation_id: &str,
            idempotency_key: &str,
            _recovery_payload: &str,
            capability: RecoveryCapability,
        ) -> anyhow::Result<()> {
            if self.fail {
                anyhow::bail!("journal unavailable");
            }
            self.log.lock().unwrap().push(format!(
                "intent session={session_id} turn={turn} op={operation_id} key={idempotency_key} capability={capability:?}"
            ));
            Ok(())
        }

        async fn persist_accepted_response(
            &self,
            session_id: &str,
            turn: u64,
            operation_id: &str,
            _response: &str,
        ) -> anyhow::Result<()> {
            if self.fail || self.fail_completion {
                anyhow::bail!("journal unavailable");
            }
            self.log.lock().unwrap().push(format!(
                "accepted session={session_id} turn={turn} op={operation_id}"
            ));
            Ok(())
        }

        async fn persist_finish(&self, session_id: &str, turn: u64) -> anyhow::Result<()> {
            if self.fail {
                anyhow::bail!("journal unavailable");
            }
            self.log
                .lock()
                .unwrap()
                .push(format!("finish session={session_id} turn={turn}"));
            Ok(())
        }
    }

    fn attempt(key: &str) -> ProviderAttempt {
        let (events, _stream) = EventSink::channel("test-session".to_owned());
        ProviderAttempt {
            messages: vec![ChatMessage::text(ChatRole::User, "hello")],
            tools: Vec::new(),
            recovery_capability: RecoveryCapability::ReconcileOnly,
            idempotency_key: key.to_owned(),
            attempt: 1,
            max_attempts: 3,
            events,
        }
    }

    fn config(base_url: String) -> ChatTransportConfig {
        ChatTransportConfig {
            base_url,
            api_key: None,
            model: "test-model".to_owned(),
            request_timeout: Duration::from_millis(500),
        }
    }

    async fn serve(router: Router) -> (String, Arc<Mutex<Vec<String>>>) {
        let log = Arc::new(Mutex::new(Vec::new()));
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base_url = format!("http://{}/v1", listener.local_addr().unwrap());
        let served_log = Arc::clone(&log);
        let router = router.layer(axum::middleware::from_fn(
            move |request: axum::extract::Request, next: axum::middleware::Next| {
                let log = Arc::clone(&served_log);
                async move {
                    log.lock().unwrap().push("http".to_owned());
                    next.run(request).await
                }
            },
        ));
        tokio::spawn(async move {
            axum::serve(listener, router).await.unwrap();
        });
        (base_url, log)
    }

    fn ok_completion() -> axum::Json<serde_json::Value> {
        axum::Json(json!({
            "choices": [{ "message": { "role": "assistant", "content": "hi there" } }]
        }))
    }

    async fn call(service: &HttpChatService, key: &str) -> Result<ChatResponse, TransportError> {
        dispatch(Arc::clone(&service.inner), attempt(key)).await
    }

    #[tokio::test]
    async fn success_parses_message_and_journals_intent_before_http() {
        let (base_url, log) =
            serve(Router::new().route("/v1/chat/completions", post(|| async { ok_completion() })))
                .await;
        let journal = Arc::new(FakeJournal {
            log: Arc::clone(&log),
            fail: false,
            fail_completion: false,
        });
        let service = HttpChatService::with_journal(config(base_url), journal);
        let response = call(&service, "sess:4").await.unwrap();
        assert_eq!(response.message, "hi there");
        let entries = log.lock().unwrap().clone();
        assert_eq!(entries.len(), 4);
        assert!(
            entries[0].starts_with("intent session=sess turn=4 op=chat:sess:4:a1"),
            "journal must precede dispatch: {entries:?}"
        );
        assert_eq!(entries[1], "http");
        assert!(entries[2].starts_with("accepted session=sess turn=4 op=chat:sess:4:a1"));
        assert_eq!(entries[3], "finish session=sess turn=4");
    }

    #[tokio::test]
    async fn journal_failure_never_crosses_the_boundary() {
        let (base_url, log) =
            serve(Router::new().route("/v1/chat/completions", post(|| async { ok_completion() })))
                .await;
        let journal = Arc::new(FakeJournal {
            log: Arc::clone(&log),
            fail: true,
            fail_completion: false,
        });
        let service = HttpChatService::with_journal(config(base_url), journal);
        let error = call(&service, "sess:1").await.unwrap_err();
        assert_eq!(error.boundary, BoundaryOutcome::NotDispatched);
        // No HTTP request was made at all.
        assert!(log.lock().unwrap().is_empty());
    }

    #[tokio::test]
    async fn accepted_response_without_durable_completion_fails_ambiguous() {
        let (base_url, log) =
            serve(Router::new().route("/v1/chat/completions", post(|| async { ok_completion() })))
                .await;
        let journal = Arc::new(FakeJournal {
            log: Arc::clone(&log),
            fail: false,
            fail_completion: true,
        });
        let service = HttpChatService::with_journal(config(base_url), journal);
        let error = call(&service, "sess:9").await.unwrap_err();
        assert_eq!(error.boundary, BoundaryOutcome::Ambiguous);
        assert!(error.message.contains("durable response evidence failed"));
        assert_eq!(
            log.lock()
                .unwrap()
                .iter()
                .filter(|entry| *entry == "http")
                .count(),
            1
        );
    }

    #[tokio::test]
    async fn connect_refused_is_not_dispatched() {
        // Bind then drop a listener so the port is closed.
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base_url = format!("http://{}/v1", listener.local_addr().unwrap());
        drop(listener);
        let service = HttpChatService::new(config(base_url));
        let error = call(&service, "sess:1").await.unwrap_err();
        assert_eq!(error.boundary, BoundaryOutcome::NotDispatched);
    }

    #[tokio::test]
    async fn timeout_after_send_is_ambiguous() {
        let (base_url, _log) = serve(Router::new().route(
            "/v1/chat/completions",
            post(|| async {
                tokio::time::sleep(Duration::from_secs(5)).await;
                ok_completion()
            }),
        ))
        .await;
        let service = HttpChatService::new(config(base_url));
        let error = call(&service, "sess:1").await.unwrap_err();
        assert_eq!(error.boundary, BoundaryOutcome::Ambiguous);
    }

    #[tokio::test]
    async fn client_error_is_permanent_server_error_is_ambiguous() {
        let (base_url, _log) = serve(Router::new().route(
            "/v1/chat/completions",
            post(|body: String| async move {
                if body.contains("permanent") {
                    (StatusCode::BAD_REQUEST, "bad request").into_response()
                } else {
                    (StatusCode::INTERNAL_SERVER_ERROR, "boom").into_response()
                }
            }),
        ))
        .await;
        let service = HttpChatService::new(config(base_url));

        let mut transient = attempt("sess:1");
        transient.messages[0].content = "transient".to_owned();
        let error = dispatch(Arc::clone(&service.inner), transient)
            .await
            .unwrap_err();
        assert_eq!(error.boundary, BoundaryOutcome::Ambiguous);

        let mut permanent = attempt("sess:2");
        permanent.messages[0].content = "permanent".to_owned();
        let error = dispatch(Arc::clone(&service.inner), permanent)
            .await
            .unwrap_err();
        assert_eq!(
            error.boundary,
            BoundaryOutcome::ProviderRejected { permanent: true }
        );
    }

    #[tokio::test]
    async fn retry_after_header_is_honoured() {
        let (base_url, _log) = serve(Router::new().route(
            "/v1/chat/completions",
            post(|| async {
                (
                    StatusCode::TOO_MANY_REQUESTS,
                    [("retry-after", "7")],
                    "slow down",
                )
            }),
        ))
        .await;
        let service = HttpChatService::new(config(base_url));
        let error = call(&service, "sess:1").await.unwrap_err();
        assert_eq!(
            error.boundary,
            BoundaryOutcome::ProviderRejected { permanent: false }
        );
        assert_eq!(error.server_delay, Some(Duration::from_secs(7)));
    }

    #[tokio::test]
    async fn unreadable_success_body_is_ambiguous_not_retryable_noise() {
        let (base_url, _log) = serve(Router::new().route(
            "/v1/chat/completions",
            post(|| async { (StatusCode::OK, "not json at all") }),
        ))
        .await;
        let service = HttpChatService::new(config(base_url));
        let error = call(&service, "sess:1").await.unwrap_err();
        assert_eq!(error.boundary, BoundaryOutcome::Ambiguous);
    }

    #[tokio::test]
    async fn malformed_idempotency_key_fails_before_journal_and_network() {
        let (base_url, log) =
            serve(Router::new().route("/v1/chat/completions", post(|| async { ok_completion() })))
                .await;
        let journal = Arc::new(FakeJournal {
            log: Arc::clone(&log),
            fail: false,
            fail_completion: false,
        });
        let service = HttpChatService::with_journal(config(base_url), journal);
        for bad in ["no-colon", "sess:", ":7", "sess:notanumber"] {
            let error = call(&service, bad).await.unwrap_err();
            assert_eq!(error.boundary, BoundaryOutcome::NotDispatched, "{bad}");
        }
        assert!(log.lock().unwrap().is_empty());
    }

    /// Full stack over real HTTP: executor → capability-gated retry → this
    /// service → axum server. A 429-then-200 script must succeed after one
    /// retry, with a fresh dispatch intent journaled per crossing.
    #[tokio::test]
    async fn full_stack_retries_transient_failures_over_real_http() {
        let hits = Arc::new(Mutex::new(0_u32));
        let route_hits = Arc::clone(&hits);
        let (base_url, log) = serve(Router::new().route(
            "/v1/chat/completions",
            post(move || {
                let hits = Arc::clone(&route_hits);
                async move {
                    let mut count = hits.lock().unwrap();
                    *count += 1;
                    if *count == 1 {
                        (StatusCode::TOO_MANY_REQUESTS, "first rate limited").into_response()
                    } else {
                        ok_completion().into_response()
                    }
                }
            }),
        ))
        .await;
        let journal = Arc::new(FakeJournal {
            log: Arc::clone(&log),
            fail: false,
            fail_completion: false,
        });
        let service = HttpChatService::with_journal(config(base_url), journal);
        let executor = ProviderTurnExecutor::new(
            service,
            RecoveryCapability::ReconcileOnly,
            hsm_agent_transport::DurableTurnCursor::fresh(),
        );
        let (agent, _events) = Agent::builder(executor)
            .session_id("stack-session")
            .build_on(TokioRuntime::current().unwrap())
            .unwrap();
        let result = agent.prompt("hello").await.unwrap().result().await.unwrap();
        assert_eq!(result.final_message, "hi there");
        assert_eq!(*hits.lock().unwrap(), 2);
        let entries = log.lock().unwrap().clone();
        // intent, http (429), intent, http (200), accepted, finish — one
        // durable intent per crossing and durable completion after success.
        let intents: Vec<&String> = entries
            .iter()
            .filter(|entry| entry.starts_with("intent"))
            .collect();
        assert_eq!(intents.len(), 2);
        assert!(intents[0].contains("op=chat:stack-session:1:a1"));
        assert!(intents[1].contains("op=chat:stack-session:1:a2"));
        assert!(intents
            .iter()
            .all(|entry| entry.contains("key=stack-session:1")));
    }

    /// Full stack fail-closed proof over real HTTP: a timeout under
    /// ReconcileOnly must surface ReconciliationRequired after ONE crossing.
    #[tokio::test]
    async fn full_stack_timeout_fails_closed_for_reconcile_only() {
        let hits = Arc::new(Mutex::new(0_u32));
        let route_hits = Arc::clone(&hits);
        let (base_url, _log) = serve(Router::new().route(
            "/v1/chat/completions",
            post(move || {
                let hits = Arc::clone(&route_hits);
                async move {
                    *hits.lock().unwrap() += 1;
                    tokio::time::sleep(Duration::from_secs(5)).await;
                    ok_completion()
                }
            }),
        ))
        .await;
        let service = HttpChatService::new(config(base_url));
        let executor = ProviderTurnExecutor::new(
            service,
            RecoveryCapability::ReconcileOnly,
            hsm_agent_transport::DurableTurnCursor::fresh(),
        );
        let (agent, _events) = spawn_agent(executor).unwrap();
        let outcome = agent.prompt("hello").await.unwrap().result().await;
        assert!(matches!(
            outcome,
            Err(AgentError::ReconciliationRequired(_))
        ));
        assert_eq!(
            *hits.lock().unwrap(),
            1,
            "ambiguous outcome must not be retried"
        );
    }

    #[test]
    fn capability_mapping_is_lossless() {
        assert_eq!(
            to_journal_capability(RecoveryCapability::ReconcileOnly),
            ProviderRecoveryCapability::ReconcileOnly
        );
        assert_eq!(
            to_journal_capability(RecoveryCapability::IdempotencyAndRetrieval),
            ProviderRecoveryCapability::IdempotencyAndRetrieval
        );
    }

    #[test]
    fn from_env_fails_closed_without_provider_config() {
        // Scope guard: this test must not race others via setenv, so it only
        // asserts the error path with both variables absent from a scratch
        // check of the error message construction.
        if std::env::var("OPENROUTER_API_KEY").is_err() && std::env::var("OLLAMA_URL").is_err() {
            assert!(ChatTransportConfig::from_env("m").is_err());
        }
    }
}
