//! Positive human-membership decisions for approval families without a
//! dedicated effect-specific decision route.

use axum::{
    extract::{Extension, Path, State},
    http::{HeaderMap, StatusCode},
    routing::post,
    Json, Router,
};
use serde::Deserialize;
use serde_json::{json, Value};
use sqlx::Row;
use uuid::Uuid;

use crate::console::ConsoleState;

fn error(status: StatusCode, code: &str, message: impl Into<String>) -> (StatusCode, Json<Value>) {
    (status, Json(json!({"error":code,"message":message.into()})))
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct ApprovalDecisionBody {
    decision: String,
    #[serde(default)]
    reason: Option<String>,
}

/// Effect class of resilience policy activation; activation re-derives the
/// required authority from it (see `company_resilience::commands`).
pub(crate) const RESILIENCE_EFFECT_CLASS: &str = "identity_or_permission_change";

/// Roll back the decision transaction, then append the refusal receipt.
async fn refuse(
    state: &ConsoleState,
    tx: sqlx::Transaction<'_, sqlx::Postgres>,
    company_id: Uuid,
    actor: &str,
    approval_id: Uuid,
    refusal: (StatusCode, Json<Value>),
) -> (StatusCode, Json<Value>) {
    drop(tx);
    super::http_worker::record_governance_refusal(
        state,
        company_id,
        actor,
        "company_approval_decision_refused",
        "company_approval_request",
        approval_id.to_string(),
        refusal.0,
        &refusal.1 .0,
    )
    .await;
    refusal
}

pub(crate) fn router() -> Router<ConsoleState> {
    Router::new().route(
        "/api/company/companies/:company_id/approval-requests/:approval_id/decision",
        post(decide_company_approval),
    )
}

/// Decisions for resilience-policy activation take an owner or admin human
/// (the `identity_or_permission_change` effect class). Other approval families
/// keep their own decision route and effect-specific contract.
async fn decide_company_approval(
    State(state): State<ConsoleState>,
    Path((company_id, approval_id)): Path<(Uuid, Uuid)>,
    headers: HeaderMap,
    Extension(admission): Extension<super::http_api::VerifiedMutationAdmission>,
    Json(body): Json<ApprovalDecisionBody>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let decision = body.decision.trim().to_ascii_lowercase();
    if !matches!(decision.as_str(), "approve" | "reject") {
        return Err(error(
            StatusCode::BAD_REQUEST,
            "company_approval_decision_invalid",
            "decision must be approve or reject",
        ));
    }
    if body
        .reason
        .as_deref()
        .is_some_and(|reason| reason.len() > 1_024 || reason.chars().any(char::is_control))
    {
        return Err(error(
            StatusCode::BAD_REQUEST,
            "company_approval_reason_invalid",
            "reason must contain at most 1024 safe characters",
        ));
    }
    admission.require_company(company_id)?;
    let pool = state.company_db.as_ref().ok_or_else(super::no_db)?;
    let mut tx = company_os_core::database::begin_tenant_transaction(pool, company_id)
        .await
        .map_err(|db_error| {
            error(
                StatusCode::INTERNAL_SERVER_ERROR,
                "company_approval_transaction_failed",
                db_error.to_string(),
            )
        })?;
    super::http_api::lock_mutation_authority_tx(
        &mut tx,
        company_id,
        super::http_api::HUMAN_APPROVAL_SCOPE,
    )
    .await?;
    let (actor, governance) = super::http_api::revalidate_mutation_admission_tx(
        &mut tx,
        &headers,
        &admission,
        super::http_api::HUMAN_APPROVAL_SCOPE,
    )
    .await?;

    let row = sqlx::query(
        r#"SELECT action_type,risk_domain,subject_type,subject_id,
                  requested_by,status,expires_at
             FROM company_approval_requests
            WHERE company_id=$1 AND id=$2
            FOR UPDATE"#,
    )
    .bind(company_id)
    .bind(approval_id)
    .fetch_optional(&mut *tx)
    .await
    .map_err(|error_value| {
        error(
            StatusCode::INTERNAL_SERVER_ERROR,
            "company_approval_lookup_failed",
            error_value.to_string(),
        )
    })?
    .ok_or_else(|| {
        error(
            StatusCode::NOT_FOUND,
            "company_approval_not_found",
            "approval request not found",
        )
    })?;
    let action_type: String = row.get("action_type");
    let risk_domain: String = row.get("risk_domain");
    let subject_type: String = row.get("subject_type");
    let subject_id: String = row.get("subject_id");
    let requested_by: Option<String> = row.get("requested_by");
    let status: String = row.get("status");
    let expires_at: Option<chrono::DateTime<chrono::Utc>> = row.get("expires_at");

    if risk_domain != "resilience"
        || subject_type != "company"
        || subject_id != company_id.to_string()
        || !matches!(
            action_type.as_str(),
            "activate_overshoot_detector_policy" | "activate_resilience_response_policy"
        )
    {
        return Err(error(
            StatusCode::FORBIDDEN,
            "company_approval_family_not_supported",
            "this approval family has no generic decision route",
        ));
    }
    if status != "pending" {
        return Err(error(
            StatusCode::CONFLICT,
            "company_approval_not_pending",
            format!("approval request is already {status}"),
        ));
    }
    if expires_at.is_some_and(|expires_at| expires_at <= chrono::Utc::now()) {
        sqlx::query(
            r#"UPDATE company_approval_requests
               SET status='expired',updated_at=clock_timestamp()
               WHERE company_id=$1 AND id=$2 AND status='pending'"#,
        )
        .bind(company_id)
        .bind(approval_id)
        .execute(&mut *tx)
        .await
        .map_err(|error_value| {
            error(
                StatusCode::INTERNAL_SERVER_ERROR,
                "company_approval_expire_failed",
                error_value.to_string(),
            )
        })?;
        tx.commit().await.map_err(|error_value| {
            error(
                StatusCode::INTERNAL_SERVER_ERROR,
                "company_approval_commit_failed",
                error_value.to_string(),
            )
        })?;
        return Err(error(
            StatusCode::CONFLICT,
            "company_approval_expired",
            "approval request expired before a decision",
        ));
    }
    if requested_by
        .as_deref()
        .is_some_and(|requester| requester.trim().eq_ignore_ascii_case(actor.trim()))
    {
        let refusal = error(
            StatusCode::FORBIDDEN,
            "company_approval_separation_required",
            "the requesting principal cannot decide its own approval",
        );
        return Err(refuse(&state, tx, company_id, &actor, approval_id, refusal).await);
    }
    let Some(human_authority) = super::tool_call_approvals::active_human_decider_authority_tx(
        &mut tx,
        company_id,
        &actor,
        &governance,
    )
    .await
    .map_err(|error_value| {
        error(
            StatusCode::INTERNAL_SERVER_ERROR,
            "company_approval_human_membership_lookup_failed",
            error_value.to_string(),
        )
    })?
    else {
        return Err(super::tool_call_approvals::human_membership_required());
    };
    // These exact activation actions are policy/authority changes. Derive the
    // class from the server-owned action type instead of trusting payload data.
    let effect_class = RESILIENCE_EFFECT_CLASS;
    let required_authority =
        super::agent_oversight::required_authority_for_effect_class(effect_class);
    if let Some(refusal) = super::agent_oversight::effect_authority_refusal(
        effect_class,
        &human_authority.role,
        "deciding a resilience policy approval",
    ) {
        return Err(refuse(&state, tx, company_id, &actor, approval_id, refusal).await);
    }

    sqlx::query(
        r#"UPDATE company_approval_requests
           SET status=$3,decided_by=$4,decided_at=clock_timestamp(),
               updated_at=clock_timestamp()
           WHERE company_id=$1 AND id=$2 AND status='pending'"#,
    )
    .bind(company_id)
    .bind(approval_id)
    .bind(if decision == "approve" {
        "approved"
    } else {
        "rejected"
    })
    .bind(&actor)
    .execute(&mut *tx)
    .await
    .map_err(|error_value| {
        error(
            StatusCode::INTERNAL_SERVER_ERROR,
            "company_approval_decide_failed",
            error_value.to_string(),
        )
    })?;
    let receipt = json!({
        "schema":"hsm.company_os.company_approval_decision.v1",
        "approval_request_id":approval_id,
        "action_type":action_type,
        "decision":decision,
        "effect_class":effect_class,
        "required_authority":required_authority,
        "requested_by":requested_by,
        "decided_by":actor,
        "reason":body.reason.as_deref().map(super::work_package_governance::redact_text),
        "human_authority":{
            "principal_token_id":human_authority.token_id,
            "membership_id":human_authority.membership_id,
            "human_identity_id":human_authority.human_identity_id,
            "role":human_authority.role,
        },
    });
    super::tool_catalog::record_governed_receipt_tx(
        &mut tx,
        company_id,
        &actor,
        "company_approval_decision",
        "company_approval_request",
        &approval_id.to_string(),
        receipt,
        &governance,
    )
    .await?;
    tx.commit().await.map_err(|error_value| {
        error(
            StatusCode::INTERNAL_SERVER_ERROR,
            "company_approval_commit_failed",
            error_value.to_string(),
        )
    })?;
    Ok(Json(json!({
        "approval_request_id":approval_id,
        "action_type":action_type,
        "status":if decision == "approve" { "approved" } else { "rejected" },
        "decided_by":actor,
        "required_authority":required_authority,
    })))
}
