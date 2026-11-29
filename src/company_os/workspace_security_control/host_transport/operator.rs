use axum::{
    extract::{rejection::JsonRejection, Extension, Path, State},
    http::{HeaderMap, StatusCode},
    Json,
};
use chrono::{DateTime, Utc};
use company_os_core::workspace_security::ObjectId;
use serde::Deserialize;
use serde_json::{json, Value};
use sqlx::{Postgres, Transaction};
use uuid::Uuid;

use super::{refused, ApiError, Config};
use crate::company_os::{db_err, http_ops, no_db, work_package_governance};
use crate::console::ConsoleState;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Issue {
    request_id: ObjectId,
    workspace_id: ObjectId,
    host_id: ObjectId,
    expires_in_seconds: u32,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Revoke {
    credential_id: ObjectId,
}

async fn authorized<'a>(
    state: &'a ConsoleState,
    company: Uuid,
    headers: &HeaderMap,
    admission: &http_ops::VerifiedMutationAdmission,
    config: Config,
) -> Result<(Transaction<'a, Postgres>, String), ApiError> {
    if admission.require_company(company).is_err() {
        return Err(refused(
            state,
            admission.company_id,
            &admission.actor,
            StatusCode::FORBIDDEN,
            "macos_host_company_mismatch",
        )
        .await);
    }
    if !config.enabled {
        return Err(refused(
            state,
            company,
            &admission.actor,
            StatusCode::SERVICE_UNAVAILABLE,
            "macos_host_transport_disabled",
        )
        .await);
    }
    let pool = state.company_db.as_ref().ok_or_else(no_db)?;
    let mut tx = company_os_core::database::begin_tenant_transaction(pool, company)
        .await
        .map_err(|e| db_err("Mac host operator transaction", e))?;
    let decision = async {
        http_ops::lock_mutation_authority_tx(
            &mut tx,
            company,
            work_package_governance::SCOPE_POLICY,
        )
        .await?;
        http_ops::revalidate_mutation_admission_envelope_tx(
            &mut tx,
            headers,
            admission,
            work_package_governance::SCOPE_POLICY,
        )
        .await
    }
    .await;
    let envelope = match decision {
        Ok(v) => v,
        Err((status, Json(body))) => {
            drop(tx);
            let reason = body
                .get("error")
                .and_then(Value::as_str)
                .unwrap_or("macos_host_operator_refused");
            return Err(refused(state, company, &admission.actor, status, reason).await);
        }
    };
    let token_id = envelope
        .governance
        .get("principal_token_id")
        .and_then(Value::as_str)
        .and_then(|value| Uuid::parse_str(value).ok());
    let owner = match token_id {
        Some(id) => {
            http_ops::principal_holds_owner_authority_tx(&mut tx, company, id, &envelope.actor)
                .await
                .map_err(|e| db_err("Mac host operator standing", e))?
        }
        None => false,
    };
    if !owner {
        drop(tx);
        return Err(refused(
            state,
            company,
            &envelope.actor,
            StatusCode::FORBIDDEN,
            "macos_host_owner_admin_required",
        )
        .await);
    }
    Ok((tx, envelope.actor))
}

async fn receipt(
    tx: &mut Transaction<'_, Postgres>,
    company: Uuid,
    actor: &str,
    action: &str,
    id: Uuid,
) -> Result<(), ApiError> {
    sqlx::query("INSERT INTO governance_events(company_id,actor,action,subject_type,subject_id,payload,severity,origin) VALUES($1,$2,$3,'macos_workspace_host',$4,$5,'info','system')")
        .bind(company).bind(actor).bind(action).bind(id.to_string())
        .bind(sqlx::types::Json(json!({"credential_id":id,"runtime_integration":"blocked"})))
        .execute(&mut **tx).await.map_err(|e| db_err("Mac host credential receipt", e))?;
    Ok(())
}

pub(super) async fn issue(
    State(state): State<ConsoleState>,
    Path(company): Path<Uuid>,
    headers: HeaderMap,
    Extension(admission): Extension<http_ops::VerifiedMutationAdmission>,
    Extension(config): Extension<Config>,
    request: Result<Json<Issue>, JsonRejection>,
) -> Result<(StatusCode, Json<Value>), ApiError> {
    let (mut tx, actor) = authorized(&state, company, &headers, &admission, config).await?;
    let body = match request {
        Ok(Json(v)) if (60..=3600).contains(&v.expires_in_seconds) => v,
        _ => {
            drop(tx);
            return Err(refused(
                &state,
                company,
                &actor,
                StatusCode::BAD_REQUEST,
                "macos_host_request_invalid",
            )
            .await);
        }
    };
    let raw = work_package_governance::mint_principal_token();
    let token = format!("hsmmh_{}", &raw[5..]);
    let expires: Option<DateTime<Utc>> = sqlx::query_scalar(
        "INSERT INTO company_macos_host_credentials(id,company_id,workspace_id,host_id,token_hash,created_by,expires_at) VALUES($1,$2,$3,$4,$5,$6,now()+make_interval(secs=>$7)) ON CONFLICT(id) DO NOTHING RETURNING expires_at"
    ).bind(body.request_id.as_uuid()).bind(company).bind(body.workspace_id.as_uuid()).bind(body.host_id.as_uuid())
        .bind(work_package_governance::hash_principal_token(&token)).bind(&actor).bind(f64::from(body.expires_in_seconds))
        .fetch_optional(&mut *tx).await.map_err(|e| db_err("issue Mac host credential", e))?;
    let Some(expires) = expires else {
        drop(tx);
        return Err(refused(
            &state,
            company,
            &actor,
            StatusCode::CONFLICT,
            "macos_host_credential_request_replayed",
        )
        .await);
    };
    receipt(
        &mut tx,
        company,
        &actor,
        "macos_host_credential_issued",
        body.request_id.as_uuid(),
    )
    .await?;
    tx.commit()
        .await
        .map_err(|e| db_err("commit Mac host credential", e))?;
    Ok((
        StatusCode::CREATED,
        Json(json!({"credentialId":body.request_id,"companyId":company,
        "workspaceId":body.workspace_id,"hostId":body.host_id,"token":token,"expiresAt":expires,
        "runtimeIntegration":"blocked","activationAvailable":false})),
    ))
}

pub(super) async fn revoke(
    State(state): State<ConsoleState>,
    Path(company): Path<Uuid>,
    headers: HeaderMap,
    Extension(admission): Extension<http_ops::VerifiedMutationAdmission>,
    Extension(config): Extension<Config>,
    request: Result<Json<Revoke>, JsonRejection>,
) -> Result<Json<Value>, ApiError> {
    let (mut tx, actor) = authorized(&state, company, &headers, &admission, config).await?;
    let body = match request {
        Ok(Json(v)) => v,
        _ => {
            drop(tx);
            return Err(refused(
                &state,
                company,
                &actor,
                StatusCode::BAD_REQUEST,
                "macos_host_request_invalid",
            )
            .await);
        }
    };
    let exists: bool = sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM company_macos_host_credentials WHERE company_id=$1 AND id=$2)",
    )
    .bind(company)
    .bind(body.credential_id.as_uuid())
    .fetch_one(&mut *tx)
    .await
    .map_err(|e| db_err("Mac host revocation lookup", e))?;
    if !exists {
        drop(tx);
        return Err(refused(
            &state,
            company,
            &actor,
            StatusCode::NOT_FOUND,
            "macos_host_credential_not_found",
        )
        .await);
    }
    let inserted = sqlx::query("INSERT INTO company_macos_host_revocations(company_id,credential_id,created_by) VALUES($1,$2,$3) ON CONFLICT DO NOTHING")
        .bind(company).bind(body.credential_id.as_uuid()).bind(&actor).execute(&mut *tx).await.map_err(|e| db_err("revoke Mac host credential", e))?;
    if inserted.rows_affected() == 1 {
        receipt(
            &mut tx,
            company,
            &actor,
            "macos_host_credential_revoked",
            body.credential_id.as_uuid(),
        )
        .await?;
    }
    tx.commit()
        .await
        .map_err(|e| db_err("commit Mac host revocation", e))?;
    Ok(Json(
        json!({"credentialId":body.credential_id,"revoked":true,"runtimeIntegration":"blocked","activationAvailable":false}),
    ))
}
