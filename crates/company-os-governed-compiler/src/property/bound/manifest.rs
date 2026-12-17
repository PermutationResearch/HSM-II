//! Separate meaning version for retained-byte integrity and snapshot intake freshness.

use serde_json::{json, Value};
use sha2::{Digest, Sha256};

/// Retained evidence query model, preserving all base asserted source types.
pub const MODEL_VERSION: &str = "company_os.property_evidence.bound.v1";
/// Compiler version for the new mandatory-integrity contract.
pub const COMPILER_VERSION: &str = "company_os.governed_compiler.property.bound.runtime.v1";
pub(super) fn hash(bytes: &[u8]) -> String {
    format!("sha256:{:x}", Sha256::digest(bytes))
}
/// Reviewable meaning snapshot, including base model and retention/schema code laws.
pub fn semantic_manifest() -> Value {
    let pins = [
        (
            "bound_types",
            "crates/company-os-governed-compiler/src/property/bound/model.rs",
            include_bytes!("model.rs").as_slice(),
        ),
        (
            "binding_and_clock_validation",
            "crates/company-os-governed-compiler/src/property/bound/validate.rs",
            include_bytes!("validate.rs").as_slice(),
        ),
        (
            "bound_compiler_contract",
            "crates/company-os-governed-compiler/src/property/bound/compile.rs",
            include_bytes!("compile.rs").as_slice(),
        ),
        (
            "retention_law",
            "migrations/20261129040000__property_retained_documents.sql",
            include_bytes!(
                "../../../../../migrations/20261129040000__property_retained_documents.sql"
            )
            .as_slice(),
        ),
    ];
    let source_pins: Vec<_> = pins
        .into_iter()
        .map(|(key, path, bytes)| json!({"key":key,"path":path,"sha256":hash(bytes)}))
        .collect();
    json!({"manifest_version":"company_os.property_evidence.bound_manifest.v1","model_version":MODEL_VERSION,"compiler_version":COMPILER_VERSION,
      "base_model_digest":crate::property::semantic_manifest_digest(),"base_semantic_manifest":crate::property::semantic_manifest(),
      "definitions":[
       {"key":"retained_document_integrity","grain":"every declared snapshot document","meaning":"The server hashes retained bytes at intake. The runtime must revalidate immutable server-hashed bindings, retention eligibility, exact IDs, lengths and digests at admission and publication. Byte integrity does not authenticate authorship, interpretation, payment, current business state or semantic truth."},
       {"key":"snapshot_intake_freshness","grain":"one exact immutable snapshot","meaning":"Historical snapshots have no age expiry. Recent snapshot intake uses an exact reviewed elapsed-time bound. New intake or reupload of old documents does not establish a fresh external source or current business state. Current counts and payment actions remain refused."}
      ],"source_pins":source_pins,"mandatory_document_integrity":"retained_bytes_required","limitations":["Documentary facts retain asserted v1 meaning, original dates and explicit refusals.","Human meaning review and exact query-instance certification remain required.","Intake byte hashing and subsequent immutable-binding/retention checks are authenticated runtime gates, not caller flags."]})
}
/// Digest the complete new manifest without changing the base v1 manifest.
pub fn semantic_manifest_digest() -> String {
    hash(&serde_json::to_vec(&semantic_manifest()).expect("closed bound manifest serializes"))
}
