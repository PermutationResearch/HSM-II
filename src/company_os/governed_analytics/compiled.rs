//! Authenticated compiler draft registration and human review, using the existing registry.

use axum::{
    extract::{rejection::JsonRejection, Extension, Path, State},
    http::{HeaderMap, StatusCode},
    routing::post,
    Json, Router,
};
use company_os_governed_compiler::{CompileContext, EXECUTION_CONTRACT_KEY, MODEL_VERSION};
use serde::Deserialize;
use serde_json::{json, Value};
use sqlx::{types::Json as SqlxJson, PgPool, Postgres, Transaction};
use uuid::Uuid;

use super::super::{db_err, http_api::VerifiedMutationAdmission, no_db};
use super::{certifications, domain, policy, ApprovedQueryDefinition};
use crate::console::ConsoleState;

type HttpError = (StatusCode, Json<Value>);

pub(super) fn router() -> Router<ConsoleState> {
    Router::new()
        .route("/api/company/companies/:company_id/governed-analytics/compile", post(compile_candidate))
        .route("/api/company/companies/:company_id/governed-analytics/queries/:query_key/versions/:query_version/review", post(review_candidate))
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct CompileBody {
    source_id: Uuid,
    query: Value,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct ReviewBody {
    decision: ReviewDecision,
    rationale: String,
    #[serde(default)]
    meaning_attestation: Option<certifications::MeaningAttestation>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "snake_case")]
enum ReviewDecision {
    Approved,
    Rejected,
    Retired,
}

impl ReviewDecision {
    fn status(&self) -> &'static str {
        match self {
            Self::Approved => "approved",
            Self::Rejected => "rejected",
            Self::Retired => "retired",
        }
    }
}

pub(super) async fn compiled_mutation_tx<'a>(
    pool: &'a PgPool,
    company_id: Uuid,
    headers: &HeaderMap,
    admission: &VerifiedMutationAdmission,
    scope: &str,
) -> Result<(Transaction<'a, Postgres>, String, Value), HttpError> {
    admission.require_company(company_id)?;
    let mut tx = company_os_core::database::begin_tenant_transaction(pool, company_id)
        .await
        .map_err(|error| db_err("compiled analytics begin", error))?;
    super::super::http_api::lock_mutation_authority_tx(&mut tx, company_id, scope).await?;
    let envelope = super::super::http_ops::revalidate_mutation_admission_envelope_tx(
        &mut tx, headers, admission, scope,
    )
    .await?;
    if scope == super::super::http_api::HUMAN_APPROVAL_SCOPE {
        let authority = super::super::tool_call_approvals::active_human_decider_authority_tx(
            &mut tx,
            company_id,
            &envelope.actor,
            &envelope.governance,
        )
        .await
        .map_err(|error| db_err("compiled analytics human reviewer", error))?;
        if !authority.is_some_and(|authority| {
            super::super::agent_oversight::role_is_owner_or_admin(&authority.role)
        }) {
            return Err(policy::refusal(
                "approval_owner_or_admin_required",
                StatusCode::FORBIDDEN,
                "an active owner/admin human membership is required for query review",
            ));
        }
    }
    Ok((tx, envelope.actor, envelope.governance))
}

async fn compile_candidate(
    State(st): State<ConsoleState>,
    Path(company_id): Path<Uuid>,
    headers: HeaderMap,
    Extension(admission): Extension<VerifiedMutationAdmission>,
    body: Result<Json<CompileBody>, JsonRejection>,
) -> Result<(StatusCode, Json<Value>), HttpError> {
    let result = compile_candidate_inner(&st, company_id, &headers, &admission, body).await;
    super::record_refusal(&st, company_id, &admission.actor, "compile", &result).await;
    result
}

async fn compile_candidate_inner(
    st: &ConsoleState,
    company_id: Uuid,
    headers: &HeaderMap,
    admission: &VerifiedMutationAdmission,
    body: Result<Json<CompileBody>, JsonRejection>,
) -> Result<(StatusCode, Json<Value>), HttpError> {
    let Json(body) = body.map_err(|error| {
        policy::refusal(
            "invalid_compile_request",
            StatusCode::BAD_REQUEST,
            &error.body_text(),
        )
    })?;
    let pool = st.company_db.as_ref().ok_or_else(no_db)?;
    let (mut tx, actor, governance) = compiled_mutation_tx(
        pool,
        company_id,
        headers,
        admission,
        super::super::work_package_governance::SCOPE_TOOLS,
    )
    .await?;
    let request = domain::DomainRequest::from_query(
        CompileContext {
            company_id: admission.company_id,
            source_id: body.source_id,
        },
        body.query,
    )?;
    let data_use = policy::admit_tx(&mut tx, company_id, &request).await?;
    let candidate = request.compile_tx(&mut tx).await?;
    let definition = &candidate.query_definition;
    sqlx::query("INSERT INTO company_analytics_query_definitions(company_id,query_key,created_by) VALUES($1,$2,$3) ON CONFLICT(company_id,query_key) DO NOTHING")
        .bind(company_id).bind(&definition.query_key).bind(&actor).execute(&mut *tx).await.map_err(|error| db_err("compiled analytics definition", error))?;
    let definition_id: Uuid = sqlx::query_scalar(
        "SELECT id FROM company_analytics_query_definitions WHERE company_id=$1 AND query_key=$2",
    )
    .bind(company_id)
    .bind(&definition.query_key)
    .fetch_one(&mut *tx)
    .await
    .map_err(|error| db_err("compiled analytics definition identity", error))?;
    let existing: Option<Uuid> = sqlx::query_scalar("SELECT id FROM company_analytics_query_versions WHERE company_id=$1 AND definition_id=$2 AND version=1")
        .bind(company_id).bind(definition_id).fetch_optional(&mut *tx).await.map_err(|error| db_err("compiled analytics existing draft", error))?;
    let version_id = if let Some(id) = existing {
        // Repeated compilation is draft retrieval, never a new approval or revival.
        validate_stored_definition(&mut tx, company_id, &definition.query_key, 1).await?;
        id
    } else {
        let id: Uuid = sqlx::query_scalar(r#"INSERT INTO company_analytics_query_versions
            (company_id,definition_id,version,sql_text,sql_digest,parameter_order,parameter_schema,result_schema,units,ontology_version,ontology_entities,ontology_relationships,definition_versions,validation_policy,created_by)
            VALUES($1,$2,1,$3,$4,$5,$6,$7,$8,$9,$10,$11,$12,$13,$14) RETURNING id"#)
            .bind(company_id).bind(definition_id).bind(&definition.sql_text).bind(&definition.sql_digest)
            .bind(SqlxJson(json!(definition.parameter_order))).bind(SqlxJson(definition.parameter_schema.clone()))
            .bind(SqlxJson(definition.result_schema.clone())).bind(SqlxJson(definition.units.clone())).bind(&definition.ontology_version)
            .bind(SqlxJson(json!(definition.ontology_entities))).bind(SqlxJson(json!(definition.ontology_relationships)))
            .bind(SqlxJson(definition.definition_versions.clone())).bind(SqlxJson(definition.validation_policy.clone())).bind(&actor)
            .fetch_one(&mut *tx).await.map_err(|error| db_err("compiled analytics draft version", error))?;
        sqlx::query("INSERT INTO company_analytics_query_approval_events(company_id,definition_id,version_id,status,evidence,created_by) VALUES($1,$2,$3,'draft',$4,$5)")
            .bind(company_id).bind(definition_id).bind(id).bind(SqlxJson(json!({"request_digest":candidate.request_digest,"compiler_version":candidate.compiler_version}))).bind(&actor)
            .execute(&mut *tx).await.map_err(|error| db_err("compiled analytics draft event", error))?;
        id
    };
    let status: String = sqlx::query_scalar("SELECT status FROM company_analytics_query_approval_events WHERE company_id=$1 AND version_id=$2 ORDER BY sequence DESC LIMIT 1")
        .bind(company_id).bind(version_id).fetch_one(&mut *tx).await.map_err(|error| db_err("compiled analytics draft status", error))?;
    let receipt_id = super::super::tool_catalog::record_governed_receipt_returning_id_tx(&mut tx, company_id, &actor, "analytics_query_compiled", "analytics_query_version", &version_id.to_string(),
        json!({"query_key":definition.query_key,"version":1,"sql_digest":definition.sql_digest,"request_digest":candidate.request_digest,"data_use":data_use}), &governance).await?;
    tx.commit()
        .await
        .map_err(|error| db_err("compiled analytics draft commit", error))?;
    Ok((
        StatusCode::CREATED,
        Json(
            json!({"status":status,"candidate":candidate.serialized,"definition_id":definition_id,"version_id":version_id,"receipt_id":receipt_id}),
        ),
    ))
}

async fn review_candidate(
    State(st): State<ConsoleState>,
    Path((company_id, key, version)): Path<(Uuid, String, String)>,
    headers: HeaderMap,
    Extension(admission): Extension<VerifiedMutationAdmission>,
    body: Result<Json<ReviewBody>, JsonRejection>,
) -> Result<(StatusCode, Json<Value>), HttpError> {
    let result =
        review_candidate_inner(&st, company_id, &key, &version, &headers, &admission, body).await;
    super::record_refusal(&st, company_id, &admission.actor, "review", &result).await;
    result
}

async fn review_candidate_inner(
    st: &ConsoleState,
    company_id: Uuid,
    key: &str,
    version: &str,
    headers: &HeaderMap,
    admission: &VerifiedMutationAdmission,
    body: Result<Json<ReviewBody>, JsonRejection>,
) -> Result<(StatusCode, Json<Value>), HttpError> {
    let Json(body) = body.map_err(|error| {
        policy::refusal(
            "invalid_review_request",
            StatusCode::BAD_REQUEST,
            &error.body_text(),
        )
    })?;
    let version: i32 = version
        .parse()
        .ok()
        .filter(|version| *version > 0)
        .ok_or_else(|| {
            policy::refusal(
                "invalid_query_version",
                StatusCode::BAD_REQUEST,
                "a positive query version is required",
            )
        })?;
    if body.rationale.trim().is_empty() || body.rationale.len() > 4000 {
        return Err(policy::refusal(
            "review_rationale_required",
            StatusCode::BAD_REQUEST,
            "review rationale must contain 1–4000 bytes",
        ));
    }
    let pool = st.company_db.as_ref().ok_or_else(no_db)?;
    let (mut tx, actor, governance) = compiled_mutation_tx(
        pool,
        company_id,
        headers,
        admission,
        super::super::http_api::HUMAN_APPROVAL_SCOPE,
    )
    .await?;
    let row: Option<(Uuid,Uuid,SqlxJson<Value>)> = sqlx::query_as("SELECT v.id,d.id,v.validation_policy FROM company_analytics_query_definitions d JOIN company_analytics_query_versions v ON v.company_id=d.company_id AND v.definition_id=d.id WHERE d.company_id=$1 AND d.query_key=$2 AND v.version=$3")
        .bind(company_id).bind(key).bind(version).fetch_optional(&mut *tx).await.map_err(|error| db_err("compiled analytics review version",error))?;
    let (version_id, definition_id, validation_policy) = row.ok_or_else(|| {
        policy::refusal(
            "approved_query_not_found",
            StatusCode::NOT_FOUND,
            "query version not found",
        )
    })?;
    // Rejection and retirement remain available when policy or compiler
    // support has been withdrawn. Neither operation grants execution.
    let data_use = if matches!(body.decision, ReviewDecision::Approved) {
        let contract = domain::contract(&validation_policy.0)?;
        let data_use = policy::admit_tx(&mut tx, company_id, &contract.request).await?;
        validate_stored_definition(&mut tx, company_id, key, version).await?;
        data_use
    } else {
        json!({"purpose":policy::PURPOSE})
    };
    let meaning_attestation = if matches!(body.decision, ReviewDecision::Approved) {
        let attestation = body.meaning_attestation.as_ref().ok_or_else(|| {
            policy::refusal(
                "query_meaning_attestation_required",
                StatusCode::FORBIDDEN,
                "human approval must explicitly attest the pinned semantic manifest's meaning",
            )
        })?;
        Some(certifications::validate_meaning_attestation(
            attestation,
            &domain::contract(&validation_policy.0)?.model_digest,
        )?)
    } else {
        None
    };
    let current: String = sqlx::query_scalar("SELECT status FROM company_analytics_query_approval_events WHERE company_id=$1 AND version_id=$2 ORDER BY sequence DESC LIMIT 1")
        .bind(company_id).bind(version_id).fetch_one(&mut *tx).await.map_err(|error|db_err("compiled analytics review status",error))?;
    if !matches!(
        (current.as_str(), &body.decision),
        ("draft", ReviewDecision::Approved | ReviewDecision::Rejected)
            | ("approved", ReviewDecision::Retired)
    ) {
        return Err(policy::refusal(
            "invalid_query_review_transition",
            StatusCode::CONFLICT,
            "review must approve/reject a draft or retire an approved version",
        ));
    }
    let event_id: Uuid = sqlx::query_scalar("INSERT INTO company_analytics_query_approval_events(company_id,definition_id,version_id,status,evidence,created_by) VALUES($1,$2,$3,$4,$5,$6) RETURNING id")
        .bind(company_id).bind(definition_id).bind(version_id).bind(body.decision.status()).bind(SqlxJson(json!({"rationale":body.rationale,"data_use":data_use,"meaning_attestation":meaning_attestation,"human_authority":governance}))).bind(&actor)
        .fetch_one(&mut *tx).await.map_err(|error|db_err("compiled analytics review event",error))?;
    let receipt_id=super::super::tool_catalog::record_governed_receipt_returning_id_tx(&mut tx,company_id,&actor,"analytics_query_reviewed","analytics_query_version",&version_id.to_string(),
        json!({"query_key":key,"version":version,"decision":body.decision.status(),"approval_event_id":event_id,"rationale":body.rationale,"data_use":data_use,"meaning_attestation":meaning_attestation}),&governance).await?;
    tx.commit()
        .await
        .map_err(|error| db_err("compiled analytics review commit", error))?;
    Ok((
        StatusCode::OK,
        Json(
            json!({"status":body.decision.status(),"approval_event_id":event_id,"receipt_id":receipt_id}),
        ),
    ))
}

async fn validate_stored_definition(
    tx: &mut Transaction<'_, Postgres>,
    company_id: Uuid,
    key: &str,
    version: i32,
) -> Result<(), HttpError> {
    let stored = super::load_query_version(tx, company_id, key, version, false).await?;
    super::validate_definition_integrity(&stored)?;
    let contract = domain::contract(&stored.validation_policy.0)?;
    policy::admit_tx(tx, company_id, &contract.request).await?;
    let template = contract.request.compile_tx(tx).await?;
    execution_request(tx, &stored, &template.parameters, company_id).await?;
    Ok(())
}

/// Rebuild the exact compiler-owned definition and validate its immutable source evidence.
/// Legacy individually authored SQL keeps its existing exact-approval contract.
pub(super) async fn execution_request(
    tx: &mut Transaction<'_, Postgres>,
    definition: &ApprovedQueryDefinition,
    parameters: &Value,
    company_id: Uuid,
) -> Result<Option<domain::DomainRequest>, HttpError> {
    if definition.ontology_version != MODEL_VERSION
        && definition.ontology_version != "company_os.property_evidence.v1"
        && definition.ontology_version
            != company_os_governed_compiler::property::bound::MODEL_VERSION
        && definition
            .validation_policy
            .0
            .get(EXECUTION_CONTRACT_KEY)
            .is_none()
    {
        return Ok(None);
    }
    let mut request = domain::contract(&definition.validation_policy.0)?.request;
    if request.context().company_id != company_id {
        return Err(policy::refusal(
            "compiler_company_mismatch",
            StatusCode::FORBIDDEN,
            "compiled tenant differs from admitted company",
        ));
    }
    request.bind_parameters(parameters)?;
    policy::admit_tx(tx, company_id, &request).await?;
    let candidate = request.compile_tx(tx).await?;
    if request.snapshot_id().is_some() && candidate.parameters != *parameters {
        return Err(policy::refusal(
            "invalid_query_parameters",
            StatusCode::BAD_REQUEST,
            "property parameters must match the exact compiled snapshot, building and question",
        ));
    }
    let expected = candidate.query_definition;
    let valid = definition.query_key == expected.query_key
        && definition.query_version == expected.version
        && definition.sql_text == expected.sql_text
        && definition.sql_digest == expected.sql_digest
        && definition.parameter_order.0 == json!(expected.parameter_order)
        && definition.parameter_schema.0 == expected.parameter_schema
        && definition.result_schema.0 == expected.result_schema
        && definition.units.0 == expected.units
        && definition.ontology_version == expected.ontology_version
        && definition.ontology_entities.0 == json!(expected.ontology_entities)
        && definition.ontology_relationships.0 == json!(expected.ontology_relationships)
        && definition.definition_versions.0 == expected.definition_versions
        && definition.validation_policy.0 == expected.validation_policy;
    if !valid {
        return Err(policy::refusal(
            "compiled_definition_mismatch",
            StatusCode::CONFLICT,
            "approved definition differs from the pinned compiler output",
        ));
    }
    Ok(Some(request))
}
