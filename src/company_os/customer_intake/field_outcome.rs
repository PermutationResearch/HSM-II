use axum::{
    extract::{Extension, Path, State},
    http::{HeaderMap, StatusCode},
    Json,
};
use serde::Deserialize;
use serde_json::{json, Value};
use sqlx::FromRow;
use uuid::Uuid;

use crate::console::ConsoleState;

use super::super::{
    agent_oversight::role_is_owner_or_admin,
    bad_request, db_err,
    http_api::{
        lock_mutation_authority_tx, revalidate_mutation_admission_tx, VerifiedMutationAdmission,
    },
    no_db,
    tool_call_approvals::active_human_decider_authority_tx,
    tool_catalog::record_governed_receipt_returning_id_tx,
    work_package_governance::SCOPE_CUSTOMERS,
};

type ApiError = (StatusCode, Json<Value>);

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct AttestFieldOutcome {
    terminal_receipt_id: Uuid,
    task_state_version: i64,
    check_ref: String,
    evidence_sha256: String,
}

#[derive(FromRow)]
struct FieldCheckTarget {
    source: String,
    source_ref: Option<String>,
    task_id: Uuid,
    run_id: Option<Uuid>,
    receipt_hash: String,
}

fn conflict(code: &str) -> ApiError {
    (StatusCode::CONFLICT, Json(json!({"error": code})))
}

pub(super) async fn attest_field_outcome(
    State(st): State<ConsoleState>,
    Path((company_id, request_id)): Path<(Uuid, Uuid)>,
    Extension(admission): Extension<VerifiedMutationAdmission>,
    headers: HeaderMap,
    Json(body): Json<AttestFieldOutcome>,
) -> Result<Json<Value>, ApiError> {
    let check_ref = body.check_ref.trim();
    if check_ref.is_empty() || check_ref.len() > 256 || check_ref.chars().any(char::is_control) {
        return Err(bad_request(
            "check_ref must be a short reference to the field check",
        ));
    }
    if body.evidence_sha256.len() != 64
        || !body
            .evidence_sha256
            .bytes()
            .all(|byte| matches!(byte, b'0'..=b'9' | b'a'..=b'f'))
    {
        return Err(bad_request(
            "evidence_sha256 must be a lowercase SHA-256 digest",
        ));
    }

    let pool = st.company_db.as_ref().ok_or_else(no_db)?;
    let mut tx = pool
        .begin()
        .await
        .map_err(|e| db_err("field outcome begin", e))?;
    lock_mutation_authority_tx(&mut tx, company_id, SCOPE_CUSTOMERS).await?;
    let (actor, governance) =
        revalidate_mutation_admission_tx(&mut tx, &headers, &admission, SCOPE_CUSTOMERS).await?;
    let reviewer = active_human_decider_authority_tx(&mut tx, company_id, &actor, &governance)
        .await
        .map_err(|e| db_err("field outcome reviewer", e))?
        .filter(|authority| role_is_owner_or_admin(&authority.role))
        .ok_or_else(|| {
            (
                StatusCode::FORBIDDEN,
                Json(json!({"error": "human_owner_or_admin_required"})),
            )
        })?;

    let target = sqlx::query_as::<_, FieldCheckTarget>(
        r#"SELECT request.source, request.source_ref, task.id AS task_id,
                  terminal.run_id, terminal.receipt_hash
             FROM customer_requests request
             JOIN tasks task ON task.company_id=request.company_id AND task.id=request.task_id
             JOIN company_terminal_receipts terminal
               ON terminal.company_id=task.company_id AND terminal.task_id=task.id
              AND terminal.terminal_generation=task.terminal_generation
              AND terminal.terminal_state=task.state
              AND terminal.run_id IS NOT DISTINCT FROM task.terminal_run_id
            WHERE request.company_id=$1 AND request.id=$2 AND request.status='linked'
              AND terminal.id=$3 AND terminal.receipt_kind='terminal_settled' AND task.state='done'
              AND $4=(SELECT max(event.aggregate_version) FROM company_task_state_events event
                       WHERE event.company_id=task.company_id AND event.task_id=task.id)
              AND company_flywheel_verify_terminal_receipt_prefix(terminal.company_id,terminal.sequence)
            FOR UPDATE OF request, task"#,
    )
    .bind(company_id)
    .bind(request_id)
    .bind(body.terminal_receipt_id)
    .bind(body.task_state_version)
    .fetch_optional(&mut *tx)
    .await
    .map_err(|e| db_err("field outcome target", e))?
    .ok_or_else(|| conflict("current_task_result_required"))?;

    let existing = sqlx::query_as::<_, (Uuid, Value)>(
        r#"SELECT id,payload FROM governance_events
            WHERE company_id=$1 AND subject_type='customer_request' AND subject_id=$2
              AND origin='system' AND action='customer_request_field_outcome_attested'
              AND payload->>'terminal_receipt_id'=$3
              AND payload->'task_state_version'=to_jsonb($4::bigint)
            LIMIT 1"#,
    )
    .bind(company_id)
    .bind(request_id.to_string())
    .bind(body.terminal_receipt_id.to_string())
    .bind(body.task_state_version)
    .fetch_optional(&mut *tx)
    .await
    .map_err(|e| db_err("field outcome replay", e))?;
    let reviewer_id = reviewer.membership_id.to_string();
    let receipt_id = if let Some((id, evidence)) = existing {
        if evidence["check_ref"].as_str() != Some(check_ref)
            || evidence["evidence_sha256"].as_str() != Some(body.evidence_sha256.as_str())
            || evidence["reviewer_membership_id"].as_str() != Some(reviewer_id.as_str())
        {
            return Err(conflict("task_result_already_attested"));
        }
        id
    } else {
        record_governed_receipt_returning_id_tx(
            &mut tx,
            company_id,
            &actor,
            "customer_request_field_outcome_attested",
            "customer_request",
            &request_id.to_string(),
            json!({
                "source": target.source,
                "source_ref": target.source_ref,
                "task_id": target.task_id,
                "terminal_run_id": target.run_id,
                "terminal_receipt_id": body.terminal_receipt_id,
                "terminal_receipt_hash": target.receipt_hash,
                "task_state_version": body.task_state_version,
                "check_ref": check_ref,
                "evidence_sha256": body.evidence_sha256,
                "reviewer_membership_id": reviewer.membership_id,
            }),
            &governance,
        )
        .await?
    };
    tx.commit()
        .await
        .map_err(|e| db_err("field outcome commit", e))?;
    Ok(Json(
        json!({ "request_id": request_id, "receipt_id": receipt_id }),
    ))
}
