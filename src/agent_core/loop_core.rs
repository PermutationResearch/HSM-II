//! Agent Loop Core - The orchestration engine
//!
//! The loop handles:
//! 1. User message processing
//! 2. Tool call execution (with replay guard on resume)
//! 3. Results fed back to LLM
//! 4. Repeats until model produces response without tool calls
//! 5. Message queuing via callback after each turn
//! 6. Per-turn checkpointing for resume by run_id
//! 7. Stable-prefix context caching with TTL

use std::sync::Arc;

use super::*;
use checkpoint::CheckpointStore;
use context_cache::ContextCache;
use events::AgentEvent;

/// The core agent loop
pub struct AgentLoop {
    state: SharedState,
    transport: Box<dyn Transport>,
    tools: Vec<Tool>,
    event_sender: Option<EventSender>,
    queue_callback: Option<QueueCallback>,
    /// Optional checkpoint store; state is saved after every turn when run_id is set.
    checkpoint_store: Option<Arc<dyn CheckpointStore>>,
    /// Optional context cache; marks stable prefix messages with cache_control hints.
    context_cache: Option<std::sync::Mutex<ContextCache>>,
}

impl AgentLoop {
    pub fn new(state: SharedState) -> Self {
        let model_config = ModelConfig::default();
        Self {
            state,
            transport: transport_for_model_config(&model_config),
            tools: Vec::new(),
            event_sender: None,
            queue_callback: None,
            checkpoint_store: None,
            context_cache: None,
        }
    }

    pub fn with_transport(mut self, transport: Box<dyn Transport>) -> Self {
        self.transport = transport;
        self
    }

    pub fn with_tools(mut self, tools: Vec<Tool>) -> Self {
        self.tools = tools;
        self
    }

    /// Names of every registered tool, in registration order.
    pub fn tool_names(&self) -> Vec<String> {
        self.tools.iter().map(|tool| tool.name.clone()).collect()
    }

    /// Add a single tool
    pub fn add_tool(&mut self, tool: Tool) {
        self.tools.push(tool);
    }

    pub fn with_event_sender(mut self, sender: EventSender) -> Self {
        self.event_sender = Some(sender);
        self
    }

    pub fn with_queue_callback(mut self, callback: QueueCallback) -> Self {
        self.queue_callback = Some(callback);
        self
    }

    /// Attach a checkpoint store. State is saved after every turn when `AgentState::run_id` is set.
    pub fn with_checkpoint_store(mut self, store: Arc<dyn CheckpointStore>) -> Self {
        self.checkpoint_store = Some(store);
        self
    }

    /// Enable stable-prefix context caching.
    ///
    /// `stable_turns` is the number of completed user/assistant turn-pairs (beyond the system
    /// messages) to mark as the stable prefix. Use `0` to cache only system messages.
    pub fn with_context_cache(mut self, stable_turns: usize) -> Self {
        self.context_cache = Some(std::sync::Mutex::new(ContextCache::new(stable_turns)));
        self
    }

    /// Emit event if sender is configured
    fn emit(&self, event: AgentEvent) {
        if let Some(sender) = &self.event_sender {
            let _ = sender.send(event);
        }
    }

    /// Maximum tool-call turns before aborting to prevent runaway loops.
    const MAX_TURNS: u32 = 50;

    /// Run the agent loop with a user message.
    pub async fn run(&self, user_message: Message, config: &ModelConfig) -> Result<(), AgentError> {
        self.run_batch(vec![user_message], config).await
    }

    /// Run one model turn with a batch of queued messages.
    ///
    /// Messages remain separate conversation entries, preserving their roles,
    /// timestamps, and attachments while letting the model consider the batch
    /// together before responding.
    pub async fn run_batch(
        &self,
        user_messages: Vec<Message>,
        config: &ModelConfig,
    ) -> Result<(), AgentError> {
        if user_messages.is_empty() {
            return Ok(());
        }
        {
            let mut state = self.state.write().await;
            for user_message in user_messages {
                state.add_message(user_message);
            }
            state.is_processing = true;
            // Bound MAX_TURNS to this run's tool-call loop, not to the state's whole
            // lifetime. Without this reset, a caller that invokes `run` repeatedly on
            // the same `AgentState` without ever calling `clear()` (e.g. a long-lived
            // loop that issues many independent queries) would accumulate turn_count
            // across unrelated queries and eventually fail every later call once the
            // cumulative total crossed MAX_TURNS.
            state.turn_count = 0;
        }
        self.emit(AgentEvent::MessageStart);
        self.drive_loop(config).await
    }

    /// Resume a previously checkpointed run.
    ///
    /// Restores `AgentState` from the checkpoint store by `run_id` and re-drives the loop if the
    /// last persisted turn ended mid-flight (tool result or user message without an assistant
    /// response). If the run had already completed cleanly, this is a no-op.
    pub async fn resume(&self, run_id: &str, config: &ModelConfig) -> Result<(), AgentError> {
        let store = self
            .checkpoint_store
            .as_ref()
            .ok_or_else(|| AgentError::StateError("No checkpoint store configured".into()))?;

        let saved = store.load(run_id).await.map_err(AgentError::StateError)?;

        let mut saved_state = saved.ok_or_else(|| {
            AgentError::StateError(format!("No checkpoint found for run_id={run_id}"))
        })?;
        saved_state.is_processing = false;

        {
            let mut state = self.state.write().await;
            *state = saved_state;
        }

        // Re-drive if the loop was interrupted before the assistant gave a final response.
        let needs_continue = {
            let state = self.state.read().await;
            matches!(
                state.conversation.last().map(|m| &m.role),
                Some(Role::Tool) | Some(Role::User)
            )
        };

        if needs_continue {
            {
                let mut state = self.state.write().await;
                state.is_processing = true;
            }
            self.emit(AgentEvent::MessageStart);
            self.drive_loop(config).await
        } else {
            Ok(())
        }
    }

    /// Core loop: call LLM → execute tool calls → repeat until no tool calls or turn limit.
    async fn drive_loop(&self, config: &ModelConfig) -> Result<(), AgentError> {
        loop {
            let turn = {
                let mut state = self.state.write().await;
                state.turn_count += 1;
                state.turn_count
            };

            if turn > Self::MAX_TURNS {
                {
                    let mut state = self.state.write().await;
                    state.is_processing = false;
                }
                let err = AgentError::TurnLimitExceeded(Self::MAX_TURNS);
                self.emit(AgentEvent::Error(err.to_string()));
                return Err(err);
            }

            self.emit(AgentEvent::TurnStart { turn });

            // Build message list, applying context-cache markers when configured.
            let messages = {
                let state = self.state.read().await;
                state.conversation.clone()
            };
            let messages = match &self.context_cache {
                Some(cache) => cache.lock().unwrap().apply(&messages),
                None => messages,
            };

            // Call LLM
            let response = match self.call_llm(&messages, config).await {
                Ok(response) => response,
                Err(err) => {
                    // Mirror the loop's normal-exit tail: a transport error must still
                    // clear is_processing and emit a terminal event, or callers waiting
                    // on Done (and any UI bound to is_processing) hang after every
                    // transport failure.
                    {
                        let mut state = self.state.write().await;
                        state.is_processing = false;
                    }
                    self.emit(AgentEvent::Error(err.to_string()));
                    return Err(err);
                }
            };

            // Add assistant message to state
            let has_tool_calls = response.tool_calls.is_some();
            {
                let mut state = self.state.write().await;
                state.add_message(Message {
                    role: Role::Assistant,
                    content: response.content.clone(),
                    tool_calls: response.tool_calls.clone(),
                    tool_call_id: None,
                    attachments: Vec::new(),
                    timestamp: now(),
                    cache_control: None,
                });
            }

            self.emit(AgentEvent::MessageComplete(Message {
                role: Role::Assistant,
                content: response.content,
                tool_calls: response.tool_calls.clone(),
                tool_call_id: None,
                attachments: Vec::new(),
                timestamp: now(),
                cache_control: None,
            }));

            // If no tool calls, this turn is the final response.
            if !has_tool_calls {
                self.emit(AgentEvent::TurnComplete { turn });
                self.maybe_checkpoint().await;
                break;
            }

            // Execute tool calls with replay guard.
            if let Some(tool_calls) = response.tool_calls {
                for tool_call in tool_calls {
                    self.emit(AgentEvent::ToolStart {
                        tool_call: tool_call.clone(),
                    });

                    // Check replay guard before executing.
                    let cached = {
                        let state = self.state.read().await;
                        state.executed_tool_calls.get(&tool_call.id).cloned()
                    };

                    if let Some(output) = cached {
                        // Replay: skip execution, reuse persisted result.
                        self.emit(AgentEvent::ToolReplayed {
                            tool_call_id: tool_call.id.clone(),
                            result: output.clone(),
                        });
                        let mut state = self.state.write().await;
                        state.add_message(Message::tool(output, &tool_call.id));
                    } else {
                        // Live execution.
                        let result = self.execute_tool(&tool_call).await;
                        match result {
                            Ok(output) => {
                                self.emit(AgentEvent::ToolComplete {
                                    tool_call_id: tool_call.id.clone(),
                                    result: output.clone(),
                                });
                                let mut state = self.state.write().await;
                                state
                                    .executed_tool_calls
                                    .insert(tool_call.id.clone(), output.clone());
                                state.add_message(Message::tool(output, &tool_call.id));
                            }
                            Err(e) => {
                                self.emit(AgentEvent::ToolError {
                                    tool_call_id: tool_call.id.clone(),
                                    error: e.to_string(),
                                });
                                let mut state = self.state.write().await;
                                state.add_message(Message::tool(
                                    format!("Error: {}", e),
                                    &tool_call.id,
                                ));
                            }
                        }
                    }
                }
            }

            self.emit(AgentEvent::TurnComplete { turn });
            self.maybe_checkpoint().await;

            // Check for queued messages after each turn
            if let Some(callback) = &self.queue_callback {
                let queued = callback();
                if !queued.is_empty() {
                    let count = queued.len();
                    {
                        let mut state = self.state.write().await;
                        for msg in queued {
                            state.add_message(msg);
                        }
                    }
                    self.emit(AgentEvent::QueuedMessagesInjected { count });
                }
            }
        }

        {
            let mut state = self.state.write().await;
            state.is_processing = false;
        }

        self.emit(AgentEvent::Done);
        Ok(())
    }

    /// Persist current state if a checkpoint store and run_id are configured.
    async fn maybe_checkpoint(&self) {
        if let Some(store) = &self.checkpoint_store {
            let state = self.state.read().await;
            if let Some(run_id) = &state.run_id {
                if let Err(err) = store.save(run_id, &state).await {
                    tracing::warn!(
                        run_id = %run_id,
                        error = %err,
                        "agent checkpoint save failed; a later resume may find a stale or missing checkpoint"
                    );
                    self.emit(AgentEvent::Error(format!(
                        "checkpoint save failed for run_id={run_id}: {err}"
                    )));
                }
            }
        }
    }

    /// Call LLM via transport
    async fn call_llm(
        &self,
        messages: &[Message],
        config: &ModelConfig,
    ) -> Result<TransportResponse, AgentError> {
        self.transport
            .complete(messages, config)
            .await
            .map_err(|e| AgentError::TransportError(e.to_string()))
    }

    /// Execute a tool
    async fn execute_tool(&self, tool_call: &ToolCall) -> Result<String, ToolError> {
        // Find tool
        let tool = self
            .tools
            .iter()
            .find(|t| t.name == tool_call.name)
            .ok_or_else(|| ToolError::NotFound(tool_call.name.clone()))?;

        // Execute
        self.emit(AgentEvent::ToolExecuting {
            name: tool_call.name.clone(),
            args: tool_call.arguments.clone(),
        });

        tool.handler.execute(&tool_call.arguments).await
    }

    /// Get current state
    pub async fn get_state(&self) -> AgentState {
        self.state.read().await.clone()
    }

    /// Clear conversation
    pub async fn clear(&self) {
        let mut state = self.state.write().await;
        state.clear();
        self.emit(AgentEvent::ConversationCleared);
    }
}

/// Agent error
#[derive(Debug, Clone)]
pub enum AgentError {
    TransportError(String),
    ToolError(String),
    StateError(String),
    TurnLimitExceeded(u32),
}

impl std::fmt::Display for AgentError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            AgentError::TransportError(msg) => write!(f, "Transport error: {}", msg),
            AgentError::ToolError(msg) => write!(f, "Tool error: {}", msg),
            AgentError::StateError(msg) => write!(f, "State error: {}", msg),
            AgentError::TurnLimitExceeded(n) => write!(f, "Turn limit exceeded ({n} turns)"),
        }
    }
}

impl std::error::Error for AgentError {}
