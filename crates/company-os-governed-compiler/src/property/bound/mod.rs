//! Mandatory retained-byte integrity with explicit historical or recent snapshot intake.

mod compile;
mod manifest;
mod model;
mod schema;
mod validate;

pub use compile::{
    compile, compiled_contract, normalize_rows, validate_measurement_set, BoundCompiledContract,
    BoundDraftCandidate,
};
pub use manifest::{semantic_manifest, semantic_manifest_digest, COMPILER_VERSION, MODEL_VERSION};
pub use model::{
    BoundCompileRequest, BoundModel, BoundQuery, DocumentBindings, DocumentIntegrityRequirement,
    RetainedDocumentBinding, SnapshotFreshness,
};
pub use schema::query_schema;
pub use validate::{
    validate_document_bindings, validate_row_freshness, validate_snapshot_for_query,
    BINDINGS_VERSION, MAX_DOCUMENT_BYTES, MAX_RECENT_AGE_SECONDS, MAX_TOTAL_BYTES,
};
