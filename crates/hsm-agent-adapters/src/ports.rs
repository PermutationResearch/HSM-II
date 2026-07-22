use async_trait::async_trait;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest, Sha256};

/// Stable SHA-256 binding for a typed JSON execution payload.
///
/// `serde_json`'s default map representation is key ordered, so equal values
/// have one compact encoding in this crate's feature set.
#[must_use]
pub fn canonical_input_digest(input: &Value) -> String {
    let encoded = serde_json::to_vec(input).expect("JSON values always serialize");
    format!("sha256:{:x}", Sha256::digest(encoded))
}

/// Product-neutral authority and turn identity passed to every adapter.
///
/// `authority_id` is intentionally opaque: Company OS binds it to a tenant;
/// embedders may bind it to a local profile or another authorization domain.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct AdapterScope {
    pub authority_id: String,
    pub session_id: String,
    pub turn: u64,
}

#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum AdapterError {
    #[error("adapter refused request: {0}")]
    Refused(String),
    #[error("adapter evidence mismatch: {0}")]
    EvidenceMismatch(String),
    #[error("adapter requires reconciliation: {0}")]
    ReconciliationRequired(String),
    #[error("adapter failed: {0}")]
    Failed(String),
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct MemoryQuery {
    pub scope: AdapterScope,
    pub query: String,
    pub limit: usize,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct MemoryItem {
    pub id: String,
    pub authority_id: String,
    pub text: String,
    pub provenance: Value,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct MemoryPage {
    pub items: Vec<MemoryItem>,
    pub truncated: bool,
}

/// Bounded retrieval only. Mutation and promotion remain product-owned
/// operations behind governance rather than implicit model-side memory writes.
#[async_trait]
pub trait MemoryAdapter: Send + Sync {
    async fn search(&self, query: MemoryQuery) -> Result<MemoryPage, AdapterError>;
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct EffectIntent {
    pub scope: AdapterScope,
    pub effect_id: String,
    pub action: String,
    pub input_digest: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct EffectLease {
    pub scope: AdapterScope,
    pub effect_id: String,
    pub action: String,
    pub input_digest: String,
    pub generation: u64,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct EffectReceipt {
    pub scope: AdapterScope,
    pub effect_id: String,
    pub action: String,
    pub input_digest: String,
    pub evidence_digest: String,
    pub succeeded: bool,
}

/// The only legal outcomes of an effect claim.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "decision", rename_all = "snake_case")]
pub enum EffectClaim {
    Execute { lease: EffectLease },
    Replay { receipt: EffectReceipt },
    ReconciliationRequired { reason: String },
}

/// Durable side-effect fencing. Implementations persist the intent before
/// dispatch and atomically settle the matching lease after dispatch.
#[async_trait]
pub trait PersistenceAdapter: Send + Sync {
    async fn claim(&self, intent: EffectIntent) -> Result<EffectClaim, AdapterError>;

    async fn complete(
        &self,
        lease: EffectLease,
        receipt: EffectReceipt,
    ) -> Result<EffectReceipt, AdapterError>;
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct GovernanceRequest {
    pub scope: AdapterScope,
    pub action: String,
    pub input_digest: String,
    /// Exact typed arguments presented for argument-sensitive policy.
    pub input: Value,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct GovernanceReceipt {
    pub receipt_id: String,
    pub scope: AdapterScope,
    pub action: String,
    pub input_digest: String,
    pub allowed: bool,
    pub reason: String,
}

/// Fail-closed authorization and receipt production. Callers must pass the
/// returned receipt, unchanged, to the execution adapter.
#[async_trait]
pub trait GovernanceAdapter: Send + Sync {
    async fn authorize(
        &self,
        request: GovernanceRequest,
    ) -> Result<GovernanceReceipt, AdapterError>;
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ExecutionRequest {
    pub scope: AdapterScope,
    pub action: String,
    pub input_digest: String,
    pub input: Value,
    pub lease: EffectLease,
    pub governance: GovernanceReceipt,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ExecutionResult {
    pub output: String,
    pub evidence_digest: String,
    pub succeeded: bool,
}

/// Governed code/tool execution boundary. Implementations must validate that
/// scope, action, digest, governance receipt, and effect lease agree before
/// performing the external effect.
#[async_trait]
pub trait ExecutionAdapter: Send + Sync {
    async fn execute(&self, request: ExecutionRequest) -> Result<ExecutionResult, AdapterError>;
}
