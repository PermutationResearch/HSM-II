//! Owned agent lifecycle: cheap cloneable handle, typed `Turn`, driver task.
//!
//! ## Provenance (Apache-2.0 §4)
//!
//! Derived from nanocodex `crates/nanocodex/src/agent.rs`, pinned at commit
//! `81386c9885c96c91fba235d634e391b198e660f1`
//! (<https://github.com/gakonst/nanocodex>, `MIT OR Apache-2.0`,
//! Copyright (c) 2026 Nanocodex Contributors). Vendored reference source lives
//! at `third_party/nanocodex/`; see its `PROVENANCE.md`.
//!
//! **Modifications from upstream:**
//! - Turn execution sits behind the [`TurnExecutor`] trait instead of a
//!   `tower::Service` over upstream's Responses WebSocket stack. The adoption
//!   plan's Phase 2 transport implements this trait; Company OS durability
//!   (tool-cycle journal, `provider_recovery`) plugs in behind it, replacing
//!   upstream's reconnect-and-replay model, which is deliberately not ported.
//! - No `ModelConfig`/API-key coupling: the executor owns provider concerns.
//!   Upstream's `workspace` path plumbing and telemetry spans are also left to
//!   the executor rather than baked into the driver.
//! - `AgentBuilder` replaces the three upstream `build()` monomorphizations.
//!
//! Ported unchanged: the `(handle, events)` construction shape, the bounded
//! command queue, prompt validation before enqueue, `Turn` resolving through a
//! oneshot, driver shutdown when every handle is dropped, and drop-safe result
//! delivery (`drop(result.send(..))`).

use tokio::sync::{mpsc, oneshot};

use crate::events::{AgentEvents, EventSink};

/// Queued-turn backpressure limit, matching upstream's `COMMAND_CAPACITY`.
const COMMAND_CAPACITY: usize = 8;

#[derive(Debug, thiserror::Error)]
pub enum AgentError {
    #[error("prompt instruction must not be empty")]
    EmptyPrompt,
    #[error("agent driver has stopped and no longer accepts prompts")]
    DriverStopped,
    #[error("agent driver stopped before completing this turn")]
    TurnStopped,
    #[error("no Tokio runtime is active; the agent driver needs one to run")]
    TokioRuntimeUnavailable,
    #[error("turn failed: {0}")]
    Turn(String),
    /// The provider outcome of this turn is externally ambiguous and the
    /// transport cannot prove it either way. The turn must NOT be blindly
    /// retried; an operator (or an idempotency-capable broker) has to
    /// reconcile the real outcome first. Typed separately from [`Self::Turn`]
    /// precisely so embedders cannot treat it as an ordinary retryable error.
    #[error("turn requires reconciliation: {0}")]
    ReconciliationRequired(String),
}

/// One user turn submitted to the agent.
#[derive(Clone, Debug)]
pub struct Prompt {
    pub instruction: String,
}

impl<T: Into<String>> From<T> for Prompt {
    fn from(instruction: T) -> Self {
        Self {
            instruction: instruction.into(),
        }
    }
}

/// Final result of a completed turn.
#[derive(Clone, Debug)]
#[non_exhaustive]
pub struct TurnResult {
    pub final_message: String,
}

/// Completion handle for an accepted turn.
///
/// Returned immediately by [`Agent::prompt`]; the driver proceeds
/// independently. Dropping the handle abandons interest in the result without
/// cancelling the turn.
pub struct Turn {
    result: oneshot::Receiver<Result<TurnResult, AgentError>>,
}

impl Turn {
    /// Waits for and returns the final typed turn result.
    ///
    /// # Errors
    ///
    /// Returns the turn's failure, or [`AgentError::TurnStopped`] if the
    /// driver stopped before completing it.
    pub async fn result(self) -> Result<TurnResult, AgentError> {
        self.result.await.map_err(|_| AgentError::TurnStopped)?
    }
}

/// Executes one turn against a model provider.
///
/// This is the seam between the embeddable lifecycle and everything Company
/// OS: the Phase 2 transport, the governed tool registry, and the durability
/// journal all live behind an implementation of this trait. The driver
/// guarantees turns execute strictly one at a time in submission order, so
/// implementations may hold per-session state (conversation history,
/// `previous_response_id`) without interior locking.
pub trait TurnExecutor: Send + 'static {
    /// Runs one turn to completion, emitting progress on `events`.
    ///
    /// The driver emits `run.started` / `run.completed` / `run.failed` itself;
    /// executors emit the intermediate events (deltas, tool calls, messages).
    fn execute(
        &mut self,
        prompt: Prompt,
        events: &EventSink,
    ) -> impl std::future::Future<Output = Result<String, AgentError>> + Send;
}

enum Command {
    Prompt {
        prompt: Prompt,
        result: oneshot::Sender<Result<TurnResult, AgentError>>,
    },
}

/// Cheap, cloneable command handle for an owned agent driver.
#[derive(Clone)]
pub struct Agent {
    commands: mpsc::Sender<Command>,
}

impl Agent {
    /// Builds a running agent, returning its handle and ordered event stream.
    ///
    /// # Errors
    ///
    /// Returns [`AgentError::TokioRuntimeUnavailable`] outside a Tokio runtime.
    pub fn new<E: TurnExecutor>(executor: E) -> Result<(Self, AgentEvents), AgentError> {
        AgentBuilder::new(executor).build()
    }

    /// Starts configuring an agent.
    #[must_use]
    pub fn builder<E: TurnExecutor>(executor: E) -> AgentBuilder<E> {
        AgentBuilder::new(executor)
    }

    /// Accepts a prompt and immediately returns its turn handle.
    ///
    /// # Errors
    ///
    /// Returns [`AgentError::EmptyPrompt`] for an empty instruction, or
    /// [`AgentError::DriverStopped`] if the driver is gone.
    pub async fn prompt(&self, prompt: impl Into<Prompt>) -> Result<Turn, AgentError> {
        let prompt = prompt.into();
        if prompt.instruction.is_empty() {
            return Err(AgentError::EmptyPrompt);
        }
        let (result, receiver) = oneshot::channel();
        if self
            .commands
            .send(Command::Prompt { prompt, result })
            .await
            .is_err()
        {
            return Err(AgentError::DriverStopped);
        }
        Ok(Turn { result: receiver })
    }
}

/// Builder for a running agent.
pub struct AgentBuilder<E> {
    executor: E,
    session_id: Option<String>,
}

impl<E: TurnExecutor> AgentBuilder<E> {
    #[must_use]
    pub fn new(executor: E) -> Self {
        Self {
            executor,
            session_id: None,
        }
    }

    /// Pins the session id stamped on every event; defaults to a fresh one.
    #[must_use]
    pub fn session_id(mut self, session_id: impl Into<String>) -> Self {
        self.session_id = Some(session_id.into());
        self
    }

    /// Spawns the driver and returns the prompt handle and event stream.
    ///
    /// # Errors
    ///
    /// Returns [`AgentError::TokioRuntimeUnavailable`] outside a Tokio runtime.
    pub fn build(self) -> Result<(Agent, AgentEvents), AgentError> {
        let runtime = tokio::runtime::Handle::try_current()
            .map_err(|_| AgentError::TokioRuntimeUnavailable)?;
        let session_id = self.session_id.unwrap_or_else(new_session_id);
        let (events, event_stream) = EventSink::channel(session_id);
        let (commands, receiver) = mpsc::channel(COMMAND_CAPACITY);
        drop(runtime.spawn(drive(receiver, events, self.executor)));
        Ok((Agent { commands }, event_stream))
    }
}

/// Drives queued turns strictly in order until every handle is dropped.
async fn drive<E: TurnExecutor>(
    mut commands: mpsc::Receiver<Command>,
    events: EventSink,
    mut executor: E,
) {
    let mut turn_index = 0_u64;
    while let Some(Command::Prompt { prompt, result }) = commands.recv().await {
        turn_index += 1;
        // Event emission failures are serialization bugs in payloads we build
        // ourselves; they must not take down the driver.
        drop(events.emit(
            crate::events::AgentEventKind::RunStarted,
            serde_json::json!({ "turn": turn_index }),
        ));
        let outcome = executor
            .execute(prompt, &events)
            .await
            .map(|final_message| TurnResult { final_message });
        match &outcome {
            Ok(turn) => drop(events.emit(
                crate::events::AgentEventKind::RunCompleted,
                serde_json::json!({ "turn": turn_index, "final_message": turn.final_message }),
            )),
            Err(error) => drop(events.emit(
                crate::events::AgentEventKind::RunFailed,
                serde_json::json!({ "turn": turn_index, "error": error.to_string() }),
            )),
        }
        // The caller may have dropped its Turn; that must not stop the driver.
        drop(result.send(outcome));
    }
}

fn new_session_id() -> String {
    // Uniqueness without a uuid dependency: nanosecond wall clock is enough
    // for a default the embedder can always override via the builder.
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |elapsed| elapsed.as_nanos());
    format!("agent-{nanos:x}")
}

#[cfg(test)]
mod tests {
    use std::sync::{
        atomic::{AtomicU64, Ordering},
        Arc,
    };

    use super::{Agent, AgentError, Prompt, TurnExecutor};
    use crate::events::{AgentEventKind, EventSink};

    struct Echo;

    impl TurnExecutor for Echo {
        async fn execute(
            &mut self,
            prompt: Prompt,
            events: &EventSink,
        ) -> Result<String, AgentError> {
            events
                .emit(
                    AgentEventKind::AssistantMessage,
                    serde_json::json!({ "text": prompt.instruction }),
                )
                .unwrap();
            Ok(format!("echo: {}", prompt.instruction))
        }
    }

    struct Failing;

    impl TurnExecutor for Failing {
        async fn execute(&mut self, _: Prompt, _: &EventSink) -> Result<String, AgentError> {
            Err(AgentError::Turn("provider exploded".to_owned()))
        }
    }

    /// Records the order in which turns actually execute.
    struct Sequencer(Arc<AtomicU64>);

    impl TurnExecutor for Sequencer {
        async fn execute(&mut self, prompt: Prompt, _: &EventSink) -> Result<String, AgentError> {
            let position = self.0.fetch_add(1, Ordering::SeqCst);
            Ok(format!("{position}:{}", prompt.instruction))
        }
    }

    #[tokio::test]
    async fn prompt_returns_immediately_and_result_resolves() {
        let (agent, _events) = Agent::new(Echo).unwrap();
        let turn = agent.prompt("hello").await.unwrap();
        assert_eq!(turn.result().await.unwrap().final_message, "echo: hello");
    }

    #[tokio::test]
    async fn empty_prompt_is_rejected_before_enqueue() {
        let (agent, _events) = Agent::new(Echo).unwrap();
        assert!(matches!(
            agent.prompt("").await,
            Err(AgentError::EmptyPrompt)
        ));
    }

    #[tokio::test]
    async fn turns_execute_strictly_in_submission_order() {
        let counter = Arc::new(AtomicU64::new(0));
        let (agent, _events) = Agent::new(Sequencer(Arc::clone(&counter))).unwrap();
        let first = agent.prompt("a").await.unwrap();
        let second = agent.prompt("b").await.unwrap();
        let third = agent.prompt("c").await.unwrap();
        assert_eq!(first.result().await.unwrap().final_message, "0:a");
        assert_eq!(second.result().await.unwrap().final_message, "1:b");
        assert_eq!(third.result().await.unwrap().final_message, "2:c");
    }

    #[tokio::test]
    async fn executor_failure_resolves_the_turn_and_keeps_the_driver_alive() {
        let (agent, _events) = Agent::new(Failing).unwrap();
        let turn = agent.prompt("x").await.unwrap();
        assert!(matches!(turn.result().await, Err(AgentError::Turn(_))));
        // Driver must still accept the next prompt after a failed turn.
        let turn = agent.prompt("y").await.unwrap();
        assert!(matches!(turn.result().await, Err(AgentError::Turn(_))));
    }

    #[tokio::test]
    async fn dropping_all_handles_stops_the_driver() {
        let (agent, mut events) = Agent::new(Echo).unwrap();
        let clone = agent.clone();
        drop(agent);
        drop(clone);
        // Driver exit drops the sink; the stream must terminate rather than
        // hang.
        while events.recv().await.is_some() {}
    }

    #[tokio::test]
    async fn dropping_the_event_stream_does_not_break_turns() {
        let (agent, events) = Agent::new(Echo).unwrap();
        drop(events);
        let turn = agent.prompt("still works").await.unwrap();
        assert_eq!(
            turn.result().await.unwrap().final_message,
            "echo: still works"
        );
    }

    #[tokio::test]
    async fn dropping_the_turn_handle_does_not_stop_the_driver() {
        let (agent, _events) = Agent::new(Echo).unwrap();
        drop(agent.prompt("abandoned").await.unwrap());
        let turn = agent.prompt("next").await.unwrap();
        assert_eq!(turn.result().await.unwrap().final_message, "echo: next");
    }

    #[tokio::test]
    async fn driver_emits_lifecycle_events_around_executor_events() {
        let (agent, mut events) = Agent::builder(Echo)
            .session_id("pinned-session")
            .build()
            .unwrap();
        let turn = agent.prompt("hi").await.unwrap();
        turn.result().await.unwrap();
        let kinds: Vec<AgentEventKind> = [
            events.recv().await.unwrap(),
            events.recv().await.unwrap(),
            events.recv().await.unwrap(),
        ]
        .iter()
        .map(|event| {
            assert_eq!(event.session_id.as_ref(), "pinned-session");
            event.kind
        })
        .collect();
        assert_eq!(
            kinds,
            vec![
                AgentEventKind::RunStarted,
                AgentEventKind::AssistantMessage,
                AgentEventKind::RunCompleted,
            ]
        );
    }

    #[test]
    fn build_outside_a_runtime_fails_cleanly() {
        assert!(matches!(
            Agent::new(Echo),
            Err(AgentError::TokioRuntimeUnavailable)
        ));
    }
}
