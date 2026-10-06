//! Prototype remote execution backend for Company OS worker lanes.
//!
//! Design note: `docs/company-os/remote-execution-backend.md`.
//!
//! The shape is "disposable compute, persistent memory":
//!
//! - A [`SandboxProvider`] provisions one sandbox per run. The sandbox boots
//!   the exec server (`company-os-remote-execd`) with a read-only memory
//!   projection and the run-capability *verifying* key. It never holds a
//!   signing key, a provider credential, or a database URL.
//! - Every request to the exec server carries the run's Ed25519 capability
//!   grant (`company-os-run-capability`). The server refuses grants that are
//!   expired, signed by another key, or bound to another run, company, or
//!   workspace.
//! - [`RemoteExecutor`] implements the typed command lane's
//!   [`company_os_command_runner::CommandExecutor`]: it builds on the host,
//!   uploads the digest-pinned artifact, and runs it inside the sandbox. The
//!   runner keeps admission, retries, and receipts unchanged.
//! - Memory writes leave the sandbox only as [`MemoryProposal`]s collected at
//!   teardown. The host must submit them through governed memory admission;
//!   nothing in this crate writes company memory.
//!
//! [`LocalProcessProvider`] is the only provider here. It runs the exec server
//! as a host process in a temp directory: it exercises the full protocol but
//! is **not** an isolation boundary.

pub mod client;
pub mod executor;
pub mod http;
pub mod protocol;
pub mod provider;
#[cfg(unix)]
pub mod server;

pub use client::SandboxClient;
pub use executor::{RemoteExecutor, RemoteRunReport};
pub use protocol::{
    ExecRequest, ExecResponse, HealthResponse, MemoryEntry, MemoryProjection, MemoryProposal,
    ProposalsResponse, RejectedProposal, ShutdownResponse,
};
#[cfg(unix)]
pub use provider::LocalProcessProvider;
pub use provider::{RateCard, Sandbox, SandboxProvider, SandboxShape, SandboxSpec};
