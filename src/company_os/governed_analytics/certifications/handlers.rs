//! Human-only query-instance certification and public semantic-contract discovery.

use super::{current_meaning_tx, resolved_reconciliation_tx, HttpError, ReconciliationRef};
use crate::company_os::governed_analytics::{
    compiled, digest_json, domain, load_query_version, policy, record_refusal,
    validate_definition_integrity,
};
use crate::company_os::{db_err, http_api::VerifiedMutationAdmission, no_db};
use crate::console::ConsoleState;
use axum::{
    extract::{rejection::JsonRejection, Extension, Path, State},
    http::{HeaderMap, StatusCode},
    routing::{get, post},
    Json, Router,
};
use serde::Deserialize;
use serde_json::{json, Value};
use sqlx::types::Json as SqlxJson;
use uuid::Uuid;

pub(super) fn router() -> Router<ConsoleState> {
    Router::new()
        .route(
            "/api/company/companies/:company_id/governed-analytics/certifications",
            post(create_certificate),
        )
        .route(
            "/api/company/companies/:company_id/governed-analytics/certifications/:certificate_id/deprecate",
            post(deprecate_certificate),
        )
        .route(
            "/api/company/companies/:company_id/governed-analytics/queries/:query_key/versions/:query_version/contract",
            get(get_contract),
        )
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct CreateCertificateBody {
    query_key: String,
    query_version: i32,
    parameters: Value,
    reconciliation: ReconciliationRef,
    note: String,
    acknowledge_asserted_evidence: bool,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct DeprecateBody {
    note: String,
}

fn checked_note(note: &str) -> Result<&str, HttpError> {
    let note = note.trim();
    if note.is_empty() || note.len() > 4000 || note.contains('\0') {
        return Err(policy::refusal(
            "certification_note_required",
            StatusCode::BAD_REQUEST,
            "certification note must contain 1–4000 UTF-8 bytes without NUL",
        ));
    }
    Ok(note)
}

async fn create_certificate(
    State(state): State<ConsoleState>,
    Path(company_id): Path<Uuid>,
    headers: HeaderMap,
    Extension(admission): Extension<VerifiedMutationAdmission>,
    body: Result<Json<CreateCertificateBody>, JsonRejection>,
) -> Result<(StatusCode, Json<Value>), HttpError> {
    let result = create_inner(&state, company_id, &headers, &admission, body).await;
    record_refusal(
        &state,
        company_id,
        &admission.actor,
        "certification",
        &result,
    )
    .await;
    result
}

async fn create_inner(
    state: &ConsoleState,
    company_id: Uuid,
    headers: &HeaderMap,
    admission: &VerifiedMutationAdmission,
    body: Result<Json<CreateCertificateBody>, JsonRejection>,
) -> Result<(StatusCode, Json<Value>), HttpError> {
    let Json(body) = body.map_err(|_| {
        policy::refusal(
            "invalid_certification_request",
            StatusCode::BAD_REQUEST,
            "a strict query-instance certification request is required",
        )
    })?;
    let note = checked_note(&body.note)?;
    if body.query_key.trim().is_empty() || body.query_version <= 0 {
        return Err(policy::refusal(
            "invalid_query_version",
            StatusCode::BAD_REQUEST,
            "an exact query key and positive version are required",
        ));
    }
    let pool = state.company_db.as_ref().ok_or_else(no_db)?;
    let (mut tx, actor, governance) = compiled::compiled_mutation_tx(
        pool,
        company_id,
        headers,
        admission,
        crate::company_os::http_api::HUMAN_APPROVAL_SCOPE,
    )
    .await?;
    let definition = load_query_version(
        &mut tx,
        company_id,
        body.query_key.trim(),
        body.query_version,
        true,
    )
    .await?;
    validate_definition_integrity(&definition)?;
    crate::company_os::governed_analytics::validate_parameter_contract(
        &definition,
        &body.parameters,
    )?;
    let request = compiled::execution_request(&mut tx, &definition, &body.parameters, company_id)
        .await?
        .ok_or_else(|| {
            policy::refusal(
                "certified_compiled_query_required",
                StatusCode::FORBIDDEN,
                "query-instance certification requires a current compiled semantic contract",
            )
        })?;
    let meaning = current_meaning_tx(&mut tx, company_id, &definition).await?;
    let data_use = policy::admit_tx(&mut tx, company_id, &request).await?;
    let reconciliation = resolved_reconciliation_tx(
        &mut tx,
        company_id,
        &request,
        &definition,
        &body.reconciliation,
        body.acknowledge_asserted_evidence,
    )
    .await?;
    let parameters_digest = digest_json(&body.parameters);
    let certificate_id: Option<Uuid> = sqlx::query_scalar(
        r#"INSERT INTO company_analytics_query_certifications
               (company_id,query_version_id,approval_event_id,approval_sequence,
                source_snapshot_id,reconciliation_case_key,reconciliation_sequence,
                model_digest,parameters_digest,expected,source_evidence_state,
                acknowledged_asserted_evidence,certified_by,governance,note)
           VALUES($1,$2,$3,$4,$5,$6,$7,$8,$9,$10,$11,$12,$13,$14,$15)
           ON CONFLICT(company_id,query_version_id,parameters_digest,
                       reconciliation_case_key,reconciliation_sequence) DO NOTHING
           RETURNING id"#,
    )
    .bind(company_id)
    .bind(definition.version_id)
    .bind(meaning.approval_event_id)
    .bind(meaning.approval_sequence)
    .bind(reconciliation.source_snapshot_id)
    .bind(&body.reconciliation.case_key)
    .bind(body.reconciliation.sequence)
    .bind(&meaning.model_digest)
    .bind(&parameters_digest)
    .bind(SqlxJson(json!(reconciliation.expected)))
    .bind(&reconciliation.source_evidence_state)
    .bind(body.acknowledge_asserted_evidence)
    .bind(&actor)
    .bind(SqlxJson(governance.clone()))
    .bind(note)
    .fetch_optional(&mut *tx)
    .await
    .map_err(|error| db_err("analytics query-instance certification", error))?;
    let certificate_id = certificate_id.ok_or_else(|| {
        policy::refusal(
            "query_certification_already_exists",
            StatusCode::CONFLICT,
            "this query, parameter set and reconciliation already has a certificate; deprecation never revives it",
        )
    })?;
    let mut context = json!({
        "certificate_id": certificate_id,
        "model_digest": meaning.model_digest,
        "parameters_digest": parameters_digest,
        "source_snapshot_id": reconciliation.source_snapshot_id,
        "source_evidence_state": reconciliation.source_evidence_state,
        "acknowledged_asserted_evidence": body.acknowledge_asserted_evidence,
        "source_captured_at": reconciliation.source_captured_at,
        "reconciliation": body.reconciliation,
        "certified_by": actor,
        "meaning_certification": meaning,
        "data_use": data_use
    });
    let integrity = request.integrity_context_tx(&mut tx).await?;
    if !integrity.is_null() {
        context["source_integrity"] = integrity;
    }
    let receipt_id = crate::company_os::tool_catalog::record_governed_receipt_returning_id_tx(
        &mut tx,
        company_id,
        &actor,
        "analytics_query_instance_certified",
        "analytics_query_certificate",
        &certificate_id.to_string(),
        json!({"context": context, "note": note}),
        &governance,
    )
    .await?;
    tx.commit()
        .await
        .map_err(|error| db_err("analytics certification commit", error))?;
    Ok((
        StatusCode::CREATED,
        Json(json!({
            "status": "certified", "certificate_id": certificate_id,
            "receipt_id": receipt_id, "context": context,
            "claim": if request.has_bound_freshness() {
                "human-attested query-instance reconciliation; retained document byte integrity is verified while extracted business facts remain asserted"
            } else {
                "human-attested query-instance reconciliation; asserted source bytes remain asserted"
            }
        })),
    ))
}

async fn deprecate_certificate(
    State(state): State<ConsoleState>,
    Path((company_id, certificate_id)): Path<(Uuid, Uuid)>,
    headers: HeaderMap,
    Extension(admission): Extension<VerifiedMutationAdmission>,
    body: Result<Json<DeprecateBody>, JsonRejection>,
) -> Result<(StatusCode, Json<Value>), HttpError> {
    let result = deprecate_inner(
        &state,
        company_id,
        certificate_id,
        &headers,
        &admission,
        body,
    )
    .await;
    record_refusal(
        &state,
        company_id,
        &admission.actor,
        "certificate_deprecation",
        &result,
    )
    .await;
    result
}

async fn deprecate_inner(
    state: &ConsoleState,
    company_id: Uuid,
    certificate_id: Uuid,
    headers: &HeaderMap,
    admission: &VerifiedMutationAdmission,
    body: Result<Json<DeprecateBody>, JsonRejection>,
) -> Result<(StatusCode, Json<Value>), HttpError> {
    let Json(body) = body.map_err(|_| {
        policy::refusal(
            "invalid_certification_request",
            StatusCode::BAD_REQUEST,
            "a deprecation note is required",
        )
    })?;
    let note = checked_note(&body.note)?;
    let pool = state.company_db.as_ref().ok_or_else(no_db)?;
    let (mut tx, actor, governance) = compiled::compiled_mutation_tx(
        pool,
        company_id,
        headers,
        admission,
        crate::company_os::http_api::HUMAN_APPROVAL_SCOPE,
    )
    .await?;
    // Do not require a current compiler, data policy or approval here: withdrawing
    // a certificate must remain possible after any of those were withdrawn.
    let exists: bool = sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM company_analytics_query_certifications WHERE company_id=$1 AND id=$2)",
    )
    .bind(company_id)
    .bind(certificate_id)
    .fetch_one(&mut *tx)
    .await
    .map_err(|error| db_err("analytics certificate deprecation lookup", error))?;
    if !exists {
        return Err(policy::refusal(
            "query_certification_not_found",
            StatusCode::NOT_FOUND,
            "query-instance certificate not found in the admitted company",
        ));
    }
    let revocation_id: Option<Uuid> = sqlx::query_scalar(
        r#"INSERT INTO company_analytics_query_certification_revocations
               (company_id,certificate_id,revoked_by,governance,note)
           VALUES($1,$2,$3,$4,$5) ON CONFLICT(company_id,certificate_id) DO NOTHING
           RETURNING id"#,
    )
    .bind(company_id)
    .bind(certificate_id)
    .bind(&actor)
    .bind(SqlxJson(governance.clone()))
    .bind(note)
    .fetch_optional(&mut *tx)
    .await
    .map_err(|error| db_err("analytics certificate deprecation", error))?;
    let revocation_id = revocation_id.ok_or_else(|| {
        policy::refusal(
            "query_certification_deprecated",
            StatusCode::CONFLICT,
            "query-instance certificate is already deprecated",
        )
    })?;
    let receipt_id = crate::company_os::tool_catalog::record_governed_receipt_returning_id_tx(
        &mut tx,
        company_id,
        &actor,
        "analytics_query_certificate_deprecated",
        "analytics_query_certificate",
        &certificate_id.to_string(),
        json!({"revocation_id": revocation_id, "note": note}),
        &governance,
    )
    .await?;
    tx.commit()
        .await
        .map_err(|error| db_err("analytics certificate deprecation commit", error))?;
    Ok((
        StatusCode::OK,
        Json(json!({
            "status": "deprecated", "certificate_id": certificate_id,
            "revocation_id": revocation_id, "receipt_id": receipt_id
        })),
    ))
}

async fn get_contract(
    State(state): State<ConsoleState>,
    Path((company_id, key, version)): Path<(Uuid, String, String)>,
    headers: HeaderMap,
) -> Result<(StatusCode, Json<Value>), HttpError> {
    let mut actor = "unauthenticated".to_string();
    let result = get_contract_inner(&state, company_id, &key, &version, &headers, &mut actor).await;
    record_refusal(&state, company_id, &actor, "semantic_contract", &result).await;
    result
}

async fn get_contract_inner(
    state: &ConsoleState,
    company_id: Uuid,
    key: &str,
    version: &str,
    headers: &HeaderMap,
    actor: &mut String,
) -> Result<(StatusCode, Json<Value>), HttpError> {
    let version = version
        .parse::<i32>()
        .ok()
        .filter(|version| *version > 0)
        .ok_or_else(|| {
            policy::refusal(
                "invalid_query_version",
                StatusCode::BAD_REQUEST,
                "a positive query version is required",
            )
        })?;
    let pool = state.company_db_read_only.as_ref().ok_or_else(no_db)?;
    let mut tx = crate::company_os::governed_analytics::begin_bounded_read_only_transaction(
        pool, company_id,
    )
    .await
    .map_err(|error| db_err("semantic contract read", error))?;
    let (principal, governance) =
        crate::company_os::tool_catalog::require_governed_principal_read_only_tx(
            &mut tx,
            company_id,
            headers,
            crate::company_os::work_package_governance::SCOPE_TOOLS,
        )
        .await?;
    *actor = principal;
    let definition = load_query_version(&mut tx, company_id, key, version, false).await?;
    validate_definition_integrity(&definition)?;
    let contract = domain::contract(&definition.validation_policy.0)?;
    let data_use = policy::admit_tx(&mut tx, company_id, &contract.request).await?;
    let candidate = contract.request.compile_tx(&mut tx).await?;
    compiled::execution_request(&mut tx, &definition, &candidate.parameters, company_id)
        .await?
        .ok_or_else(|| {
            policy::refusal(
                "certified_compiled_query_required",
                StatusCode::FORBIDDEN,
                "a compiled semantic contract is required",
            )
        })?;
    let lifecycle: String = sqlx::query_scalar(
        "SELECT status FROM company_analytics_query_approval_events WHERE company_id=$1 AND id=$2",
    )
    .bind(company_id)
    .bind(definition.approval_event_id)
    .fetch_one(&mut *tx)
    .await
    .map_err(|error| db_err("semantic contract lifecycle", error))?;
    let meaning = if lifecycle == "approved" {
        match current_meaning_tx(&mut tx, company_id, &definition).await {
            Ok(certification) => Some(certification),
            Err((status, _)) if status.is_client_error() => None,
            Err(error) => return Err(error),
        }
    } else {
        None
    };
    let meaning_status = if meaning.is_some() {
        "human_attested"
    } else {
        "uncertified"
    };
    tx.commit()
        .await
        .map_err(|error| db_err("semantic contract read commit", error))?;
    // Deliberately return only semantic/authority metadata. No certificate lookup,
    // expected measurement set, precomputed answer or reconciliation gold rows.
    Ok((
        StatusCode::OK,
        Json(json!({
            "query_key": definition.query_key, "query_version": definition.query_version,
            "status": lifecycle, "meaning_status": meaning_status,
            "model_digest": contract.model_digest, "semantic_manifest": contract.semantic_manifest,
            "meaning_certification": meaning,
            "parameter_order": definition.parameter_order.0,
            "parameter_schema": definition.parameter_schema.0,
            "result_schema": definition.result_schema.0,
            "units": definition.units.0,
            "execution": {"required_limit":contract.required_execution_limit,"query_instance_certificate_required":true},
            "permission_context": {"principal": actor.as_str(), "authority": governance, "data_use":data_use}
        })),
    ))
}
