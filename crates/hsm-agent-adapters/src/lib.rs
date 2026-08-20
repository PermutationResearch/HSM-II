//! Strict adapter contracts around the dependency-light agent kernel.
//!
//! This crate is the composition-facing boundary: it re-exports the canonical
//! provider, tool, context, and turn-execution seams and defines the four
//! product-neutral ports that do not belong in `hsm-agent-core`. Concrete
//! database, HTTP, provider SDK, tool-registry, product policy, and sandbox
//! implementations depend on these contracts; none are imported here.
//!
//! The persistence contract makes effect replay explicit. A caller must obtain
//! [`EffectClaim::Execute`] before dispatch. A completed identical effect
//! returns [`EffectClaim::Replay`], while an unfinished or conflicting claim
//! returns [`EffectClaim::ReconciliationRequired`]. There is no "try again"
//! state for an ambiguous external side effect.

mod ports;

pub mod testing;

/// Canonical provider boundary. Base transports implement Tower's `Service`
/// over these provider-neutral request/response types.
pub mod provider {
    pub use hsm_agent_transport::tower::Service;
    pub use hsm_agent_transport::{
        BoundaryOutcome, ChatResponse, Model, ProviderAttempt, RecoveryCapability, TransportError,
    };
}

/// Canonical tool boundary. Concrete governed registries adapt to `Tool`.
pub mod tools {
    pub use hsm_agent_tools::{
        Tool, ToolContext, ToolDefinition, ToolExecution, ToolInput, Tools, ToolsBuilder,
    };
}

/// Canonical context boundary. Company OS implements `CompactionGate`; the
/// pure context manager owns budgeting and receipted truncation.
pub mod context {
    pub use hsm_agent_context::{
        CompactionGate, ContextManager, GateDecision, GateMarker, GateProposal,
    };
}

/// Canonical kernel execution boundary. Product composition supplies the
/// executor; the kernel owns turn lifecycle and cancellation.
pub mod turn {
    pub use hsm_agent_core::{AgentError, EventSink, Prompt, TurnCancellation, TurnExecutor};
}

pub use ports::{
    canonical_input_digest, AdapterError, AdapterScope, EffectClaim, EffectIntent, EffectLease,
    EffectReceipt, ExecutionAdapter, ExecutionRequest, ExecutionResult, GovernanceAdapter,
    GovernanceReceipt, GovernanceRequest, MemoryAdapter, MemoryItem, MemoryPage, MemoryQuery,
    PersistenceAdapter,
};
