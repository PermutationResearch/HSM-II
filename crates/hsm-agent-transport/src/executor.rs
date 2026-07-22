//! `TurnExecutor` over a Tower provider stack.
//!
//! ## Provenance (Apache-2.0 §4)
//!
//! Derived from the driver/model-run split in nanocodex
//! `crates/nanocodex/src/agent.rs` and `crates/nanocodex-service/src/service.rs`,
//! pinned at commit `81386c9885c96c91fba235d634e391b198e660f1`
//! (<https://github.com/gakonst/nanocodex>, `MIT OR Apache-2.0`,
//! Copyright (c) 2026 Nanocodex Contributors). Vendored reference source lives
//! at `third_party/nanocodex/`; see its `PROVENANCE.md`.
//!
//! **Modifications from upstream:**
//! - Session continuity is retained history resent per call, not
//!   `previous_response_id` on a persistent WebSocket; upstream's
//!   reconnect-and-replay durability is deliberately not ported (adoption
//!   plan §2) — recovery belongs to the tool-cycle journal.
//! - Ambiguous transport failures surface as the typed
//!   `AgentError::ReconciliationRequired`, never as a retryable error.
//! - Idempotency keys are `{session_id}:{turn}` per the Company OS
//!   `CycleKey` contract.

use hsm_agent_context::{ContextConfig, ContextManager, MessageRole, OutputPart, TranscriptItem};
use hsm_agent_core::{
    AgentError, AgentEventKind, EventSink, Prompt, TurnCancellation, TurnExecutor,
};
use tower::{retry::Retry, Service, ServiceExt};

use crate::{
    attempt::{
        BoundaryOutcome, ChatMessage, ChatResponse, ChatRole, ProviderAttempt, TransportError,
    },
    retry::{ProviderRetryPolicy, RecoveryCapability},
};

/// Default attempt budget per model call, matching upstream's max attempts.
const DEFAULT_MAX_ATTEMPTS: u32 = 3;

/// Turn executor dispatching through a capability-gated Tower retry stack.
///
/// `S` is the base provider service (an HTTP adapter, or a fake in tests). It
/// sees provider-agnostic [`ProviderAttempt`]s and maps them to its wire
/// format. The executor owns conversation history; the transport is stateless
/// across calls.
pub struct ProviderTurnExecutor<S>
where
    S: Service<ProviderAttempt, Response = ChatResponse, Error = TransportError>,
{
    service: Retry<ProviderRetryPolicy, S>,
    system_prompt: Option<String>,
    context: ContextManager,
    turn: u64,
    max_attempts: u32,
}

impl<S> ProviderTurnExecutor<S>
where
    S: Service<ProviderAttempt, Response = ChatResponse, Error = TransportError>
        + Clone
        + Send
        + 'static,
    S::Future: Send,
{
    /// Wraps `service` in the retry stack gated on `capability`.
    ///
    /// `capability` must come from trusted provider configuration — never
    /// from a model or tool argument (tool_cycle_resume contract).
    #[must_use]
    pub fn new(service: S, capability: RecoveryCapability) -> Self {
        Self {
            service: Retry::new(ProviderRetryPolicy::new(capability), service),
            system_prompt: None,
            context: ContextManager::new(ContextConfig::default()),
            turn: 0,
            max_attempts: DEFAULT_MAX_ATTEMPTS,
        }
    }

    /// Replaces the context-management configuration (window size, caps).
    #[must_use]
    pub fn context_config(mut self, config: ContextConfig) -> Self {
        self.context = ContextManager::new(config);
        self
    }

    /// Read access to the managed transcript and its token accounting.
    pub fn context(&self) -> &ContextManager {
        &self.context
    }

    /// Sets the stable system prompt sent as the first message of every call.
    #[must_use]
    pub fn system_prompt(mut self, prompt: impl Into<String>) -> Self {
        self.system_prompt = Some(prompt.into());
        self
    }

    /// Overrides the per-call attempt budget.
    #[must_use]
    pub fn max_attempts(mut self, max_attempts: u32) -> Self {
        self.max_attempts = max_attempts.max(1);
        self
    }

    fn messages_for(&self, instruction: &str) -> Vec<ChatMessage> {
        let items = self.context.prompt_items();
        let mut messages = Vec::with_capacity(items.len() + 2);
        if let Some(system) = &self.system_prompt {
            messages.push(ChatMessage {
                role: ChatRole::System,
                content: system.clone(),
            });
        }
        messages.extend(items.iter().filter_map(chat_message));
        messages.push(ChatMessage {
            role: ChatRole::User,
            content: instruction.to_owned(),
        });
        messages
    }
}

/// Provider-facing rendering of one transcript item. Tool calls/outputs and
/// installed compaction summaries render as plain-text turns until the tool
/// loop lands; the mapping is total so nothing silently drops.
fn chat_message(item: &TranscriptItem) -> Option<ChatMessage> {
    match item {
        TranscriptItem::Message { role, content } => Some(ChatMessage {
            role: match role {
                MessageRole::System => ChatRole::System,
                MessageRole::User => ChatRole::User,
                MessageRole::Assistant => ChatRole::Assistant,
            },
            content: content.clone(),
        }),
        TranscriptItem::Compaction { summary } => Some(ChatMessage {
            role: ChatRole::Assistant,
            content: format!("[conversation summary] {summary}"),
        }),
        TranscriptItem::ToolCall {
            call_id,
            name,
            arguments,
        } => Some(ChatMessage {
            role: ChatRole::Assistant,
            content: format!("[tool call {call_id}] {name}({arguments})"),
        }),
        TranscriptItem::ToolOutput { call_id, parts } => {
            let text: String = parts
                .iter()
                .filter_map(|part| match part {
                    OutputPart::Text { text } => Some(text.as_str()),
                    OutputPart::Image { .. } | OutputPart::Encrypted { .. } => None,
                })
                .collect::<Vec<_>>()
                .join("\n");
            Some(ChatMessage {
                role: ChatRole::User,
                content: format!("[tool result {call_id}] {text}"),
            })
        }
    }
}

impl<S> TurnExecutor for ProviderTurnExecutor<S>
where
    S: Service<ProviderAttempt, Response = ChatResponse, Error = TransportError>
        + Clone
        + Send
        + 'static,
    S::Future: Send,
{
    async fn execute(
        &mut self,
        prompt: Prompt,
        events: &EventSink,
        _cancellation: TurnCancellation,
    ) -> Result<String, AgentError> {
        self.turn += 1;
        // Budgeting governs the live turn: over-window trailing tool outputs
        // are rewritten (receipted) before this dispatch is assembled.
        let trimmed = self.context.trim_tool_outputs_to_fit_window();
        if trimmed > 0 {
            drop(events.emit(
                AgentEventKind::ModelCallStarted,
                serde_json::json!({
                    "turn": self.turn,
                    "note": "context trim",
                    "tool_outputs_rewritten": trimmed,
                }),
            ));
        }
        // CycleKey::as_idempotency_key format; stable for this (session, turn)
        // and therefore identical across every retry of this call.
        let idempotency_key = format!("{}:{}", events.session_id(), self.turn);
        let attempt = ProviderAttempt {
            messages: self.messages_for(&prompt.instruction),
            idempotency_key,
            attempt: 1,
            max_attempts: self.max_attempts,
            events: events.clone(),
        };
        drop(events.emit(
            AgentEventKind::ModelCallStarted,
            serde_json::json!({ "turn": self.turn, "max_attempts": self.max_attempts }),
        ));
        let outcome = self
            .service
            .ready()
            .await
            .map_err(map_transport_error)?
            .call(attempt)
            .await;
        match outcome {
            Ok(response) => {
                drop(events.emit(
                    AgentEventKind::ModelCallCompleted,
                    serde_json::json!({ "turn": self.turn }),
                ));
                // History advances only on success: a failed turn leaves no
                // half-recorded exchange for the next turn to build on.
                self.context.record_items([
                    TranscriptItem::user(prompt.instruction),
                    TranscriptItem::assistant(response.message.clone()),
                ]);
                self.context.update_reported_tokens(response.total_tokens);
                Ok(response.message)
            }
            Err(error) => {
                drop(events.emit(
                    AgentEventKind::ModelCallFailed,
                    serde_json::json!({
                        "turn": self.turn,
                        "error": error.message,
                        "reconciliation_required":
                            matches!(error.boundary, BoundaryOutcome::Ambiguous),
                    }),
                ));
                Err(map_transport_error(error))
            }
        }
    }
}

fn map_transport_error(error: TransportError) -> AgentError {
    match error.boundary {
        // An ambiguous outcome that survived the retry policy means the
        // transport could not prove it either way: fail closed, typed.
        BoundaryOutcome::Ambiguous => AgentError::ReconciliationRequired(error.message),
        BoundaryOutcome::NotDispatched | BoundaryOutcome::ProviderRejected { .. } => {
            AgentError::Turn(error.message)
        }
    }
}
