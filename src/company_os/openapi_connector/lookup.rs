//! Authentication for a read-only status check on a previously dispatched operation.
use super::*;

type Refusal = (StatusCode, Json<Value>);

pub(in crate::company_os) fn supports(scheme: &str) -> bool {
    matches!(scheme, "none" | "bearer" | "api_key_header")
}

pub(super) fn api_key_header(name: &str) -> Result<reqwest::header::HeaderName, Refusal> {
    let parsed = reqwest::header::HeaderName::from_bytes(name.as_bytes()).ok();
    parsed
        .filter(|header| {
            !matches!(
                header.as_str(),
                "host"
                    | "content-length"
                    | "connection"
                    | "transfer-encoding"
                    | "proxy-authorization"
                    | "cookie"
                    | "set-cookie"
            )
        })
        .ok_or_else(|| {
            (
                StatusCode::BAD_REQUEST,
                Json(json!({"error":"api_key_header is invalid or security-sensitive"})),
            )
        })
}

fn unavailable() -> Refusal {
    (
        StatusCode::FORBIDDEN,
        Json(json!({"error":"connector credential unavailable for this operation lookup"})),
    )
}

pub(in crate::company_os) async fn authenticated_get(
    pool: &sqlx::PgPool,
    company_id: Uuid,
    execution_id: Uuid,
    meta: &Value,
    url: &str,
) -> Result<reqwest::RequestBuilder, Refusal> {
    let client = pinned_public_client(url).await.map_err(|_| {
        (
            StatusCode::BAD_GATEWAY,
            Json(json!({"error":"provider lookup destination unavailable"})),
        )
    })?;
    let request = client.get(url);
    let scheme = meta["auth_scheme"].as_str().ok_or_else(unavailable)?;
    if scheme == "none" {
        return Ok(request);
    }
    let header = match scheme {
        "bearer" => reqwest::header::AUTHORIZATION,
        "api_key_header" => api_key_header(meta["api_key_header"].as_str().unwrap_or("X-API-Key"))?,
        _ => return Err(unavailable()),
    };
    let key = meta["credential_key"]
        .as_str()
        .filter(|k| !k.is_empty())
        .ok_or_else(unavailable)?;
    // The operator can request settlement, but cannot lend their own connector
    // grants to the agent that made the original dispatch.
    let mut tx = company_os_core::database::begin_read_only_tenant_transaction(pool, company_id)
        .await
        .map_err(|_| unavailable())?;
    let actor: String = sqlx::query_scalar(
        "SELECT actor FROM governance_events WHERE company_id=$1 AND subject_type='tool_execution'
         AND subject_id=$2 AND action='authored_tool_effect_prepared' AND origin='system'",
    )
    .bind(company_id)
    .bind(execution_id.to_string())
    .fetch_one(&mut *tx)
    .await
    .map_err(|_| unavailable())?;
    tx.commit().await.map_err(|_| unavailable())?;
    let agent = verified_company_agent_id(pool, company_id, &actor)
        .await
        .map_err(|_| unavailable())?;
    let secret = resolve_credential(pool, company_id, key, url, agent)
        .await
        .map_err(|_| unavailable())?
        .filter(|token| !token.trim().is_empty())
        .ok_or_else(unavailable)?;
    let value = if scheme == "bearer" {
        format!("Bearer {secret}")
    } else {
        secret
    };
    let mut value = reqwest::header::HeaderValue::from_str(&value).map_err(|_| unavailable())?;
    value.set_sensitive(true);
    Ok(request.header(header, value))
}
