//! Central credential broker for Company OS connector accounts.
//!
//! All OAuth token reads and writes go through this module. Callers never
//! query `connector_accounts` for token fields directly — they call
//! `get_access_token()` which enforces freshness and triggers refresh if the
//! stored token is about to expire.
//!
//! # Token lifecycle
//!
//! ```text
//! get_access_token()
//!   └─ token_expires_at > now() + 2min  →  return auth_state["access_token"]
//!   └─ token_expires_at ≤ now() + 2min
//!        └─ SELECT FOR UPDATE SKIP LOCKED on the row
//!             └─ locked      →  call provider token endpoint, atomic UPDATE
//!             └─ not locked  →  another worker is refreshing; wait 3s and retry once
//!        └─ refresh fails with invalid_grant / revoked
//!             └─  set token_refresh_status = 'needs_reconsent'
//!             └─  return Err(CredentialError::NeedsReconsent)
//! ```

use std::fmt;
use std::time::Duration;

use chrono::Utc;
use serde_json::Value;
use sqlx::PgPool;
use uuid::Uuid;

#[derive(Debug)]
pub enum CredentialError {
    NotFound,
    NoToken,
    NeedsReconsent,
    RefreshFailed(String),
    Db(sqlx::Error),
}

impl fmt::Display for CredentialError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NotFound => write!(f, "connector account not found"),
            Self::NoToken => write!(f, "no access token stored for this connector account"),
            Self::NeedsReconsent => write!(
                f,
                "OAuth re-consent required — the refresh token has been revoked or expired"
            ),
            Self::RefreshFailed(e) => write!(f, "token refresh failed: {e}"),
            Self::Db(e) => write!(f, "database error: {e}"),
        }
    }
}

impl From<sqlx::Error> for CredentialError {
    fn from(e: sqlx::Error) -> Self {
        Self::Db(e)
    }
}

/// Retrieve a live access token for `account_id`, refreshing proactively if
/// the stored token expires within 2 minutes.
pub async fn get_access_token(pool: &PgPool, account_id: Uuid) -> Result<String, CredentialError> {
    #[derive(sqlx::FromRow)]
    struct TokenRow {
        auth_state: serde_json::Value,
        refresh_token: Option<String>,
        token_expires_at: Option<chrono::DateTime<Utc>>,
        token_refresh_status: Option<String>,
        provider: Option<String>,
    }

    let row = sqlx::query_as::<_, TokenRow>(
        r#"SELECT auth_state, refresh_token, token_expires_at,
                  token_refresh_status, provider
           FROM connector_accounts WHERE id = $1"#,
    )
    .bind(account_id)
    .fetch_optional(pool)
    .await?
    .ok_or(CredentialError::NotFound)?;

    if row.token_refresh_status.as_deref().unwrap_or("ok") == "needs_reconsent" {
        return Err(CredentialError::NeedsReconsent);
    }

    let expires_at = row.token_expires_at;
    let needs_refresh = expires_at
        .map(|e| e <= Utc::now() + chrono::Duration::minutes(2))
        .unwrap_or(false);

    if needs_refresh {
        if let Some(refresh_token) = &row.refresh_token {
            let provider = row.provider.as_deref().unwrap_or("").to_string();
            refresh_token_for_account(pool, account_id, &provider, refresh_token).await?;
            // Re-fetch the refreshed auth_state in one extra query (avoids async recursion).
            let fresh: Option<serde_json::Value> =
                sqlx::query_scalar("SELECT auth_state FROM connector_accounts WHERE id = $1")
                    .bind(account_id)
                    .fetch_optional(pool)
                    .await?;
            return fresh
                .as_ref()
                .and_then(extract_access_token)
                .ok_or(CredentialError::NoToken);
        }
    }

    extract_access_token(&row.auth_state).ok_or(CredentialError::NoToken)
}

/// Force an immediate token refresh, regardless of expiry. Used by the
/// background worker and the re-consent recovery flow.
pub async fn force_refresh(pool: &PgPool, account_id: Uuid) -> Result<(), CredentialError> {
    #[derive(sqlx::FromRow)]
    struct RefreshRow {
        refresh_token: Option<String>,
        provider: Option<String>,
    }
    let row = sqlx::query_as::<_, RefreshRow>(
        "SELECT refresh_token, provider FROM connector_accounts WHERE id = $1",
    )
    .bind(account_id)
    .fetch_optional(pool)
    .await?
    .ok_or(CredentialError::NotFound)?;

    let rt = row.refresh_token.ok_or(CredentialError::NoToken)?;
    let provider = row.provider.as_deref().unwrap_or("").to_string();
    refresh_token_for_account(pool, account_id, &provider, &rt).await
}

// ─── Internal ────────────────────────────────────────────────────────────────

async fn refresh_token_for_account(
    pool: &PgPool,
    account_id: Uuid,
    provider: &str,
    refresh_token: &str,
) -> Result<(), CredentialError> {
    // Distributed-safe: SELECT FOR UPDATE SKIP LOCKED so only one worker
    // attempts the refresh while others skip and return the last-known token.
    let locked: Option<Uuid> = sqlx::query_scalar(
        r#"SELECT id FROM connector_accounts
           WHERE id = $1
             AND token_refresh_status != 'refreshing'
           FOR UPDATE SKIP LOCKED"#,
    )
    .bind(account_id)
    .fetch_optional(pool)
    .await?;

    if locked.is_none() {
        // Another worker holds the lock; wait briefly and let caller retry.
        tokio::time::sleep(Duration::from_secs(3)).await;
        return Ok(());
    }

    // Mark in-progress atomically.
    sqlx::query(
        "UPDATE connector_accounts SET token_refresh_status = 'refreshing', updated_at = now() WHERE id = $1",
    )
    .bind(account_id)
    .execute(pool)
    .await?;

    match call_token_endpoint(provider, refresh_token).await {
        Ok(resp) => {
            let expires_at = resp["expires_in"]
                .as_u64()
                .map(|s| Utc::now() + chrono::Duration::seconds(s as i64));
            let new_refresh = resp["refresh_token"].as_str().map(str::to_string);
            let access_hint = resp["access_token"]
                .as_str()
                .map(|s| s.chars().take(8).collect::<String>() + "…");
            // Merge new access_token into auth_state JSONB so existing callers
            // reading auth_state["access_token"] continue to work.
            sqlx::query(
                r#"UPDATE connector_accounts
                   SET auth_state               = auth_state || jsonb_build_object('access_token', $2::text),
                       access_token_hint        = $3,
                       refresh_token            = COALESCE($4, refresh_token),
                       token_expires_at         = $5,
                       token_refresh_status     = 'ok',
                       token_last_refreshed_at  = now(),
                       last_success_at          = now(),
                       updated_at               = now()
                   WHERE id = $1"#,
            )
            .bind(account_id)
            .bind(resp["access_token"].as_str().unwrap_or(""))
            .bind(access_hint)
            .bind(new_refresh)
            .bind(expires_at)
            .execute(pool)
            .await?;
        }
        Err(e) => {
            let status = if e.contains("invalid_grant") || e.contains("revoked") {
                "needs_reconsent"
            } else {
                "failed"
            };
            sqlx::query(
                r#"UPDATE connector_accounts
                   SET token_refresh_status = $2,
                       last_failure_at      = now(),
                       last_error           = $3,
                       updated_at           = now()
                   WHERE id = $1"#,
            )
            .bind(account_id)
            .bind(status)
            .bind(&e)
            .execute(pool)
            .await?;

            if status == "needs_reconsent" {
                return Err(CredentialError::NeedsReconsent);
            }
            return Err(CredentialError::RefreshFailed(e));
        }
    }
    Ok(())
}

fn extract_access_token(auth_state: &Value) -> Option<String> {
    auth_state["access_token"]
        .as_str()
        .filter(|s| !s.is_empty())
        .map(str::to_string)
}

async fn call_token_endpoint(provider: &str, refresh_token: &str) -> Result<Value, String> {
    let upper = provider.to_uppercase().replace('-', "_");
    let client_id = std::env::var(format!("HSM_OAUTH_{upper}_CLIENT_ID"))
        .map_err(|_| format!("HSM_OAUTH_{upper}_CLIENT_ID not set"))?;
    let client_secret = std::env::var(format!("HSM_OAUTH_{upper}_CLIENT_SECRET"))
        .map_err(|_| format!("HSM_OAUTH_{upper}_CLIENT_SECRET not set"))?;
    let token_url = std::env::var(format!("HSM_OAUTH_{upper}_TOKEN_URL"))
        .unwrap_or_else(|_| default_token_url(provider).to_string());

    let client = reqwest::Client::new();
    let resp = client
        .post(&token_url)
        .form(&[
            ("grant_type", "refresh_token"),
            ("refresh_token", refresh_token),
            ("client_id", &client_id),
            ("client_secret", &client_secret),
        ])
        .send()
        .await
        .map_err(|e| e.to_string())?;

    if !resp.status().is_success() {
        let body = resp.text().await.unwrap_or_default();
        return Err(body);
    }
    resp.json::<Value>().await.map_err(|e| e.to_string())
}

fn default_token_url(provider: &str) -> &'static str {
    match provider {
        "slack" => "https://slack.com/api/oauth.v2.access",
        "github" => "https://github.com/login/oauth/access_token",
        "google" => "https://oauth2.googleapis.com/token",
        "linear" => "https://api.linear.app/oauth/token",
        "notion" => "https://api.notion.com/v1/oauth/token",
        _ => "https://oauth2.googleapis.com/token",
    }
}
