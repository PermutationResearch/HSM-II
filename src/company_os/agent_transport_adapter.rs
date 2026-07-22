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
    tower::Service, ChatResponse, ProviderAttempt, RecoveryCapability, TransportError,
};
use serde_json::json;

use crate::company_os::{
    provider_recovery::persist_provider_dispatch_intent,
    tool_cycle_journal::ToolCycleJournalRunScope, tool_cycle_resume::ProviderRecoveryCapability,
};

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
    ) -> anyhow::Result<()>;
}

/// Production journal binding: persists through the run scope's encrypted
/// `ProviderDispatchIntent` records. Capability is attested from transport
/// configuration at construction — never from a model or tool argument.
pub struct RunScopeDispatchJournal {
    run: ToolCycleJournalRunScope,
    capability: ProviderRecoveryCapability,
}

impl RunScopeDispatchJournal {
    pub fn new(run: ToolCycleJournalRunScope, capability: ProviderRecoveryCapability) -> Self {
        Self { run, capability }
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
            self.capability,
        )
        .await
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
    pub fn new(config: ChatTransportConfig) -> Self {
        Self {
            inner: Arc::new(Inner {
                http: reqwest::Client::new(),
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
                http: reqwest::Client::new(),
                config,
                journal: Some(journal),
            }),
        }
    }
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
            .map(|message| {
                json!({
                    "role": match message.role {
                        hsm_agent_transport::ChatRole::System => "system",
                        hsm_agent_transport::ChatRole::User => "user",
                        hsm_agent_transport::ChatRole::Assistant => "assistant",
                    },
                    "content": message.content,
                })
            })
            .collect::<Vec<_>>(),
        "stream": false,
    });

    // 1. Journal-before-dispatch. A failure here means the request never
    //    left: NotDispatched, safely retryable by any capability.
    if let Some(journal) = &inner.journal {
        let (session_id, turn) = split_cycle_key(&attempt.idempotency_key)?;
        let operation_id = format!("chat:{}:a{}", attempt.idempotency_key, attempt.attempt);
        let payload = body.to_string();
        journal
            .persist_intent(
                session_id,
                turn,
                &operation_id,
                &attempt.idempotency_key,
                &payload,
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
        .json(&body);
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
        let parsed: serde_json::Value = response.json().await.map_err(|error| {
            // The provider ACCEPTED and answered; we just cannot read it.
            // Retrying would re-run an operation that already succeeded.
            TransportError::ambiguous(format!(
                "provider accepted the request but the response was unreadable: {error}"
            ))
        })?;
        let Some(message) = parsed["choices"][0]["message"]["content"].as_str() else {
            return Err(TransportError::ambiguous(
                "provider accepted the request but returned no message content",
            ));
        };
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

#[cfg(test)]
mod tests {
    use std::sync::Mutex;

    use axum::{http::StatusCode, response::IntoResponse, routing::post, Router};
    use hsm_agent_core::{Agent, AgentError, EventSink};
    use hsm_agent_transport::{BoundaryOutcome, ChatMessage, ChatRole, ProviderTurnExecutor};
    use tokio::net::TcpListener;

    use super::*;

    /// Records journal/http ordering and can be told to fail.
    struct FakeJournal {
        log: Arc<Mutex<Vec<String>>>,
        fail: bool,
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
        ) -> anyhow::Result<()> {
            if self.fail {
                anyhow::bail!("journal unavailable");
            }
            self.log.lock().unwrap().push(format!(
                "intent session={session_id} turn={turn} op={operation_id} key={idempotency_key}"
            ));
            Ok(())
        }
    }

    fn attempt(key: &str) -> ProviderAttempt {
        let (events, _stream) = EventSink::channel("test-session".to_owned());
        ProviderAttempt {
            messages: vec![ChatMessage {
                role: ChatRole::User,
                content: "hello".to_owned(),
            }],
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
        });
        let service = HttpChatService::with_journal(config(base_url), journal);
        let response = call(&service, "sess:4").await.unwrap();
        assert_eq!(response.message, "hi there");
        let entries = log.lock().unwrap().clone();
        assert_eq!(entries.len(), 2);
        assert!(
            entries[0].starts_with("intent session=sess turn=4 op=chat:sess:4:a1"),
            "journal must precede dispatch: {entries:?}"
        );
        assert_eq!(entries[1], "http");
    }

    #[tokio::test]
    async fn journal_failure_never_crosses_the_boundary() {
        let (base_url, log) =
            serve(Router::new().route("/v1/chat/completions", post(|| async { ok_completion() })))
                .await;
        let journal = Arc::new(FakeJournal {
            log: Arc::clone(&log),
            fail: true,
        });
        let service = HttpChatService::with_journal(config(base_url), journal);
        let error = call(&service, "sess:1").await.unwrap_err();
        assert_eq!(error.boundary, BoundaryOutcome::NotDispatched);
        // No HTTP request was made at all.
        assert!(log.lock().unwrap().is_empty());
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
    async fn client_error_is_permanent_server_error_is_transient() {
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
        assert_eq!(
            error.boundary,
            BoundaryOutcome::ProviderRejected { permanent: false }
        );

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
        });
        let service = HttpChatService::with_journal(config(base_url), journal);
        for bad in ["no-colon", "sess:", ":7", "sess:notanumber"] {
            let error = call(&service, bad).await.unwrap_err();
            assert_eq!(error.boundary, BoundaryOutcome::NotDispatched, "{bad}");
        }
        assert!(log.lock().unwrap().is_empty());
    }

    /// Full stack over real HTTP: executor → capability-gated retry → this
    /// service → axum server. A 500-then-200 script must succeed after one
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
                        (StatusCode::INTERNAL_SERVER_ERROR, "first fails").into_response()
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
        });
        let service = HttpChatService::with_journal(config(base_url), journal);
        let executor = ProviderTurnExecutor::new(service, RecoveryCapability::ReconcileOnly);
        let (agent, _events) = Agent::builder(executor)
            .session_id("stack-session")
            .build()
            .unwrap();
        let result = agent.prompt("hello").await.unwrap().result().await.unwrap();
        assert_eq!(result.final_message, "hi there");
        assert_eq!(*hits.lock().unwrap(), 2);
        let entries = log.lock().unwrap().clone();
        // intent, http (500), intent, http (200) — one durable intent per
        // boundary crossing, same idempotency key, distinct attempt ids.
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
        let executor = ProviderTurnExecutor::new(service, RecoveryCapability::ReconcileOnly);
        let (agent, _events) = Agent::new(executor).unwrap();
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
