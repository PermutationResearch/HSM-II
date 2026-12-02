//! Code-defined property semantics and repository source pins, never source certification.

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

/// Exact property vocabulary, separate from recorded-orders v1.
pub const MODEL_VERSION: &str = "company_os.property_evidence.v1";
/// Compiler implementation for immutable documentary snapshot questions.
pub const COMPILER_VERSION: &str = "company_os.governed_compiler.property.runtime.v1";
/// Common unit for an entire structured documentary answer, not a monetary total.
pub const ANSWER_UNIT: &str = "property_evidence_answer";

/// A repository law or implementation file included in the semantic digest.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PropertySourcePin {
    pub key: String,
    pub path: String,
    pub sha256: String,
}

/// One bounded meaning that human review must distinguish from current operational truth.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PropertyDefinition {
    pub key: String,
    pub grain: String,
    pub unit: String,
    pub meaning: String,
    pub evidence_keys: Vec<String>,
}

/// Complete built-in meaning snapshot; no certification status can be self-asserted here.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PropertySemanticManifest {
    pub model_version: String,
    pub definitions: Vec<PropertyDefinition>,
    pub source_pins: Vec<PropertySourcePin>,
    pub limitations: Vec<String>,
}

pub(super) fn hash(bytes: &[u8]) -> String {
    format!("sha256:{:x}", Sha256::digest(bytes))
}

/// Return the exact property model and byte-pinned repository evidence for review.
pub fn semantic_manifest() -> PropertySemanticManifest {
    let definitions = [
        ("asserted_document", "one explicit building/document/digest", "document", "Documents and citations are asserted source claims. Digest linkage is validated, not independently authenticated."),
        ("invoice_face_revision", "one building/supplier/invoice/revision", "explicit currency or unverified", "Latest explicit revision determines the invoice face; payment amounts never overwrite it."),
        ("payment_acknowledgment", "at most one acknowledgment per building/supplier/invoice", "explicit or same-invoice grounded currency", "Reported paid status, amount and invoice balance are distinct from bank settlement, physical cash custody or payer authority. Unknown acknowledgment currency may inherit only its exact invoice's explicit face currency; original source fields remain unchanged."),
        ("invoice_reconciliation", "selected supplier-local invoice identities", "separate explicit currency totals", "No conversion or aggregation across unknown currencies. Numeric amount differences do not establish their cause. No fresh payable, vendor-wide balance or payment action is inferred."),
        ("heating_annex_coverage", "one cited building/annex with explicit unique unit list", "distinct units", "Missing actual annex or requested coverage refuses before SQL. An empty requested unit filter selects the entire declared annex, not an invented unit inventory."),
        ("dated_intercom_observation", "one building/unit/aspect/channel/document/date observation", "documentary observation", "Directory listing, malfunction, prerequisites, management registration and additional requests coexist. No current pending ticket count is established."),
        ("broker_incident_association", "one cited building/unit/broker-local reference observation", "distinct references and selected units", "Repeated dated evidence is retained but distinct counts do not multiply it. Broker submission statements apply only to their named files and as-of date."),
        ("insurer_claim_association", "one cited insurer-local claim association", "distinct insurer claim references", "Insurer claims remain a separate namespace and unknown lifecycle; broker links are used only when explicit. No current open claim count is established."),
    ].into_iter().map(|(key,grain,unit,meaning)| PropertyDefinition { key:key.into(),grain:grain.into(),unit:unit.into(),meaning:meaning.into(),evidence_keys:vec!["snapshot_law".into(),"typed_facts".into(),"validation".into(),"sql_lowering".into(),"whole_answer".into()] }).collect();
    let pins = [
        (
            "snapshot_law",
            "migrations/20260918010000__enterprise_context_data_plane.sql",
            include_bytes!(
                "../../../../migrations/20260918010000__enterprise_context_data_plane.sql"
            )
            .as_slice(),
        ),
        (
            "typed_facts",
            "crates/company-os-governed-compiler/src/property/model.rs",
            include_bytes!("model.rs").as_slice(),
        ),
        (
            "validation",
            "crates/company-os-governed-compiler/src/property/validate.rs",
            include_bytes!("validate.rs").as_slice(),
        ),
        (
            "sql_lowering",
            "crates/company-os-governed-compiler/src/property/sql.rs",
            include_bytes!("sql.rs").as_slice(),
        ),
        (
            "whole_answer",
            "crates/company-os-governed-compiler/src/property/answer.rs",
            include_bytes!("answer.rs").as_slice(),
        ),
        (
            "structured_comparison",
            "crates/company-os-governed-compiler/src/property/measurement.rs",
            include_bytes!("measurement.rs").as_slice(),
        ),
        (
            "compiler_contract",
            "crates/company-os-governed-compiler/src/property/compile.rs",
            include_bytes!("compile.rs").as_slice(),
        ),
    ];
    PropertySemanticManifest { model_version:MODEL_VERSION.into(),definitions,source_pins:pins.into_iter().map(|(key,path,bytes)| PropertySourcePin {key:key.into(),path:path.into(),sha256:hash(bytes)}).collect(),limitations:vec![
        "Source observations are asserted documentary evidence, not verified source bytes, current inventory, bank proof, payer authority or permission to pay.".into(),
        "Human meaning review and an exact query-instance certificate remain authenticated runtime gates. Structured statuses, dates, citations and refusals all participate in comparison.".into(),
        "Money is plain decimal text; arithmetic is PostgreSQL numeric with lexical scale removal, no financial rounding or regional currency inference.".into(),
    ] }
}

/// Digest the complete code-defined semantic snapshot, without private source observations.
pub fn semantic_manifest_digest() -> String {
    hash(
        &serde_json::to_vec(&semantic_manifest())
            .expect("property manifest contains serializable data"),
    )
}
