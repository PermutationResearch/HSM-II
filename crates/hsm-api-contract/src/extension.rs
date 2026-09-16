//! Universal extension wire contracts.
//!
//! This module is deliberately transport-neutral. It describes the stable
//! identity, capability, effect, lifecycle, invocation, event, token, and
//! error envelopes shared by tools, connectors, gateways, workers, providers,
//! retrievers, evaluators, and other extension kinds.
//!
//! The contract does not grant authority. A Company OS host must still bind a
//! token to the authenticated tenant/principal, re-check policy and current
//! ledger truth, and append the relevant receipt before a governed effect.

use chrono::{DateTime, Duration, Utc};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest, Sha256};
use uuid::Uuid;

pub const EXTENSION_MANIFEST_SCHEMA: &str = "hsm.extension.manifest.v1";
pub const EXTENSION_TOKEN_SCHEMA: &str = "hsm.extension.capability_token.v1";
pub const EXTENSION_INVOCATION_SCHEMA: &str = "hsm.extension.invocation.v1";
pub const EXTENSION_EVENT_SCHEMA: &str = "hsm.extension.event.v1";
pub const EXTENSION_ERROR_SCHEMA: &str = "hsm.extension.error.v1";
pub const EXTENSION_EFFECT_SCHEMA: &str = "hsm.extension.effect.v1";
pub const EXTENSION_NEGOTIATION_SCHEMA: &str = "hsm.extension.negotiation.v1";
pub const EXTENSION_LIFECYCLE_SCHEMA: &str = "hsm.extension.lifecycle.v1";
pub const EXTENSION_TELEMETRY_SCHEMA: &str = "hsm.extension.telemetry.v1";
pub const EXTENSION_HOST_OPERATION_SCHEMA: &str = "hsm.extension.host_operation.v1";
pub const EXTENSION_HOST_OPERATION_RESPONSE_SCHEMA: &str =
    "hsm.extension.host_operation_response.v1";
pub const EXTENSION_CONTRACT_VERSION: &str = "hsm-extension/1";
pub const MAX_EXTENSION_TOKEN_LIFETIME: Duration = Duration::hours(24);
const SHA256_HEX_LENGTH: usize = 64;

/// A universal extension manifest. Kind and protocol remain strings so a
/// newer host can preserve an unknown extension kind/protocol during staged
/// inspection instead of failing deserialization before policy can reject it.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ExtensionManifest {
    pub api_version: String,
    pub kind: String,
    pub metadata: ExtensionMetadata,
    pub spec: ExtensionSpec,
    /// Detached signer identity and signature are part of the admission
    /// envelope, not the manifest identity hash.  They are optional while a
    /// manifest is being compiled, but required by signed production
    /// admission.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub signer: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub signature: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ExtensionMetadata {
    pub id: String,
    pub version: String,
    pub publisher: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub digest: Option<String>,
}

/// A declarative dependency on another Company OS extension.  The host
/// resolves this against the tenant's immutable trust registry before enable;
/// the constraint is intentionally opaque here so newer semver/range syntax
/// can be preserved by older hosts while still enforcing bounded input and
/// exact dependency identity.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ExtensionDependency {
    pub id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub version_constraint: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ExtensionSpec {
    #[serde(rename = "type")]
    pub extension_type: String,
    pub protocol: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub entrypoint: Option<String>,
    pub capabilities: Vec<ExtensionCapability>,
    #[serde(default)]
    pub permissions: ExtensionPermissions,
    #[serde(default)]
    pub schemas: ExtensionSchemas,
    #[serde(default)]
    pub lifecycle: ExtensionLifecycle,
    #[serde(default)]
    pub governance: ExtensionGovernance,
    /// Host-rendered UI contract.  It is declarative by construction; native
    /// modules and arbitrary GPUI code are not represented in this type.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ui: Option<ExtensionUiContract>,
    /// Host-mediated MCP connectors.  Environment values are references only;
    /// the manifest cannot carry a token or inline credential.
    #[serde(default)]
    pub mcp: Vec<ExtensionMcpDeclaration>,
    /// Other extension identities required before this version can be enabled.
    #[serde(default)]
    pub dependencies: Vec<ExtensionDependency>,
    /// WASI hostcalls and declarative GPUI surfaces brokered by Company OS.
    #[serde(default)]
    pub contributions: Vec<ExtensionBrokerContribution>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ExtensionUiContract {
    #[serde(default)]
    pub settings: Vec<ExtensionUiSetting>,
    #[serde(default)]
    pub surfaces: Vec<ExtensionUiSurface>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ExtensionUiSetting {
    pub key: String,
    pub label: String,
    #[serde(rename = "type")]
    pub setting_type: String,
    #[serde(default)]
    pub default: Value,
    #[serde(default)]
    pub secret_ref: bool,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ExtensionUiSurface {
    pub id: String,
    pub kind: String,
    #[serde(default)]
    pub title: Option<String>,
    #[serde(default)]
    pub schema: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ExtensionMcpDeclaration {
    pub name: String,
    pub transport: String,
    #[serde(default)]
    pub endpoint: Option<String>,
    #[serde(default)]
    pub command: Option<String>,
    #[serde(default)]
    pub args: Vec<String>,
    #[serde(default)]
    pub env_refs: Vec<String>,
    #[serde(default)]
    pub requested_capabilities: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ExtensionBrokerContribution {
    pub kind: String,
    pub contract_schema: String,
    #[serde(default)]
    pub capabilities: Vec<String>,
}

/// Transport startup request. A transport must negotiate the logical
/// extension contract before it can invoke a capability; HTTP, WebSocket,
/// stdio, MCP, WASI, and in-process adapters all use this same shape.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ExtensionNegotiationRequest {
    pub schema: String,
    pub protocol_versions: Vec<String>,
    pub transport: String,
    #[serde(default)]
    pub requested_capabilities: Vec<String>,
}

/// Transport-neutral lifecycle verbs. Adapters map their native startup,
/// streaming, cancellation, suspend/resume, and shutdown messages to these
/// methods instead of inventing provider-specific Company OS semantics.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ExtensionLifecycleMethod {
    Initialize,
    Negotiate,
    Invoke,
    Event,
    Cancel,
    Suspend,
    Resume,
    Health,
    Finalize,
    Shutdown,
}

impl ExtensionLifecycleMethod {
    #[must_use]
    pub const fn requires_invocation(self) -> bool {
        matches!(
            self,
            Self::Invoke
                | Self::Event
                | Self::Cancel
                | Self::Suspend
                | Self::Resume
                | Self::Finalize
        )
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ExtensionLifecycleRequest {
    pub schema: String,
    pub request_id: Uuid,
    pub method: ExtensionLifecycleMethod,
    pub extension_id: String,
    pub extension_version: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub invocation_id: Option<Uuid>,
    #[serde(default)]
    pub payload: Value,
}

impl ExtensionLifecycleRequest {
    pub fn validate(&self) -> Result<(), ExtensionContractError> {
        if self.schema != EXTENSION_LIFECYCLE_SCHEMA {
            return Err(ExtensionContractError::InvalidField {
                field: "schema",
                reason: format!("expected {EXTENSION_LIFECYCLE_SCHEMA}"),
            });
        }
        validate_identifier("extensionId", &self.extension_id)?;
        validate_non_empty("extensionVersion", &self.extension_version)?;
        if self.method.requires_invocation() && self.invocation_id.is_none() {
            return Err(ExtensionContractError::InvalidField {
                field: "invocationId",
                reason: "required for this lifecycle method".into(),
            });
        }
        Ok(())
    }
}

/// First governed Component hostcall. Authority is intentionally absent: the
/// host binds company, principal, run, extension version, generation, grants,
/// and token outside guest memory.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(
    tag = "operation",
    rename_all = "snake_case",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
pub enum ExtensionHostOperation {
    StateGet {
        schema: String,
        request_id: Uuid,
        namespace: String,
        state_key: String,
    },
}

impl ExtensionHostOperation {
    #[must_use]
    pub const fn request_id(&self) -> Uuid {
        match self {
            Self::StateGet { request_id, .. } => *request_id,
        }
    }

    pub fn validate(&self) -> Result<(), ExtensionContractError> {
        let Self::StateGet {
            schema,
            namespace,
            state_key,
            ..
        } = self;
        if schema != EXTENSION_HOST_OPERATION_SCHEMA {
            return Err(ExtensionContractError::InvalidField {
                field: "schema",
                reason: format!("expected {EXTENSION_HOST_OPERATION_SCHEMA}"),
            });
        }
        validate_identifier("namespace", namespace)?;
        validate_identifier("stateKey", state_key)
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ExtensionHostOperationResponse {
    pub schema: String,
    pub request_id: Uuid,
    pub accepted: bool,
    #[serde(default)]
    pub result: Value,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<Value>,
}

impl ExtensionHostOperationResponse {
    pub fn validate(&self) -> Result<(), ExtensionContractError> {
        if self.schema != EXTENSION_HOST_OPERATION_RESPONSE_SCHEMA {
            return Err(ExtensionContractError::InvalidField {
                field: "schema",
                reason: format!("expected {EXTENSION_HOST_OPERATION_RESPONSE_SCHEMA}"),
            });
        }
        if self.accepted == self.error.is_some() {
            return Err(ExtensionContractError::InvalidField {
                field: "error",
                reason: "must be absent exactly when the host operation is accepted".into(),
            });
        }
        Ok(())
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ExtensionLifecycleResponse {
    pub schema: String,
    pub request_id: Uuid,
    pub method: ExtensionLifecycleMethod,
    pub accepted: bool,
    #[serde(default)]
    pub terminal: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub invocation_id: Option<Uuid>,
    #[serde(default)]
    pub payload: Value,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<Value>,
}

impl ExtensionLifecycleResponse {
    pub fn validate(&self) -> Result<(), ExtensionContractError> {
        if self.schema != EXTENSION_LIFECYCLE_SCHEMA {
            return Err(ExtensionContractError::InvalidField {
                field: "schema",
                reason: format!("expected {EXTENSION_LIFECYCLE_SCHEMA}"),
            });
        }
        if self.accepted && self.error.is_some() {
            return Err(ExtensionContractError::InvalidField {
                field: "error",
                reason: "must be absent when lifecycle request is accepted".into(),
            });
        }
        if !self.accepted && self.error.as_ref().is_none_or(Value::is_null) {
            return Err(ExtensionContractError::InvalidField {
                field: "error",
                reason: "required when lifecycle request is rejected".into(),
            });
        }
        if self.method.requires_invocation() && self.invocation_id.is_none() {
            return Err(ExtensionContractError::InvalidField {
                field: "invocationId",
                reason: "required for this lifecycle method".into(),
            });
        }
        Ok(())
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ExtensionFeatureSet {
    pub streaming: bool,
    pub cancellation: bool,
    pub resumability: bool,
    pub dry_run: bool,
    pub idempotency: bool,
    pub artifact_upload: bool,
    pub prepare_commit_verify: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ExtensionNegotiationResponse {
    pub schema: String,
    pub extension_id: String,
    pub extension_version: String,
    pub protocol_version: String,
    pub accepted: bool,
    #[serde(default)]
    pub capabilities: Vec<String>,
    pub features: ExtensionFeatureSet,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rejection_reason: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ExtensionPermissions {
    #[serde(default)]
    pub network: Vec<String>,
    #[serde(default)]
    pub secrets: Vec<String>,
    #[serde(default)]
    pub company_scopes: Vec<String>,
    #[serde(default)]
    pub filesystem: Vec<String>,
    #[serde(default)]
    pub processes: Vec<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ExtensionSchemas {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub input: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub output: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub events: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub errors: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ExtensionCapability {
    pub id: String,
    pub effect: EffectClass,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub input_schema: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub output_schema: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub event_schema: Option<String>,
    #[serde(default)]
    pub idempotency_required: bool,
    #[serde(default)]
    pub verification_required: bool,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EffectClass {
    #[default]
    Pure,
    ReadOnly,
    LocalArtifact,
    DatabaseMutation,
    WorkspaceMutation,
    ExternalMutation,
    FinancialEffect,
    CommunicationEffect,
    IdentityOrPermissionChange,
    DestructiveEffect,
}

impl EffectClass {
    #[must_use]
    pub const fn requires_receipt(self) -> bool {
        !matches!(self, Self::Pure)
    }

    #[must_use]
    pub const fn requires_verification(self) -> bool {
        matches!(
            self,
            Self::ExternalMutation
                | Self::FinancialEffect
                | Self::CommunicationEffect
                | Self::IdentityOrPermissionChange
                | Self::DestructiveEffect
        )
    }

    #[must_use]
    pub const fn requires_idempotency(self) -> bool {
        matches!(
            self,
            Self::ExternalMutation
                | Self::FinancialEffect
                | Self::CommunicationEffect
                | Self::IdentityOrPermissionChange
                | Self::DestructiveEffect
        )
    }

    /// Effects that can escape the host transaction must use the durable
    /// prepare/commit/verify settlement protocol. Local and database effects
    /// have their own transactional receipt paths.
    #[must_use]
    pub const fn requires_prepare_commit_verify(self) -> bool {
        self.requires_verification()
    }

    /// Returns true when this ceiling permits the requested effect class.
    ///
    /// Effect classes are deliberately *not* a total ordering.  Financial,
    /// communication, identity, destructive, and transport-specific effects
    /// have different risk dimensions, so a ceiling in one domain must not
    /// silently authorize a capability in another domain merely because an
    /// enum discriminant happens to be larger.  Every non-pure ceiling permits
    /// the low-risk `pure` and `read_only` baseline plus its own domain only;
    /// callers that need multiple mutation domains must request an explicit
    /// grant for each one (the future multi-dimensional grant can preserve
    /// that rule without reintroducing a numeric ordering).
    #[must_use]
    pub const fn covers(self, requested: Self) -> bool {
        match self {
            Self::Pure => matches!(requested, Self::Pure),
            Self::ReadOnly => matches!(requested, Self::Pure | Self::ReadOnly),
            Self::LocalArtifact => {
                matches!(requested, Self::Pure | Self::ReadOnly | Self::LocalArtifact)
            }
            Self::DatabaseMutation => {
                matches!(
                    requested,
                    Self::Pure | Self::ReadOnly | Self::DatabaseMutation
                )
            }
            Self::WorkspaceMutation => {
                matches!(
                    requested,
                    Self::Pure | Self::ReadOnly | Self::WorkspaceMutation
                )
            }
            Self::ExternalMutation => {
                matches!(
                    requested,
                    Self::Pure | Self::ReadOnly | Self::ExternalMutation
                )
            }
            Self::FinancialEffect => {
                matches!(
                    requested,
                    Self::Pure | Self::ReadOnly | Self::FinancialEffect
                )
            }
            Self::CommunicationEffect => matches!(
                requested,
                Self::Pure | Self::ReadOnly | Self::CommunicationEffect
            ),
            Self::IdentityOrPermissionChange => matches!(
                requested,
                Self::Pure | Self::ReadOnly | Self::IdentityOrPermissionChange
            ),
            Self::DestructiveEffect => matches!(
                requested,
                Self::Pure | Self::ReadOnly | Self::DestructiveEffect
            ),
        }
    }

    #[must_use]
    pub const fn is_read_only(self) -> bool {
        matches!(self, Self::Pure | Self::ReadOnly)
    }
}

/// Closed host-owned vocabulary for extension telemetry. Extensions may emit
/// lifecycle events, but only the Company OS host records this observed
/// economics and verification envelope after re-checking invocation authority.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ExtensionTelemetryEventType {
    InvocationStarted,
    CapabilityRequested,
    CapabilityAdmitted,
    CapabilityDenied,
    ExternalCallStarted,
    ExternalCallCompleted,
    ArtifactProduced,
    InvocationSuspended,
    InvocationResumed,
    InvocationCancelled,
    InvocationCompleted,
    InvocationFailed,
    VerificationCompleted,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ExtensionRoutingMode {
    Model,
    Tool,
    Retrieval,
    FineTune,
    TestTimeCompute,
    Workflow,
    Hybrid,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ExtensionTerminalStatus {
    NonTerminal,
    Succeeded,
    Failed,
    Cancelled,
    ReconciliationRequired,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ExtensionVerifierStatus {
    NotRun,
    Pending,
    Passed,
    Failed,
    Inconclusive,
}

/// Digest-only observed outcome evidence for one extension invocation attempt.
///
/// There is deliberately no free-form payload, header, credential, prompt,
/// context, trajectory, or verifier body. Proprietary inputs and corrections
/// are referenced by SHA-256 digest so the ledger can support replay and later
/// receipt-bound Pareto evaluation without becoming a secret exfiltration
/// surface. The v1 persistence slice marks these values non-promotable until
/// authoritative host instrumentation supplies settlement/verifier lineage.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ExtensionTelemetry {
    pub schema: String,
    pub event_id: Uuid,
    pub company_id: Uuid,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub task_id: Option<Uuid>,
    pub run_id: Uuid,
    pub invocation_id: Uuid,
    pub extension_id: String,
    pub extension_version: String,
    pub sequence: u64,
    pub attempt: u64,
    pub event_type: ExtensionTelemetryEventType,
    pub capability: String,
    pub effect: EffectClass,
    pub routing_mode: ExtensionRoutingMode,
    pub occurred_at: DateTime<Utc>,
    pub latency_micros: u64,
    pub cost_microunits: u64,
    pub retry_count: u64,
    pub human_intervention_count: u64,
    pub terminal_status: ExtensionTerminalStatus,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub quality_millis: Option<u16>,
    pub verifier_status: ExtensionVerifierStatus,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub failure_code: Option<String>,
    pub context_digest: String,
    pub trajectory_digest: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub correction_digest: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub verifier_evidence_digest: Option<String>,
}

impl ExtensionTelemetry {
    pub fn validate(&self) -> Result<(), ExtensionContractError> {
        const MAX_JSON_SAFE_INTEGER: u64 = 9_007_199_254_740_991;

        if self.schema != EXTENSION_TELEMETRY_SCHEMA {
            return Err(ExtensionContractError::InvalidField {
                field: "schema",
                reason: format!("expected {EXTENSION_TELEMETRY_SCHEMA}"),
            });
        }
        validate_bounded_identifier("extensionId", &self.extension_id)?;
        validate_bounded_identifier("capability", &self.capability)?;
        validate_printable_bounded("extensionVersion", &self.extension_version)?;
        if self.sequence == 0 {
            return invalid_extension_telemetry("sequence", "must be at least one");
        }
        if self.attempt == 0 {
            return invalid_extension_telemetry("attempt", "must be at least one");
        }
        for (field, value) in [
            ("sequence", self.sequence),
            ("attempt", self.attempt),
            ("latencyMicros", self.latency_micros),
            ("costMicrounits", self.cost_microunits),
            ("retryCount", self.retry_count),
            ("humanInterventionCount", self.human_intervention_count),
        ] {
            if value > MAX_JSON_SAFE_INTEGER {
                return invalid_extension_telemetry(field, "must be exactly representable in JSON");
            }
        }
        if self.quality_millis.is_some_and(|quality| quality > 1000) {
            return invalid_extension_telemetry("qualityMillis", "must be in 0..=1000");
        }
        for (field, digest) in [
            ("contextDigest", Some(self.context_digest.as_str())),
            ("trajectoryDigest", Some(self.trajectory_digest.as_str())),
            ("correctionDigest", self.correction_digest.as_deref()),
            (
                "verifierEvidenceDigest",
                self.verifier_evidence_digest.as_deref(),
            ),
        ] {
            if digest.is_some_and(|value| !is_sha256_digest(value)) {
                return invalid_extension_telemetry(field, "must be a complete SHA-256 digest");
            }
        }

        let terminal_matches = match self.event_type {
            ExtensionTelemetryEventType::InvocationCompleted => {
                self.terminal_status == ExtensionTerminalStatus::Succeeded
            }
            ExtensionTelemetryEventType::InvocationFailed => matches!(
                self.terminal_status,
                ExtensionTerminalStatus::Failed | ExtensionTerminalStatus::ReconciliationRequired
            ),
            ExtensionTelemetryEventType::InvocationCancelled => {
                self.terminal_status == ExtensionTerminalStatus::Cancelled
            }
            ExtensionTelemetryEventType::VerificationCompleted => matches!(
                self.terminal_status,
                ExtensionTerminalStatus::Succeeded
                    | ExtensionTerminalStatus::Failed
                    | ExtensionTerminalStatus::ReconciliationRequired
            ),
            _ => self.terminal_status == ExtensionTerminalStatus::NonTerminal,
        };
        if !terminal_matches {
            return invalid_extension_telemetry(
                "terminalStatus",
                "is inconsistent with the telemetry event type",
            );
        }

        let failure_required = self.event_type == ExtensionTelemetryEventType::CapabilityDenied
            || matches!(
                self.terminal_status,
                ExtensionTerminalStatus::Failed
                    | ExtensionTerminalStatus::Cancelled
                    | ExtensionTerminalStatus::ReconciliationRequired
            );
        match (failure_required, self.failure_code.as_deref()) {
            (true, Some(code)) => validate_bounded_identifier("failureCode", code)?,
            (true, None) => {
                return invalid_extension_telemetry(
                    "failureCode",
                    "is required for denial and non-success terminal events",
                );
            }
            (false, Some(_)) => {
                return invalid_extension_telemetry(
                    "failureCode",
                    "is permitted only for denial and non-success terminal events",
                );
            }
            (false, None) => {}
        }

        let verifier_complete = matches!(
            self.verifier_status,
            ExtensionVerifierStatus::Passed
                | ExtensionVerifierStatus::Failed
                | ExtensionVerifierStatus::Inconclusive
        );
        if verifier_complete != self.verifier_evidence_digest.is_some() {
            return invalid_extension_telemetry(
                "verifierEvidenceDigest",
                "must be present exactly when a verifier result is complete",
            );
        }
        if self.event_type == ExtensionTelemetryEventType::VerificationCompleted
            && !verifier_complete
        {
            return invalid_extension_telemetry(
                "verifierStatus",
                "must be complete for verification_completed",
            );
        }
        Ok(())
    }
}

fn invalid_extension_telemetry<T>(
    field: &'static str,
    reason: &str,
) -> Result<T, ExtensionContractError> {
    Err(ExtensionContractError::InvalidField {
        field,
        reason: reason.into(),
    })
}

fn validate_printable_bounded(
    field: &'static str,
    value: &str,
) -> Result<(), ExtensionContractError> {
    if value.is_empty()
        || value.len() > 256
        || !value
            .bytes()
            .all(|byte| byte.is_ascii_graphic() && !byte.is_ascii_whitespace())
    {
        return Err(ExtensionContractError::InvalidField {
            field,
            reason: "must contain 1..=256 printable non-whitespace ASCII bytes".into(),
        });
    }
    Ok(())
}

fn validate_bounded_identifier(
    field: &'static str,
    value: &str,
) -> Result<(), ExtensionContractError> {
    validate_identifier(field, value)?;
    if value.len() > 256 {
        return Err(ExtensionContractError::InvalidField {
            field,
            reason: "must contain at most 256 ASCII bytes".into(),
        });
    }
    Ok(())
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ExtensionLifecycle {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub health: Option<String>,
    #[serde(default = "default_timeout_seconds")]
    pub timeout_seconds: u32,
    #[serde(default)]
    pub streaming: bool,
    #[serde(default)]
    pub cancellation: bool,
    #[serde(default)]
    pub resumability: bool,
}

impl Default for ExtensionLifecycle {
    fn default() -> Self {
        Self {
            health: None,
            timeout_seconds: default_timeout_seconds(),
            streaming: false,
            cancellation: false,
            resumability: false,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ExtensionGovernance {
    #[serde(default)]
    pub dry_run: bool,
    #[serde(default)]
    pub human_approval: ApprovalMode,
    #[serde(default)]
    pub idempotency: ContractRequirement,
    #[serde(default)]
    pub verification: ContractRequirement,
    #[serde(default = "default_true")]
    pub receipts: bool,
}

impl Default for ExtensionGovernance {
    fn default() -> Self {
        Self {
            dry_run: false,
            human_approval: ApprovalMode::PolicyControlled,
            idempotency: ContractRequirement::Optional,
            verification: ContractRequirement::Optional,
            receipts: true,
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ApprovalMode {
    #[default]
    PolicyControlled,
    Always,
    Never,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ContractRequirement {
    #[default]
    Optional,
    Required,
    Unsupported,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CapabilityGrant {
    pub capability: String,
    pub effect: EffectClass,
    pub resources: Vec<ExtensionResourceScope>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(
    tag = "scope",
    rename_all = "snake_case",
    rename_all_fields = "camelCase"
)]
pub enum ExtensionResourceScope {
    /// Authority is confined to the invocation payload itself and does not
    /// permit access to a tenant resource.
    Invocation,
    /// Every resource of one semantic type in the authenticated company.
    Tenant { resource_type: String },
    /// One exact, transport-neutral resource identity.
    Exact {
        resource_type: String,
        resource_id: String,
    },
}

impl ExtensionResourceScope {
    pub fn validate(&self) -> Result<(), ExtensionContractError> {
        match self {
            Self::Invocation => Ok(()),
            Self::Tenant { resource_type } => validate_identifier("resourceType", resource_type),
            Self::Exact {
                resource_type,
                resource_id,
            } => {
                validate_identifier("resourceType", resource_type)?;
                validate_resource_id(resource_id)
            }
        }
    }

    /// A tenant-type grant covers exact resources of that type. Exact grants
    /// never use patterns, prefixes, globbing, or transport-specific matching.
    #[must_use]
    pub fn permits(&self, requested: &Self) -> bool {
        match (self, requested) {
            (Self::Invocation, Self::Invocation) => true,
            (
                Self::Tenant {
                    resource_type: granted,
                },
                Self::Tenant {
                    resource_type: requested,
                }
                | Self::Exact {
                    resource_type: requested,
                    ..
                },
            ) => granted == requested,
            (
                Self::Exact {
                    resource_type: granted_type,
                    resource_id: granted_id,
                },
                Self::Exact {
                    resource_type: requested_type,
                    resource_id: requested_id,
                },
            ) => granted_type == requested_type && granted_id == requested_id,
            _ => false,
        }
    }
}

impl CapabilityGrant {
    pub fn validate(&self) -> Result<(), ExtensionContractError> {
        validate_identifier("grant.capability", &self.capability)?;
        if self.resources.is_empty() {
            return Err(ExtensionContractError::InvalidField {
                field: "grant.resources",
                reason: "must contain at least one explicit resource scope".into(),
            });
        }
        for resource in &self.resources {
            resource.validate()?;
        }
        for (index, resource) in self.resources.iter().enumerate() {
            if self.resources[..index].contains(resource) {
                return Err(ExtensionContractError::InvalidField {
                    field: "grant.resources",
                    reason: "contains a duplicate resource scope".into(),
                });
            }
        }
        Ok(())
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CapabilityToken {
    pub schema: String,
    pub token_id: String,
    pub company_id: Uuid,
    pub principal_id: Uuid,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub task_id: Option<Uuid>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub run_id: Option<Uuid>,
    pub extension_id: String,
    pub extension_version: String,
    pub grants: Vec<CapabilityGrant>,
    pub audience: String,
    pub issued_at: DateTime<Utc>,
    pub expires_at: DateTime<Utc>,
    pub generation_epoch: i64,
    #[serde(default)]
    pub delegable: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ExtensionContractError {
    InvalidField { field: &'static str, reason: String },
    DuplicateCapability(String),
    CapabilityEffectMismatch(String),
    TokenHasNoCapabilities,
    TokenExtensionMismatch,
    TokenGrantEffectMismatch(String),
    TokenLifetimeTooLong,
    TokenExpiryBeforeIssue,
}

impl std::fmt::Display for ExtensionContractError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::InvalidField { field, reason } => write!(f, "{field}: {reason}"),
            Self::DuplicateCapability(capability) => {
                write!(f, "duplicate capability '{capability}'")
            }
            Self::CapabilityEffectMismatch(capability) => {
                write!(f, "capability '{capability}' has incompatible governance")
            }
            Self::TokenHasNoCapabilities => write!(f, "capability token grants no capabilities"),
            Self::TokenExtensionMismatch => {
                write!(f, "capability token does not match the extension manifest")
            }
            Self::TokenGrantEffectMismatch(capability) => write!(
                f,
                "token grant effect does not match capability '{capability}'"
            ),
            Self::TokenLifetimeTooLong => write!(f, "capability token lifetime exceeds 24 hours"),
            Self::TokenExpiryBeforeIssue => {
                write!(f, "capability token expires before it is issued")
            }
        }
    }
}

impl std::error::Error for ExtensionContractError {}

impl ExtensionManifest {
    pub fn validate(&self) -> Result<(), ExtensionContractError> {
        if self.api_version != EXTENSION_MANIFEST_SCHEMA {
            return Err(ExtensionContractError::InvalidField {
                field: "apiVersion",
                reason: format!("expected {EXTENSION_MANIFEST_SCHEMA}"),
            });
        }
        if self.kind != "Extension" {
            return Err(ExtensionContractError::InvalidField {
                field: "kind",
                reason: "must be Extension".into(),
            });
        }
        validate_identifier("metadata.id", &self.metadata.id)?;
        validate_non_empty("metadata.version", &self.metadata.version)?;
        validate_non_empty("metadata.publisher", &self.metadata.publisher)?;
        if let Some(digest) = &self.metadata.digest {
            if !is_sha256_digest(digest) {
                return Err(ExtensionContractError::InvalidField {
                    field: "metadata.digest",
                    reason: "must use sha256:<hex> format".into(),
                });
            }
        }
        match (&self.signer, &self.signature) {
            (Some(signer), Some(signature)) => {
                validate_printable_bounded("signer", signer)?;
                validate_printable_bounded("signature", signature)?;
            }
            (Some(_), None) | (None, Some(_)) => {
                return Err(ExtensionContractError::InvalidField {
                    field: "signature",
                    reason: "signer and signature must be supplied together".into(),
                });
            }
            (None, None) => {}
        }
        validate_identifier("spec.type", &self.spec.extension_type)?;
        validate_identifier("spec.protocol", &self.spec.protocol)?;
        if self.spec.capabilities.is_empty() {
            return Err(ExtensionContractError::InvalidField {
                field: "spec.capabilities",
                reason: "at least one capability is required".into(),
            });
        }
        let mut dependency_ids = std::collections::BTreeSet::new();
        for dependency in &self.spec.dependencies {
            validate_identifier("spec.dependencies[].id", &dependency.id)?;
            if dependency.id.eq_ignore_ascii_case(&self.metadata.id) {
                return Err(ExtensionContractError::InvalidField {
                    field: "spec.dependencies[].id",
                    reason: "an extension may not depend on itself".into(),
                });
            }
            if !dependency_ids.insert(dependency.id.to_ascii_lowercase()) {
                return Err(ExtensionContractError::InvalidField {
                    field: "spec.dependencies[].id",
                    reason: "contains a duplicate dependency".into(),
                });
            }
            validate_dependency_version_constraint(dependency)?;
        }
        if is_remote_protocol(&self.spec.protocol)
            && self
                .spec
                .entrypoint
                .as_deref()
                .is_none_or(|entrypoint| !is_valid_entrypoint(entrypoint))
        {
            return Err(ExtensionContractError::InvalidField {
                field: "spec.entrypoint",
                reason: "required for remote protocols".into(),
            });
        }
        if self.spec.lifecycle.timeout_seconds == 0 || self.spec.lifecycle.timeout_seconds > 86_400
        {
            return Err(ExtensionContractError::InvalidField {
                field: "spec.lifecycle.timeoutSeconds",
                reason: "must be in 1..=86400".into(),
            });
        }
        let mut seen = std::collections::BTreeSet::new();
        for capability in &self.spec.capabilities {
            validate_identifier("spec.capabilities[].id", &capability.id)?;
            if !seen.insert(capability.id.to_ascii_lowercase()) {
                return Err(ExtensionContractError::DuplicateCapability(
                    capability.id.clone(),
                ));
            }
            if capability.effect.requires_receipt() && !self.spec.governance.receipts {
                return Err(ExtensionContractError::CapabilityEffectMismatch(
                    capability.id.clone(),
                ));
            }
            if capability.effect.requires_idempotency()
                && (!capability.idempotency_required
                    || self.spec.governance.idempotency == ContractRequirement::Unsupported)
            {
                return Err(ExtensionContractError::CapabilityEffectMismatch(
                    capability.id.clone(),
                ));
            }
            if capability.effect.requires_verification()
                && (!capability.verification_required
                    || self.spec.governance.verification == ContractRequirement::Unsupported)
            {
                return Err(ExtensionContractError::CapabilityEffectMismatch(
                    capability.id.clone(),
                ));
            }
            if capability.effect.requires_verification()
                && self.spec.governance.idempotency == ContractRequirement::Unsupported
            {
                return Err(ExtensionContractError::CapabilityEffectMismatch(
                    capability.id.clone(),
                ));
            }
        }
        validate_unique_identifiers("permissions.network", &self.spec.permissions.network)?;
        validate_unique_identifiers("permissions.secrets", &self.spec.permissions.secrets)?;
        validate_unique_identifiers(
            "permissions.companyScopes",
            &self.spec.permissions.company_scopes,
        )?;
        validate_unique_identifiers("permissions.filesystem", &self.spec.permissions.filesystem)?;
        validate_unique_identifiers("permissions.processes", &self.spec.permissions.processes)?;
        if let Some(ui) = &self.spec.ui {
            validate_ui_contract(ui)?;
        }
        let mut mcp_names = std::collections::BTreeSet::new();
        for declaration in &self.spec.mcp {
            validate_identifier("spec.mcp[].name", &declaration.name)?;
            if !mcp_names.insert(declaration.name.to_ascii_lowercase()) {
                return Err(ExtensionContractError::InvalidField {
                    field: "spec.mcp[].name",
                    reason: "contains a duplicate MCP declaration".into(),
                });
            }
            if !matches!(declaration.transport.as_str(), "stdio" | "streamable_http") {
                return Err(ExtensionContractError::InvalidField {
                    field: "spec.mcp[].transport",
                    reason: "must be stdio or streamable_http".into(),
                });
            }
            if declaration.transport == "streamable_http"
                && declaration
                    .endpoint
                    .as_deref()
                    .is_none_or(|endpoint| !is_valid_entrypoint(endpoint))
            {
                return Err(ExtensionContractError::InvalidField {
                    field: "spec.mcp[].endpoint",
                    reason: "required for streamable_http and must not carry credentials".into(),
                });
            }
            if declaration.transport == "stdio"
                && declaration.command.as_deref().is_none_or(str::is_empty)
            {
                return Err(ExtensionContractError::InvalidField {
                    field: "spec.mcp[].command",
                    reason: "required for stdio declarations".into(),
                });
            }
            for env_ref in &declaration.env_refs {
                validate_identifier("spec.mcp[].envRefs[]", env_ref)?;
            }
        }
        for contribution in &self.spec.contributions {
            if !matches!(contribution.kind.as_str(), "wasi_hostcall" | "gpui_surface") {
                return Err(ExtensionContractError::InvalidField {
                    field: "spec.contributions[].kind",
                    reason: "must be wasi_hostcall or gpui_surface".into(),
                });
            }
            validate_non_empty(
                "spec.contributions[].contractSchema",
                &contribution.contract_schema,
            )?;
            for capability in &contribution.capabilities {
                validate_identifier("spec.contributions[].capabilities[]", capability)?;
            }
        }
        Ok(())
    }

    /// Negotiate the logical contract independently of the selected transport.
    /// Rejection is represented in-band so a remote adapter can explain why a
    /// version or capability set was not accepted without receiving authority.
    pub fn negotiate(&self, request: &ExtensionNegotiationRequest) -> ExtensionNegotiationResponse {
        let features = ExtensionFeatureSet {
            streaming: self.spec.lifecycle.streaming,
            cancellation: self.spec.lifecycle.cancellation,
            resumability: self.spec.lifecycle.resumability,
            dry_run: self.spec.governance.dry_run,
            idempotency: self.spec.governance.idempotency != ContractRequirement::Unsupported,
            artifact_upload: self.spec.capabilities.iter().any(|capability| {
                matches!(capability.id.as_str(), "artifact:write" | "artifact:upload")
            }),
            prepare_commit_verify: self
                .spec
                .capabilities
                .iter()
                .any(|capability| capability.effect.requires_verification()),
        };
        let mut response = ExtensionNegotiationResponse {
            schema: EXTENSION_NEGOTIATION_SCHEMA.into(),
            extension_id: self.metadata.id.clone(),
            extension_version: self.metadata.version.clone(),
            protocol_version: EXTENSION_CONTRACT_VERSION.into(),
            accepted: false,
            capabilities: Vec::new(),
            features,
            rejection_reason: None,
        };

        if let Err(error) = request.validate() {
            response.rejection_reason = Some(error.to_string());
            return response;
        }
        if let Err(error) = self.validate() {
            response.rejection_reason = Some(format!("manifest is not valid: {error}"));
            return response;
        }
        if !request
            .protocol_versions
            .iter()
            .any(|version| version == EXTENSION_CONTRACT_VERSION)
        {
            response.rejection_reason = Some(format!(
                "no compatible protocol version; host supports {EXTENSION_CONTRACT_VERSION}"
            ));
            return response;
        }
        let supported = self
            .spec
            .capabilities
            .iter()
            .map(|capability| capability.id.as_str())
            .collect::<std::collections::BTreeSet<_>>();
        if let Some(unknown) = request
            .requested_capabilities
            .iter()
            .find(|capability| !supported.contains(capability.as_str()))
        {
            response.rejection_reason = Some(format!(
                "requested capability `{unknown}` is not provided by this extension"
            ));
            return response;
        }
        response.accepted = true;
        response.capabilities = if request.requested_capabilities.is_empty() {
            supported.into_iter().map(str::to_string).collect()
        } else {
            request.requested_capabilities.clone()
        };
        response
    }
}

impl ExtensionNegotiationRequest {
    pub fn validate(&self) -> Result<(), ExtensionContractError> {
        if self.schema != EXTENSION_NEGOTIATION_SCHEMA {
            return Err(ExtensionContractError::InvalidField {
                field: "schema",
                reason: format!("expected {EXTENSION_NEGOTIATION_SCHEMA}"),
            });
        }
        if self.protocol_versions.is_empty() {
            return Err(ExtensionContractError::InvalidField {
                field: "protocolVersions",
                reason: "at least one protocol version is required".into(),
            });
        }
        validate_unique_identifiers("protocolVersions", &self.protocol_versions)?;
        validate_identifier("transport", &self.transport)?;
        validate_unique_identifiers("requestedCapabilities", &self.requested_capabilities)?;
        Ok(())
    }
}

impl ExtensionNegotiationResponse {
    pub fn validate(&self) -> Result<(), ExtensionContractError> {
        if self.schema != EXTENSION_NEGOTIATION_SCHEMA {
            return Err(ExtensionContractError::InvalidField {
                field: "schema",
                reason: format!("expected {EXTENSION_NEGOTIATION_SCHEMA}"),
            });
        }
        validate_identifier("extensionId", &self.extension_id)?;
        validate_non_empty("extensionVersion", &self.extension_version)?;
        validate_identifier("protocolVersion", &self.protocol_version)?;
        validate_unique_identifiers("capabilities", &self.capabilities)?;
        if self.accepted && self.rejection_reason.is_some() {
            return Err(ExtensionContractError::InvalidField {
                field: "rejectionReason",
                reason: "must be absent when negotiation is accepted".into(),
            });
        }
        if !self.accepted
            && self
                .rejection_reason
                .as_deref()
                .is_none_or(|reason| reason.trim().is_empty())
        {
            return Err(ExtensionContractError::InvalidField {
                field: "rejectionReason",
                reason: "is required when negotiation is rejected".into(),
            });
        }
        Ok(())
    }
}

impl CapabilityToken {
    pub fn validate(&self, now: DateTime<Utc>) -> Result<(), ExtensionContractError> {
        if self.schema != EXTENSION_TOKEN_SCHEMA {
            return Err(ExtensionContractError::InvalidField {
                field: "schema",
                reason: format!("expected {EXTENSION_TOKEN_SCHEMA}"),
            });
        }
        validate_non_empty("tokenId", &self.token_id)?;
        validate_identifier("extensionId", &self.extension_id)?;
        validate_non_empty("extensionVersion", &self.extension_version)?;
        validate_non_empty("audience", &self.audience)?;
        if self.generation_epoch < 0 {
            return Err(ExtensionContractError::InvalidField {
                field: "generationEpoch",
                reason: "must be non-negative".into(),
            });
        }
        if self.expires_at <= self.issued_at {
            return Err(ExtensionContractError::TokenExpiryBeforeIssue);
        }
        if self.expires_at - self.issued_at > MAX_EXTENSION_TOKEN_LIFETIME {
            return Err(ExtensionContractError::TokenLifetimeTooLong);
        }
        if self.expires_at <= now {
            return Err(ExtensionContractError::InvalidField {
                field: "expiresAt",
                reason: "token is expired".into(),
            });
        }
        if self.grants.is_empty() {
            return Err(ExtensionContractError::TokenHasNoCapabilities);
        }
        for (index, grant) in self.grants.iter().enumerate() {
            grant.validate()?;
            if self.grants[..index]
                .iter()
                .any(|candidate| candidate.capability.eq_ignore_ascii_case(&grant.capability))
            {
                return Err(ExtensionContractError::DuplicateCapability(
                    grant.capability.clone(),
                ));
            }
        }
        Ok(())
    }

    #[must_use]
    pub fn grants_resource(&self, capability: &str, resource: &ExtensionResourceScope) -> bool {
        self.grants.iter().any(|grant| {
            grant.capability == capability
                && grant
                    .resources
                    .iter()
                    .any(|candidate| candidate.permits(resource))
        })
    }

    #[must_use]
    pub fn authorizes(
        &self,
        capability: &str,
        effect: EffectClass,
        resource: &ExtensionResourceScope,
    ) -> bool {
        self.grants.iter().any(|grant| {
            grant.capability == capability
                && grant.effect == effect
                && grant
                    .resources
                    .iter()
                    .any(|candidate| candidate.permits(resource))
        })
    }

    /// Validate the token against the manifest it claims to invoke. This is
    /// intentionally separate from wire-shape validation because the host
    /// must resolve the signed/trusted manifest before comparing grants.
    pub fn validate_for_manifest(
        &self,
        manifest: &ExtensionManifest,
        now: DateTime<Utc>,
    ) -> Result<(), ExtensionContractError> {
        self.validate(now)?;
        manifest.validate()?;
        if self.extension_id != manifest.metadata.id
            || self.extension_version != manifest.metadata.version
            || self.audience != manifest.metadata.id
        {
            return Err(ExtensionContractError::TokenExtensionMismatch);
        }
        for grant in &self.grants {
            let capability = manifest
                .spec
                .capabilities
                .iter()
                .find(|candidate| candidate.id == grant.capability)
                .ok_or_else(|| ExtensionContractError::InvalidField {
                    field: "grants",
                    reason: format!("capability '{}' is not in the manifest", grant.capability),
                })?;
            if grant.effect != capability.effect {
                return Err(ExtensionContractError::TokenGrantEffectMismatch(
                    capability.id.clone(),
                ));
            }
        }
        Ok(())
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ExtensionInvocation {
    pub schema: String,
    pub invocation_id: Uuid,
    pub capability: String,
    pub resource: ExtensionResourceScope,
    pub token: CapabilityToken,
    pub idempotency_key: String,
    pub input_digest: String,
    pub input: Value,
}

impl ExtensionInvocation {
    pub fn validate(&self, now: DateTime<Utc>) -> Result<(), ExtensionContractError> {
        if self.schema != EXTENSION_INVOCATION_SCHEMA {
            return Err(ExtensionContractError::InvalidField {
                field: "schema",
                reason: format!("expected {EXTENSION_INVOCATION_SCHEMA}"),
            });
        }
        validate_identifier("capability", &self.capability)?;
        validate_non_empty("idempotencyKey", &self.idempotency_key)?;
        if !is_sha256_digest(&self.input_digest) {
            return Err(ExtensionContractError::InvalidField {
                field: "inputDigest",
                reason: "must use sha256:<hex> format".into(),
            });
        }
        let expected_input_digest = canonical_input_digest(&self.input);
        if self.input_digest != expected_input_digest {
            return Err(ExtensionContractError::InvalidField {
                field: "inputDigest",
                reason: "does not match the canonical invocation input".into(),
            });
        }
        self.token.validate(now)?;
        self.resource.validate()?;
        if !self.token.grants_resource(&self.capability, &self.resource) {
            return Err(ExtensionContractError::InvalidField {
                field: "resource",
                reason: "capability token does not grant this resource".into(),
            });
        }
        Ok(())
    }

    pub fn validate_with_manifest(
        &self,
        manifest: &ExtensionManifest,
        now: DateTime<Utc>,
    ) -> Result<(), ExtensionContractError> {
        self.validate(now)?;
        self.token.validate_for_manifest(manifest, now)?;
        let capability = manifest
            .spec
            .capabilities
            .iter()
            .find(|candidate| candidate.id == self.capability)
            .ok_or_else(|| ExtensionContractError::InvalidField {
                field: "capability",
                reason: "is not declared by the extension manifest".into(),
            })?;
        if !self
            .token
            .authorizes(&self.capability, capability.effect, &self.resource)
        {
            return Err(ExtensionContractError::InvalidField {
                field: "resource",
                reason: "capability grant effect/resource does not authorize invocation".into(),
            });
        }
        Ok(())
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ExtensionEvent {
    pub schema: String,
    pub extension_id: String,
    pub extension_version: String,
    pub company_id: Uuid,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub task_id: Option<Uuid>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub run_id: Option<Uuid>,
    pub invocation_id: Uuid,
    pub sequence: u64,
    pub event_type: String,
    pub occurred_at: DateTime<Utc>,
    pub payload_schema: String,
    pub payload: Value,
}

/// Durable prepare/commit/verify settlement for a governed extension effect.
///
/// The envelope is transport-neutral; the Company OS host remains the source
/// of truth for authorization, receipt append, and reconciliation state. A
/// provider may return an external reference after commit, but an unknown
/// outcome is represented explicitly as `reconciliation_required` rather than
/// being treated as a safe retry.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ExtensionEffect {
    pub schema: String,
    pub extension_id: String,
    pub extension_version: String,
    pub company_id: Uuid,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub task_id: Option<Uuid>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub run_id: Option<Uuid>,
    pub invocation_id: Uuid,
    pub operation_id: Uuid,
    pub capability: String,
    pub effect: EffectClass,
    pub resource: ExtensionResourceScope,
    pub state: ExtensionEffectState,
    pub idempotency_key: String,
    pub input_digest: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub external_reference: Option<String>,
    #[serde(default = "default_json_object")]
    pub prepared_effect: Value,
    #[serde(default = "default_json_object")]
    pub verification: Value,
    #[serde(default = "default_json_object")]
    pub failure: Value,
    pub occurred_at: DateTime<Utc>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ExtensionEffectState {
    Prepared,
    Committed,
    Verified,
    ReconciliationRequired,
    Failed,
}

impl ExtensionEffectState {
    /// Settlement transitions deliberately exclude self-transitions and any
    /// transition out of a terminal state. Reconciliation is a hold state,
    /// never an instruction to repeat the side effect.
    #[must_use]
    pub const fn can_transition_to(self, next: Self) -> bool {
        matches!(
            (self, next),
            (
                Self::Prepared,
                Self::Committed | Self::ReconciliationRequired | Self::Failed
            ) | (
                Self::Committed,
                Self::Verified | Self::ReconciliationRequired | Self::Failed
            ) | (
                Self::ReconciliationRequired,
                Self::Committed | Self::Verified | Self::Failed
            )
        )
    }

    #[must_use]
    pub const fn is_terminal(self) -> bool {
        matches!(self, Self::Verified | Self::Failed)
    }
}

impl ExtensionEffect {
    pub fn validate(&self) -> Result<(), ExtensionContractError> {
        if self.schema != EXTENSION_EFFECT_SCHEMA {
            return Err(ExtensionContractError::InvalidField {
                field: "schema",
                reason: format!("expected {EXTENSION_EFFECT_SCHEMA}"),
            });
        }
        validate_identifier("extensionId", &self.extension_id)?;
        validate_non_empty("extensionVersion", &self.extension_version)?;
        validate_identifier("capability", &self.capability)?;
        self.resource.validate()?;
        validate_non_empty("idempotencyKey", &self.idempotency_key)?;
        if self.idempotency_key.chars().count() > 256 {
            return Err(ExtensionContractError::InvalidField {
                field: "idempotencyKey",
                reason: "must contain at most 256 characters".into(),
            });
        }
        if !is_sha256_digest(&self.input_digest) {
            return Err(ExtensionContractError::InvalidField {
                field: "inputDigest",
                reason: "must use sha256:<hex> format".into(),
            });
        }
        if !self.effect.requires_prepare_commit_verify() {
            return Err(ExtensionContractError::InvalidField {
                field: "effect",
                reason: "prepare/commit/verify is only valid for externally settled effects".into(),
            });
        }
        for (field, value) in [
            ("preparedEffect", &self.prepared_effect),
            ("verification", &self.verification),
            ("failure", &self.failure),
        ] {
            if !value.is_object() {
                return Err(ExtensionContractError::InvalidField {
                    field,
                    reason: "must be a JSON object".into(),
                });
            }
        }
        if self.external_reference.as_deref().is_some_and(|reference| {
            reference.trim().is_empty() || reference.chars().count() > 1024
        }) {
            return Err(ExtensionContractError::InvalidField {
                field: "externalReference",
                reason: "must be a non-empty string of at most 1024 characters".into(),
            });
        }
        let empty_verification = self
            .verification
            .as_object()
            .is_some_and(|value| value.is_empty());
        let empty_failure = self
            .failure
            .as_object()
            .is_some_and(|value| value.is_empty());
        if matches!(
            self.state,
            ExtensionEffectState::Committed | ExtensionEffectState::Verified
        ) && self.external_reference.is_none()
        {
            return Err(ExtensionContractError::InvalidField {
                field: "externalReference",
                reason: "required after an external commit".into(),
            });
        }
        match self.state {
            ExtensionEffectState::Prepared => {
                if self.external_reference.is_some() || !empty_verification || !empty_failure {
                    return Err(ExtensionContractError::InvalidField {
                        field: "state",
                        reason: "prepared effects cannot contain commit, verification, or failure evidence".into(),
                    });
                }
            }
            ExtensionEffectState::Committed => {
                if self.external_reference.is_none() || !empty_verification || !empty_failure {
                    return Err(ExtensionContractError::InvalidField {
                        field: "state",
                        reason: "committed effects require an external reference and no terminal evidence".into(),
                    });
                }
            }
            ExtensionEffectState::Verified => {
                if self.external_reference.is_none() || empty_verification || !empty_failure {
                    return Err(ExtensionContractError::InvalidField {
                        field: "state",
                        reason: "verified effects require an external reference and verification evidence".into(),
                    });
                }
            }
            ExtensionEffectState::ReconciliationRequired => {}
            ExtensionEffectState::Failed => {
                if !empty_verification || empty_failure {
                    return Err(ExtensionContractError::InvalidField {
                        field: "state",
                        reason:
                            "failed effects require failure evidence and cannot claim verification"
                                .into(),
                    });
                }
            }
        }
        Ok(())
    }

    #[must_use]
    pub fn has_same_operation_identity(&self, other: &Self) -> bool {
        self.schema == other.schema
            && self.extension_id == other.extension_id
            && self.extension_version == other.extension_version
            && self.company_id == other.company_id
            && self.task_id == other.task_id
            && self.run_id == other.run_id
            && self.invocation_id == other.invocation_id
            && self.operation_id == other.operation_id
            && self.capability == other.capability
            && self.effect == other.effect
            && self.resource == other.resource
            && self.idempotency_key == other.idempotency_key
            && self.input_digest.eq_ignore_ascii_case(&other.input_digest)
            && self.prepared_effect == other.prepared_effect
    }

    pub fn validate_transition_from(&self, previous: &Self) -> Result<(), ExtensionContractError> {
        previous.validate()?;
        self.validate()?;
        if !self.has_same_operation_identity(previous) {
            return Err(ExtensionContractError::InvalidField {
                field: "operationId",
                reason: "effect operation identity is immutable across transitions".into(),
            });
        }
        if !previous.state.can_transition_to(self.state) {
            return Err(ExtensionContractError::InvalidField {
                field: "state",
                reason: format!(
                    "invalid effect transition {:?} -> {:?}",
                    previous.state, self.state
                ),
            });
        }
        if self.occurred_at < previous.occurred_at {
            return Err(ExtensionContractError::InvalidField {
                field: "occurredAt",
                reason: "must not move backwards across a settlement transition".into(),
            });
        }
        if previous.external_reference.is_some()
            && previous.external_reference != self.external_reference
        {
            return Err(ExtensionContractError::InvalidField {
                field: "externalReference",
                reason: "cannot change once supplied by the external provider".into(),
            });
        }
        Ok(())
    }
}

impl ExtensionEvent {
    pub fn validate(&self) -> Result<(), ExtensionContractError> {
        if self.schema != EXTENSION_EVENT_SCHEMA {
            return Err(ExtensionContractError::InvalidField {
                field: "schema",
                reason: format!("expected {EXTENSION_EVENT_SCHEMA}"),
            });
        }
        validate_identifier("extensionId", &self.extension_id)?;
        validate_non_empty("extensionVersion", &self.extension_version)?;
        if self.sequence == 0 {
            return Err(ExtensionContractError::InvalidField {
                field: "sequence",
                reason: "must be greater than zero".into(),
            });
        }
        validate_identifier("eventType", &self.event_type)?;
        validate_identifier("payloadSchema", &self.payload_schema)?;
        Ok(())
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ExtensionError {
    pub schema: String,
    pub invocation_id: Uuid,
    pub code: String,
    pub message: String,
    #[serde(default)]
    pub retryable: bool,
    #[serde(default)]
    pub reconciliation_required: bool,
    #[serde(default)]
    pub details: Value,
}

impl ExtensionError {
    pub fn validate(&self) -> Result<(), ExtensionContractError> {
        if self.schema != EXTENSION_ERROR_SCHEMA {
            return Err(ExtensionContractError::InvalidField {
                field: "schema",
                reason: format!("expected {EXTENSION_ERROR_SCHEMA}"),
            });
        }
        validate_identifier("code", &self.code)?;
        validate_non_empty("message", &self.message)?;
        if self.reconciliation_required && self.retryable {
            return Err(ExtensionContractError::InvalidField {
                field: "retryable",
                reason: "reconciliation-required outcomes are not blind-retryable".into(),
            });
        }
        Ok(())
    }
}

fn default_timeout_seconds() -> u32 {
    30
}

fn default_true() -> bool {
    true
}

fn default_json_object() -> Value {
    Value::Object(serde_json::Map::new())
}

/// Canonical JSON bytes used for invocation and artifact digests. Object keys
/// are sorted recursively; array order and scalar representation remain part
/// of the input contract. This prevents semantically identical JSON objects
/// from producing different idempotency evidence due only to key order.
pub fn canonical_json_bytes(value: &Value) -> Vec<u8> {
    fn canonicalize(value: &Value) -> Value {
        match value {
            Value::Object(map) => {
                let mut entries: Vec<(&String, &Value)> = map.iter().collect();
                entries.sort_by(|left, right| left.0.cmp(right.0));
                let mut sorted = serde_json::Map::new();
                for (key, child) in entries {
                    sorted.insert(key.clone(), canonicalize(child));
                }
                Value::Object(sorted)
            }
            Value::Array(items) => Value::Array(items.iter().map(canonicalize).collect()),
            scalar => scalar.clone(),
        }
    }

    serde_json::to_vec(&canonicalize(value)).expect("canonical JSON serializes")
}

#[must_use]
pub fn canonical_input_digest(value: &Value) -> String {
    format!("sha256:{:x}", Sha256::digest(canonical_json_bytes(value)))
}

fn is_sha256_digest(value: &str) -> bool {
    let Some(hex) = value.strip_prefix("sha256:") else {
        return false;
    };
    hex.len() == SHA256_HEX_LENGTH && hex.bytes().all(|byte| byte.is_ascii_hexdigit())
}

fn is_remote_protocol(protocol: &str) -> bool {
    matches!(
        protocol,
        "http" | "https" | "websocket" | "ws" | "wss" | "mcp"
    )
}

fn is_valid_entrypoint(entrypoint: &str) -> bool {
    let trimmed = entrypoint.trim();
    !trimmed.is_empty()
        && !trimmed.bytes().any(|byte| byte.is_ascii_whitespace())
        && trimmed
            .split_once("://")
            .is_some_and(|(scheme, rest)| !scheme.is_empty() && !rest.is_empty())
}

fn validate_non_empty(field: &'static str, value: &str) -> Result<(), ExtensionContractError> {
    if value.trim().is_empty() {
        return Err(ExtensionContractError::InvalidField {
            field,
            reason: "must not be empty".into(),
        });
    }
    Ok(())
}

fn validate_dependency_version_constraint(
    dependency: &ExtensionDependency,
) -> Result<(), ExtensionContractError> {
    let Some(constraint) = dependency.version_constraint.as_deref() else {
        return Ok(());
    };
    validate_non_empty("spec.dependencies[].versionConstraint", constraint)?;
    if constraint.len() > 256 || constraint.bytes().any(|byte| byte.is_ascii_control()) {
        return Err(ExtensionContractError::InvalidField {
            field: "spec.dependencies[].versionConstraint",
            reason: "must be at most 256 non-control bytes".into(),
        });
    }
    Ok(())
}

fn validate_ui_contract(ui: &ExtensionUiContract) -> Result<(), ExtensionContractError> {
    let mut setting_keys = std::collections::BTreeSet::new();
    for setting in &ui.settings {
        validate_identifier("spec.ui.settings[].key", &setting.key)?;
        validate_non_empty("spec.ui.settings[].label", &setting.label)?;
        validate_identifier("spec.ui.settings[].type", &setting.setting_type)?;
        if !setting_keys.insert(setting.key.to_ascii_lowercase()) {
            return Err(ExtensionContractError::InvalidField {
                field: "spec.ui.settings[].key",
                reason: "contains a duplicate setting key".into(),
            });
        }
    }
    let mut surface_ids = std::collections::BTreeSet::new();
    for surface in &ui.surfaces {
        validate_identifier("spec.ui.surfaces[].id", &surface.id)?;
        if !matches!(
            surface.kind.as_str(),
            "sidebar" | "settings" | "transcript_card" | "right_panel"
        ) {
            return Err(ExtensionContractError::InvalidField {
                field: "spec.ui.surfaces[].kind",
                reason: "must be sidebar, settings, transcript_card, or right_panel".into(),
            });
        }
        if !surface_ids.insert(surface.id.to_ascii_lowercase()) {
            return Err(ExtensionContractError::InvalidField {
                field: "spec.ui.surfaces[].id",
                reason: "contains a duplicate surface id".into(),
            });
        }
    }
    Ok(())
}

fn validate_identifier(field: &'static str, value: &str) -> Result<(), ExtensionContractError> {
    validate_non_empty(field, value)?;
    if !value
        .as_bytes()
        .first()
        .is_some_and(u8::is_ascii_alphanumeric)
    {
        return Err(ExtensionContractError::InvalidField {
            field,
            reason: "must start with an ASCII letter or digit".into(),
        });
    }
    if !value.bytes().all(|byte| {
        byte.is_ascii_alphanumeric() || matches!(byte, b'.' | b'_' | b'-' | b':' | b'/')
    }) {
        return Err(ExtensionContractError::InvalidField {
            field,
            reason: "contains unsupported identifier characters".into(),
        });
    }
    Ok(())
}

fn validate_resource_id(value: &str) -> Result<(), ExtensionContractError> {
    if value.is_empty() || value.chars().count() > 1024 || value.trim_matches(' ') != value {
        return Err(ExtensionContractError::InvalidField {
            field: "resourceId",
            reason: "must contain 1..=1024 Unicode scalar values without edge U+0020 spaces".into(),
        });
    }
    if value.chars().any(char::is_control)
        || value
            .bytes()
            .any(|byte| matches!(byte, b'*' | b'?' | b'[' | b']' | b'{' | b'}'))
    {
        return Err(ExtensionContractError::InvalidField {
            field: "resourceId",
            reason: "must be exact and cannot contain control or pattern characters".into(),
        });
    }
    Ok(())
}

fn validate_unique_identifiers(
    field: &'static str,
    values: &[String],
) -> Result<(), ExtensionContractError> {
    let mut seen = std::collections::BTreeSet::new();
    for value in values {
        validate_identifier(field, value)?;
        if !seen.insert(value.to_ascii_lowercase()) {
            return Err(ExtensionContractError::DuplicateCapability(value.clone()));
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn manifest() -> ExtensionManifest {
        ExtensionManifest {
            api_version: EXTENSION_MANIFEST_SCHEMA.into(),
            kind: "Extension".into(),
            metadata: ExtensionMetadata {
                id: "acme.salesforce".into(),
                version: "2.1.0".into(),
                publisher: "acme".into(),
                digest: Some(format!("sha256:{}", "a".repeat(SHA256_HEX_LENGTH))),
            },
            spec: ExtensionSpec {
                extension_type: "connector".into(),
                protocol: "https".into(),
                entrypoint: Some("https://connector.example.com/hsm".into()),
                capabilities: vec![
                    ExtensionCapability {
                        id: "crm.customer.read".into(),
                        effect: EffectClass::ReadOnly,
                        input_schema: Some("schemas/customer-read.v1".into()),
                        output_schema: Some("schemas/customer.v1".into()),
                        event_schema: None,
                        idempotency_required: false,
                        verification_required: false,
                    },
                    ExtensionCapability {
                        id: "crm.customer.update".into(),
                        effect: EffectClass::ExternalMutation,
                        input_schema: Some("schemas/customer-update.v1".into()),
                        output_schema: Some("schemas/customer.v1".into()),
                        event_schema: Some("schemas/connector-event.v1".into()),
                        idempotency_required: true,
                        verification_required: true,
                    },
                ],
                permissions: ExtensionPermissions {
                    network: vec!["api.salesforce.com".into()],
                    secrets: vec!["salesforce.oauth".into()],
                    company_scopes: vec!["customer:read".into(), "customer:write".into()],
                    ..ExtensionPermissions::default()
                },
                schemas: ExtensionSchemas::default(),
                lifecycle: ExtensionLifecycle {
                    health: Some("/health".into()),
                    timeout_seconds: 30,
                    streaming: true,
                    cancellation: true,
                    resumability: true,
                },
                governance: ExtensionGovernance {
                    dry_run: true,
                    human_approval: ApprovalMode::PolicyControlled,
                    idempotency: ContractRequirement::Required,
                    verification: ContractRequirement::Required,
                    receipts: true,
                },
                ui: None,
                mcp: Vec::new(),
                dependencies: Vec::new(),
                contributions: Vec::new(),
            },
            signer: None,
            signature: None,
        }
    }

    #[test]
    fn universal_manifest_validates_and_round_trips_wire_names() {
        let manifest = manifest();
        manifest.validate().expect("manifest should validate");
        let encoded = serde_json::to_value(manifest).expect("serialize");
        assert_eq!(encoded["apiVersion"], EXTENSION_MANIFEST_SCHEMA);
        assert_eq!(encoded["metadata"]["id"], "acme.salesforce");
        assert_eq!(encoded["spec"]["type"], "connector");
        assert_eq!(
            encoded["spec"]["capabilities"][1]["effect"],
            "external_mutation"
        );
    }

    #[test]
    fn dependencies_are_bounded_unique_and_not_self_referential() {
        let mut manifest = manifest();
        manifest.spec.dependencies.push(ExtensionDependency {
            id: "acme.crm.core".into(),
            version_constraint: Some("^2.0".into()),
        });
        manifest.validate().expect("dependency should validate");

        let mut duplicate = manifest.clone();
        duplicate.spec.dependencies.push(ExtensionDependency {
            id: "ACME.CRM.CORE".into(),
            version_constraint: None,
        });
        assert!(duplicate.validate().is_err());

        let mut self_dependency = manifest;
        self_dependency.spec.dependencies[0].id = "acme.salesforce".into();
        assert!(self_dependency.validate().is_err());
    }

    #[test]
    fn exact_resource_scope_uses_canonical_camel_case_wire_fields() {
        let scope = ExtensionResourceScope::Exact {
            resource_type: "crm.customer".into(),
            resource_id: "customer-1".into(),
        };
        let encoded = serde_json::to_value(&scope).expect("serialize resource scope");
        assert_eq!(
            encoded,
            json!({
                "scope": "exact",
                "resourceType": "crm.customer",
                "resourceId": "customer-1"
            })
        );
        let decoded: ExtensionResourceScope =
            serde_json::from_value(encoded).expect("deserialize resource scope");
        assert_eq!(decoded, scope);
    }

    #[test]
    fn negotiation_is_transport_neutral_and_fails_closed() {
        let manifest = manifest();
        let request = ExtensionNegotiationRequest {
            schema: EXTENSION_NEGOTIATION_SCHEMA.into(),
            protocol_versions: vec!["hsm-extension/0".into(), EXTENSION_CONTRACT_VERSION.into()],
            transport: "https".into(),
            requested_capabilities: vec!["crm.customer.read".into()],
        };
        let response = manifest.negotiate(&request);
        assert!(response.accepted);
        response.validate().expect("accepted negotiation validates");
        assert_eq!(response.protocol_version, EXTENSION_CONTRACT_VERSION);
        assert_eq!(response.capabilities, vec!["crm.customer.read".to_string()]);
        assert!(response.features.streaming);
        assert!(response.features.prepare_commit_verify);

        let mut unsupported = request;
        unsupported.protocol_versions = vec!["hsm-extension/99".into()];
        let response = manifest.negotiate(&unsupported);
        assert!(!response.accepted);
        response
            .validate()
            .expect("rejected negotiation carries a reason");
        assert!(response
            .rejection_reason
            .as_deref()
            .is_some_and(|reason| reason.contains("compatible protocol")));

        let mut unknown = unsupported;
        unknown.protocol_versions = vec![EXTENSION_CONTRACT_VERSION.into()];
        unknown.requested_capabilities = vec!["crm.customer.delete".into()];
        let response = manifest.negotiate(&unknown);
        assert!(!response.accepted);
        response
            .validate()
            .expect("unknown capability rejection validates");
        assert!(response
            .rejection_reason
            .as_deref()
            .is_some_and(|reason| reason.contains("not provided")));
    }

    #[test]
    fn negotiation_advertises_artifact_upload_only_when_granted_by_manifest() {
        let mut manifest = manifest();
        manifest.spec.capabilities.push(ExtensionCapability {
            id: "artifact:write".into(),
            effect: EffectClass::LocalArtifact,
            input_schema: None,
            output_schema: None,
            event_schema: None,
            idempotency_required: false,
            verification_required: false,
        });
        let request = ExtensionNegotiationRequest {
            schema: EXTENSION_NEGOTIATION_SCHEMA.into(),
            protocol_versions: vec![EXTENSION_CONTRACT_VERSION.into()],
            transport: "stdio".into(),
            requested_capabilities: vec!["artifact:write".into()],
        };
        let response = manifest.negotiate(&request);
        assert!(response.accepted);
        assert!(response.features.artifact_upload);
    }

    #[test]
    fn mutation_capabilities_require_idempotency_verification_and_receipts() {
        let mut invalid_verification = manifest();
        invalid_verification.spec.capabilities[1].verification_required = false;
        assert!(matches!(
            invalid_verification.validate(),
            Err(ExtensionContractError::CapabilityEffectMismatch(capability))
                if capability == "crm.customer.update"
        ));

        let mut no_receipts = manifest();
        no_receipts.spec.governance.receipts = false;
        assert!(matches!(
            no_receipts.validate(),
            Err(ExtensionContractError::CapabilityEffectMismatch(capability))
                if capability == "crm.customer.read"
        ));
    }

    #[test]
    fn invocation_requires_a_token_capability_and_bounded_expiry() {
        let now = Utc::now();
        let token = CapabilityToken {
            schema: EXTENSION_TOKEN_SCHEMA.into(),
            token_id: "tok-1".into(),
            company_id: Uuid::new_v4(),
            principal_id: Uuid::new_v4(),
            task_id: Some(Uuid::new_v4()),
            run_id: Some(Uuid::new_v4()),
            extension_id: "acme.salesforce".into(),
            extension_version: "2.1.0".into(),
            grants: vec![CapabilityGrant {
                capability: "crm.customer.update".into(),
                effect: EffectClass::ExternalMutation,
                resources: vec![ExtensionResourceScope::Exact {
                    resource_type: "crm.customer".into(),
                    resource_id: "c-1".into(),
                }],
            }],
            audience: "acme.salesforce".into(),
            issued_at: now,
            expires_at: now + Duration::minutes(5),
            generation_epoch: 4,
            delegable: false,
        };
        let invocation = ExtensionInvocation {
            schema: EXTENSION_INVOCATION_SCHEMA.into(),
            invocation_id: Uuid::new_v4(),
            capability: "crm.customer.update".into(),
            resource: ExtensionResourceScope::Exact {
                resource_type: "crm.customer".into(),
                resource_id: "c-1".into(),
            },
            token,
            idempotency_key: "idem-1".into(),
            input_digest: canonical_input_digest(&json!({"customer_id": "c-1"})),
            input: json!({"customer_id": "c-1"}),
        };
        invocation
            .validate(now)
            .expect("invocation should validate");

        let mut expired = invocation;
        expired.token.expires_at = now + Duration::hours(25);
        assert_eq!(
            expired.validate(now),
            Err(ExtensionContractError::TokenLifetimeTooLong)
        );
    }

    #[test]
    fn invocation_digest_is_bound_to_canonical_input_bytes() {
        let input_a = json!({"z": 1, "a": {"b": true, "a": null}});
        let input_b = json!({"a": {"a": null, "b": true}, "z": 1});
        assert_eq!(
            canonical_input_digest(&input_a),
            canonical_input_digest(&input_b)
        );

        let now = Utc::now();
        let token = CapabilityToken {
            schema: EXTENSION_TOKEN_SCHEMA.into(),
            token_id: "tok-digest".into(),
            company_id: Uuid::new_v4(),
            principal_id: Uuid::new_v4(),
            task_id: None,
            run_id: None,
            extension_id: "acme.salesforce".into(),
            extension_version: "2.1.0".into(),
            grants: vec![CapabilityGrant {
                capability: "crm.customer.read".into(),
                effect: EffectClass::ReadOnly,
                resources: vec![ExtensionResourceScope::Invocation],
            }],
            audience: "acme.salesforce".into(),
            issued_at: now,
            expires_at: now + Duration::minutes(5),
            generation_epoch: 0,
            delegable: false,
        };
        let mut invocation = ExtensionInvocation {
            schema: EXTENSION_INVOCATION_SCHEMA.into(),
            invocation_id: Uuid::new_v4(),
            capability: "crm.customer.read".into(),
            resource: ExtensionResourceScope::Invocation,
            token,
            idempotency_key: "idem-digest".into(),
            input_digest: canonical_input_digest(&input_a),
            input: input_a,
        };
        invocation
            .validate(now)
            .expect("canonical digest validates");
        invocation.input = json!({"z": 2, "a": {"b": true, "a": null}});
        assert!(matches!(
            invocation.validate(now),
            Err(ExtensionContractError::InvalidField {
                field: "inputDigest",
                ..
            })
        ));
    }

    #[test]
    fn events_require_nonzero_sequence_and_typed_names() {
        let event = ExtensionEvent {
            schema: EXTENSION_EVENT_SCHEMA.into(),
            extension_id: "acme.salesforce".into(),
            extension_version: "2.1.0".into(),
            company_id: Uuid::new_v4(),
            task_id: None,
            run_id: None,
            invocation_id: Uuid::new_v4(),
            sequence: 1,
            event_type: "capability.completed".into(),
            occurred_at: Utc::now(),
            payload_schema: "acme.salesforce.customer.v2".into(),
            payload: json!({"id": "c-1"}),
        };
        event.validate().expect("event should validate");
        let mut invalid = event;
        invalid.sequence = 0;
        assert!(invalid.validate().is_err());
    }

    #[test]
    fn effect_settlement_requires_external_commit_evidence() {
        let now = Utc::now();
        let mut effect = ExtensionEffect {
            schema: EXTENSION_EFFECT_SCHEMA.into(),
            extension_id: "acme.salesforce".into(),
            extension_version: "2.1.0".into(),
            company_id: Uuid::new_v4(),
            task_id: None,
            run_id: None,
            invocation_id: Uuid::new_v4(),
            operation_id: Uuid::new_v4(),
            capability: "crm.customer.update".into(),
            effect: EffectClass::ExternalMutation,
            resource: ExtensionResourceScope::Exact {
                resource_type: "crm.customer".into(),
                resource_id: "c-1".into(),
            },
            state: ExtensionEffectState::Prepared,
            idempotency_key: "idem-effect-1".into(),
            input_digest: format!("sha256:{}", "d".repeat(SHA256_HEX_LENGTH)),
            external_reference: None,
            prepared_effect: json!({"provider": "salesforce"}),
            verification: json!({}),
            failure: json!({}),
            occurred_at: now,
        };
        effect.validate().expect("prepared effect should validate");
        let prepared = effect.clone();

        effect.state = ExtensionEffectState::Committed;
        assert!(effect.validate().is_err());

        effect.external_reference = Some("salesforce:contact:123".into());
        effect.validate().expect("committed effect should validate");
        effect
            .validate_transition_from(&prepared)
            .expect("prepared may transition to committed");
        let committed = effect.clone();

        effect.state = ExtensionEffectState::Verified;
        assert!(effect.validate().is_err());
        effect.verification = json!({"status": "read_back"});
        effect.validate().expect("verified effect should validate");
        effect
            .validate_transition_from(&committed)
            .expect("committed may transition to verified");
        assert!(committed.validate_transition_from(&effect).is_err());
    }

    #[test]
    fn reconciliation_is_a_hold_state_not_a_retry_transition() {
        assert!(ExtensionEffectState::Prepared
            .can_transition_to(ExtensionEffectState::ReconciliationRequired));
        assert!(ExtensionEffectState::ReconciliationRequired
            .can_transition_to(ExtensionEffectState::Verified));
        assert!(!ExtensionEffectState::ReconciliationRequired
            .can_transition_to(ExtensionEffectState::Prepared));
        assert!(!ExtensionEffectState::Verified.can_transition_to(ExtensionEffectState::Committed));
        assert!(ExtensionEffectState::Verified.is_terminal());
        assert!(ExtensionEffectState::Failed.is_terminal());
    }

    #[test]
    fn pure_effects_cannot_claim_settlement() {
        let effect = ExtensionEffect {
            schema: EXTENSION_EFFECT_SCHEMA.into(),
            extension_id: "acme.salesforce".into(),
            extension_version: "2.1.0".into(),
            company_id: Uuid::new_v4(),
            task_id: None,
            run_id: None,
            invocation_id: Uuid::new_v4(),
            operation_id: Uuid::new_v4(),
            capability: "crm.customer.preview".into(),
            effect: EffectClass::Pure,
            resource: ExtensionResourceScope::Invocation,
            state: ExtensionEffectState::Prepared,
            idempotency_key: "idem-effect-2".into(),
            input_digest: format!("sha256:{}", "e".repeat(SHA256_HEX_LENGTH)),
            external_reference: None,
            prepared_effect: json!({}),
            verification: json!({}),
            failure: json!({}),
            occurred_at: Utc::now(),
        };
        assert!(effect.validate().is_err());
    }

    #[test]
    fn reconciliation_errors_are_not_blind_retryable() {
        let error = ExtensionError {
            schema: EXTENSION_ERROR_SCHEMA.into(),
            invocation_id: Uuid::new_v4(),
            code: "external.outcome_unknown".into(),
            message: "provider outcome could not be confirmed".into(),
            retryable: true,
            reconciliation_required: true,
            details: Value::Null,
        };
        assert!(error.validate().is_err());
    }

    #[test]
    fn irreversible_capabilities_require_explicit_idempotency() {
        let mut invalid = manifest();
        invalid.spec.capabilities[1].idempotency_required = false;
        assert!(matches!(
            invalid.validate(),
            Err(ExtensionContractError::CapabilityEffectMismatch(capability))
                if capability == "crm.customer.update"
        ));
    }

    #[test]
    fn token_grant_effect_must_match_manifest_and_resources_are_explicit() {
        let now = Utc::now();
        let mut token = CapabilityToken {
            schema: EXTENSION_TOKEN_SCHEMA.into(),
            token_id: "tok-2".into(),
            company_id: Uuid::new_v4(),
            principal_id: Uuid::new_v4(),
            task_id: None,
            run_id: None,
            extension_id: "acme.salesforce".into(),
            extension_version: "2.1.0".into(),
            grants: vec![CapabilityGrant {
                capability: "crm.customer.update".into(),
                effect: EffectClass::ReadOnly,
                resources: vec![ExtensionResourceScope::Exact {
                    resource_type: "crm.customer".into(),
                    resource_id: "c-1".into(),
                }],
            }],
            audience: "acme.salesforce".into(),
            issued_at: now,
            expires_at: now + Duration::minutes(5),
            generation_epoch: 1,
            delegable: false,
        };
        assert!(matches!(
            token.validate_for_manifest(&manifest(), now),
            Err(ExtensionContractError::TokenGrantEffectMismatch(capability))
                if capability == "crm.customer.update"
        ));

        token.grants[0].effect = EffectClass::ExternalMutation;
        assert!(token.validate_for_manifest(&manifest(), now).is_ok());
        assert!(token.authorizes(
            "crm.customer.update",
            EffectClass::ExternalMutation,
            &ExtensionResourceScope::Exact {
                resource_type: "crm.customer".into(),
                resource_id: "c-1".into(),
            }
        ));
        assert!(!token.grants_resource(
            "crm.customer.update",
            &ExtensionResourceScope::Exact {
                resource_type: "crm.customer".into(),
                resource_id: "c-2".into(),
            }
        ));
        token.grants.clear();
        assert_eq!(
            token.validate(now),
            Err(ExtensionContractError::TokenHasNoCapabilities)
        );
    }

    #[test]
    fn resource_id_bounds_are_unicode_portable_and_exact() {
        let accepted = ExtensionResourceScope::Exact {
            resource_type: "crm.customer".into(),
            resource_id: "🙂".repeat(1024),
        };
        assert!(accepted.validate().is_ok());

        let too_long = ExtensionResourceScope::Exact {
            resource_type: "crm.customer".into(),
            resource_id: "🙂".repeat(1025),
        };
        assert!(too_long.validate().is_err());

        let edge_space = ExtensionResourceScope::Exact {
            resource_type: "crm.customer".into(),
            resource_id: " customer-1".into(),
        };
        assert!(edge_space.validate().is_err());
    }

    #[test]
    fn effect_ceilings_do_not_cross_incomparable_risk_domains() {
        assert!(EffectClass::CommunicationEffect.covers(EffectClass::ReadOnly));
        assert!(EffectClass::CommunicationEffect.covers(EffectClass::CommunicationEffect));
        assert!(EffectClass::FinancialEffect.covers(EffectClass::FinancialEffect));
        assert!(!EffectClass::CommunicationEffect.covers(EffectClass::FinancialEffect));
        assert!(!EffectClass::FinancialEffect.covers(EffectClass::CommunicationEffect));
        assert!(!EffectClass::ExternalMutation.covers(EffectClass::DatabaseMutation));
        assert!(!EffectClass::DestructiveEffect.covers(EffectClass::IdentityOrPermissionChange));
    }

    #[test]
    fn digests_require_a_full_sha256_hex_value() {
        let mut invalid = manifest();
        invalid.metadata.digest = Some("sha256:abc123".into());
        assert!(invalid.validate().is_err());

        let mut invocation = ExtensionInvocation {
            schema: EXTENSION_INVOCATION_SCHEMA.into(),
            invocation_id: Uuid::new_v4(),
            capability: "crm.customer.read".into(),
            resource: ExtensionResourceScope::Invocation,
            token: CapabilityToken {
                schema: EXTENSION_TOKEN_SCHEMA.into(),
                token_id: "tok-3".into(),
                company_id: Uuid::new_v4(),
                principal_id: Uuid::new_v4(),
                task_id: None,
                run_id: None,
                extension_id: "acme.salesforce".into(),
                extension_version: "2.1.0".into(),
                grants: vec![CapabilityGrant {
                    capability: "crm.customer.read".into(),
                    effect: EffectClass::ReadOnly,
                    resources: vec![ExtensionResourceScope::Invocation],
                }],
                audience: "acme.salesforce".into(),
                issued_at: Utc::now(),
                expires_at: Utc::now() + Duration::minutes(5),
                generation_epoch: 0,
                delegable: false,
            },
            idempotency_key: "idem-3".into(),
            input_digest: canonical_input_digest(&Value::Null),
            input: Value::Null,
        };
        invocation.input_digest = "sha256:xyz".into();
        assert!(invocation.validate(Utc::now()).is_err());
    }

    #[test]
    fn lifecycle_messages_share_one_transport_neutral_shape() {
        let request = ExtensionLifecycleRequest {
            schema: EXTENSION_LIFECYCLE_SCHEMA.into(),
            request_id: Uuid::new_v4(),
            method: ExtensionLifecycleMethod::Initialize,
            extension_id: "acme.salesforce".into(),
            extension_version: "2.1.0".into(),
            invocation_id: None,
            payload: json!({"host": "company-os"}),
        };
        request
            .validate()
            .expect("initialize should not require an invocation");

        let invoke = ExtensionLifecycleRequest {
            method: ExtensionLifecycleMethod::Invoke,
            invocation_id: Some(Uuid::new_v4()),
            ..request.clone()
        };
        invoke.validate().expect("invoke carries an invocation id");

        let missing_invocation = ExtensionLifecycleRequest {
            method: ExtensionLifecycleMethod::Cancel,
            ..request
        };
        assert!(missing_invocation.validate().is_err());
    }

    #[test]
    fn lifecycle_responses_fail_closed_on_error_shape() {
        let request_id = Uuid::new_v4();
        let invocation_id = Uuid::new_v4();
        let accepted = ExtensionLifecycleResponse {
            schema: EXTENSION_LIFECYCLE_SCHEMA.into(),
            request_id,
            method: ExtensionLifecycleMethod::Finalize,
            accepted: true,
            terminal: true,
            invocation_id: Some(invocation_id),
            payload: json!({"status": "verified"}),
            error: None,
        };
        accepted
            .validate()
            .expect("accepted response should validate");

        let rejected = ExtensionLifecycleResponse {
            schema: EXTENSION_LIFECYCLE_SCHEMA.into(),
            request_id,
            method: ExtensionLifecycleMethod::Finalize,
            accepted: false,
            terminal: true,
            invocation_id: Some(invocation_id),
            payload: Value::Null,
            error: Some(json!({"code": "policy.denied"})),
        };
        rejected
            .validate()
            .expect("rejected response needs an error");

        let mut invalid = rejected;
        invalid.error = None;
        assert!(invalid.validate().is_err());
    }

    #[test]
    fn telemetry_contract_captures_observed_economics_without_raw_evidence() {
        let telemetry = ExtensionTelemetry {
            schema: EXTENSION_TELEMETRY_SCHEMA.into(),
            event_id: Uuid::new_v4(),
            company_id: Uuid::new_v4(),
            task_id: Some(Uuid::new_v4()),
            run_id: Uuid::new_v4(),
            invocation_id: Uuid::new_v4(),
            extension_id: "acme.salesforce".into(),
            extension_version: "2.1.0".into(),
            sequence: 7,
            attempt: 2,
            event_type: ExtensionTelemetryEventType::InvocationCompleted,
            capability: "crm.customer.read".into(),
            effect: EffectClass::ReadOnly,
            routing_mode: ExtensionRoutingMode::Tool,
            occurred_at: Utc::now(),
            latency_micros: 125_000,
            cost_microunits: 42,
            retry_count: 1,
            human_intervention_count: 0,
            terminal_status: ExtensionTerminalStatus::Succeeded,
            quality_millis: Some(930),
            verifier_status: ExtensionVerifierStatus::Passed,
            failure_code: None,
            context_digest: format!("sha256:{}", "a".repeat(64)),
            trajectory_digest: format!("sha256:{}", "b".repeat(64)),
            correction_digest: Some(format!("sha256:{}", "c".repeat(64))),
            verifier_evidence_digest: Some(format!("sha256:{}", "d".repeat(64))),
        };
        telemetry.validate().expect("complete telemetry is valid");

        let encoded = serde_json::to_string(&telemetry).expect("telemetry serializes");
        assert!(!encoded.contains("payload"));
        assert!(!encoded.contains("credential"));
        assert!(!encoded.contains("authorization"));
    }

    #[test]
    fn telemetry_fails_closed_on_terminal_and_verifier_mismatches() {
        let base = ExtensionTelemetry {
            schema: EXTENSION_TELEMETRY_SCHEMA.into(),
            event_id: Uuid::new_v4(),
            company_id: Uuid::new_v4(),
            task_id: None,
            run_id: Uuid::new_v4(),
            invocation_id: Uuid::new_v4(),
            extension_id: "acme.salesforce".into(),
            extension_version: "2.1.0".into(),
            sequence: 1,
            attempt: 1,
            event_type: ExtensionTelemetryEventType::InvocationStarted,
            capability: "crm.customer.read".into(),
            effect: EffectClass::ReadOnly,
            routing_mode: ExtensionRoutingMode::Tool,
            occurred_at: Utc::now(),
            latency_micros: 0,
            cost_microunits: 0,
            retry_count: 0,
            human_intervention_count: 0,
            terminal_status: ExtensionTerminalStatus::NonTerminal,
            quality_millis: None,
            verifier_status: ExtensionVerifierStatus::NotRun,
            failure_code: None,
            context_digest: format!("sha256:{}", "a".repeat(64)),
            trajectory_digest: format!("sha256:{}", "b".repeat(64)),
            correction_digest: None,
            verifier_evidence_digest: None,
        };
        base.validate().expect("non-terminal start is valid");

        assert!(ExtensionTelemetry {
            terminal_status: ExtensionTerminalStatus::Succeeded,
            ..base.clone()
        }
        .validate()
        .is_err());
        assert!(ExtensionTelemetry {
            verifier_status: ExtensionVerifierStatus::Passed,
            ..base.clone()
        }
        .validate()
        .is_err());
        assert!(ExtensionTelemetry {
            event_type: ExtensionTelemetryEventType::InvocationFailed,
            terminal_status: ExtensionTerminalStatus::Failed,
            ..base.clone()
        }
        .validate()
        .is_err());

        let mut telemetry = ExtensionTelemetry {
            event_type: ExtensionTelemetryEventType::InvocationStarted,
            terminal_status: ExtensionTerminalStatus::NonTerminal,
            ..base
        };
        telemetry.capability = "x".repeat(257);
        assert!(telemetry.validate().is_err());

        let nullable = serde_json::json!({
            "schema": EXTENSION_TELEMETRY_SCHEMA,
            "eventId": Uuid::new_v4(),
            "companyId": Uuid::new_v4(),
            "taskId": null,
            "runId": Uuid::new_v4(),
            "invocationId": Uuid::new_v4(),
            "extensionId": "acme.salesforce",
            "extensionVersion": "2.1.0",
            "sequence": 1,
            "attempt": 1,
            "eventType": "invocation_started",
            "capability": "crm.customer.read",
            "effect": "read_only",
            "routingMode": "tool",
            "occurredAt": "2026-08-12T12:00:00Z",
            "latencyMicros": 0,
            "costMicrounits": 0,
            "retryCount": 0,
            "humanInterventionCount": 0,
            "terminalStatus": "non_terminal",
            "qualityMillis": null,
            "verifierStatus": "not_run",
            "failureCode": null,
            "contextDigest": format!("sha256:{}", "a".repeat(64)),
            "trajectoryDigest": format!("sha256:{}", "b".repeat(64)),
            "correctionDigest": null,
            "verifierEvidenceDigest": null
        });
        let decoded: ExtensionTelemetry =
            serde_json::from_value(nullable).expect("optional telemetry fields accept null");
        decoded.validate().expect("null optionals behave as absent");
    }

    #[test]
    fn component_host_operation_contains_no_guest_authority() {
        let request_id = Uuid::new_v4();
        let operation = ExtensionHostOperation::StateGet {
            schema: EXTENSION_HOST_OPERATION_SCHEMA.into(),
            request_id,
            namespace: "cache".into(),
            state_key: "customer_42".into(),
        };
        operation.validate().unwrap();
        let encoded = serde_json::to_value(&operation).unwrap();
        assert_eq!(encoded["requestId"], request_id.to_string());
        for forbidden in [
            "token",
            "companyId",
            "principalId",
            "runId",
            "extensionId",
            "extensionVersion",
            "generationEpoch",
        ] {
            assert!(
                encoded.get(forbidden).is_none(),
                "guest authority field {forbidden}"
            );
        }
    }

    #[test]
    fn component_host_operation_rejects_guest_supplied_authority_fields() {
        let encoded = json!({
            "operation": "state_get",
            "schema": EXTENSION_HOST_OPERATION_SCHEMA,
            "requestId": Uuid::new_v4(),
            "namespace": "cache",
            "stateKey": "customer_42",
            "token": "guest-controlled"
        });
        assert!(serde_json::from_value::<ExtensionHostOperation>(encoded).is_err());
    }
}
