//! Blocking facade over the async agent handle — bead
//! `hsm-nanocodex-bindings-e5n`, first slice.
//!
//! Every language binding (Python/pyo3, Node/napi, WASM) needs the same
//! thing before any binding toolchain enters the build: a thread-safe,
//! synchronous surface over `hsm-agent-core`'s `(Agent, AgentEvents)` handle
//! that owns its tokio runtime, so foreign callers never touch Rust async.
//! This module is that surface; the per-language wrappers become thin
//! mechanical shells over it in later slices, keeping the heavy binding
//! toolchains out of the kernel crates entirely.
//!
//! Semantics are exactly the kernel's: turns run strictly in submission
//! order through the same driver, events are the same totally-ordered
//! stream, and nothing here adds capabilities — a binding gets precisely
//! what an embedded Rust caller gets.

use std::sync::Mutex;
use std::time::Duration;

use hsm_agent_core::{Agent, AgentError, AgentEvent, AgentEvents, TurnExecutor};

/// Thread-safe blocking wrapper owning the runtime, handle, and event stream.
pub struct BlockingAgent {
    runtime: tokio::runtime::Runtime,
    agent: Agent,
    events: Mutex<AgentEvents>,
}

impl BlockingAgent {
    /// Builds the agent driver on an owned runtime.
    ///
    /// # Errors
    ///
    /// Runtime construction or kernel [`AgentError`] failures, as a message.
    pub fn new<E: TurnExecutor>(executor: E) -> Result<Self, String> {
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(1)
            .enable_all()
            .build()
            .map_err(|error| format!("blocking agent runtime failed: {error}"))?;
        let (agent, events) = {
            let _guard = runtime.enter();
            Agent::new(executor).map_err(|error| error.to_string())?
        };
        Ok(Self {
            runtime,
            agent,
            events: Mutex::new(events),
        })
    }

    /// Runs one prompt to completion and returns the final message.
    /// Turns submitted from multiple threads keep the kernel's strict
    /// submission ordering.
    ///
    /// # Errors
    ///
    /// The kernel's [`AgentError`] rendered as a message.
    pub fn prompt(&self, instruction: &str) -> Result<String, String> {
        self.runtime
            .block_on(async {
                let turn = self.agent.prompt(instruction).await?;
                turn.result().await
            })
            .map(|result| result.final_message)
            .map_err(|error: AgentError| error.to_string())
    }

    /// Receives the next agent event, waiting at most `timeout`.
    /// `Ok(None)` means the stream ended (all emitters dropped);
    /// `Err(Elapsed)` timeouts are returned as `Ok(Some(None))`-free
    /// explicit `TimedOut`.
    pub fn next_event(&self, timeout: Duration) -> BlockingEventPoll {
        let mut events = self
            .events
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        match self
            .runtime
            .block_on(async { tokio::time::timeout(timeout, events.recv()).await })
        {
            Ok(Some(event)) => BlockingEventPoll::Event(event),
            Ok(None) => BlockingEventPoll::Ended,
            Err(_) => BlockingEventPoll::TimedOut,
        }
    }
}

/// One poll of the event stream, with the timeout explicit rather than
/// conflated with end-of-stream.
#[derive(Debug)]
pub enum BlockingEventPoll {
    Event(AgentEvent),
    /// The stream is closed: no further events will ever arrive.
    Ended,
    /// Nothing arrived within the timeout; poll again.
    TimedOut,
}

#[cfg(test)]
mod tests {
    use super::*;
    use hsm_agent_core::{EventSink, Prompt, TurnCancellation};

    struct EchoExecutor;

    impl TurnExecutor for EchoExecutor {
        fn execute(
            &mut self,
            prompt: Prompt,
            _events: &EventSink,
            _cancellation: TurnCancellation,
        ) -> impl std::future::Future<Output = Result<String, hsm_agent_core::AgentError>> + Send
        {
            async move { Ok(format!("echo:{}", prompt.instruction)) }
        }
    }

    #[test]
    fn a_blocking_prompt_runs_to_the_final_message_without_caller_async() {
        let agent = BlockingAgent::new(EchoExecutor).expect("agent");
        assert_eq!(agent.prompt("hello").unwrap(), "echo:hello");
        assert_eq!(agent.prompt("again").unwrap(), "echo:again");
    }

    #[test]
    fn events_stream_through_the_blocking_poll_with_explicit_timeouts() {
        let agent = BlockingAgent::new(EchoExecutor).expect("agent");
        // Nothing submitted yet: a short poll times out rather than lying
        // about the stream having ended.
        assert!(matches!(
            agent.next_event(Duration::from_millis(20)),
            BlockingEventPoll::TimedOut
        ));
        agent.prompt("go").unwrap();
        // The driver's lifecycle events for the completed turn are readable
        // synchronously, in order.
        let mut kinds = Vec::new();
        loop {
            match agent.next_event(Duration::from_millis(200)) {
                BlockingEventPoll::Event(event) => kinds.push(format!("{:?}", event.kind)),
                BlockingEventPoll::TimedOut | BlockingEventPoll::Ended => break,
            }
        }
        assert!(
            kinds.iter().any(|kind| kind.contains("RunStarted")),
            "expected a run lifecycle in {kinds:?}"
        );
        assert!(
            kinds.iter().any(|kind| kind.contains("RunCompleted")),
            "expected completion in {kinds:?}"
        );
    }

    #[test]
    fn prompts_from_multiple_threads_keep_submission_ordering_per_call() {
        let agent = std::sync::Arc::new(BlockingAgent::new(EchoExecutor).expect("agent"));
        let handles: Vec<_> = (0..4)
            .map(|index| {
                let agent = std::sync::Arc::clone(&agent);
                std::thread::spawn(move || agent.prompt(&format!("t{index}")).unwrap())
            })
            .collect();
        for (index, handle) in handles.into_iter().enumerate() {
            // Each caller gets its own turn's result, whatever the global
            // interleaving.
            assert_eq!(handle.join().unwrap(), format!("echo:t{index}"));
        }
    }
}
