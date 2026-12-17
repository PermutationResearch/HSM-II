//! Separate human attestations for semantic meaning and exact query-instance evidence.
//!
//! Semantic meaning is accepted through the existing immutable query approval event.
//! Instance certificates reuse source snapshots and reconciliation events; asserted
//! evidence never becomes server-verified by a human clicking certify.

mod admission;
mod handlers;

use super::{domain, policy, ApprovedQueryDefinition};
use crate::console::ConsoleState;
use axum::{http::StatusCode, Json, Router};
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sqlx::{types::Json as SqlxJson, FromRow, Postgres, Transaction};
use uuid::Uuid;

type HttpError = (StatusCode, Json<Value>);

/// The human reviewer explicitly attests the displayed, byte-pinned semantic
/// manifest. This is separate from agreeing that one source reconciliation fits.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct MeaningAttestation {
    pub model_digest: String,
    pub definitions_confirmed: bool,
    pub grain_confirmed: bool,
    pub relationships_confirmed: bool,
    pub evidence_requirements_confirmed: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct ReconciliationRef {
    case_key: String,
    sequence: i64,
}

#[derive(Debug, Clone, Serialize)]
struct MeaningCertification {
    approval_event_id: Uuid,
    approval_sequence: i32,
    model_digest: String,
    certified_by: String,
    certified_at: DateTime<Utc>,
}

/// Expected rows stay internal to source comparison, never in an HTTP response.
#[derive(Debug)]
pub(super) struct CertificationAdmission {
    pub(super) certificate_id: Uuid,
    pub(super) expected: Vec<Value>,
    pub(super) permission_context: Value,
}

impl CertificationAdmission {
    /// Bind only public-safe authority evidence; authoritative measurements stay internal.
    pub(super) fn bind_permissions(&self, authority: &mut Value) {
        for key in [
            "data_use",
            "meaning_certification",
            "query_instance_certification",
        ] {
            authority[key] = self.permission_context[key].clone();
        }
    }
}

#[derive(Debug, FromRow)]
struct Approval {
    id: Uuid,
    sequence: i32,
    status: String,
    evidence: SqlxJson<Value>,
    created_by: String,
    created_at: DateTime<Utc>,
}

#[derive(Debug, FromRow)]
struct ReconciliationHead {
    sequence: i64,
    event_kind: String,
    source_snapshot_id: Uuid,
    expected: SqlxJson<Value>,
    observed: SqlxJson<Value>,
}

#[derive(Debug, FromRow)]
struct SourceSnapshot {
    source_id: Uuid,
    captured_at: DateTime<Utc>,
    evidence_state: String,
}

#[derive(Debug)]
struct ResolvedReconciliation {
    source_snapshot_id: Uuid,
    source_captured_at: DateTime<Utc>,
    source_evidence_state: String,
    expected: Value,
}

pub(super) fn router() -> Router<ConsoleState> {
    handlers::router()
}

pub(super) fn validate_meaning_attestation(
    attestation: &MeaningAttestation,
    model_digest: &str,
) -> Result<Value, HttpError> {
    if attestation.model_digest != model_digest
        || !attestation.definitions_confirmed
        || !attestation.grain_confirmed
        || !attestation.relationships_confirmed
        || !attestation.evidence_requirements_confirmed
    {
        return Err(policy::refusal(
            "query_meaning_attestation_invalid",
            StatusCode::CONFLICT,
            "the current semantic manifest, definitions, grain, relationships and evidence requirements must all be reviewed and confirmed",
        ));
    }
    Ok(json!(attestation))
}

pub(super) async fn admit_tx(
    tx: &mut Transaction<'_, Postgres>,
    company_id: Uuid,
    definition: &ApprovedQueryDefinition,
    parameters: &Value,
    certificate_id: Option<Uuid>,
    request: &domain::DomainRequest,
) -> Result<CertificationAdmission, HttpError> {
    admission::admit_tx(
        tx,
        company_id,
        definition,
        parameters,
        certificate_id,
        request,
    )
    .await
}

pub(super) fn compare_rows(
    certification: &CertificationAdmission,
    request: &domain::DomainRequest,
    rows: &[Value],
) -> Result<(), HttpError> {
    admission::compare_rows(certification, request, rows)
}

async fn current_meaning_tx(
    tx: &mut Transaction<'_, Postgres>,
    company_id: Uuid,
    definition: &ApprovedQueryDefinition,
) -> Result<MeaningCertification, HttpError> {
    let approval: Approval = sqlx::query_as(
        r#"SELECT id,sequence,status,evidence,created_by,created_at
             FROM company_analytics_query_approval_events
            WHERE company_id=$1 AND version_id=$2 ORDER BY sequence DESC LIMIT 1"#,
    )
    .bind(company_id)
    .bind(definition.version_id)
    .fetch_optional(&mut **tx)
    .await
    .map_err(|error| crate::company_os::db_err("semantic meaning approval", error))?
    .ok_or_else(|| {
        policy::refusal(
            "query_meaning_attestation_required",
            StatusCode::FORBIDDEN,
            "current human approval of the semantic meaning is required",
        )
    })?;
    if approval.status != "approved"
        || approval.id != definition.approval_event_id
        || approval.sequence != definition.approval_sequence
    {
        return Err(policy::refusal(
            "query_approval_changed",
            StatusCode::CONFLICT,
            "the exact approved query version is no longer current",
        ));
    }
    let attestation: MeaningAttestation = approval
        .evidence
        .0
        .get("meaning_attestation")
        .cloned()
        .and_then(|value| serde_json::from_value(value).ok())
        .ok_or_else(|| {
            policy::refusal(
                "query_meaning_attestation_required",
                StatusCode::FORBIDDEN,
                "the current approval has no explicit human semantic-meaning attestation",
            )
        })?;
    validate_meaning_attestation(
        &attestation,
        &domain::contract(&definition.validation_policy.0)?.model_digest,
    )?;
    Ok(MeaningCertification {
        approval_event_id: approval.id,
        approval_sequence: approval.sequence,
        model_digest: attestation.model_digest,
        certified_by: approval.created_by,
        certified_at: approval.created_at,
    })
}

async fn resolved_reconciliation_tx(
    tx: &mut Transaction<'_, Postgres>,
    company_id: Uuid,
    request: &domain::DomainRequest,
    definition: &ApprovedQueryDefinition,
    reference: &ReconciliationRef,
    acknowledge_asserted_evidence: bool,
) -> Result<ResolvedReconciliation, HttpError> {
    if reference.case_key.trim().is_empty()
        || reference.case_key.len() > 240
        || reference.sequence <= 0
    {
        return Err(policy::refusal(
            "invalid_reconciliation_reference",
            StatusCode::BAD_REQUEST,
            "an exact reconciliation case and positive sequence are required",
        ));
    }
    let head: ReconciliationHead = sqlx::query_as(
        r#"SELECT sequence,event_kind,source_snapshot_id,expected,observed
             FROM company_business_reconciliation_events
            WHERE company_id=$1 AND case_key=$2 ORDER BY sequence DESC LIMIT 1"#,
    )
    .bind(company_id)
    .bind(&reference.case_key)
    .fetch_optional(&mut **tx)
    .await
    .map_err(|error| crate::company_os::db_err("analytics reconciliation head", error))?
    .ok_or_else(|| {
        policy::refusal(
            "reconciliation_not_current",
            StatusCode::CONFLICT,
            "reconciliation reference is not the current case head",
        )
    })?;
    if head.sequence != reference.sequence {
        return Err(policy::refusal(
            "reconciliation_not_current",
            StatusCode::CONFLICT,
            "reconciliation reference is not the current case head",
        ));
    }
    if head.event_kind != "resolved" {
        return Err(policy::refusal(
            "reconciliation_not_resolved",
            StatusCode::CONFLICT,
            "only a current resolved reconciliation can support certification; waived evidence cannot",
        ));
    }
    let snapshot: SourceSnapshot = sqlx::query_as(
        "SELECT source_id,captured_at,evidence_state FROM company_business_source_snapshots WHERE company_id=$1 AND id=$2",
    )
    .bind(company_id)
    .bind(head.source_snapshot_id)
    .fetch_optional(&mut **tx)
    .await
    .map_err(|error| crate::company_os::db_err("analytics certification source snapshot", error))?
    .ok_or_else(|| {
        policy::refusal(
            "source_snapshot_mismatch",
            StatusCode::CONFLICT,
            "reconciliation source snapshot is unavailable in the admitted company",
        )
    })?;
    if snapshot.source_id != request.context().source_id
        || request
            .snapshot_id()
            .is_some_and(|id| id != head.source_snapshot_id)
    {
        return Err(policy::refusal(
            "source_snapshot_mismatch",
            StatusCode::CONFLICT,
            "reconciliation source snapshot does not belong to the compiled source",
        ));
    }
    if snapshot.evidence_state != "asserted" {
        return Err(policy::refusal(
            "source_snapshot_verification_unavailable",
            StatusCode::CONFLICT,
            "server-verified source evidence is reserved until a retained-byte verifier is available; a verification label alone is insufficient",
        ));
    }
    if !acknowledge_asserted_evidence {
        return Err(policy::refusal(
            "asserted_source_evidence_ack_required",
            StatusCode::BAD_REQUEST,
            if request.has_bound_freshness() {
                "a human must acknowledge the asserted business projection; retained-byte integrity does not verify extraction or business meaning"
            } else {
                "a human must acknowledge that source evidence is asserted and is not server-verified"
            },
        ));
    }
    // Bound contracts validate their explicit historical/recent policy while
    // recompiling and loading retained documents, including publication admission.
    // Legacy contracts retain their original fixed snapshot-age requirement.
    if !request.has_bound_freshness() {
        let max_age = definition
            .validation_policy
            .0
            .pointer("/freshness/max_age_seconds")
            .and_then(Value::as_i64)
            .filter(|age| *age >= 0)
            .ok_or_else(|| {
                policy::refusal(
                    "compiled_contract_invalid",
                    StatusCode::CONFLICT,
                    "approved source-evidence freshness bound is missing or invalid",
                )
            })?;
        let now = Utc::now();
        if snapshot.captured_at > now
            || now
                .signed_duration_since(snapshot.captured_at)
                .num_seconds()
                > max_age
        {
            return Err(policy::refusal(
                "source_snapshot_stale",
                StatusCode::UNPROCESSABLE_ENTITY,
                "source snapshot is outside the approved evidence freshness interval",
            ));
        }
    }
    let expected = request
        .validate_measurement_set_tx(tx, head.expected.0)
        .await
        .map_err(|_| invalid_measurements())?;
    let observed = request
        .validate_measurement_set_tx(tx, head.observed.0)
        .await
        .map_err(|_| invalid_measurements())?;
    if expected["rows"] != observed["rows"] {
        return Err(policy::refusal(
            "reconciliation_values_mismatch",
            StatusCode::CONFLICT,
            "resolved expected and observed measurements do not agree for this exact calculation",
        ));
    }
    Ok(ResolvedReconciliation {
        source_snapshot_id: head.source_snapshot_id,
        source_captured_at: snapshot.captured_at,
        source_evidence_state: snapshot.evidence_state,
        expected,
    })
}

fn invalid_measurements() -> HttpError {
    policy::refusal(
        "reconciliation_measurements_invalid",
        StatusCode::CONFLICT,
        "reconciliation requires nonempty typed measurement sets bound to the complete model, query, source evidence and exact parameters",
    )
}
