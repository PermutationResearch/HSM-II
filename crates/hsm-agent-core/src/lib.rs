//! # hsm-agent-core
//!
//! Library-first embeddable agent lifecycle for Company OS.
//!
//! The shape (adopted from nanocodex — see per-module provenance headers):
//!
//! ```rust
//! # use hsm_agent_core::{Agent, AgentError, Prompt, TurnExecutor};
//! # use hsm_agent_core::events::EventSink;
//! # struct MyExecutor;
//! # impl TurnExecutor for MyExecutor {
//! #     async fn execute(&mut self, p: Prompt, _: &EventSink) -> Result<String, AgentError> {
//! #         Ok(p.instruction)
//! #     }
//! # }
//! # #[tokio::main(flavor = "current_thread")]
//! # async fn main() -> Result<(), AgentError> {
//! let (agent, mut events) = Agent::new(MyExecutor)?;
//! let turn = agent.prompt("do the thing").await?;   // returns immediately
//! // ... drive `events.recv()` elsewhere, or drop `events` entirely ...
//! let result = turn.result().await?;                 // typed final result
//! # Ok(())
//! # }
//! ```
//!
//! Hard boundaries, by design:
//! - **No Postgres, no tenancy, no capability plumbing.** Those belong to the
//!   embedder and to the [`TurnExecutor`] implementation it supplies.
//! - **No provider transport.** Phase 2 of the adoption plan delivers it as a
//!   `TurnExecutor` implementation; this crate compiles and tests without it.
//! - **No tool registry.** Executors dispatch tools; the lifecycle only
//!   carries their events.

pub mod agent;
pub mod events;

pub use agent::{Agent, AgentBuilder, AgentError, Prompt, Turn, TurnExecutor, TurnResult};
pub use events::{AgentEvent, AgentEventKind, AgentEvents, EventError, EventSink};
