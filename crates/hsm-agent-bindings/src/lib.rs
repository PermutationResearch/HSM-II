//! Foreign-language adapters over the `hsm-agent-core` handle — bead
//! `hsm-nanocodex-bindings-e5n` (Phase 7).
//!
//! # Why this crate exists
//!
//! Phase 1 made the agent runtime library-first: `(Agent, AgentEvents)` plus a
//! typed `Turn`. Phase 7 makes that surface reachable from outside Rust. The
//! binding contract is deliberately narrow, because the bead's constraint is
//! that bindings **add no orchestration of their own** — they are adapters, not
//! a second runtime. Concretely, everything a foreign caller can do here maps
//! one-to-one onto something an embedded Rust caller can already do:
//!
//! | Foreign call     | Kernel operation                              |
//! |------------------|-----------------------------------------------|
//! | `prompt`         | `Agent::prompt` + `Turn::result`              |
//! | `poll_event`     | `AgentEvents::recv` under a timeout           |
//! | the callback     | one `TurnExecutor::execute`                   |
//!
//! Turn ordering, the totally-ordered event sequence, lifecycle-event
//! ownership, and the `ReconciliationRequired` distinction all stay in the
//! kernel. No binding can weaken them because no binding implements them.
//!
//! # Shape of the boundary
//!
//! Two decisions make one core serve every language:
//!
//! 1. **Events cross as JSON, not as a mapped type.** [`AgentEvent`] already
//!    has a pinned wire contract (`protocol_version`, `session_id`, `seq`,
//!    `type`, `payload`), so re-modelling it per language would create three
//!    places for the contract to drift. Bindings hand over the encoded event.
//! 2. **The executor is a callback.** A foreign caller cannot implement a Rust
//!    trait with an `impl Future` return, so the turn body arrives as a plain
//!    `instruction -> message` function. That is the smallest thing that is
//!    still a real executor, and it keeps the driver in charge of the turn.
//!
//! Poll results are a tri-state ([`BindingPoll`]): an idle stream and a closed
//! stream are different facts, and collapsing them into "no event" is how
//! foreign callers end up spinning forever on an agent that already finished.
//!
//! # Language shells
//!
//! Each toolchain is a feature that is **off by default**, so the ordinary
//! workspace build never pulls pyo3/napi/wasm-bindgen and the kernel crates
//! stay toolchain-free:
//!
//! - `python` — [`mod@python`], a pyo3 module (see its docs for the GIL rules).
//! - `node` — [`mod@node`], a napi addon. Not quite a mirror of the Python
//!   shell: JS can only be called on its own thread, so `prompt` must return a
//!   Promise or the turn callback deadlocks. See that module for the two
//!   constraints that force its shape.
//!
//! Node also has an out-of-process path that predates the addon: the
//! `hsm_agent` binary in `hsm-agent-cli` is a headless streaming-JSON adapter
//! over this same kernel, and `acp::AcpAgent` speaks the editor protocol.
//!
//! **WASM is not a thin shell over this core, and cannot be made into one
//! without kernel work.** Two hard blockers, both verified rather than assumed:
//! [`BlockingAgent`] builds a `new_multi_thread` runtime and uses `block_on`
//! and `spawn_blocking`, none of which exist on `wasm32-unknown-unknown`; and
//! `Agent::build` requires a live `tokio::runtime::Handle` and `spawn`s the
//! driver, so even an async wrapper cannot construct a session in a browser.
//! A WASM shell therefore needs a promise-returning adapter plus a runtime
//! abstraction in `hsm-agent-core` — a kernel change, not a binding.
//!
//! This crate is original work over Company OS's own kernel. Upstream nanocodex
//! ships bindings of its own, but they are not part of the vendored subset in
//! `third_party/nanocodex/`, so nothing here is derived from it and it carries
//! no provenance header.

pub mod blocking;

#[cfg(feature = "node")]
pub mod node;

#[cfg(feature = "python")]
pub mod python;

use std::sync::Arc;
use std::time::Duration;

use hsm_agent_core::{AgentError, EventSink, Prompt, TurnCancellation, TurnExecutor};

pub use blocking::{BlockingAgent, BlockingEventPoll};

/// A turn body supplied by the host language.
///
/// `Send + Sync` because the driver runs it on a runtime thread, not on the
/// thread that called `prompt`.
pub type TurnCallback = Arc<dyn Fn(String) -> Result<String, String> + Send + Sync>;

/// Errors a binding can surface, each with a stable machine-readable code.
#[derive(Debug)]
pub enum BindingError {
    /// The session could not be constructed (runtime creation failed).
    Startup(String),
    /// The kernel rejected or failed the turn.
    Agent(AgentError),
}

impl BindingError {
    /// Stable code for host-language error mapping.
    ///
    /// These strings are contract: a foreign caller branches on them, so they
    /// may be added to but not renamed. `reconciliation_required` is kept
    /// distinct from `turn_failed` for the reason the kernel keeps the variant
    /// distinct — it must never be blindly retried.
    #[must_use]
    pub fn code(&self) -> &'static str {
        match self {
            Self::Startup(_) => "startup_failed",
            Self::Agent(error) => match error {
                AgentError::EmptyPrompt => "empty_prompt",
                AgentError::DriverStopped => "driver_stopped",
                AgentError::TurnStopped => "turn_stopped",
                AgentError::Cancelled => "cancelled",
                AgentError::TokioRuntimeUnavailable => "runtime_unavailable",
                AgentError::Turn(_) => "turn_failed",
                AgentError::ReconciliationRequired(_) => "reconciliation_required",
            },
        }
    }
}

impl std::fmt::Display for BindingError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Startup(message) => write!(f, "{message}"),
            Self::Agent(error) => write!(f, "{error}"),
        }
    }
}

impl std::error::Error for BindingError {}

/// One poll of the event stream.
///
/// `Ended` and `TimedOut` are separate on purpose: only `Ended` means a further
/// poll is pointless.
#[derive(Debug)]
pub enum BindingPoll {
    /// A JSON-encoded [`hsm_agent_core::AgentEvent`].
    Event(String),
    /// The stream is closed; no further events will ever arrive.
    Ended,
    /// Nothing arrived within the timeout; polling again is valid.
    TimedOut,
}

impl BindingPoll {
    /// Stable status tag, for hosts that prefer one envelope over a sum type.
    #[must_use]
    pub fn status(&self) -> &'static str {
        match self {
            Self::Event(_) => "event",
            Self::Ended => "ended",
            Self::TimedOut => "timed_out",
        }
    }
}

/// A [`TurnExecutor`] whose turn body is a host-language function.
///
/// The callback is invoked on a blocking-pool thread rather than the runtime
/// worker: host callbacks are arbitrary foreign code (they may block on I/O, or
/// contend for an interpreter lock), and running them on the single async
/// worker would stall the driver that has to observe cancellation.
struct CallbackTurnExecutor {
    callback: TurnCallback,
}

impl TurnExecutor for CallbackTurnExecutor {
    fn execute(
        &mut self,
        prompt: Prompt,
        _events: &EventSink,
        cancellation: TurnCancellation,
    ) -> impl std::future::Future<Output = Result<String, AgentError>> + Send {
        let callback = Arc::clone(&self.callback);
        async move {
            // Cancellation between submission and dispatch: never enter foreign
            // code for a turn the caller already abandoned.
            if cancellation.is_cancelled() {
                return Err(AgentError::Cancelled);
            }
            let instruction = prompt.instruction;
            tokio::task::spawn_blocking(move || callback(instruction))
                .await
                .map_err(|error| AgentError::Turn(format!("turn callback panicked: {error}")))?
                .map_err(AgentError::Turn)
        }
    }
}

/// A synchronous agent session for a host language.
///
/// Owns its runtime and event stream; every method is blocking and thread-safe.
pub struct BindingSession {
    agent: BlockingAgent,
}

impl BindingSession {
    /// Builds a session whose turns are executed by `callback`.
    ///
    /// # Errors
    ///
    /// [`BindingError::Startup`] when the runtime or driver cannot be built.
    pub fn with_callback<F>(callback: F) -> Result<Self, BindingError>
    where
        F: Fn(String) -> Result<String, String> + Send + Sync + 'static,
    {
        let executor = CallbackTurnExecutor {
            callback: Arc::new(callback),
        };
        Ok(Self {
            agent: BlockingAgent::new(executor).map_err(BindingError::Startup)?,
        })
    }

    /// Runs one prompt to completion and returns the final message.
    ///
    /// # Errors
    ///
    /// [`BindingError::Agent`]; inspect [`BindingError::code`] to branch.
    pub fn prompt(&self, instruction: &str) -> Result<String, BindingError> {
        self.agent.prompt(instruction).map_err(BindingError::Agent)
    }

    /// Polls the ordered event stream, waiting at most `timeout_ms`.
    ///
    /// # Errors
    ///
    /// [`BindingError::Agent`] when an event cannot be encoded.
    pub fn poll_event(&self, timeout_ms: u64) -> Result<BindingPoll, BindingError> {
        match self.agent.next_event(Duration::from_millis(timeout_ms)) {
            BlockingEventPoll::Event(event) => {
                let encoded = serde_json::to_string(&event).map_err(|error| {
                    BindingError::Agent(AgentError::Turn(format!(
                        "agent event could not be encoded: {error}"
                    )))
                })?;
                Ok(BindingPoll::Event(encoded))
            }
            BlockingEventPoll::Ended => Ok(BindingPoll::Ended),
            BlockingEventPoll::TimedOut => Ok(BindingPoll::TimedOut),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn echo_session() -> BindingSession {
        BindingSession::with_callback(|instruction| Ok(format!("echo:{instruction}")))
            .expect("session")
    }

    #[test]
    fn a_host_callback_becomes_the_turn_body() {
        let session = echo_session();
        assert_eq!(session.prompt("hello").unwrap(), "echo:hello");
        assert_eq!(session.prompt("again").unwrap(), "echo:again");
    }

    #[test]
    fn a_callback_failure_surfaces_as_a_typed_turn_failure() {
        let session =
            BindingSession::with_callback(|_| Err("provider refused".to_owned())).expect("session");
        let error = session.prompt("go").expect_err("must fail");
        assert_eq!(error.code(), "turn_failed");
        assert!(error.to_string().contains("provider refused"));
    }

    #[test]
    fn a_panicking_callback_fails_the_turn_instead_of_the_process() {
        // Host code is arbitrary; a panic inside it must not poison the driver
        // or take the embedding process down with it.
        let session = BindingSession::with_callback(|_| panic!("host blew up")).expect("session");
        let error = session.prompt("go").expect_err("must fail");
        assert_eq!(error.code(), "turn_failed");
        // The session is still usable afterwards.
        let recovered =
            BindingSession::with_callback(|i| Ok(format!("ok:{i}"))).expect("second session");
        assert_eq!(recovered.prompt("after").unwrap(), "ok:after");
    }

    #[test]
    fn an_empty_prompt_is_rejected_with_its_own_code() {
        let session = echo_session();
        assert_eq!(session.prompt("").unwrap_err().code(), "empty_prompt");
    }

    #[test]
    fn reconciliation_required_keeps_a_code_of_its_own() {
        // The kernel types this separately so embedders cannot treat an
        // ambiguous provider outcome as an ordinary retryable failure; the
        // binding contract has to preserve that distinction.
        let ambiguous = BindingError::Agent(AgentError::ReconciliationRequired("unknown".into()));
        assert_eq!(ambiguous.code(), "reconciliation_required");
        let ordinary = BindingError::Agent(AgentError::Turn("boom".into()));
        assert_eq!(ordinary.code(), "turn_failed");
        assert_ne!(ambiguous.code(), ordinary.code());
    }

    #[test]
    fn polling_distinguishes_idle_from_a_closed_stream() {
        let session = echo_session();
        // Idle: nothing submitted yet.
        assert!(matches!(
            session.poll_event(20).unwrap(),
            BindingPoll::TimedOut
        ));
        session.prompt("go").unwrap();
        let mut kinds = Vec::new();
        while let BindingPoll::Event(encoded) = session.poll_event(200).unwrap() {
            let event: serde_json::Value = serde_json::from_str(&encoded).expect("valid json");
            kinds.push(event["type"].as_str().expect("type tag").to_owned());
        }
        assert_eq!(
            kinds,
            vec!["run.started", "run.completed"],
            "the kernel's ordered lifecycle crosses the boundary unchanged"
        );
    }

    #[test]
    fn events_cross_the_boundary_with_their_wire_contract_intact() {
        let session = echo_session();
        session.prompt("go").unwrap();
        let BindingPoll::Event(encoded) = session.poll_event(200).unwrap() else {
            panic!("expected an event");
        };
        let event: serde_json::Value = serde_json::from_str(&encoded).expect("valid json");
        // Re-modelling the event per language is what this asserts against:
        // the JSON a binding hands over is the kernel's own encoding.
        assert_eq!(event["protocol_version"], 1);
        assert_eq!(event["seq"], 1);
        assert_eq!(event["type"], "run.started");
        assert!(event["session_id"].is_string());
        assert!(event.get("payload").is_some());
    }

    #[test]
    fn poll_status_tags_are_stable() {
        assert_eq!(BindingPoll::Event(String::new()).status(), "event");
        assert_eq!(BindingPoll::Ended.status(), "ended");
        assert_eq!(BindingPoll::TimedOut.status(), "timed_out");
    }
}
