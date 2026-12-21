//! Deterministic draft-only compilers for recorded orders and asserted property evidence.
//!
//! The CLI emits recorded-order registry candidates; the property module exposes a pure API.
//! Neither compiler connects to a database, registers a
//! query, approves it, or grants access. An authenticated runtime adapter must construct its
//! context from admitted authority, not trust model-provided tenant/source identifiers.

mod compile;
mod contract;
/// Restricted GraphQL frontend lowering into the existing governed query vocabulary.
pub mod graphql;
mod manifest;
mod measurement;
mod model;
/// Closed documentary property questions over asserted immutable source snapshots.
pub mod property;

pub use contract::{
    compiled_contract, enforced_execution_limit, CompiledQueryContract, EXECUTION_CONTRACT_KEY,
};
pub use manifest::{
    semantic_manifest, semantic_manifest_digest, DefinitionKind, EvidenceKind, RelationshipKey,
    SemanticDefinition, SemanticManifest, SemanticRelationship, SemanticUnit, SourceEvidence,
    SEMANTIC_MANIFEST_VERSION,
};
pub use measurement::{
    canonical_decimal, normalize_measurements, validate_measurement_set, CanonicalMeasurement,
    MeasurementSet, ReconciliationComparison,
};
pub use model::{describe_model, Dimension, Metric, MODEL_VERSION};

use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::fmt;
use uuid::Uuid;

/// Version of the compiler implementation bound into each draft artifact.
pub const COMPILER_VERSION: &str = "company_os.governed_compiler.runtime.v3";

/// Maximum supported output groups; overflow invalidates every returned row.
pub const MAX_GROUPS: usize = 500;

/// Context supplied by an offline operator or an authenticated runtime adapter.
/// Identifiers constrain a draft and do not themselves grant permissions.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CompileContext {
    /// Tenant that must appear on every source scan.
    pub company_id: Uuid,
    /// Single source namespace for order and customer external IDs.
    pub source_id: Uuid,
}

/// A business question with no raw SQL, join specification, or arbitrary expression fields.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Query {
    /// Metric to compute.
    pub metric: Metric,
    /// One uppercase ISO-style three-letter currency code; conversion is unsupported.
    pub currency: String,
    /// Inclusive RFC3339 ingestion timestamp.
    pub recorded_from: String,
    /// Exclusive RFC3339 ingestion timestamp.
    pub recorded_to: String,
    /// Zero to two unique grouping dimensions.
    #[serde(default)]
    pub dimensions: Vec<Dimension>,
    /// Optional exact provider status; passed as a bound value.
    #[serde(default)]
    pub status: Option<String>,
}

/// Complete compiler input, separate from runtime admission and query approval.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CompileRequest {
    /// Operator context, separate from the business question.
    pub context: CompileContext,
    /// Supported business question.
    pub query: Query,
}

/// An unapproved definition shaped for the existing immutable query-version registry.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct QueryDefinition {
    /// Stable key for this SQL shape and fixed parameter constraints.
    pub query_key: String,
    /// Initial registry version; the operator owns subsequent registry versioning.
    pub version: i32,
    /// Compiler-owned SQL with positional placeholders only.
    pub sql_text: String,
    /// SHA-256 of exact SQL bytes, matching the registry digest convention.
    pub sql_digest: String,
    /// Binding order consumed by the governed executor.
    pub parameter_order: Vec<String>,
    /// Existing supported parameter-schema subset, including fixed tenant/source/currency enums.
    pub parameter_schema: Value,
    /// Existing result column allowlist and required columns.
    pub result_schema: Value,
    /// Units for every top-level numerical output.
    pub units: Value,
    /// Exact business model version.
    pub ontology_version: String,
    /// Source entity keys used by the plan.
    pub ontology_entities: Vec<String>,
    /// Relationship keys used by the plan.
    pub ontology_relationships: Vec<String>,
    /// Versioned definitions involved in this calculation.
    pub definition_versions: Value,
    /// Publication checks understood by the existing executor.
    pub validation_policy: Value,
}

/// Resolved semantic plan, lowered into SQL entirely by the compiler.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct QueryPlan {
    /// One fact row per recorded order, preserved by every supported relationship.
    pub grain: &'static str,
    /// Closed, typed aggregation selected from the versioned model.
    pub metric: Metric,
    /// Canonical grouping order, independent of request ordering.
    pub dimensions: Vec<Dimension>,
    /// Exact relationship roles used, with no inferred cross-source matching.
    pub relationships: Vec<String>,
    /// Reviewed formula at the fact grain.
    pub aggregation: &'static str,
}

/// A review artifact, never an execution capability.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct DraftCandidate {
    /// Always `draft`.
    pub status: &'static str,
    /// Compiler version responsible for the SQL.
    pub compiler_version: &'static str,
    /// Exact domain model version.
    pub model_version: &'static str,
    /// Full code-defined semantic snapshot exposed for human review.
    pub semantic_manifest: SemanticManifest,
    /// Digest of the complete semantic snapshot and its repository source pins.
    pub model_digest: String,
    /// Digest binding normalized input and compiler/model versions.
    pub request_digest: String,
    /// Resolved business calculation to inspect alongside the SQL.
    pub plan: QueryPlan,
    /// Candidate registry definition; no registry insertion has taken place.
    pub query_definition: QueryDefinition,
    /// Example bindings for this question.
    pub parameters: Value,
    /// Required executor row limit to return all supported groups (overflow still refuses).
    pub required_execution_limit: usize,
    /// Business and authority limitations that must accompany review.
    pub warnings: Vec<String>,
}

/// A request outside the compiler's explicit supported vocabulary or value constraints.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CompileError {
    code: &'static str,
    message: String,
}

impl CompileError {
    pub(crate) fn new(code: &'static str, message: impl Into<String>) -> Self {
        Self {
            code,
            message: message.into(),
        }
    }

    /// Stable refusal code for programmatic callers.
    pub fn code(&self) -> &'static str {
        self.code
    }
}

impl fmt::Display for CompileError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(&self.message)
    }
}

impl std::error::Error for CompileError {}

/// Compile a supported question into a reviewable draft with no side effects.
///
/// # Errors
/// Returns a reason-coded refusal for unsupported dimensions, invalid dates/currency/IDs,
/// or a status outside the supported bound. Raw expressions cannot enter the typed request.
pub fn compile(request: &CompileRequest) -> Result<DraftCandidate, CompileError> {
    compile::compile(request)
}

/// Parse and compile a strict JSON input, rejecting unknown fields and vocabulary.
///
/// # Errors
/// Returns `invalid_request` on malformed input and the compiler's value refusal otherwise.
pub fn compile_json(input: &str) -> Result<DraftCandidate, CompileError> {
    let request = serde_json::from_str(input)
        .map_err(|error| CompileError::new("invalid_request", error.to_string()))?;
    compile(&request)
}
