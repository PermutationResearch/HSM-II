//! Closed retained-byte requirements, separate from the documentary facts they bind.

use crate::{
    property::{PropertyCompileRequest, PropertyModel, PropertyQuery, PropertyQuestion},
    CompileContext,
};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

/// Bound property vocabulary; retained bytes never certify documentary meaning.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum BoundModel {
    /// All declared documents require independently checked retained byte bindings.
    #[serde(rename = "company_os.property_evidence.bound.v1")]
    V1,
}
/// Exact intake freshness requirement, never a claim of current external business state.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "mode", rename_all = "snake_case", deny_unknown_fields)]
pub enum SnapshotFreshness {
    /// A specific immutable historical snapshot has no wall-clock age expiry.
    HistoricalSnapshot,
    /// Snapshot intake must be within this reviewed bound, from one second to seven days.
    RecentSnapshot { max_age_seconds: u32 },
}
/// New versioned query; original asserted v1 inputs remain unchanged.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BoundQuery {
    /// Fixed retained-integrity query vocabulary.
    pub model: BoundModel,
    /// Exact immutable source snapshot.
    pub snapshot_id: Uuid,
    /// Explicit source building namespace.
    pub building_key: String,
    /// Unchanged closed documentary question.
    pub question: PropertyQuestion,
    /// Reviewed snapshot intake requirement.
    pub freshness: SnapshotFreshness,
}
/// Authenticated context and a retained-byte property question.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BoundCompileRequest {
    /// Runtime-admitted company and source.
    pub context: CompileContext,
    /// Exact bound query and intake mode.
    pub query: BoundQuery,
}
impl BoundCompileRequest {
    /// Preserve the unchanged documentary semantics of the asserted base model.
    pub fn base_request(&self) -> PropertyCompileRequest {
        PropertyCompileRequest {
            context: self.context.clone(),
            query: PropertyQuery {
                model: PropertyModel::V1,
                snapshot_id: self.query.snapshot_id,
                building_key: self.query.building_key.clone(),
                question: self.query.question.clone(),
            },
        }
    }
}
/// Immutable metadata resolved by the runtime; this is not a self-asserted verification flag.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RetainedDocumentBinding {
    /// Exact document ID in the asserted manifest.
    pub document_id: String,
    /// Immutable server-generated retention row identity.
    pub retained_document_id: Uuid,
    /// Exact SHA-256 matching the source declaration and server-hashed bytes.
    pub digest: String,
    /// Server-derived retained length, bounded by the retention law.
    pub byte_length: u64,
}
/// Complete retained-document set for one immutable snapshot, sorted canonically by document ID.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DocumentBindings {
    /// Exact retained binding vocabulary version.
    pub version: String,
    /// Complete metadata set; actual eligibility is checked by the runtime.
    pub documents: Vec<RetainedDocumentBinding>,
}
/// Compiler-owned mandatory requirement; no asserted/downgrade variant exists.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DocumentIntegrityRequirement {
    /// The runtime must validate immutable server-hashed retained bindings at admission and publication.
    RetainedBytesRequired,
}
