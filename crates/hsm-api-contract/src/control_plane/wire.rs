use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use uuid::Uuid;

/// The v1 draft was never live; this incompatible hardened wire shape starts at v2.
pub const CONTROL_PROTOCOL_SCHEMA: &str = "company_os.control.v2";
pub const MAX_READY_WORK_LIMIT: u16 = 100;
pub const MAX_CONTEXT_TOKEN_BUDGET: u32 = 32_768;
pub const MAX_IDEMPOTENCY_KEY_BYTES: usize = 256;
pub const MAX_OFFER_TOKEN_BYTES: usize = 4_096;
pub const MAX_QUERY_TEXT_BYTES: usize = 4_096;
pub const MAX_REFERENCE_BYTES: usize = 1_024;
pub const MAX_IDENTIFIER_BYTES: usize = 256;
pub const MAX_COMMAND_TEXT_BYTES: usize = 16_384;
pub const MAX_COMMAND_VECTOR_ITEMS: usize = 64;
pub const MAX_CAPABILITY_ARGUMENT_BYTES: usize = 65_536;

/// Long-lived authority roles that may own fields in the Company OS ledger.
///
/// Product and provider names intentionally do not appear here. In particular,
/// advisory analytics may contribute provenance, but cannot be field authority.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FieldAuthorityRole {
    CompanyLedger,
    ExternalWorkLedger,
    PolicyAuthority,
    ContextStore,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct FieldAuthority {
    pub field: String,
    pub role: FieldAuthorityRole,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct AuthorityVersion {
    pub role: FieldAuthorityRole,
    pub version: String,
}

/// Version vector binding an actionable read to every authority it observed.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct AuthorityVersionVector {
    pub authorities: Vec<AuthorityVersion>,
    pub evaluated_at: DateTime<Utc>,
}

/// A source may be useful provenance without owning any Company OS field.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ProvenanceSource {
    CompanyLedger,
    ExternalWorkLedger,
    PolicyAuthority,
    ContextStore,
    AdvisoryAnalytics,
    AuthenticatedPrincipal,
    ModelGenerated,
    ExternalContent,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProjectionFreshness {
    pub source: ProvenanceSource,
    pub observed_at: DateTime<Utc>,
    pub stale: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WorkLifecycleState {
    Available,
    ClaimPending,
    Active,
    NeedsHuman,
    Blocked,
    ClosePending,
    ReconciliationRequired,
    Completed,
    Cancelled,
}

/// Cross-store settlement state for work linked to an external authority.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ExternalTransitionState {
    NotLinked,
    /// Correlated to an external work item, but no claim effect has started.
    LinkedAvailable,
    ClaimPending,
    ClaimSettled,
    ClosePending,
    Settled,
    ReconciliationRequired,
}

/// State of the effect initiated by a command or tracked operation.
///
/// This is deliberately independent of external work settlement: an internal
/// effect can require reconciliation even when no external work ledger exists.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EffectState {
    NoEffect,
    Pending,
    Applied,
    ReconciliationRequired,
    Failed,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ControlOperation {
    GetOperatingContext,
    GetReadyWork,
    InspectWork,
    RetrieveContext,
    DiscoverCapabilities,
    GetOperationStatus,
    ProposeWorkGraph,
    ClaimWork,
    UpdateWork,
    InvokeCapability,
    CheckpointWork,
    RecordEvidence,
    Remember,
    RequestHuman,
    RecoverOrReconcile,
    SettleWork,
}

/// Scope sealed into an opaque action offer by the server.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct OfferBinding {
    pub company_id: Uuid,
    pub work_id: Uuid,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub run_id: Option<Uuid>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub operation_id: Option<Uuid>,
    pub operation: ControlOperation,
}

/// JSON Schema is retained only at the capability boundary. The rest of the
/// control protocol uses concrete Rust/serde types.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct CapabilityInputContract {
    pub json_schema: Value,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "input_type", rename_all = "snake_case")]
pub enum ActionInputContract {
    NoInput,
    WorkGraphProposal,
    WorkUpdate,
    CapabilityArguments {
        capability_id: String,
        input: CapabilityInputContract,
    },
    Checkpoint,
    EvidenceRecord,
    MemoryRecord,
    HumanRequest,
    Reconciliation,
    Settlement,
}

/// A server-advertised legal action. The opaque offer token is necessary but
/// never sufficient authorization: execution re-checks the transport-attested
/// principal, binding, payload, current versions, policy, and expiry.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ActionOffer {
    pub offer_token: String,
    pub binding: OfferBinding,
    pub expected: AuthorityVersionVector,
    pub expires_at: DateTime<Utc>,
    pub input: ActionInputContract,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ContentTrust {
    ServerAttested,
    AuthenticatedPrincipal,
    Untrusted,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum InstructionAuthority {
    None,
    CompanyPolicy,
    AuthenticatedPrincipal,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ContextDetail {
    L0,
    L1,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ArtifactHandle {
    pub artifact_id: String,
    pub media_type: String,
    pub digest: String,
    pub size_bytes: u64,
}

/// A finite, separately requested expansion of a manifest entry.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ContextExpansion {
    pub detail: ContextDetail,
    pub handle: ArtifactHandle,
    pub max_tokens: u32,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ContextProvenance {
    pub source: ProvenanceSource,
    pub source_ref: String,
    pub observed_at: DateTime<Utc>,
    pub trust: ContentTrust,
    pub instruction_authority: InstructionAuthority,
}

/// Manifest-first context. Artifacts remain behind bounded expansion handles.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ContextSummary {
    pub id: String,
    pub kind: String,
    pub l0: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub l1: Option<String>,
    pub provenance: ContextProvenance,
    #[serde(default)]
    pub expansions: Vec<ContextExpansion>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "operation", rename_all = "snake_case")]
pub enum ControlQuery {
    GetOperatingContext {
        work_id: Uuid,
    },
    GetReadyWork {
        limit: u16,
    },
    InspectWork {
        work_id: Uuid,
        detail: ContextDetail,
    },
    RetrieveContext {
        work_id: Uuid,
        query: String,
        token_budget: u32,
    },
    DiscoverCapabilities {
        work_id: Uuid,
    },
    GetOperationStatus {
        operation_id: Uuid,
    },
}

/// The authenticated principal and any delegation chain are transport/server
/// attestations. They never come from this model-authored payload.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct QueryEnvelope {
    pub schema: String,
    pub request_id: Uuid,
    pub company_id: Uuid,
    pub query: ControlQuery,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OmissionReason {
    TokenBudget,
    PageLimit,
    NotRequested,
    NotAuthorized,
    Redacted,
    Unavailable,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ResultOmission {
    pub section: String,
    pub reason: OmissionReason,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ResultCompleteness {
    Complete,
    Partial,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ResultWindow {
    pub completeness: ResultCompleteness,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub next_cursor: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct OperatingContext {
    pub work_id: Uuid,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub run_id: Option<Uuid>,
    pub objective: String,
    pub lifecycle: WorkLifecycleState,
    pub external_transition: ExternalTransitionState,
    pub authority_map: Vec<FieldAuthority>,
    pub context: Vec<ContextSummary>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReadyWorkItem {
    pub work_id: Uuid,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub run_id: Option<Uuid>,
    pub objective: String,
    pub lifecycle: WorkLifecycleState,
    pub external_transition: ExternalTransitionState,
    pub authority_map: Vec<FieldAuthority>,
    pub summary: ContextSummary,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReadyWorkFrontier {
    pub items: Vec<ReadyWorkItem>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct WorkInspection {
    pub work_id: Uuid,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub run_id: Option<Uuid>,
    pub objective: String,
    pub lifecycle: WorkLifecycleState,
    pub external_transition: ExternalTransitionState,
    pub detail: ContextDetail,
    pub authority_map: Vec<FieldAuthority>,
    pub context: Vec<ContextSummary>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RetrievedContextItem {
    pub excerpt: String,
    pub token_count: u32,
    pub provenance: ContextProvenance,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub artifact: Option<ArtifactHandle>,
    #[serde(default)]
    pub expansions: Vec<ContextExpansion>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ContextRetrieval {
    pub work_id: Uuid,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub run_id: Option<Uuid>,
    pub requested_token_budget: u32,
    pub used_tokens: u32,
    pub items: Vec<RetrievedContextItem>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct CapabilityDescriptor {
    /// Stable domain capability identifier, not an authorization token.
    pub capability_id: String,
    pub display_name: String,
    pub description: String,
    pub input: CapabilityInputContract,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct CapabilityDiscovery {
    pub work_id: Uuid,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub run_id: Option<Uuid>,
    pub capabilities: Vec<CapabilityDescriptor>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DenialReasonClass {
    AuthenticationRequired,
    NotAuthorized,
    AdmissionPolicy,
    InvalidInput,
    Conflict,
    StaleVersion,
    ExpiredOffer,
    NotFound,
    RateLimited,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FailureReasonClass {
    ExternalDependency,
    Timeout,
    Integrity,
    Internal,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RetryGuidance {
    pub retryable: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub retry_after_seconds: Option<u64>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "reason_type", rename_all = "snake_case")]
pub enum OutcomeReason {
    Denial {
        code: String,
        class: DenialReasonClass,
        message: String,
        retry: RetryGuidance,
    },
    Failure {
        code: String,
        class: FailureReasonClass,
        message: String,
        retry: RetryGuidance,
    },
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct OperationStatus {
    pub operation_id: Uuid,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub command_id: Option<Uuid>,
    pub work_id: Uuid,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub run_id: Option<Uuid>,
    pub operation: ControlOperation,
    pub effect: EffectState,
    pub lifecycle: WorkLifecycleState,
    pub external_transition: ExternalTransitionState,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub receipt_id: Option<Uuid>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<OutcomeReason>,
    pub updated_at: DateTime<Utc>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "result_type", content = "data", rename_all = "snake_case")]
pub enum ControlQueryResult {
    OperatingContext(OperatingContext),
    ReadyWorkFrontier(ReadyWorkFrontier),
    WorkInspection(WorkInspection),
    ContextRetrieval(ContextRetrieval),
    CapabilityDiscovery(CapabilityDiscovery),
    OperationStatus(OperationStatus),
}

/// Common metadata for all typed query results.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct QueryResultEnvelope {
    pub schema: String,
    pub request_id: Uuid,
    pub company_id: Uuid,
    pub versions: AuthorityVersionVector,
    pub freshness: Vec<ProjectionFreshness>,
    #[serde(default)]
    pub omissions: Vec<ResultOmission>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub window: Option<ResultWindow>,
    #[serde(default)]
    pub allowed_action_offers: Vec<ActionOffer>,
    pub result: ControlQueryResult,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SettlementRequest {
    Complete,
    Release,
    Block,
    Cancel,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "operation", rename_all = "snake_case")]
pub enum ControlCommand {
    ProposeWorkGraph {
        proposal_ref: String,
    },
    ClaimWork {
        /// Advisory provenance for a guided claim. The server rechecks the offer and eligibility.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        selection_decision_id: Option<Uuid>,
    },
    UpdateWork {
        transition: String,
        justification: String,
    },
    InvokeCapability {
        /// Stable domain capability identifier. Authorization uses the offer
        /// token on `CommandEnvelope`, never this identifier.
        capability_id: String,
        arguments: Value,
        payload_digest: String,
    },
    CheckpointWork {
        summary: String,
        unresolved: Vec<String>,
    },
    RecordEvidence {
        evidence_refs: Vec<String>,
        claim: String,
    },
    Remember {
        scope: String,
        content: String,
        confidence_bps: u16,
        source_refs: Vec<String>,
    },
    RequestHuman {
        decision: String,
        options: Vec<String>,
        evidence_refs: Vec<String>,
    },
    RecoverOrReconcile {
        operation_id: Uuid,
    },
    SettleWork {
        requested: SettlementRequest,
        evidence_refs: Vec<String>,
    },
}

/// The authenticated principal and any delegation chain are transport/server
/// attestations. They never come from this model-authored payload.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CommandEnvelope {
    pub schema: String,
    pub command_id: Uuid,
    pub company_id: Uuid,
    pub work_id: Uuid,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub run_id: Option<Uuid>,
    pub idempotency_key: String,
    /// Opaque authorization capability. The server-issued offer binds the
    /// authoritative version snapshot; model payloads do not copy it here.
    pub offer_token: String,
    pub command: ControlCommand,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CommandStatus {
    Applied,
    Pending,
    Denied,
    ReconciliationRequired,
    Failed,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct CommandResult {
    pub schema: String,
    pub command_id: Uuid,
    pub company_id: Uuid,
    pub work_id: Uuid,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub run_id: Option<Uuid>,
    pub status: CommandStatus,
    pub effect: EffectState,
    pub lifecycle: WorkLifecycleState,
    pub external_transition: ExternalTransitionState,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub receipt_id: Option<Uuid>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub operation_id: Option<Uuid>,
    pub versions: AuthorityVersionVector,
    pub allowed_next_actions: Vec<ActionOffer>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<OutcomeReason>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ControlProtocolError {
    SchemaMismatch,
    CompanyLedgerVersionRequired,
    EmptyAuthorityVersion,
    DuplicateAuthorityRole,
    EmptyOfferToken,
    OfferTokenTooLong,
    OfferOperationNotCommand,
    OfferInputMismatch,
    ActiveBeforeExternalClaimSettled,
    CompletedBeforeExternalCloseSettled,
    AppliedBeforeExternalSettlement,
    AppliedWithoutReceipt,
    OperationIdRequired,
    EffectStateMismatch,
    ReasonRequired,
    ReasonTypeMismatch,
    UnexpectedReason,
    UntrustedInstructionAuthority,
    InvalidInstructionAuthority,
    RetrievalBudgetExceeded,
    ReadyWorkLimitOutOfRange,
    ContextTokenBudgetOutOfRange,
    InvalidIdempotencyKey,
    CompleteResultHasCursor,
    PartialResultHasNoContinuation,
    OfferCompanyMismatch,
    OfferVersionMismatch,
    OfferWorkMismatch,
    OfferRunMismatch,
    OfferOperationIdMismatch,
    MissingAuthorityVersion,
    QueryTextEmpty,
    QueryTextTooLong,
    ReferenceEmpty,
    ReferenceTooLong,
    IdentifierEmpty,
    IdentifierTooLong,
    CommandTextEmpty,
    CommandTextTooLong,
    TooManyCommandItems,
    OptionsRequired,
    ConfidenceOutOfRange,
    InvalidPayloadDigest,
    CapabilityArgumentsTooLarge,
    CapabilityArgumentsSerializationFailed,
}
