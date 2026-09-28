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

pub use hsm_agent_context::ReasoningItem;
use hsm_agent_core::EventSink;
use hsm_agent_tools::ToolDefinition;
use serde::{Deserialize, Serialize};

use crate::retry::RecoveryCapability;

/// One chat message in provider-agnostic form.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChatMessage {
    pub role: ChatRole,
    pub content: String,
    /// Function calls requested by an assistant message. Empty for ordinary
    /// text and tool-result messages.
    pub tool_calls: Vec<ProviderToolCall>,
    /// Correlation id on a `tool` role result.
    pub tool_call_id: Option<String>,
    /// Private provider continuation state. Adapters replay only items whose
    /// provider tag they understand; this is never assistant-visible text.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub reasoning: Vec<ReasoningItem>,
}

impl ChatMessage {
    #[must_use]
    pub fn text(role: ChatRole, content: impl Into<String>) -> Self {
        Self {
            role,
            content: content.into(),
            tool_calls: Vec::new(),
            tool_call_id: None,
            reasoning: Vec::new(),
        }
    }

    #[must_use]
    pub fn assistant_tool_calls(
        content: impl Into<String>,
        tool_calls: Vec<ProviderToolCall>,
    ) -> Self {
        Self {
            role: ChatRole::Assistant,
            content: content.into(),
            tool_calls,
            tool_call_id: None,
            reasoning: Vec::new(),
        }
    }

    #[must_use]
    pub fn assistant_response(
        content: impl Into<String>,
        tool_calls: Vec<ProviderToolCall>,
        reasoning: Vec<ReasoningItem>,
    ) -> Self {
        Self {
            role: ChatRole::Assistant,
            content: content.into(),
            tool_calls,
            tool_call_id: None,
            reasoning,
        }
    }

    #[must_use]
    pub fn tool_result(call_id: impl Into<String>, content: impl Into<String>) -> Self {
        Self {
            role: ChatRole::Tool,
            content: content.into(),
            tool_calls: Vec::new(),
            tool_call_id: Some(call_id.into()),
            reasoning: Vec::new(),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ChatRole {
    System,
    User,
    Assistant,
    Tool,
}

/// One provider-requested function call in provider-agnostic form.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProviderToolCall {
    pub id: String,
    pub name: String,
    /// Raw JSON arguments. Keeping the original string preserves the exact
    /// provider payload across retries and lets invalid JSON become a failed
    /// tool result rather than a transport panic.
    pub arguments: String,
}

/// Final provider response for one model call.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChatResponse {
    pub message: String,
    /// Empty for a terminal assistant response. Non-empty requests one or more
    /// registered tool calls and requires another model call with results.
    pub tool_calls: Vec<ProviderToolCall>,
    /// Provider-reported total token usage for this call, when available.
    /// Feeds the context manager's accounting; `None` falls back to local
    /// estimates.
    pub total_tokens: Option<u64>,
    /// Provider-reported usage. Missing fields remain unknown rather than zero.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub usage: Option<ProviderUsage>,
    /// Elapsed time from dispatch start to the first streamed output item.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub time_to_first_token_ms: Option<u64>,
    /// Private reasoning continuation items returned by the provider.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub reasoning: Vec<ReasoningItem>,
}

/// Cache and token counters as reported by the provider, with no inferred hits.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProviderUsage {
    pub input_tokens: Option<u64>,
    pub output_tokens: Option<u64>,
    pub cached_input_tokens: Option<u64>,
    pub cache_miss_input_tokens: Option<u64>,
    pub cache_creation_input_tokens: Option<u64>,
    /// Decimal text preserves the provider's reported value without float rounding.
    pub reported_cost_usd: Option<String>,
}

/// Host-owned identity carried by construction through every provider call
/// and tool admission, so a model call or tool effect can be joined back to
/// the run that caused it without the host re-stitching it from session ids.
///
/// Every field is optional: an embedded or test harness has no run. The
/// transport never interprets these values; it forwards them to the journal,
/// the event stream, and (for the journal) lets the host cross-check them
/// against the scope it already holds.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct TraceContext {
    pub company_id: Option<String>,
    pub run_id: Option<String>,
    pub task_id: Option<String>,
    pub correlation_id: Option<String>,
}

impl TraceContext {
    /// No identity: the embedded/test default.
    #[must_use]
    pub const fn none() -> Self {
        Self {
            company_id: None,
            run_id: None,
            task_id: None,
            correlation_id: None,
        }
    }

    #[must_use]
    pub fn for_run(company_id: impl Into<String>, run_id: impl Into<String>) -> Self {
        Self {
            company_id: Some(company_id.into()),
            run_id: Some(run_id.into()),
            task_id: None,
            correlation_id: None,
        }
    }

    #[must_use]
    pub fn task(mut self, task_id: impl Into<String>) -> Self {
        self.task_id = Some(task_id.into());
        self
    }

    #[must_use]
    pub fn correlation(mut self, correlation_id: impl Into<String>) -> Self {
        self.correlation_id = Some(correlation_id.into());
        self
    }

    /// Whether any identity is present.
    #[must_use]
    pub fn is_bound(&self) -> bool {
        self.run_id.is_some() || self.task_id.is_some() || self.correlation_id.is_some()
    }

    /// Event/receipt projection; omitted fields are absent, not null.
    #[must_use]
    pub fn to_json(&self) -> serde_json::Value {
        let mut object = serde_json::Map::new();
        for (key, value) in [
            ("company_id", &self.company_id),
            ("run_id", &self.run_id),
            ("task_id", &self.task_id),
            ("correlation_id", &self.correlation_id),
        ] {
            if let Some(value) = value {
                object.insert(key.to_owned(), serde_json::Value::String(value.clone()));
            }
        }
        serde_json::Value::Object(object)
    }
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
    /// Host-supplied detached results first delivered by this request. The
    /// adapter must claim these inputs atomically with durable dispatch intent;
    /// they are never inferred from model-authored message text.
    pub detached_call_ids: Vec<String>,
    /// Model-visible function definitions for this call.
    pub tools: Vec<ToolDefinition>,
    /// Trusted recovery capability selected by the executor. The journal
    /// persists this exact value so retry authority and recovery evidence
    /// cannot be configured independently.
    pub recovery_capability: RecoveryCapability,
    /// Stable per-(session, turn) key in `CycleKey` format. REUSED on retry.
    pub idempotency_key: String,
    /// 1-based attempt counter.
    pub attempt: u32,
    pub max_attempts: u32,
    /// Sink for retry/attempt telemetry emitted mid-stack.
    pub events: EventSink,
    /// Host identity for this call. Forwarded, never interpreted.
    pub trace: TraceContext,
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
