//! Local-only workspace security contracts and deterministic admission checks.
//!
//! No network, persistence, token minting, runtime registration, or dispatch is
//! performed here. Callers must load trusted context from authoritative stores
//! and persist refusal/approval receipts at the eventual execution boundary.

mod admission;
mod baseline_receipt;
mod event;
mod grant;
mod macos_control;
mod macos_host;
mod macos_observers;
mod policy;
mod value;

pub use admission::{
    validate_admission, AdmissionRefusal, AppliedState, ApprovedTool, TrustedContext,
    ValidatedExecution,
};
pub use baseline_receipt::{
    WorkspaceBaselineObservations, WorkspaceBaselineReceiptV1, WORKSPACE_BASELINE_DIAGNOSTIC_KIND,
    WORKSPACE_BASELINE_RECEIPT_SCHEMA,
};
pub use event::SecurityEvent;
pub use grant::{ContainerBinding, ExecutionGrant, ExecutionIdentity};
pub use macos_control::{
    assess_macos_sync, AuthenticatedMacosAcknowledgement, MacosArtifactPins, MacosDesiredPolicyV1,
    MacosObservation, MacosObservationGapReason, MacosSecurityObservationV1,
    MacosSyncAcknowledgementV1, MacosSyncStatus, MacosWorkspaceScope, MACOS_SYNC_FRESHNESS_MS,
};
pub use macos_host::{
    MacosHostEvent, MacosHostEventsV1, MacosHostGapReason, MacosHostObservation,
    MACOS_HOST_EVENT_LIMIT,
};
pub use macos_observers::{
    assess_macos_observer_status, MacosObserverEvent, MacosObserverEventsV1,
    MacosObserverGapReason, MacosObserverObservation, MacosObserverSource, MacosObserverState,
    MacosObserverStatus, MacosOwnedProcessPhase, MacosOwnedProcessRole, MacosProxyOutcome,
    MACOS_OBSERVER_EVENT_LIMIT,
};
pub use policy::{EnforcementRevision, SecurityPolicy};
pub use value::{ContractError, Digest, ExactHost, ObjectId};
