//! Canonical publication receipts with current identity, policy and certificate revalidation.

use super::{
    api_error, certifications, compiled, digest_bytes, digest_json, load_approved_query, policy,
    ApprovedQueryDefinition, ValidationOutcome,
};
use crate::company_os::{db_err, no_db};
use crate::console::ConsoleState;
use axum::{
    http::{HeaderMap, StatusCode},
    Json,
};
use serde_json::Value;
use sqlx::types::Json as SqlxJson;
use uuid::Uuid;

#[allow(clippy::too_many_arguments)]
pub(super) async fn record_execution_receipt(
    state: &ConsoleState,
    company_id: Uuid,
    headers: &HeaderMap,
    admission: &crate::company_os::http_api::VerifiedMutationAdmission,
    principal: &str,
    permission_context: &Value,
    definition: &ApprovedQueryDefinition,
    request_id: Uuid,
    trace_id: Option<Uuid>,
    certificate_id: Option<Uuid>,
    parameters: &Value,
    data_snapshot: &str,
    rows: &[Value],
    validation: &ValidationOutcome,
) -> Result<Uuid, (StatusCode, Json<Value>)> {
    let Some(ref pool) = state.company_db else {
        return Err(no_db());
    };
    let mut tx = company_os_core::database::begin_tenant_transaction(pool, company_id)
        .await
        .map_err(|error| db_err("begin analytics receipt transaction", error))?;
    crate::company_os::http_api::lock_mutation_authority_tx(
        &mut tx,
        company_id,
        crate::company_os::work_package_governance::SCOPE_TOOLS,
    )
    .await?;
    let (current_principal, mut current_permissions) =
        crate::company_os::http_api::revalidate_mutation_admission_tx(
            &mut tx,
            headers,
            admission,
            crate::company_os::work_package_governance::SCOPE_TOOLS,
        )
        .await?;
    if let Some(request) =
        compiled::execution_request(&mut tx, definition, parameters, company_id).await?
    {
        let current = load_approved_query(
            &mut tx,
            company_id,
            &definition.query_key,
            definition.query_version,
        )
        .await?;
        if current.approval_event_id != definition.approval_event_id {
            return Err(policy::refusal(
                "analytics_approval_changed",
                StatusCode::CONFLICT,
                "approval changed during execution; result was not published",
            ));
        }
        let certification = certifications::admit_tx(
            &mut tx,
            company_id,
            &current,
            parameters,
            certificate_id,
            &request,
        )
        .await?;
        certification.bind_permissions(&mut current_permissions);
    }
    if current_principal != principal
        || digest_json(&current_permissions) != digest_json(permission_context)
    {
        return Err(api_error(
            StatusCode::CONFLICT,
            "permissions changed during analytics execution; result was not published",
        ));
    }

    let result = Value::Array(rows.to_vec());
    let receipt_id: Uuid = sqlx::query_scalar(
        r#"INSERT INTO company_analytics_query_execution_receipts
               (company_id, request_id, principal, permission_context, permission_digest,
                query_definition_id, query_version_id, approval_event_id, approval_sequence,
                query_key, query_version, sql_digest,
                bound_parameters, parameters_digest, data_snapshot, data_snapshot_digest,
                result, result_digest, validation_state, quality_state, warnings, trace_id, certificate_id)
           VALUES ($1,$2,$3,$4,$5,$6,$7,$8,$9,$10,$11,$12,$13,$14,$15,$16,$17,$18,$19,$20,$21,$22,$23)
           ON CONFLICT (company_id, request_id) DO NOTHING
           RETURNING id"#,
    )
    .bind(company_id)
    .bind(request_id)
    .bind(principal)
    .bind(SqlxJson(permission_context.clone()))
    .bind(digest_json(permission_context))
    .bind(definition.definition_id)
    .bind(definition.version_id)
    .bind(definition.approval_event_id)
    .bind(definition.approval_sequence)
    .bind(&definition.query_key)
    .bind(definition.query_version)
    .bind(&definition.sql_digest)
    .bind(SqlxJson(parameters.clone()))
    .bind(digest_json(parameters))
    .bind(data_snapshot)
    .bind(digest_bytes(data_snapshot.as_bytes()))
    .bind(SqlxJson(result.clone()))
    .bind(digest_json(&result))
    .bind(SqlxJson(validation.validation_state.clone()))
    .bind(SqlxJson(validation.quality_state.clone()))
    .bind(SqlxJson(validation.warnings.clone()))
    .bind(trace_id)
    .bind(certificate_id)
    .fetch_optional(&mut *tx)
    .await
    .map_err(|error| db_err("insert analytics execution receipt", error))?
    .ok_or_else(|| {
        api_error(
            StatusCode::CONFLICT,
            "analytics request_id already has a canonical receipt",
        )
    })?;
    tx.commit()
        .await
        .map_err(|error| db_err("commit analytics execution receipt", error))?;
    Ok(receipt_id)
}
