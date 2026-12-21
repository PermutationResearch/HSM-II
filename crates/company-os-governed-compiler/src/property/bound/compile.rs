//! Compose unchanged documentary SQL with mandatory retained-byte and intake contracts.

use super::{
    manifest,
    model::{BoundCompileRequest, DocumentBindings, DocumentIntegrityRequirement},
    validate,
};
use crate::{
    property::{self, PropertyCompiledContract, PropertyEvidence, PropertyMeasurementSet},
    CompileError, QueryDefinition, EXECUTION_CONTRACT_KEY, MAX_GROUPS,
};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

/// New draft identity and metadata; the base documentary SQL is reused verbatim.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct BoundDraftCandidate {
    pub status: &'static str,
    pub compiler_version: &'static str,
    pub model_version: &'static str,
    pub model_digest: String,
    pub semantic_manifest: Value,
    pub request_digest: String,
    pub plan: Value,
    pub query_definition: QueryDefinition,
    pub parameters: Value,
    pub required_execution_limit: usize,
    pub warnings: Vec<String>,
}
/// Immutable requirements; metadata alone never asserts that runtime byte checks succeeded.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BoundCompiledContract {
    pub compiler_version: String,
    pub model_version: String,
    pub request: BoundCompileRequest,
    pub model_digest: String,
    pub semantic_manifest: Value,
    pub evidence_digest: String,
    pub document_bindings: DocumentBindings,
    pub document_bindings_digest: String,
    pub document_integrity: DocumentIntegrityRequirement,
    pub required_execution_limit: usize,
    pub query_instance_certification_required: bool,
    /// Base request validation and evidence pin remain separately typed and unchanged.
    pub base_contract: PropertyCompiledContract,
}
/// Compile metadata requirements while reusing the base model's exact SQL and whole answers.
///
/// # Errors
/// Refuses base documentary errors, invalid intake requirements and incomplete retained bindings.
pub fn compile(
    request: &BoundCompileRequest,
    evidence: &PropertyEvidence,
    bindings: &DocumentBindings,
) -> Result<BoundDraftCandidate, CompileError> {
    validate::validate_request(request)?;
    validate::validate_document_bindings(evidence, bindings)?;
    let base = property::compile(&request.base_request(), evidence)?;
    let base_contract = property::compiled_contract(&base.query_definition.validation_policy)?;
    let mut bindings = bindings.clone();
    bindings
        .documents
        .sort_by(|a, b| a.document_id.cmp(&b.document_id));
    let bindings_digest =
        manifest::hash(&serde_json::to_vec(&bindings).expect("typed bindings serialize"));
    let semantic_manifest = manifest::semantic_manifest();
    let model_digest = manifest::semantic_manifest_digest();
    let identity = json!([
        manifest::COMPILER_VERSION,
        model_digest,
        request,
        bindings_digest,
        base_contract.evidence_digest,
        base.query_definition
    ]);
    let query_key = format!(
        "property.bound.v1.{}",
        manifest::hash(&serde_json::to_vec(&identity).expect("bound identity serializes"))
            .trim_start_matches("sha256:")
    );
    let contract = BoundCompiledContract {
        compiler_version: manifest::COMPILER_VERSION.into(),
        model_version: manifest::MODEL_VERSION.into(),
        request: request.clone(),
        model_digest: model_digest.clone(),
        semantic_manifest: semantic_manifest.clone(),
        evidence_digest: base_contract.evidence_digest.clone(),
        document_bindings: bindings,
        document_bindings_digest: bindings_digest,
        document_integrity: DocumentIntegrityRequirement::RetainedBytesRequired,
        required_execution_limit: MAX_GROUPS,
        query_instance_certification_required: true,
        base_contract,
    };
    let mut definition = base.query_definition;
    definition.query_key = query_key;
    definition.ontology_version = manifest::MODEL_VERSION.into();
    definition
        .ontology_relationships
        .push("property.retained_document_all_manifest".into());
    definition.definition_versions = json!({"property_evidence":manifest::MODEL_VERSION,"base_property_evidence":property::MODEL_VERSION,"compiler":manifest::COMPILER_VERSION});
    definition.validation_policy[EXECUTION_CONTRACT_KEY] =
        serde_json::to_value(&contract).expect("bound contract serializes");
    definition.validation_policy["document_integrity"] = json!({"requirement":"retained_bytes_required","coverage":"all_manifest_documents","semantic_truth":"asserted_documentary_facts"});
    definition.validation_policy["freshness"] = match request.query.freshness {
        super::SnapshotFreshness::HistoricalSnapshot => {
            json!({"mode":"historical_snapshot","as_of_column":"as_of"})
        }
        super::SnapshotFreshness::RecentSnapshot { max_age_seconds } => {
            json!({"mode":"recent_snapshot","as_of_column":"as_of","max_age_seconds":max_age_seconds})
        }
    };
    Ok(BoundDraftCandidate {status:"draft",compiler_version:manifest::COMPILER_VERSION,model_version:manifest::MODEL_VERSION,model_digest,semantic_manifest,
       request_digest:manifest::hash(&serde_json::to_vec(&json!([request,contract.evidence_digest,contract.document_bindings_digest])).expect("bound request serializes")),
       plan:json!({"base_plan":base.plan,"document_integrity":"retained_bytes_required","freshness":request.query.freshness,"meaning":"asserted documentary facts; integrity and intake time do not establish current external truth"}),
       query_definition:definition,parameters:base.parameters,required_execution_limit:MAX_GROUPS,
       warnings:vec!["Mandatory retained-byte checks do not prove authorship, extraction correctness, semantic truth or authority to pay.".into(),"Recent snapshot intake can be a reupload of old documents; current external source and business state remain unestablished.".into()]})
}
/// Parse and validate a complete current bound contract, without accepting downgrade flags.
///
/// # Errors
/// Refuses altered model/manifest/binding pins, malformed requests, limits or missing certification.
pub fn compiled_contract(policy: &Value) -> Result<BoundCompiledContract, CompileError> {
    let invalid = |message: String| validate::error("invalid_compiled_contract", message);
    let value = policy
        .get(EXECUTION_CONTRACT_KEY)
        .ok_or_else(|| invalid("bound contract is required".into()))?;
    let contract: BoundCompiledContract = serde_json::from_value(value.clone())
        .map_err(|e| invalid(format!("malformed bound contract: {e}")))?;
    validate::validate_request(&contract.request).map_err(|e| invalid(e.to_string()))?;
    validate::validate_binding_shape(&contract.document_bindings)
        .map_err(|e| invalid(e.to_string()))?;
    let base =
        property::compiled_contract(&json!({(EXECUTION_CONTRACT_KEY):contract.base_contract}))
            .map_err(|e| invalid(e.to_string()))?;
    let mut canonical = contract.document_bindings.clone();
    canonical
        .documents
        .sort_by(|a, b| a.document_id.cmp(&b.document_id));
    if contract.compiler_version != manifest::COMPILER_VERSION
        || contract.model_version != manifest::MODEL_VERSION
        || contract.model_digest != manifest::semantic_manifest_digest()
        || contract.semantic_manifest != manifest::semantic_manifest()
        || contract.required_execution_limit != MAX_GROUPS
        || !contract.query_instance_certification_required
        || contract.document_bindings != canonical
        || contract.document_bindings_digest
            != manifest::hash(&serde_json::to_vec(&canonical).expect("typed bindings serialize"))
        || base.request != contract.request.base_request()
        || base.evidence_digest != contract.evidence_digest
    {
        return Err(invalid("bound model, complete source bindings, request or mandatory execution/certification requirements are incompatible".into()));
    }
    Ok(contract)
}
/// Preserve every supplied source/status/refusal field through the unchanged base normalizer.
///
/// # Errors
/// Returns base whole-answer shape and monetary encoding errors.
pub fn normalize_rows(
    request: &BoundCompileRequest,
    rows: &[Value],
) -> Result<Vec<Value>, CompileError> {
    validate::validate_request(request)?;
    property::normalize_rows(&request.base_request(), rows)
}
/// Bind independent full-answer gold to this exact retained-source query identity.
///
/// # Errors
/// Refuses mismatched model/key/version/parameters/unit or invalid complete structured rows.
pub fn validate_measurement_set(
    request: &BoundCompileRequest,
    evidence: &PropertyEvidence,
    bindings: &DocumentBindings,
    set: &PropertyMeasurementSet,
) -> Result<Vec<Value>, CompileError> {
    let candidate = compile(request, evidence, bindings)?;
    if set.model_digest != candidate.model_digest
        || set.query_key != candidate.query_definition.query_key
        || set.query_version != candidate.query_definition.version
        || set.parameters != candidate.parameters
        || set.unit != property::ANSWER_UNIT
    {
        return Err(validate::error("measurement_binding_mismatch","retained bindings, intake requirement, model/key/version/parameters/unit must match this exact admitted query"));
    }
    normalize_rows(request, &set.rows)
}
