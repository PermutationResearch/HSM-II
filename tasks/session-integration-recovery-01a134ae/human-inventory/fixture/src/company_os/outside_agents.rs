//! Durable human consent for the desktop MCP bridge. OAuth secrets are hash-only.
use super::work_package_governance::{
    hash_principal_token, mint_principal_token, verify_principal_token_read_only_tx,
};
use super::{db_err, no_db};
use crate::console::ConsoleState;
use axum::{
    extract::{Path, State},
    http::{HeaderMap, StatusCode},
    routing::{get, post},
    Json, Router,
};
use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine as _};
use serde::Deserialize;
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use sqlx::{postgres::PgRow, Postgres, Row, Transaction};
use uuid::Uuid;
#[path = "outside_agents/clients.rs"]
mod clients;
#[path = "outside_agents/consent.rs"]
mod consent;
#[path = "outside_agents/credentials.rs"]
mod credentials;
type ApiError = (StatusCode, Json<Value>);
type ApiResult = Result<Json<Value>, ApiError>;
const BASE: &str = "/api/company/companies/:company_id/human-access/outside-agents";
pub(super) fn router() -> Router<ConsoleState> {
    Router::new()
        .route(BASE, get(consent::list))
        .route(
            &format!("{BASE}/configuration"),
            get(consent::configuration),
        )
        .route(&format!("{BASE}/clients"), post(clients::register))
        .route(
            &format!("{BASE}/clients/:client_id"),
            get(clients::get_client),
        )
        .route(&format!("{BASE}/requests"), post(consent::request))
        .route(
            &format!("{BASE}/requests/:request_id"),
            get(consent::preview),
        )
        .route(
            &format!("{BASE}/requests/:request_id/decision"),
            post(consent::decide),
        )
        .route(
            &format!("{BASE}/grants/:grant_id/revoke"),
            post(consent::revoke),
        )
        .route(&format!("{BASE}/token"), post(credentials::exchange))
        .route(&format!("{BASE}/introspect"), post(credentials::introspect))
        .route(&format!("{BASE}/actions"), post(credentials::action))
}
fn error(status: StatusCode, code: &str) -> ApiError {
    (status, Json(json!({"error":code,"code":code})))
}
fn invalid() -> ApiError {
    error(StatusCode::BAD_REQUEST, "invalid_request")
}
fn invalid_grant() -> ApiError {
    error(StatusCode::BAD_REQUEST, "invalid_grant")
}
fn bounded(value: &str, max: usize) -> bool {
    !value.is_empty() && value.len() <= max && !value.chars().any(char::is_control)
}
fn safe_url(value: &str) -> bool {
    let Ok(url) = url::Url::parse(value) else {
        return false;
    };
    bounded(value, 2048)
        && url.username().is_empty()
        && url.password().is_none()
        && url.fragment().is_none()
        && url.host_str().is_some()
        && (url.scheme() == "https"
            || (url.scheme() == "http"
                && matches!(
                    url.host_str(),
                    Some("localhost" | "127.0.0.1" | "[::1]" | "::1")
                )))
}
fn safe_callback_url(value: &str) -> bool {
    safe_url(value)
        && url::Url::parse(value).is_ok_and(|url| {
            !url.query_pairs().any(|(key, _)| {
                matches!(
                    key.as_ref(),
                    "code" | "state" | "error" | "error_description"
                )
            })
        })
}
fn configured_resource(company: Uuid) -> Option<String> {
    if std::env::var("HSM_COMPANY_OS_REMOTE_MCP_COMPANY_ID")
        .ok()
        .and_then(|value| Uuid::parse_str(&value).ok())
        != Some(company)
    {
        return None;
    }
    std::env::var("HSM_COMPANY_OS_REMOTE_MCP_RESOURCE")
        .ok()
        .filter(|s| {
            safe_url(s)
                && url::Url::parse(s).is_ok_and(|url| url.query().is_none() && url.as_str() == s)
        })
}
fn management_url(company: Uuid) -> Option<String> {
    let origin = std::env::var("HSM_COMPANY_OS_CONSOLE_ORIGIN").ok()?;
    if !safe_url(&origin) {
        return None;
    }
    let parsed = url::Url::parse(&origin).ok()?;
    if parsed.path() != "/" || parsed.query().is_some() {
        return None;
    }
    Some(format!(
        "{}/outside-agents?company_id={company}",
        origin.trim_end_matches('/')
    ))
}
fn require_resource(value: &str, company: Uuid) -> Result<(), ApiError> {
    if std::env::var("HSM_COMPANY_OS_REMOTE_MCP_COMPANY_ID")
        .ok()
        .and_then(|value| Uuid::parse_str(&value).ok())
        .is_some_and(|pinned| pinned != company)
    {
        return Err(error(
            StatusCode::FORBIDDEN,
            "outside_agents_company_mismatch",
        ));
    }
    let expected = configured_resource(company).ok_or_else(|| {
        error(
            StatusCode::SERVICE_UNAVAILABLE,
            "outside_agents_not_configured",
        )
    })?;
    if value != expected {
        return Err(error(StatusCode::BAD_REQUEST, "invalid_target"));
    }
    Ok(())
}
async fn begin(st: &ConsoleState, company: Uuid) -> Result<Transaction<'_, Postgres>, ApiError> {
    let mut tx = st
        .company_db
        .as_ref()
        .ok_or_else(no_db)?
        .begin()
        .await
        .map_err(|e| db_err("outside agent begin", e))?;
    sqlx::query("SELECT company_set_tenant_context($1)")
        .bind(company)
        .execute(&mut *tx)
        .await
        .map_err(|e| db_err("outside agent tenant", e))?;
    Ok(tx)
}
async fn authenticate(
    tx: &mut Transaction<'_, Postgres>,
    company: Uuid,
    headers: &HeaderMap,
) -> Result<(Uuid, String), ApiError> {
    let token = headers
        .get("x-hsm-principal-token")
        .and_then(|h| h.to_str().ok())
        .filter(|t| !t.is_empty())
        .ok_or_else(|| error(StatusCode::UNAUTHORIZED, "principal_required"))?;
    verify_principal_token_read_only_tx(tx, company, token)
        .await
        .map_err(|e| db_err("outside agent principal", e))?
        .ok_or_else(|| error(StatusCode::UNAUTHORIZED, "invalid_principal"))
}
async fn bridge(
    tx: &mut Transaction<'_, Postgres>,
    company: Uuid,
    headers: &HeaderMap,
) -> Result<(String, String), ApiError> {
    let (token, actor) = authenticate(tx, company, headers).await?;
    let id:Option<Uuid>=sqlx::query_scalar("SELECT principal_id FROM company_principal_tokens WHERE company_id=$1 AND id=$2 AND principal_kind='company_agent'").bind(company).bind(token).fetch_optional(&mut **tx).await.map_err(|e|db_err("outside agent bridge",e))?.flatten();
    let id = id.ok_or_else(|| error(StatusCode::FORBIDDEN, "bridge_principal_required"))?;
    if std::env::var("HSM_COMPANY_OS_REMOTE_MCP_BRIDGE_PRINCIPAL")
        .ok()
        .is_some_and(|expected| expected != actor)
    {
        return Err(error(StatusCode::FORBIDDEN, "bridge_principal_required"));
    }
    Ok((format!("company_agent:{id}"), actor))
}
async fn human(
    tx: &mut Transaction<'_, Postgres>,
    company: Uuid,
    headers: &HeaderMap,
) -> Result<(String, PgRow), ApiError> {
    let (token, actor) = authenticate(tx, company, headers).await?;
    let row = sqlx::query("SELECT * FROM company_outside_agent_human_authority($1,$2)")
        .bind(company)
        .bind(token)
        .fetch_optional(&mut **tx)
        .await
        .map_err(|e| db_err("outside agent human authority", e))?
        .ok_or_else(|| error(StatusCode::FORBIDDEN, "human_owner_admin_required"))?;
    Ok((actor, row))
}
async fn receipt(
    tx: &mut Transaction<'_, Postgres>,
    company: Uuid,
    actor: &str,
    event: &str,
    id: Uuid,
    payload: Value,
) -> Result<(), ApiError> {
    sqlx::query("INSERT INTO governance_events(company_id,actor,action,subject_type,subject_id,payload,origin) VALUES($1,$2,$3,'outside_agent',$4,$5,'system')")
        .bind(company).bind(actor).bind(event).bind(id.to_string()).bind(sqlx::types::Json(payload)).execute(&mut **tx).await.map_err(|e|db_err("outside agent receipt",e))?;
    Ok(())
}
async fn commit(tx: Transaction<'_, Postgres>) -> Result<(), ApiError> {
    tx.commit()
        .await
        .map_err(|e| db_err("outside agent commit", e))
}
async fn finish(st: &ConsoleState, company: Uuid, result: ApiResult) -> ApiResult {
    if let Err((status, body)) = &result {
        if status.is_client_error() {
            // Handler transaction has dropped/rolled back before this refusal receipt.
            if let Ok(mut tx) = begin(st, company).await {
                let code = body
                    .0
                    .get("code")
                    .and_then(Value::as_str)
                    .unwrap_or("outside_agent_refused");
                let logged = receipt(
                    &mut tx,
                    company,
                    "outside-agent-api",
                    "outside_agent_refused",
                    Uuid::new_v4(),
                    json!({"reason_code":code,"status":status.as_u16()}),
                )
                .await;
                if logged.is_ok() {
                    if let Err(e) = commit(tx).await {
                        tracing::warn!(?e, "outside agent refusal receipt failed");
                    }
                } else {
                    tracing::warn!(?logged, "outside agent refusal receipt failed");
                }
            }
        }
    }
    result
}
fn grant_json(row: &PgRow) -> Value {
    json!({"id":row.get::<Uuid,_>("id"),"company_id":row.get::<Uuid,_>("company_id"),"client_id":row.get::<String,_>("client_id"),"client_name":row.get::<String,_>("client_name"),"mode":row.get::<String,_>("mode"),"project_ids":row.get::<Option<Vec<String>>,_>("project_ids"),"device_id":row.get::<String,_>("device_id"),"sandbox":"workspace-write","expires_at":row.get::<String,_>("expires_at"),"revoked_at":row.get::<Option<String>,_>("revoked_at"),"active":row.get::<bool,_>("active")})
}
const GRANT_COLUMNS:&str="id,company_id,client_id,client_name,mode,project_ids,device_id,expires_at::text,revoked_at::text,bridge_identity,resource,company_outside_agent_grant_is_live(company_id,id) AS active";
async fn live_grant(
    tx: &mut Transaction<'_, Postgres>,
    company: Uuid,
    id: Uuid,
    identity: &str,
) -> Result<PgRow, ApiError> {
    let row=sqlx::query(&format!("SELECT {GRANT_COLUMNS} FROM company_outside_agent_grants WHERE company_id=$1 AND id=$2 AND bridge_identity=$3 AND company_outside_agent_grant_is_live($1,id) FOR SHARE"))
        .bind(company).bind(id).bind(identity).fetch_optional(&mut **tx).await.map_err(|e|db_err("outside agent grant",e))?.ok_or_else(invalid_grant)?;
    require_resource(&row.get::<String, _>("resource"), company)?;
    Ok(row)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn callbacks_require_https_or_loopback_without_credentials_or_fragments() {
        for url in [
            "https://client.example/callback?session=one",
            "http://127.0.0.1:8484/callback",
            "http://[::1]:8484/callback",
            "http://localhost:8484/callback",
        ] {
            assert!(safe_url(url), "valid public-client callback: {url}");
        }
        for url in [
            "http://client.example/callback",
            "http://localhost.evil/callback",
            "https://user:password@client.example/callback",
            "https://client.example/callback#token",
            "file:///tmp/callback",
            "javascript:alert(1)",
        ] {
            assert!(!safe_url(url), "unsafe callback must be rejected: {url}");
        }
        assert!(safe_callback_url(
            "https://client.example/callback?session=one"
        ));
        for query in ["code", "state", "error", "error_description", "%73tate"] {
            assert!(!safe_callback_url(&format!(
                "https://client.example/callback?{query}=fixed"
            )));
        }
    }
}
