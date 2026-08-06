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

use hsm_agent_context::{
    CompactionGate, ContextConfig, ContextManager, DeferredCompactor, DeferredConfig,
    DeferredOutcome, MessageRole, OutputPart, SummaryProvider, TranscriptItem,
};
use hsm_agent_core::{
    AgentError, AgentEventKind, EventSink, Prompt, TurnCancellation, TurnExecutor,
};
use hsm_agent_tools::{ToolContext, ToolExecution, ToolInput, Tools};
use std::sync::Arc;
use tower::{retry::Retry, Service, ServiceExt};

use crate::{
    attempt::{
        BoundaryOutcome, ChatMessage, ChatResponse, ChatRole, ProviderAttempt, ProviderToolCall,
        TransportError,
    },
    retry::{ProviderRetryPolicy, RecoveryCapability},
};

/// Default attempt budget per model call, matching upstream's max attempts.
const DEFAULT_MAX_ATTEMPTS: u32 = 3;
const DEFAULT_MAX_MODEL_CALLS: u32 = 32;
const MAX_TOOL_CALLS_PER_RESPONSE: usize = 64;
const MAX_PROMPT_BYTES: usize = 1024 * 1024;

/// Durable high-water mark for provider model-call ids in one session.
///
/// Callers reconstructing an executor for an existing session must load the
/// last allocated turn from their durable dispatch journal and pass it to
/// [`ProviderTurnExecutor::new`]. A fresh durable session uses [`Self::fresh`].
/// The next provider call is allocated `last + 1`.
///
/// The wrapper makes the recovery boundary explicit at construction sites;
/// it does not itself persist. Persistence must happen before the provider
/// boundary is crossed (the Company OS adapter does this in its dispatch
/// journal).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DurableTurnCursor {
    last_allocated: u64,
}

/// Durable decision returned before a registered tool may execute.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ToolAdmission {
    /// The journal durably claimed this fresh call; execution may begin.
    Execute,
    /// A durable result already exists; replay it without re-executing.
    Replay(ToolExecution),
    /// A prior claim has no durable result and cannot be proven safe to replay.
    ReconciliationRequired(String),
}

/// Crash-safe journal binding for model-requested registered tools.
///
/// `admit` must durably record/resolve the call before returning `Execute`.
/// `complete` must durably persist the exact result after execution. A failure
/// in either method stops the model loop; an effect is never silently retried.
#[async_trait::async_trait]
pub trait ToolExecutionJournal: Send + Sync {
    async fn admit(
        &self,
        session_id: &str,
        turn: u64,
        call: &ProviderToolCall,
    ) -> Result<ToolAdmission, String>;

    async fn complete(
        &self,
        session_id: &str,
        turn: u64,
        call: &ProviderToolCall,
        result: &ToolExecution,
    ) -> Result<(), String>;
}

impl DurableTurnCursor {
    /// Cursor for a new session whose durable journal contains no calls.
    #[must_use]
    pub const fn fresh() -> Self {
        Self { last_allocated: 0 }
    }

    /// Restores the high-water mark read from a durable dispatch journal.
    #[must_use]
    pub const fn from_last_allocated(last_allocated: u64) -> Self {
        Self { last_allocated }
    }
}

/// The deferred-compaction lane injected into the executor: the crate-side
/// state machine plus the monolith-bound gate and summary provider. The
/// executor drives it at turn boundaries; the gate remains the authority.
pub struct DeferredCompactionLane {
    compactor: DeferredCompactor,
    gate: Arc<dyn CompactionGate + Send + Sync>,
    provider: Arc<dyn SummaryProvider + Send + Sync>,
}

impl DeferredCompactionLane {
    #[must_use]
    pub fn new(
        config: DeferredConfig,
        gate: Arc<dyn CompactionGate + Send + Sync>,
        provider: Arc<dyn SummaryProvider + Send + Sync>,
    ) -> Self {
        Self {
            compactor: DeferredCompactor::new(config),
            gate,
            provider,
        }
    }
}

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
    tools: Tools,
    tool_journal: Option<Arc<dyn ToolExecutionJournal>>,
    deferred: Option<DeferredCompactionLane>,
    turn: u64,
    max_attempts: u32,
    max_model_calls: u32,
    recovery_capability: RecoveryCapability,
}

impl<S> ProviderTurnExecutor<S>
where
    S: Service<ProviderAttempt, Response = ChatResponse, Error = TransportError>
        + Clone
        + Send
        + 'static,
    S::Future: Send,
{
    /// Wraps `service` in the retry stack gated on `capability`, restoring the
    /// session's mandatory durable provider-call cursor.
    ///
    /// `capability` must come from trusted provider configuration — never
    /// from a model or tool argument (tool_cycle_resume contract).
    #[must_use]
    pub fn new(
        service: S,
        capability: RecoveryCapability,
        durable_cursor: DurableTurnCursor,
    ) -> Self {
        Self {
            service: Retry::new(ProviderRetryPolicy::new(capability), service),
            system_prompt: None,
            context: ContextManager::new(ContextConfig::default()),
            tools: Tools::builder()
                .build()
                .expect("an empty tool registry is valid"),
            tool_journal: None,
            deferred: None,
            turn: durable_cursor.last_allocated,
            max_attempts: DEFAULT_MAX_ATTEMPTS,
            max_model_calls: DEFAULT_MAX_MODEL_CALLS,
            recovery_capability: capability,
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

    /// Installs the validated heterogeneous registry used for model-requested
    /// function calls. Unknown calls become failed tool results returned to the
    /// model; they never bypass registry validation.
    #[must_use]
    pub fn tools(mut self, tools: Tools) -> Self {
        self.tools = tools;
        self
    }

    /// Installs the mandatory durable admission/result journal for registered
    /// tool execution. Exposing registered tools without this seam fails
    /// before the provider is called.
    #[must_use]
    pub fn tool_journal(mut self, journal: Arc<dyn ToolExecutionJournal>) -> Self {
        self.tool_journal = Some(journal);
        self
    }

    /// Installs the deferred-compaction lane. Without it the executor never
    /// compacts — only the receipted truncation paths run (status quo).
    #[must_use]
    pub fn deferred_compaction(mut self, lane: DeferredCompactionLane) -> Self {
        self.deferred = Some(lane);
        self
    }

    /// Drives the deferred lane once and emits a `context.compaction` event
    /// for every significant outcome. Quiet states (idle/observing) stay
    /// silent so the event stream carries signal, not polling noise.
    fn drive_deferred(&mut self, events: &EventSink, phase: &str, forced: bool) {
        let Some(lane) = &mut self.deferred else {
            return;
        };
        let outcome = if forced {
            lane.compactor
                .force(&mut self.context, lane.gate.as_ref(), lane.provider.as_ref())
        } else {
            lane.compactor
                .tick(&mut self.context, lane.gate.as_ref(), lane.provider.as_ref())
        };
        let payload = match &outcome {
            DeferredOutcome::Idle
            | DeferredOutcome::Observing { .. }
            | DeferredOutcome::NotPlannable => None,
            DeferredOutcome::Planned => Some(serde_json::json!({ "outcome": "planned" })),
            DeferredOutcome::Repaired { misses } => {
                Some(serde_json::json!({ "outcome": "repaired", "misses": misses }))
            }
            DeferredOutcome::Installed {
                receipt,
                validation,
            } => Some(serde_json::json!({
                "outcome": "installed",
                "receipt": receipt,
                "validation": validation,
            })),
            DeferredOutcome::Refused { reason } => {
                Some(serde_json::json!({ "outcome": "refused", "reason": reason }))
            }
            DeferredOutcome::Invalidated => {
                Some(serde_json::json!({ "outcome": "invalidated" }))
            }
        };
        if let Some(mut payload) = payload {
            payload["turn"] = serde_json::json!(self.turn);
            payload["phase"] = serde_json::json!(phase);
            drop(events.emit(AgentEventKind::ContextCompaction, payload));
        }
    }

    /// Overrides the per-call attempt budget.
    #[must_use]
    pub fn max_attempts(mut self, max_attempts: u32) -> Self {
        self.max_attempts = max_attempts.max(1);
        self
    }

    /// Bounds model → tool → model continuation so a provider cannot create an
    /// unending tool loop inside one accepted turn.
    #[must_use]
    pub fn max_model_calls(mut self, max_model_calls: u32) -> Self {
        self.max_model_calls = max_model_calls.max(1);
        self
    }

    fn messages_for(&self, pending: &[ChatMessage]) -> Vec<ChatMessage> {
        let items = self.context.prompt_items();
        let mut messages = Vec::with_capacity(items.len() + pending.len() + 1);
        if let Some(system) = &self.system_prompt {
            messages.push(ChatMessage::text(ChatRole::System, system));
        }
        append_transcript_messages(&mut messages, &items);
        messages.extend_from_slice(pending);
        messages
    }
}

/// Provider-facing rendering of committed transcript history. Consecutive tool
/// calls are reconstructed as one assistant call batch so subsequent `tool`
/// messages remain valid OpenAI-compatible chat history.
fn append_transcript_messages(messages: &mut Vec<ChatMessage>, items: &[TranscriptItem]) {
    let mut index = 0;
    while index < items.len() {
        match &items[index] {
            TranscriptItem::Message { role, content } => messages.push(ChatMessage::text(
                match role {
                    MessageRole::System => ChatRole::System,
                    MessageRole::User => ChatRole::User,
                    MessageRole::Assistant => ChatRole::Assistant,
                },
                content,
            )),
            TranscriptItem::Compaction { summary } => messages.push(ChatMessage::text(
                ChatRole::Assistant,
                format!("[conversation summary] {summary}"),
            )),
            TranscriptItem::ToolCall { .. } => {
                let mut calls = Vec::new();
                while let Some(TranscriptItem::ToolCall {
                    call_id,
                    name,
                    arguments,
                }) = items.get(index)
                {
                    calls.push(ProviderToolCall {
                        id: call_id.clone(),
                        name: name.clone(),
                        arguments: arguments.clone(),
                    });
                    index += 1;
                }
                messages.push(ChatMessage::assistant_tool_calls("", calls));
                continue;
            }
            TranscriptItem::ToolOutput { call_id, parts } => {
                let text = parts
                    .iter()
                    .filter_map(|part| match part {
                        OutputPart::Text { text } => Some(text.as_str()),
                        OutputPart::Image { .. } | OutputPart::Encrypted { .. } => None,
                    })
                    .collect::<Vec<_>>()
                    .join("\n");
                messages.push(ChatMessage::tool_result(call_id, text));
            }
        }
        index += 1;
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
        cancellation: TurnCancellation,
    ) -> Result<String, AgentError> {
        if !self.tools.definitions().is_empty() && self.tool_journal.is_none() {
            return Err(AgentError::Turn(
                "registered provider tools require a durable execution journal".to_owned(),
            ));
        }
        if prompt.instruction.len() > MAX_PROMPT_BYTES {
            return Err(AgentError::Turn(format!(
                "prompt exceeds {MAX_PROMPT_BYTES} bytes"
            )));
        }
        let mut pending_messages = vec![ChatMessage::text(ChatRole::User, &prompt.instruction)];
        let mut pending_transcript = vec![TranscriptItem::user(prompt.instruction)];

        for model_call in 1..=self.max_model_calls {
            if cancellation.is_cancelled() {
                return Err(AgentError::Cancelled);
            }
            self.turn += 1;
            // Over the actual window (not merely the compact threshold): the
            // deferred lane must settle now — this is the blocking path.
            if self.context.active_context_tokens() >= self.context.config().context_window_tokens {
                self.drive_deferred(events, "pre_call", true);
            }
            // Budgeting governs the committed history. Pending calls/results
            // belong to this atomic turn and are never rewritten before the
            // provider has consumed them.
            let trimmed = self.context.trim_tool_outputs_to_fit_window();
            if trimmed > 0 {
                // Host contract: any external history mutation drops the
                // pending candidate; the lane re-plans from live state.
                if let Some(lane) = &mut self.deferred {
                    lane.compactor.invalidate();
                }
                drop(events.emit(
                    AgentEventKind::ModelCallStarted,
                    serde_json::json!({
                        "turn": self.turn,
                        "note": "context trim",
                        "tool_outputs_rewritten": trimmed,
                    }),
                ));
            }
            let attempt = ProviderAttempt {
                messages: self.messages_for(&pending_messages),
                tools: self.tools.definitions(),
                recovery_capability: self.recovery_capability,
                idempotency_key: format!("{}:{}", events.session_id(), self.turn),
                attempt: 1,
                max_attempts: self.max_attempts,
                events: events.clone(),
            };
            drop(events.emit(
                AgentEventKind::ModelCallStarted,
                serde_json::json!({
                    "turn": self.turn,
                    "model_call": model_call,
                    "max_attempts": self.max_attempts
                }),
            ));
            let outcome = self
                .service
                .ready()
                .await
                .map_err(map_transport_error)?
                .call(attempt)
                .await;
            let response = match outcome {
                Ok(response) => response,
                Err(error) => {
                    drop(events.emit(
                        AgentEventKind::ModelCallFailed,
                        serde_json::json!({
                            "turn": self.turn,
                            "model_call": model_call,
                            "error": error.message,
                            "reconciliation_required":
                                matches!(error.boundary, BoundaryOutcome::Ambiguous),
                        }),
                    ));
                    return Err(map_transport_error(error));
                }
            };
            drop(events.emit(
                AgentEventKind::ModelCallCompleted,
                serde_json::json!({ "turn": self.turn, "model_call": model_call }),
            ));
            self.context.update_reported_tokens(response.total_tokens);

            if response.tool_calls.is_empty() {
                if response.message.is_empty() {
                    return Err(AgentError::Turn(
                        "provider returned neither assistant content nor tool calls".to_owned(),
                    ));
                }
                pending_transcript.push(TranscriptItem::assistant(response.message.clone()));
                // History advances only after a final response. Any provider or
                // tool-loop failure leaves no half-recorded exchange behind.
                self.context.record_items(pending_transcript);
                // Turn committed: drive the deferred lane (plan at the soft
                // threshold, observe, validate, install through the gate).
                self.drive_deferred(events, "turn_commit", false);
                return Ok(response.message);
            }
            if response.tool_calls.len() > MAX_TOOL_CALLS_PER_RESPONSE {
                return Err(AgentError::Turn(format!(
                    "provider requested {} tools in one response; limit is {MAX_TOOL_CALLS_PER_RESPONSE}",
                    response.tool_calls.len()
                )));
            }

            let calls = response.tool_calls;
            pending_messages.push(ChatMessage::assistant_tool_calls(
                response.message.clone(),
                calls.clone(),
            ));
            if !response.message.is_empty() {
                pending_transcript.push(TranscriptItem::assistant(response.message));
            }
            for call in calls {
                if cancellation.is_cancelled() {
                    return Err(AgentError::Cancelled);
                }
                drop(events.emit(
                    AgentEventKind::ToolCall,
                    serde_json::json!({
                        "call_id": call.id,
                        "name": call.name,
                        "arguments": call.arguments,
                    }),
                ));
                pending_transcript.push(TranscriptItem::ToolCall {
                    call_id: call.id.clone(),
                    name: call.name.clone(),
                    arguments: call.arguments.clone(),
                });

                let execution = if let Some(tool) = self.tools.get(&call.name) {
                    match serde_json::from_str(&call.arguments) {
                        Ok(arguments) => match ToolInput::function(&arguments) {
                            Ok(input) => match self
                                .tool_journal
                                .as_ref()
                                .expect("registered tools checked above")
                                .admit(events.session_id(), self.turn, &call)
                                .await
                                .map_err(|error| {
                                    AgentError::Turn(format!(
                                        "tool admission could not be journaled: {error}"
                                    ))
                                })? {
                                ToolAdmission::Execute => {
                                    let result = tool
                                        .execute(
                                            input,
                                            ToolContext {
                                                session_id: events.session_id(),
                                                call_id: &call.id,
                                            },
                                        )
                                        .await;
                                    self.tool_journal
                                        .as_ref()
                                        .expect("registered tools checked above")
                                        .complete(events.session_id(), self.turn, &call, &result)
                                        .await
                                        .map_err(|error| {
                                            AgentError::ReconciliationRequired(format!(
                                                "tool result could not be journaled after execution: {error}"
                                            ))
                                        })?;
                                    result
                                }
                                ToolAdmission::Replay(result) => result,
                                ToolAdmission::ReconciliationRequired(reason) => {
                                    return Err(AgentError::ReconciliationRequired(reason));
                                }
                            },
                            Err(error) => hsm_agent_tools::ToolExecution::error(format!(
                                "invalid tool arguments: {error}"
                            )),
                        },
                        Err(error) => hsm_agent_tools::ToolExecution::error(format!(
                            "invalid tool arguments: {error}"
                        )),
                    }
                } else {
                    hsm_agent_tools::ToolExecution::error(format!(
                        "tool `{}` is not registered",
                        call.name
                    ))
                };
                let status = if execution.success {
                    "completed"
                } else {
                    "failed"
                };
                drop(events.emit(
                    AgentEventKind::ToolResult,
                    serde_json::json!({
                        "call_id": call.id,
                        "name": call.name,
                        "status": status,
                        "result": execution.output,
                    }),
                ));
                pending_transcript.push(TranscriptItem::tool_output_text(
                    call.id.clone(),
                    execution.output.clone(),
                ));
                pending_messages.push(ChatMessage::tool_result(call.id, execution.output));
            }
        }

        Err(AgentError::Turn(format!(
            "model/tool loop exceeded {} model calls",
            self.max_model_calls
        )))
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
