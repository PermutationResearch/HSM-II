//! Provider attempt request/response types for the Tower stack.
//!
//! ## Provenance (Apache-2.0 §4)
//!
//! Derived from nanocodex `crates/nanocodex-service/src/attempt.rs` and
//! `service_error.rs`, pinned at commit
//! `81386c9885c96c91fba235d634e391b198e660f1`
//! (<https://github.com/gakonst/nanocodex>, `MIT OR Apache-2.0`,
//! Copyright (c) 2026 Nanocodex Contributors). Vendored reference source lives
//! at `third_party/nanocodex/`; see its `PROVENANCE.md`.
//!
//! **Modifications from upstream:**
//! - Requests are provider-agnostic chat messages, not OpenAI Responses wire
//!   items; the base service maps them to its provider's format.
//! - The attempt carries a stable idempotency key in Company OS
//!   `CycleKey::as_idempotency_key` format (`{session_id}:{turn}`), reused
//!   verbatim across retries — the resume contract in
//!   `src/company_os/tool_cycle_resume.rs` depends on that reuse.
//! - Error classification replaces upstream's connection-phase enum with
//!   [`BoundaryOutcome`]: what matters for fail-closed recovery is not where a
//!   failure happened but whether the request may have crossed the provider
//!   boundary with an unknown outcome.
//!
//! Ported unchanged: the observer-in-request pattern (the attempt carries its
//! event sink so retry middleware can emit without extra plumbing), and
//! attempt/max-attempt bookkeeping with `prepare_retry`.

use std::time::Duration;

use hsm_agent_core::EventSink;
use serde::{Deserialize, Serialize};

/// One chat message in provider-agnostic form.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChatMessage {
    pub role: ChatRole,
    pub content: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ChatRole {
    System,
    User,
    Assistant,
}

/// Final provider response for one model call.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ChatResponse {
    pub message: String,
    /// Provider-reported total token usage for this call, when available.
    /// Feeds the context manager's accounting; `None` falls back to local
    /// estimates.
    pub total_tokens: Option<u64>,
}

/// One dispatch attempt travelling through the Tower stack.
///
/// Cloneable because `tower::retry` retains a clone for the next attempt; the
/// idempotency key is part of the clone, which is what guarantees its reuse.
#[derive(Clone)]
pub struct ProviderAttempt {
    /// Full conversation for this call; the transport is stateless across
    /// calls, the executor owns history.
    pub messages: Vec<ChatMessage>,
    /// Stable per-(session, turn) key in `CycleKey` format. REUSED on retry.
    pub idempotency_key: String,
    /// 1-based attempt counter.
    pub attempt: u32,
    pub max_attempts: u32,
    /// Sink for retry/attempt telemetry emitted mid-stack.
    pub events: EventSink,
}

impl ProviderAttempt {
    /// Advances bookkeeping for the next attempt. Returns `false` when the
    /// attempt budget is exhausted.
    pub fn prepare_retry(&mut self) -> bool {
        if self.attempt >= self.max_attempts {
            return false;
        }
        self.attempt += 1;
        true
    }
}

/// Whether a failed attempt may have crossed the provider boundary.
///
/// This is the load-bearing distinction for fail-closed recovery: retrying a
/// request whose outcome the provider may already have accepted is a duplicate
/// side effect unless the transport can prove deduplication.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BoundaryOutcome {
    /// The request provably never reached the provider (connect/encode
    /// failure). Safe for any transport to retry.
    NotDispatched,
    /// The provider itself reported a terminal failure for this request
    /// (e.g. HTTP 429/5xx response received). The outcome is known — not
    /// accepted — so retry is safe; `permanent` marks failures (4xx-class)
    /// that will not succeed on retry and must surface immediately.
    ProviderRejected { permanent: bool },
    /// The request crossed (or may have crossed) the boundary and no terminal
    /// outcome was observed: send failure mid-flight, stream EOF without a
    /// finish marker, idle timeout. Only an idempotency-and-retrieval-capable
    /// transport may retry this, reusing the exact key; everyone else stops
    /// for reconciliation.
    Ambiguous,
}

/// Typed failure produced by a base provider service.
#[derive(Clone, Debug, thiserror::Error)]
#[error("{message}")]
pub struct TransportError {
    pub message: String,
    pub boundary: BoundaryOutcome,
    /// Server-requested backoff (e.g. `Retry-After`), honoured over local
    /// exponential delay when present.
    pub server_delay: Option<Duration>,
}

impl TransportError {
    #[must_use]
    pub fn not_dispatched(message: impl Into<String>) -> Self {
        Self {
            message: message.into(),
            boundary: BoundaryOutcome::NotDispatched,
            server_delay: None,
        }
    }

    #[must_use]
    pub fn provider_rejected(message: impl Into<String>, permanent: bool) -> Self {
        Self {
            message: message.into(),
            boundary: BoundaryOutcome::ProviderRejected { permanent },
            server_delay: None,
        }
    }

    #[must_use]
    pub fn ambiguous(message: impl Into<String>) -> Self {
        Self {
            message: message.into(),
            boundary: BoundaryOutcome::Ambiguous,
            server_delay: None,
        }
    }

    #[must_use]
    pub fn with_server_delay(mut self, delay: Duration) -> Self {
        self.server_delay = Some(delay);
        self
    }
}
