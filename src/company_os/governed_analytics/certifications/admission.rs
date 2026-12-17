//! Admission for a query-instance certificate; expected rows never enter public responses.

use super::{
    current_meaning_tx, resolved_reconciliation_tx, CertificationAdmission, HttpError,
    ReconciliationRef,
};
use crate::company_os::governed_analytics::{digest_json, domain, policy, ApprovedQueryDefinition};
use axum::http::StatusCode;
use serde_json::{json, Value};
use sqlx::{types::Json as SqlxJson, FromRow, Postgres, Transaction};
use uuid::Uuid;

#[derive(Debug, FromRow)]
struct Certificate {
    id: Uuid,
    query_version_id: Uuid,
    approval_event_id: Uuid,
    approval_sequence: i32,
    source_snapshot_id: Uuid,
    reconciliation_case_key: String,
    reconciliation_sequence: i64,
    model_digest: String,
    parameters_digest: String,
    expected: SqlxJson<Value>,
    source_evidence_state: String,
    acknowledged_asserted_evidence: bool,
    certified_by: String,
    deprecated: bool,
}

pub(super) async fn admit_tx(
    tx: &mut Transaction<'_, Postgres>,
    company_id: Uuid,
    definition: &ApprovedQueryDefinition,
    parameters: &Value,
    certificate_id: Option<Uuid>,
    request: &domain::DomainRequest,
) -> Result<CertificationAdmission, HttpError> {
    let id = certificate_id.ok_or_else(|| {
        policy::refusal(
            "query_certification_required",
            StatusCode::FORBIDDEN,
            "a current query-instance certificate is required for compiled execution",
        )
    })?;
    let meaning = current_meaning_tx(tx, company_id, definition).await?;
    let data_use = policy::admit_tx(tx, company_id, request).await?;
    let certificate: Certificate = sqlx::query_as(
        r#"SELECT c.id,c.query_version_id,c.approval_event_id,c.approval_sequence,
                  c.source_snapshot_id,c.reconciliation_case_key,c.reconciliation_sequence,
                  c.model_digest,c.parameters_digest,c.expected,c.source_evidence_state,
                  c.acknowledged_asserted_evidence,c.certified_by,
                  EXISTS(SELECT 1 FROM company_analytics_query_certification_revocations r
                          WHERE r.company_id=c.company_id AND r.certificate_id=c.id) AS deprecated
             FROM company_analytics_query_certifications c
            WHERE c.company_id=$1 AND c.id=$2"#,
    )
    .bind(company_id)
    .bind(id)
    .fetch_optional(&mut **tx)
    .await
    .map_err(|error| crate::company_os::db_err("analytics certificate read", error))?
    .ok_or_else(|| {
        policy::refusal(
            "query_certification_not_found",
            StatusCode::NOT_FOUND,
            "query-instance certificate not found in the admitted company",
        )
    })?;
    if certificate.deprecated {
        return Err(policy::refusal(
            "query_certification_deprecated",
            StatusCode::FORBIDDEN,
            "query-instance certificate has been deprecated and cannot be reused",
        ));
    }
    if certificate.query_version_id != definition.version_id
        || certificate.approval_event_id != meaning.approval_event_id
        || certificate.approval_sequence != meaning.approval_sequence
        || certificate.model_digest != meaning.model_digest
        || certificate.parameters_digest != digest_json(parameters)
    {
        return Err(policy::refusal(
            "query_certification_binding_mismatch",
            StatusCode::CONFLICT,
            "certificate does not bind the current approved model and exact query parameters",
        ));
    }
    let reference = ReconciliationRef {
        case_key: certificate.reconciliation_case_key.clone(),
        sequence: certificate.reconciliation_sequence,
    };
    let reconciliation = resolved_reconciliation_tx(
        tx,
        company_id,
        request,
        definition,
        &reference,
        certificate.acknowledged_asserted_evidence,
    )
    .await?;
    if reconciliation.source_snapshot_id != certificate.source_snapshot_id
        || reconciliation.source_evidence_state != certificate.source_evidence_state
    {
        return Err(policy::refusal(
            "query_certification_binding_mismatch",
            StatusCode::CONFLICT,
            "certificate source snapshot or evidence state no longer matches its reconciliation",
        ));
    }
    let expected = request
        .validate_measurement_set_tx(tx, certificate.expected.0)
        .await
        .map_err(|_| {
            policy::refusal(
                "query_certification_binding_mismatch",
                StatusCode::CONFLICT,
                "stored certificate measurements do not bind this calculation and evidence",
            )
        })?;
    if expected["rows"] != reconciliation.expected["rows"] {
        return Err(policy::refusal(
            "query_certification_binding_mismatch",
            StatusCode::CONFLICT,
            "stored certificate measurements differ from the current resolved reconciliation",
        ));
    }
    let expected_rows = expected["rows"].as_array().cloned().ok_or_else(|| {
        policy::refusal(
            "query_certification_binding_mismatch",
            StatusCode::CONFLICT,
            "stored certificate measurements lack complete typed rows",
        )
    })?;
    let mut permission_context = json!({
        "data_use": data_use,
        "meaning_certification": meaning,
        "query_instance_certification": {
            "certificate_id": certificate.id,
            "status": "certified",
            "model_digest": certificate.model_digest,
            "parameters_digest": certificate.parameters_digest,
            "source_snapshot_id": certificate.source_snapshot_id,
            "source_evidence_state": certificate.source_evidence_state,
            "acknowledged_asserted_evidence": certificate.acknowledged_asserted_evidence,
            "reconciliation": reference,
            "certified_by": certificate.certified_by
        }
    });
    let integrity = request.integrity_context_tx(tx).await?;
    if !integrity.is_null() {
        permission_context["query_instance_certification"]["source_integrity"] = integrity;
    }
    Ok(CertificationAdmission {
        certificate_id: certificate.id,
        expected: expected_rows,
        permission_context,
    })
}

pub(super) fn compare_rows(
    admission: &CertificationAdmission,
    request: &domain::DomainRequest,
    rows: &[Value],
) -> Result<(), HttpError> {
    let actual = request.normalize_rows(rows).map_err(|_| {
        policy::refusal(
            "query_measurements_invalid",
            StatusCode::UNPROCESSABLE_ENTITY,
            "computed measurements do not satisfy the pinned typed result contract",
        )
    })?;
    if actual != admission.expected {
        return Err(policy::refusal(
            "authoritative_result_mismatch",
            StatusCode::UNPROCESSABLE_ENTITY,
            "computed measurements differ from the authoritative query-instance reconciliation",
        ));
    }
    Ok(())
}
