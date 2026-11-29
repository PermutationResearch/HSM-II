use axum::http::{HeaderMap, StatusCode};
use company_os_core::workspace_security::{MacosDesiredPolicyV1, MacosWorkspaceScope};
use serde_json::json;
use sqlx::types::Json as SqlxJson;
use sqlx::{Postgres, Transaction};
use uuid::Uuid;

use super::{error, refused, ApiError};
use crate::company_os::{db_err, http_ops, no_db, work_package_governance};
use crate::console::ConsoleState;

pub(super) struct Credential {
    pub id: Uuid,
    pub scope: MacosWorkspaceScope,
}

impl Credential {
    pub fn workspace(&self) -> Uuid {
        self.scope.workspace_id.as_uuid()
    }
    pub fn actor(&self) -> String {
        format!("macos-host:{}", self.id)
    }
}

pub(super) async fn authenticate<'a>(
    state: &'a ConsoleState,
    company: Uuid,
    host: Uuid,
    headers: &HeaderMap,
) -> Result<(Transaction<'a, Postgres>, Credential), ApiError> {
    let invalid = || error(StatusCode::UNAUTHORIZED, "macos_host_credential_invalid");
    let values = headers.get_all("x-hsm-macos-host-token");
    if values.iter().count() != 1 {
        return Err(invalid());
    }
    let token = values
        .iter()
        .next()
        .and_then(|v| v.to_str().ok())
        .ok_or_else(invalid)?;
    if token.len() != 70
        || !token.starts_with("hsmmh_")
        || !token[6..]
            .bytes()
            .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
    {
        return Err(invalid());
    }
    let pool = state.company_db.as_ref().ok_or_else(no_db)?;
    let mut tx = company_os_core::database::begin_tenant_transaction(pool, company)
        .await
        .map_err(|e| db_err("Mac host authentication transaction", e))?;
    let hash = work_package_governance::hash_principal_token(token);
    let row: Option<(Uuid, Uuid, Uuid)> = sqlx::query_as(
        "SELECT id,workspace_id,host_id FROM company_macos_host_credentials WHERE company_id=$1 AND token_hash=$2"
    ).bind(company).bind(hash).fetch_optional(&mut *tx).await.map_err(|e| db_err("Mac host credential lookup", e))?;
    let Some((id, workspace, bound_host)) = row else {
        return Err(invalid());
    };
    let scope = serde_json::from_value(
        json!({"company_id":company,"workspace_id":workspace,"host_id":bound_host}),
    )
    .map_err(|e| db_err("stored Mac host scope", e))?;
    let credential = Credential { id, scope };
    if bound_host != host {
        drop(tx);
        return Err(refused(
            state,
            company,
            &credential.actor(),
            StatusCode::FORBIDDEN,
            "macos_host_scope_mismatch",
        )
        .await);
    }
    if let Err((status, _)) = http_ops::lock_mutation_authority_tx(
        &mut tx,
        company,
        work_package_governance::SCOPE_POLICY,
    )
    .await
    {
        drop(tx);
        return Err(refused(
            state,
            company,
            &credential.actor(),
            status,
            "macos_host_authority_unavailable",
        )
        .await);
    }
    if !active(&mut tx, company, id).await? {
        drop(tx);
        return Err(refused(
            state,
            company,
            &credential.actor(),
            StatusCode::UNAUTHORIZED,
            "macos_host_credential_invalid",
        )
        .await);
    }
    Ok((tx, credential))
}

pub(super) async fn active(
    tx: &mut Transaction<'_, Postgres>,
    company: Uuid,
    id: Uuid,
) -> Result<bool, ApiError> {
    sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM company_macos_host_credentials c WHERE c.company_id=$1 AND c.id=$2 AND c.expires_at>clock_timestamp() AND NOT EXISTS(SELECT 1 FROM company_macos_host_revocations r WHERE r.company_id=c.company_id AND r.credential_id=c.id))")
        .bind(company).bind(id).fetch_one(&mut **tx).await.map_err(|e| db_err("Mac host credential standing", e))
}

pub(super) async fn desired(
    tx: &mut Transaction<'_, Postgres>,
    scope: &MacosWorkspaceScope,
) -> Result<Option<MacosDesiredPolicyV1>, ApiError> {
    let row: Option<(SqlxJson<serde_json::Value>, String)> = sqlx::query_as(
        "SELECT policy,policy_digest FROM company_macos_workspace_policy_revisions WHERE company_id=$1 AND workspace_id=$2 AND host_id=$3 ORDER BY created_at DESC,id DESC LIMIT 1"
    ).bind(scope.company_id.as_uuid()).bind(scope.workspace_id.as_uuid()).bind(scope.host_id.as_uuid())
        .fetch_optional(&mut **tx).await.map_err(|e| db_err("Mac host desired policy", e))?;
    let Some((SqlxJson(body), digest)) = row else {
        return Ok(None);
    };
    let policy: MacosDesiredPolicyV1 =
        serde_json::from_value(body).map_err(|e| db_err("stored Mac host policy", e))?;
    if policy.scope() != scope
        || policy
            .digest()
            .map_err(|e| db_err("stored Mac host policy digest", e))?
            .as_str()
            != digest
    {
        return Err(error(
            StatusCode::INTERNAL_SERVER_ERROR,
            "macos_policy_integrity_failed",
        ));
    }
    Ok(Some(policy))
}
