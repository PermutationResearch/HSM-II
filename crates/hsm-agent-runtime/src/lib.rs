//! One surface-neutral runtime session API over `hsm-agent-core`.
//!
//! Embedders supply a [`TurnExecutor`]; this crate owns the shared mechanics
//! around it: prompt acceptance, ordered event observation, cancellation,
//! exactly one driver-owned terminal, and agreement between the terminal event
//! and typed turn result.

use std::future::{pending, Future};

use hsm_agent_core::{
    Agent, AgentError, AgentEvent, AgentEventKind, AgentEvents, TurnExecutor, TurnResult,
};
use serde::{Deserialize, Serialize};

pub use hsm_agent_core::{EventSink, Prompt, TurnCancellation};

/// Supported embedders of the same runtime contract.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum RuntimeSurface {
    Console,
    HeadlessCli,
    Eval,
    MetaHarness,
    NativeWorker,
    ExternalWorker,
    ProtocolAdapter,
}

/// A terminal turn outcome. Ordinary executor failures are typed outcomes,
/// not runtime plumbing errors.
#[derive(Debug)]
pub enum RuntimeTerminal {
    Completed(TurnResult),
    Failed(AgentError),
}

impl RuntimeTerminal {
    #[must_use]
    pub const fn is_success(&self) -> bool {
        matches!(self, Self::Completed(_))
    }
}

#[derive(Debug, thiserror::Error)]
pub enum RuntimeError {
    #[error("runtime rejected the turn before acceptance: {0}")]
    NotAccepted(#[source] AgentError),
    #[error("runtime event observer failed: {0}")]
    Observer(#[source] anyhow::Error),
    #[error("runtime event stream ended before a terminal event after sequence {last_seq}")]
    MissingTerminal { last_seq: u64 },
    #[error("runtime terminal {terminal:?} disagreed with typed result {result_kind}")]
    TerminalMismatch {
        terminal: AgentEventKind,
        result_kind: &'static str,
    },
}

/// A persistent single-session runtime. Calls execute sequentially through the
/// kernel-owned driver and share the executor's conversation state.
pub struct RuntimeSession {
    surface: RuntimeSurface,
    agent: Agent,
    events: AgentEvents,
}

impl RuntimeSession {
    pub fn new<E: TurnExecutor>(
        surface: RuntimeSurface,
        session_id: impl AsRef<str>,
        executor: E,
    ) -> Result<Self, AgentError> {
        let (agent, events) = Agent::builder(executor)
            .session_id(session_id.as_ref())
            .build()?;
        Ok(Self {
            surface,
            agent,
            events,
        })
    }

    #[must_use]
    pub const fn surface(&self) -> RuntimeSurface {
        self.surface
    }

    /// Runs one turn without an external cancellation signal.
    pub async fn run_turn(
        &mut self,
        prompt: impl Into<String>,
        observe: impl FnMut(&AgentEvent) -> anyhow::Result<()>,
    ) -> Result<RuntimeTerminal, RuntimeError> {
        self.run_turn_with_cancel(prompt, observe, pending()).await
    }

    /// Runs one turn and requests kernel cancellation when `cancel` resolves.
    /// Event observation continues through the driver-owned terminal so every
    /// accepted turn has one visible final state.
    pub async fn run_turn_with_cancel<C>(
        &mut self,
        prompt: impl Into<String>,
        mut observe: impl FnMut(&AgentEvent) -> anyhow::Result<()>,
        cancel: C,
    ) -> Result<RuntimeTerminal, RuntimeError>
    where
        C: Future<Output = ()>,
    {
        let turn = self
            .agent
            .prompt(prompt.into())
            .await
            .map_err(RuntimeError::NotAccepted)?;
        tokio::pin!(cancel);
        let mut cancellation_requested = false;
        let mut observer_error = None;
        let mut last_seq = 0;
        let terminal = loop {
            tokio::select! {
                biased;
                () = &mut cancel, if !cancellation_requested => {
                    cancellation_requested = true;
                    turn.cancel();
                }
                event = self.events.recv() => {
                    let Some(event) = event else {
                        return Err(RuntimeError::MissingTerminal { last_seq });
                    };
                    last_seq = event.seq;
                    let kind = event.kind;
                    if observer_error.is_none() {
                        if let Err(error) = observe(&event) {
                            turn.cancel();
                            cancellation_requested = true;
                            observer_error = Some(error);
                        }
                    }
                    if kind.is_terminal() {
                        break kind;
                    }
                }
            }
        };
        let result = turn.result().await;
        if let Some(error) = observer_error {
            return Err(RuntimeError::Observer(error));
        }
        match (terminal, result) {
            (AgentEventKind::RunCompleted, Ok(result)) => Ok(RuntimeTerminal::Completed(result)),
            (AgentEventKind::RunFailed, Err(error)) => Ok(RuntimeTerminal::Failed(error)),
            (terminal, Ok(_)) => Err(RuntimeError::TerminalMismatch {
                terminal,
                result_kind: "success",
            }),
            (terminal, Err(_)) => Err(RuntimeError::TerminalMismatch {
                terminal,
                result_kind: "failure",
            }),
        }
    }
}
