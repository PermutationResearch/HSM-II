//! Immutable property candidate and contract construction over separately loaded evidence.

use super::{
    manifest::{
        hash, semantic_manifest, semantic_manifest_digest, PropertySemanticManifest, ANSWER_UNIT,
        COMPILER_VERSION, MODEL_VERSION,
    },
    model::{PropertyCompileRequest, PropertyEvidence},
    validate::{digest, error, validate_evidence_for_query, validate_request},
};
use crate::{CompileError, QueryDefinition, EXECUTION_CONTRACT_KEY, MAX_GROUPS};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

/// Draft output with the same registry definition seam as recorded orders.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct PropertyDraftCandidate {
    pub status: &'static str,
    pub compiler_version: &'static str,
    pub model_version: &'static str,
    pub semantic_manifest: PropertySemanticManifest,
    pub model_digest: String,
    pub request_digest: String,
    pub plan: Value,
    pub query_definition: QueryDefinition,
    pub parameters: Value,
    pub required_execution_limit: usize,
    pub warnings: Vec<String>,
}

/// Compiler-owned property contract; source facts remain in the immutable snapshot.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PropertyCompiledContract {
    pub compiler_version: String,
    pub model_version: String,
    pub request: PropertyCompileRequest,
    pub model_digest: String,
    pub semantic_manifest: PropertySemanticManifest,
    pub evidence_digest: String,
    pub required_execution_limit: usize,
    pub query_instance_certification_required: bool,
}

/// Compile only after independently validating separately loaded documentary evidence.
///
/// # Errors
/// Returns reason-coded source, unsupported question, building/subset and annex refusals.
pub fn compile(
    request: &PropertyCompileRequest,
    evidence: &PropertyEvidence,
) -> Result<PropertyDraftCandidate, CompileError> {
    validate_evidence_for_query(request, evidence)?;
    let semantic_manifest = semantic_manifest();
    let model_digest = semantic_manifest_digest();
    let evidence_digest =
        hash(&serde_json::to_vec(evidence).expect("typed property evidence serializes"));
    let question_json =
        serde_json::to_string(&request.query.question).expect("closed question serializes");
    let parameters = json!({
        "company_id":request.context.company_id.to_string(),"source_id":request.context.source_id.to_string(),
        "snapshot_id":request.query.snapshot_id.to_string(),"building_key":request.query.building_key,"question_json":question_json,
    });
    let names = [
        "company_id",
        "source_id",
        "snapshot_id",
        "building_key",
        "question_json",
    ];
    let properties: serde_json::Map<String, Value> = names
        .iter()
        .map(|name| {
            (
                (*name).into(),
                json!({"type":"string","enum":[parameters[*name].clone()]}),
            )
        })
        .collect();
    let parameter_schema = json!({"type":"object","properties":properties,"required":names,"additionalProperties":false});
    let sql_text = super::sql::emit_sql();
    let query_key = format!(
        "property.v1.{}",
        hash(
            &serde_json::to_vec(&json!([
                COMPILER_VERSION,
                MODEL_VERSION,
                model_digest,
                evidence_digest,
                request,
                sql_text,
                parameter_schema
            ]))
            .expect("property identity serializes")
        )
        .trim_start_matches("sha256:")
    );
    let contract = PropertyCompiledContract {
        compiler_version: COMPILER_VERSION.into(),
        model_version: MODEL_VERSION.into(),
        request: request.clone(),
        model_digest: model_digest.clone(),
        semantic_manifest: semantic_manifest.clone(),
        evidence_digest,
        required_execution_limit: MAX_GROUPS,
        query_instance_certification_required: true,
    };
    let finance = request.query.question.policy_scopes().contains(&"invoice");
    let entities = if finance {
        vec![
            "analysis".into(),
            "metric".into(),
            "invoice".into(),
            "supplier".into(),
        ]
    } else {
        vec!["analysis".into(), "metric".into()]
    };
    Ok(PropertyDraftCandidate {
        status:"draft",compiler_version:COMPILER_VERSION,model_version:MODEL_VERSION,semantic_manifest,model_digest,
        request_digest:hash(&serde_json::to_vec(&json!([COMPILER_VERSION,request,&contract.evidence_digest])).expect("request digest serializes")),
        plan:json!({"grain":"one whole structured documentary answer","question":request.query.question,"building_key":request.query.building_key,"snapshot_id":request.query.snapshot_id,"authority":"asserted documentary facts only"}),
        query_definition:QueryDefinition {query_key,version:1,sql_digest:hash(sql_text.as_bytes()),sql_text,parameter_order:names.map(str::to_string).into(),parameter_schema,
            result_schema:json!({"type":"object","properties":{"answer":{"type":"object"},"as_of":{"type":"string"}},"required":["answer","as_of"],"additionalProperties":false}),
            units:json!({"answer":ANSWER_UNIT}),ontology_version:MODEL_VERSION.into(),ontology_entities:entities,
            ontology_relationships:vec!["property.document_building_digest".into(),"property.supplier_invoice_identity".into(),"property.broker_insurer_distinct_namespaces".into()],
            definition_versions:json!({"property_evidence":MODEL_VERSION,"compiler":COMPILER_VERSION}),
            validation_policy:json!({(EXECUTION_CONTRACT_KEY):contract,"value_encoding":"structured_evidence","completeness":{"min_rows":1,"max_rows":1},"freshness":{"as_of_column":"as_of","max_age_seconds":86400},"quality_checks":[],"no_quality_checks_reason":"Typed snapshot facts and explicit requested coverage are validated before SQL; this does not independently authenticate documentary claims.","reconciliation":{"required":false,"reason":"Legacy quality-check reconciliation is not used. Mandatory property query-instance certification binds complete structured gold, snapshot, question, model and unit before execution/publication."}}),
        },parameters,required_execution_limit:MAX_GROUPS,
        warnings:vec!["Draft documentary adapter: no live data authority, automatic certification, payer permission or payment/reapproval action.".into(),"Historical observations and scoped references do not establish current pending/open inventory or vendor-wide balances.".into()],
    })
}

/// Parse a property contract without changing the recorded-order contract parser.
///
/// # Errors
/// Refuses missing/unknown fields, unsupported model/compiler, altered meaning pins,
/// missing certification requirements, invalid evidence digest or malformed question.
pub fn compiled_contract(policy: &Value) -> Result<PropertyCompiledContract, CompileError> {
    let invalid = |message: String| error("invalid_compiled_contract", message);
    let value = policy
        .get(EXECUTION_CONTRACT_KEY)
        .ok_or_else(|| invalid("property compiled-query contract is required".into()))?;
    let contract: PropertyCompiledContract = serde_json::from_value(value.clone())
        .map_err(|e| invalid(format!("malformed property contract: {e}")))?;
    if contract.compiler_version != COMPILER_VERSION
        || contract.model_version != MODEL_VERSION
        || contract.model_digest != semantic_manifest_digest()
        || contract.semantic_manifest != semantic_manifest()
        || contract.required_execution_limit != MAX_GROUPS
        || !contract.query_instance_certification_required
        || !digest(&contract.evidence_digest)
    {
        return Err(invalid("property compiler/model/source pins or mandatory execution/certification requirements are incompatible".into()));
    }
    validate_request(&contract.request)
        .map_err(|e| invalid(format!("invalid stored property question: {e}")))?;
    Ok(contract)
}
