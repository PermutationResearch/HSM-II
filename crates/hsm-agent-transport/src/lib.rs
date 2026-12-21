//! # hsm-agent-transport
//!
//! Composable Tower transport for [`hsm_agent_core`] turn execution — the
//! adoption plan's Phase 2.
//!
//! The stack, outermost first:
//!
//! ```text
//! ProviderTurnExecutor            (implements hsm_agent_core::TurnExecutor;
//!    │                             owns history + idempotency keys)
//!    ▼
//! tower::retry::Retry<ProviderRetryPolicy, S>
//!    │                            (backoff + capability-gated retry)
//!    ▼
//! S: Service<ProviderAttempt>     (base provider adapter: HTTP client in the
//!                                  monolith, fakes in tests)
//! ```
//!
//! The load-bearing difference from upstream nanocodex: retries are bound to
//! the Company OS provider-recovery contract. A failure whose outcome is
//! [`BoundaryOutcome::Ambiguous`] — the request may have crossed the provider
//! boundary — is retried only by a transport attesting
//! [`RecoveryCapability::IdempotencyAndRetrieval`], reusing the exact
//! idempotency key. A [`RecoveryCapability::ReconcileOnly`] transport fails
//! closed with the typed `AgentError::ReconciliationRequired` instead of
//! risking a duplicate side effect. Upstream retries such failures blindly,
//! which is safe only because upstream replay has no external side effects.
//!
//! This crate has no Postgres, no tenancy, and no provider SDK; the base
//! service supplies provider specifics, and the tool-cycle journal binding
//! lands with the monolith adapter.

pub mod attempt;
pub mod cache_identity;
pub mod compression_eval;
pub mod detach;
pub mod executor;
pub mod model;
pub mod recall;
pub mod replay;
pub mod retry;
pub mod route;
pub mod spill;
pub mod task_aware;
pub mod tool_loop;

/// Re-exported so base-service implementors compile against the exact tower
/// version this crate's `Retry` stack uses; the monolith pins tower 0.4 for
/// its HTTP middleware, and implementing `Service` from the wrong major
/// version fails with a confusing trait-mismatch error.
pub use tower;

pub use attempt::{
    BoundaryOutcome, ChatMessage, ChatResponse, ChatRole, ProviderAttempt, ProviderToolCall,
    ProviderUsage, ReasoningItem, TokenUsage, ToolChoice, TraceContext, TransportError,
};
pub use cache_identity::CacheRequestIdentity;
pub use compression_eval::{
    builtin_task_aware_compression_fixtures, evaluate_task_aware_compression,
    CompressionEvalBudget, CompressionEvalFixture,
};
pub use detach::{
    detached_stub, DetachRequestError, DetachedWork, DetachedWorkHost, LandedResult,
    MemoryDetachHost, RunningDetachedCall,
};
pub use executor::{
    DeferredCompactionLane, DurableTurnCursor, EventDetail, OverheadMeasurement,
    ProviderResumeState, ProviderTurnExecutor, ToolAdmission, ToolExecutionJournal,
};
pub use model::Model;
pub use recall::{ToolOutputRecall, TOOL_OUTPUT_RECALL_NAME};
pub use replay::{
    ReplayChatResponse, ReplayError, ReplayFault, ReplayFrame, ReplayOverride, ReplayOverrides,
    ReplayProvider, ReplayRecording, ReplayResponse,
};
pub use retry::{ProviderRetryPolicy, RecoveryCapability};
pub use route::{ProviderRouteError, ProviderRoutePolicy, ProviderRouter, ReversionPolicy};
pub use spill::{
    compare_observation_projection_policies, recall_tool_result, spill_tool_result,
    DeterministicEvidenceReducer, EvidenceReducer, EvidenceReduction, EvidenceReductionContext,
    MemorySpillStore, ObservationProjectionComparison, ObservationProjectionMeasurement,
    ObservationProjectionPolicy, RecallError, RecallStore, SpillError, SpillScope, SpillStore,
    SpilledToolResult,
};
pub use task_aware::{task_aware_compression_enabled, TaskAwareEvidenceReducer};
pub use tool_loop::{ToolLoopError, ToolLoopGuard, ToolLoopPolicy, ToolLoopToken};
