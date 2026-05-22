//! Bearer auth for `/runtime/daemons/*` (P1-11).

use axum::{
    http::{header::HeaderMap, StatusCode},
    Json,
};
use serde_json::json;
use uuid::Uuid;

use crate::console::ConsoleState;

fn constant_time_eq_bytes(a: &[u8], b: &[u8]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    let mut v = 0u8;
    for (x, y) in a.iter().zip(b.iter()) {
        v |= x ^ y;
    }
    v == 0
}

fn bearer_from_headers(headers: &HeaderMap) -> Option<String> {
    headers
        .get(axum::http::header::AUTHORIZATION)
        .and_then(|h| h.to_str().ok())
        .and_then(|s| s.strip_prefix("Bearer "))
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(|s| s.to_string())
}

fn env_daemon_token() -> Option<String> {
    std::env::var("HSM_DAEMON_AUTH_TOKEN")
        .ok()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .or_else(|| {
            std::env::var("HSM_COMPANY_API_BEARER_TOKEN")
                .ok()
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty())
        })
        .or_else(|| {
            std::env::var("HSM_COMPANY_API_TOKEN")
                .ok()
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty())
        })
}

async fn company_daemon_token(pool: &sqlx::PgPool, company_id: Uuid) -> Option<String> {
    let row: Option<String> = sqlx::query_scalar(
        r#"SELECT secret_value FROM company_credentials
           WHERE company_id = $1 AND provider_key = 'daemon_token' AND status = 'connected'
           LIMIT 1"#,
    )
    .bind(company_id)
    .fetch_optional(pool)
    .await
    .ok()
    .flatten();
    row.map(|s| s.trim().to_string()).filter(|s| !s.is_empty())
}

fn token_matches(presented: &str, expected: &str) -> bool {
    constant_time_eq_bytes(presented.as_bytes(), expected.as_bytes())
}

/// Verify Bearer token for runtime daemon registry routes.
pub async fn verify_daemon_bearer(
    headers: &HeaderMap,
    company_id: Uuid,
    st: &ConsoleState,
) -> Result<(), (StatusCode, Json<serde_json::Value>)> {
    let bypass = std::env::var("HSM_DAEMON_AUTH_ALLOW_NO_AUTH")
        .ok()
        .map(|v| {
            let s = v.trim().to_ascii_lowercase();
            s == "1" || s == "true" || s == "yes"
        })
        .unwrap_or(false);
    if bypass {
        return Ok(());
    }

    let presented = bearer_from_headers(headers).ok_or((
        StatusCode::UNAUTHORIZED,
        Json(json!({ "error": "Authorization: Bearer required" })),
    ))?;

    if let Some(expected) = env_daemon_token() {
        if token_matches(&presented, &expected) {
            return Ok(());
        }
    }

    if let Some(ref pool) = st.company_db {
        if let Some(expected) = company_daemon_token(pool, company_id).await {
            if token_matches(&presented, &expected) {
                return Ok(());
            }
        }
    }

    Err((
        StatusCode::UNAUTHORIZED,
        Json(json!({ "error": "invalid daemon bearer token" })),
    ))
}
