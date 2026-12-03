//! Secret-free online binding of a Pi Durable wake to its admitted agent/run.
use super::*;
use axum::extract::Query;

#[derive(serde::Deserialize)]
pub(super) struct IdentityQuery {
    purpose: Option<String>,
}

pub(super) async fn identity(
    State(state): State<ConsoleState>,
    Path((company_id, run_id)): Path<(Uuid, Uuid)>,
    Query(query): Query<IdentityQuery>,
    headers: HeaderMap,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let result_only = match query.purpose.as_deref() {
        None | Some("execution") => false,
        Some("result") => true,
        _ => {
            return Err(error(
                StatusCode::BAD_REQUEST,
                "pi_durable_identity_purpose_invalid",
                "purpose must be execution or result",
            ))
        }
    };
    let pool = state.company_db.as_ref().ok_or_else(super::super::no_db)?;
    let mut tx = company_os_core::database::begin_tenant_transaction(pool, company_id)
        .await
        .map_err(|e| super::super::db_err("Pi Durable identity transaction", e))?;
    super::super::http_api::lock_mutation_authority_tx(
        &mut tx,
        company_id,
        super::super::work_package_governance::SCOPE_TASKS,
    )
    .await?;
    let actor =
        super::super::http_ops::require_company_read_principal_tx(&mut tx, company_id, &headers)
            .await?;
    let field = |name: &str| {
        headers
            .get(name)
            .and_then(|v| v.to_str().ok())
            .map(str::trim)
            .filter(|v| !v.is_empty())
    };
    let payload = field(RUN_CAPABILITY_GRANT_HEADER).ok_or_else(|| {
        error(
            StatusCode::UNAUTHORIZED,
            "run_capability_http_binding_missing",
            "missing run grant",
        )
    })?;
    let signature = field(RUN_CAPABILITY_SIGNATURE_HEADER).ok_or_else(|| {
        error(
            StatusCode::UNAUTHORIZED,
            "run_capability_http_binding_missing",
            "missing run signature",
        )
    })?;
    let claims =
        validate_live_grant_tx(&mut tx, company_id, run_id, payload, signature, true).await?;
    let token =
        field(super::super::work_package_governance::PRINCIPAL_TOKEN_HEADER).ok_or_else(|| {
            error(
                StatusCode::UNAUTHORIZED,
                "principal_token_required",
                "agent principal token required",
            )
        })?;
    let token_hash = super::super::work_package_governance::hash_principal_token(token);
    let agent_id: Option<Uuid> = sqlx::query_scalar(
        "SELECT principal_id FROM company_principal_tokens WHERE company_id=$1 AND token_hash=$2 AND principal_kind='company_agent'",
    ).bind(company_id).bind(token_hash).fetch_optional(&mut *tx).await
        .map_err(|e| super::super::db_err("Pi Durable principal identity", e))?;
    let row = sqlx::query(
        "SELECT company_agent_id,task_id,cancel_requested_at IS NOT NULL AS cancel_requested FROM agent_runs WHERE company_id=$1 AND id=$2",
    )
    .bind(company_id)
    .bind(run_id)
    .fetch_one(&mut *tx)
    .await
    .map_err(|e| super::super::db_err("Pi Durable run identity", e))?;
    let run_agent_id: Option<Uuid> = row.get("company_agent_id");
    let task_id: Option<Uuid> = row.get("task_id");
    if agent_id.is_none()
        || agent_id != run_agent_id
        || actor != claims.principal
        || task_id.is_none()
        || claims.task_id != task_id
    {
        return Err(error(
            StatusCode::FORBIDDEN,
            "pi_durable_identity_mismatch",
            "run, task, signed principal and authenticated company agent must agree",
        ));
    }
    if !result_only {
        if row.get::<bool, _>("cancel_requested") {
            return Err(error(
                StatusCode::CONFLICT,
                "pi_durable_run_cancelled",
                "cancelled run cannot start or resume inference",
            ));
        }
        if let Some(suspension) =
            super::super::agent_oversight::principal_suspension_tx(&mut tx, company_id, &actor)
                .await
                .map_err(|e| super::super::db_err("Pi Durable oversight", e))?
        {
            return Err(suspension.refusal());
        }
    }
    tx.commit()
        .await
        .map_err(|e| super::super::db_err("Pi Durable identity commit", e))?;
    Ok(Json(
        json!({"verified":true,"company_id":company_id,"run_id":run_id,
        "company_agent_id":run_agent_id,"task_id":task_id,"principal":claims.principal,
        "provider":claims.provider,"model":claims.model}),
    ))
}
