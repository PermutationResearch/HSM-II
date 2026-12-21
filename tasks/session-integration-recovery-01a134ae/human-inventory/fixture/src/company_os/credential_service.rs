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
use std::time::{Duration, Instant};

use chrono::Utc;
use serde_json::Value;
use sqlx::PgPool;
use uuid::Uuid;

use super::connectors::decrypt_auth_state_stored;
use super::workspace_catalog::{
    connector_secret_context, decrypt_company_secret_stored_for, encrypt_credential_secret_for,
};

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
    Ok(get_access_token_versioned(pool, account_id).await?.value)
}

// No Debug: the value is a provider credential. The version is read in the
// same row snapshot as the token so post-request health updates cannot use a
// pre-refresh timestamp or overwrite a later reconnect.
pub(crate) struct VersionedAccessToken {
    pub(crate) value: String,
    pub(crate) updated_at: chrono::DateTime<Utc>,
}

pub(crate) async fn get_access_token_versioned(
    pool: &PgPool,
    account_id: Uuid,
) -> Result<VersionedAccessToken, CredentialError> {
    #[derive(sqlx::FromRow)]
    struct TokenRow {
        auth_state: serde_json::Value,
        refresh_token: Option<String>,
        token_expires_at: Option<chrono::DateTime<Utc>>,
        token_refresh_status: Option<String>,
        provider: Option<String>,
        company_id: Uuid,
        account_ref: String,
        updated_at: chrono::DateTime<Utc>,
    }

    let row = sqlx::query_as::<_, TokenRow>(
        r#"SELECT auth_state, refresh_token, token_expires_at,
                  token_refresh_status, provider, company_id, account_ref, updated_at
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
        if row.refresh_token.is_some() {
            let provider = row.provider.as_deref().unwrap_or("").to_string();
            refresh_token_for_account(
                pool,
                account_id,
                row.company_id,
                &provider,
                &row.account_ref,
            )
            .await?;
            // Re-fetch the refreshed auth_state in one extra query (avoids async recursion).
            let fresh: Option<(serde_json::Value, chrono::DateTime<Utc>)> = sqlx::query_as(
                "SELECT auth_state,updated_at FROM connector_accounts WHERE id = $1",
            )
            .bind(account_id)
            .fetch_optional(pool)
            .await?;
            let (fresh, updated_at) = fresh.ok_or(CredentialError::NoToken)?;
            let fresh =
                decrypt_auth_state_stored(row.company_id, &provider, &row.account_ref, &fresh)
                    .map_err(CredentialError::RefreshFailed)?;
            return Ok(VersionedAccessToken {
                value: extract_access_token(&fresh).ok_or(CredentialError::NoToken)?,
                updated_at,
            });
        }
        sqlx::query(
            "UPDATE connector_accounts SET token_refresh_status='needs_reconsent',last_error='expired access token has no refresh token',updated_at=now() WHERE id=$1",
        )
        .bind(account_id)
        .execute(pool)
        .await?;
        return Err(CredentialError::NeedsReconsent);
    }

    let auth_state = decrypt_auth_state_stored(
        row.company_id,
        row.provider.as_deref().unwrap_or(""),
        &row.account_ref,
        &row.auth_state,
    )
    .map_err(CredentialError::RefreshFailed)?;
    Ok(VersionedAccessToken {
        value: extract_access_token(&auth_state).ok_or(CredentialError::NoToken)?,
        updated_at: row.updated_at,
    })
}

/// Force an immediate token refresh, regardless of expiry. Used by the
/// background worker and the re-consent recovery flow.
pub async fn force_refresh(pool: &PgPool, account_id: Uuid) -> Result<(), CredentialError> {
    #[derive(sqlx::FromRow)]
    struct RefreshRow {
        refresh_token: Option<String>,
        provider: Option<String>,
        company_id: Uuid,
        account_ref: String,
    }
    let row = sqlx::query_as::<_, RefreshRow>(
        "SELECT refresh_token, provider, company_id, account_ref FROM connector_accounts WHERE id = $1",
    )
    .bind(account_id)
    .fetch_optional(pool)
    .await?
    .ok_or(CredentialError::NotFound)?;

    row.refresh_token.ok_or(CredentialError::NoToken)?;
    let provider = row.provider.as_deref().unwrap_or("").to_string();
    refresh_token_for_account(
        pool,
        account_id,
        row.company_id,
        &provider,
        &row.account_ref,
    )
    .await
}

// ─── Internal ────────────────────────────────────────────────────────────────

async fn record_refresh_attempt(
    pool: &PgPool,
    company_id: Uuid,
    account_id: Uuid,
    attempt_id: Uuid,
    provider: &str,
    started_at: chrono::DateTime<Utc>,
    elapsed: Duration,
    outcome: &str,
    reason_code: Option<&str>,
) {
    // Observability must not turn a successfully rotated credential into a
    // failed refresh. The refresh claim is the idempotency key; losing callers
    // never reach this function.
    let result = async {
        let mut tx = company_os_core::database::begin_tenant_transaction(pool, company_id).await?;
        sqlx::query(
            "INSERT INTO company_operational_refresh_attempts \
             (attempt_id, company_id, source, provider, account_id, outcome, reason_code, duration_ms, started_at, finished_at) \
             VALUES ($1,$2,'connector',$3,$4,$5,$6,$7,$8,$9) ON CONFLICT (attempt_id) DO NOTHING",
        )
        .bind(attempt_id)
        .bind(company_id)
        .bind(if !provider.is_empty()
            && provider.len() <= 100
            && provider.bytes().all(|byte| {
                byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'_' || byte == b'-'
            })
        {
            provider.to_owned()
        } else {
            "other".to_owned()
        })
        .bind(account_id)
        .bind(outcome)
        .bind(reason_code)
        .bind(elapsed.as_millis().min(i32::MAX as u128) as i32)
        .bind(started_at)
        .bind(Utc::now())
        .execute(&mut *tx)
        .await?;
        // Keep a bounded 90-day history. The tenant context and RLS constrain
        // this cleanup to the company whose refresh just completed.
        sqlx::query(
            "DELETE FROM company_operational_refresh_attempts \
             WHERE company_id=$1 AND finished_at < now() - interval '90 days'",
        )
        .bind(company_id)
        .execute(&mut *tx)
        .await?;
        tx.commit().await
    }
    .await;
    if let Err(error) = result {
        tracing::warn!(%company_id, %account_id, %attempt_id, %error, "connector refresh metric could not be recorded");
    }
}

async fn refresh_token_for_account(
    pool: &PgPool,
    account_id: Uuid,
    company_id: Uuid,
    provider: &str,
    account_ref: &str,
) -> Result<(), CredentialError> {
    let refresh_started_at = Utc::now();
    let auth_context = connector_secret_context(company_id, provider, account_ref, "auth_state");
    let refresh_context =
        connector_secret_context(company_id, provider, account_ref, "refresh_token");
    let probe = encrypt_credential_secret_for(&auth_context, "connector-vault-key-check")
        .map_err(CredentialError::RefreshFailed)?;
    if !probe.starts_with("enc:v2:") {
        return Err(CredentialError::RefreshFailed(
            "connector vault writes require HSM_COMPANY_CREDENTIALS_KEY".to_string(),
        ));
    }
    // Generation-safe lease claim: no database lock is held during provider I/O.
    // A loser waits and retries; stale claims can be recovered after five minutes.
    let claim = Uuid::new_v4();
    let mut generation: Option<i64> = None;
    for attempt in 0..3 {
        generation = sqlx::query_scalar(
            r#"UPDATE connector_accounts
               SET token_refresh_status='refreshing', token_refresh_claim=$2,
                   token_refresh_generation=token_refresh_generation+1, updated_at=NOW()
               WHERE id=$1 AND (token_refresh_status IS DISTINCT FROM 'refreshing'
                    OR updated_at < NOW()-INTERVAL '5 minutes')
               RETURNING token_refresh_generation"#,
        )
        .bind(account_id)
        .bind(claim)
        .fetch_optional(pool)
        .await?;
        if generation.is_some() {
            break;
        }
        if attempt < 2 {
            tokio::time::sleep(Duration::from_secs(1)).await;
            let status: Option<(Option<String>, Option<chrono::DateTime<Utc>>)> = sqlx::query_as(
                "SELECT token_refresh_status,token_last_refreshed_at FROM connector_accounts WHERE id=$1",
            )
            .bind(account_id)
            .fetch_optional(pool)
            .await?;
            if let Some((status, refreshed_at)) = status {
                if status.as_deref() == Some("ok")
                    && refreshed_at.is_some_and(|at| at >= refresh_started_at)
                {
                    return Ok(());
                }
                if status.as_deref() != Some("refreshing") {
                    return Err(CredentialError::RefreshFailed(
                        "concurrent credential refresh did not produce a fresh token".to_string(),
                    ));
                }
            }
        }
    }
    let generation = generation.ok_or_else(|| {
        CredentialError::RefreshFailed("credential refresh is already in progress".to_string())
    })?;
    let attempt_started_at = Utc::now();
    let attempt_clock = Instant::now();

    let token_result = async {
        // Read both parts of the credential only after claiming this version.
        // A reconnect before the claim must not pair its new client config
        // with a refresh token captured from the previous login.
        let (stored, stored_refresh): (Value, Option<String>) = sqlx::query_as("SELECT auth_state,refresh_token FROM connector_accounts WHERE id=$1 AND token_refresh_claim=$2 AND token_refresh_generation=$3")
            .bind(account_id).bind(claim).bind(generation).fetch_optional(pool).await
            .map_err(|_| "Could not read the claimed OAuth client configuration".to_string())?
            .ok_or_else(|| "Credential refresh claim was superseded".to_string())?;
        let auth = decrypt_auth_state_stored(company_id, provider, account_ref, &stored)?;
        let stored_refresh = stored_refresh.ok_or("The claimed account has no refresh token")?;
        let refresh_token = decrypt_company_secret_stored_for(&refresh_context, &stored_refresh)?;
        match super::connector_oauth::refresh_direct_token(provider, &refresh_token, &auth).await {
            Some(result) => result,
            None => call_token_endpoint(provider, &refresh_token).await,
        }
    }.await;
    match token_result {
        Ok(resp) => {
            let outcome: Result<(), CredentialError> = async {
                let expires_at = resp["expires_in"]
                    .as_u64()
                    .map(|s| Utc::now() + chrono::Duration::seconds(s as i64));
                let new_refresh = resp["refresh_token"]
                    .as_str()
                    .map(|secret| encrypt_credential_secret_for(&refresh_context, secret))
                    .transpose()
                    .map_err(CredentialError::RefreshFailed)?;
                if new_refresh
                    .as_deref()
                    .is_some_and(|value| !value.starts_with("enc:v2:"))
                {
                    return Err(CredentialError::RefreshFailed(
                        "connector vault writes require HSM_COMPANY_CREDENTIALS_KEY".to_string(),
                    ));
                }
                let access_hint = resp["access_token"]
                    .as_str()
                    .map(|_| "configured".to_string());
                let access_token = resp
                    .get("access_token")
                    .and_then(Value::as_str)
                    .filter(|value| !value.trim().is_empty())
                    .ok_or_else(|| {
                        CredentialError::RefreshFailed(
                            "OAuth provider response omitted access_token".to_string(),
                        )
                    })?;
                let mut tx = pool.begin().await?;
                let stored: Value = sqlx::query_scalar(
                    "SELECT auth_state FROM connector_accounts WHERE id=$1 AND token_refresh_claim=$2 AND token_refresh_generation=$3 FOR UPDATE",
                )
                .bind(account_id)
                .bind(claim)
                .bind(generation)
                .fetch_optional(&mut *tx)
                .await?
                .ok_or_else(|| {
                    CredentialError::RefreshFailed(
                        "credential refresh claim was superseded".to_string(),
                    )
                })?;
                let mut auth =
                    decrypt_auth_state_stored(company_id, provider, account_ref, &stored)
                        .map_err(CredentialError::RefreshFailed)?;
                auth["access_token"] = Value::String(access_token.to_string());
                let serialized = serde_json::to_string(&auth)
                    .map_err(|e| CredentialError::RefreshFailed(e.to_string()))?;
                let encrypted = encrypt_credential_secret_for(&auth_context, &serialized)
                    .map_err(CredentialError::RefreshFailed)?;
                if !encrypted.starts_with("enc:v2:") {
                    return Err(CredentialError::RefreshFailed(
                        "connector vault writes require HSM_COMPANY_CREDENTIALS_KEY".to_string(),
                    ));
                }
                let stored_auth = serde_json::json!({"__encrypted": encrypted});
                let updated = sqlx::query(
                    r#"UPDATE connector_accounts
                   SET auth_state               = $2,
                       access_token_hint        = $3,
                       refresh_token            = COALESCE($4, refresh_token),
                       token_expires_at         = $5,
                       token_refresh_status     = 'ok',
                       token_refresh_claim      = NULL,
                       token_last_refreshed_at  = now(),
                       last_success_at          = CASE WHEN config_meta->>'connection_source'='native_oauth' THEN last_success_at ELSE now() END,
                       updated_at               = now()
                   WHERE id = $1 AND token_refresh_claim=$6 AND token_refresh_generation=$7"#,
                )
                .bind(account_id)
                .bind(sqlx::types::Json(stored_auth))
                .bind(access_hint)
                .bind(new_refresh)
                .bind(expires_at)
                .bind(claim)
                .bind(generation)
                .execute(&mut *tx)
                .await?;
                if updated.rows_affected() != 1 {
                    return Err(CredentialError::RefreshFailed(
                        "credential refresh claim was superseded".to_string(),
                    ));
                }
                tx.commit().await?;
                Ok(())
            }
            .await;
            if let Err(error) = outcome {
                let safe = super::work_package_governance::redact_secret_text(&error.to_string());
                let marked = sqlx::query(
                    "UPDATE connector_accounts SET token_refresh_status='failed',token_refresh_claim=NULL,last_failure_at=NOW(),last_error=$4,updated_at=NOW() WHERE id=$1 AND token_refresh_claim=$2 AND token_refresh_generation=$3",
                ).bind(account_id).bind(claim).bind(generation).bind(safe).execute(pool).await;
                if marked
                    .as_ref()
                    .is_ok_and(|result| result.rows_affected() == 1)
                {
                    record_refresh_attempt(
                        pool,
                        company_id,
                        account_id,
                        claim,
                        provider,
                        attempt_started_at,
                        attempt_clock.elapsed(),
                        "failure",
                        Some("credential_commit_failed"),
                    )
                    .await;
                }
                return Err(error);
            }
            record_refresh_attempt(
                pool,
                company_id,
                account_id,
                claim,
                provider,
                attempt_started_at,
                attempt_clock.elapsed(),
                "success",
                None,
            )
            .await;
        }
        Err(e) => {
            let e = super::work_package_governance::redact_secret_text(&e);
            let status = if e.contains("invalid_grant") || e.contains("revoked") {
                "needs_reconsent"
            } else {
                "failed"
            };
            let updated = sqlx::query(
                r#"UPDATE connector_accounts
                   SET token_refresh_status = $2,
                       token_refresh_claim  = NULL,
                       last_failure_at      = now(),
                       last_error           = $3,
                       updated_at           = now()
                   WHERE id = $1 AND token_refresh_claim=$4 AND token_refresh_generation=$5"#,
            )
            .bind(account_id)
            .bind(status)
            .bind(&e)
            .bind(claim)
            .bind(generation)
            .execute(pool)
            .await?;
            if updated.rows_affected() != 1 {
                return Err(CredentialError::RefreshFailed(
                    "credential refresh claim was superseded".to_string(),
                ));
            }

            record_refresh_attempt(
                pool,
                company_id,
                account_id,
                claim,
                provider,
                attempt_started_at,
                attempt_clock.elapsed(),
                status,
                Some(if status == "needs_reconsent" {
                    "provider_reconsent_required"
                } else {
                    "provider_refresh_failed"
                }),
            )
            .await;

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
    let default_url = default_token_url(provider)
        .ok_or_else(|| format!("unsupported OAuth provider: {provider}"))?;
    let token_url = std::env::var(format!("HSM_OAUTH_{upper}_TOKEN_URL"))
        .unwrap_or_else(|_| default_url.to_string());
    let allowed_origins =
        std::env::var(format!("HSM_OAUTH_{upper}_ALLOWED_TOKEN_ORIGINS")).unwrap_or_default();
    validate_oauth_token_url(default_url, &token_url, &allowed_origins)?;

    let client = super::openapi_connector::pinned_public_client(&token_url).await?;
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
        let status = resp.status().as_u16();
        let body = super::openapi_connector::read_response_capped(resp, 1024 * 1024)
            .await
            .ok()
            .and_then(|body| serde_json::from_str::<Value>(&body).ok())
            .unwrap_or(Value::Null);
        let code = body
            .get("error")
            .and_then(Value::as_str)
            .filter(|code| {
                matches!(
                    *code,
                    "invalid_grant" | "invalid_client" | "unauthorized_client" | "access_denied"
                )
            })
            .unwrap_or("provider_error");
        return Err(format!("OAuth provider returned HTTP {status} ({code})"));
    }
    let body = super::openapi_connector::read_response_capped(resp, 1024 * 1024).await?;
    let payload: Value = serde_json::from_str(&body)
        .map_err(|_| "OAuth provider returned invalid JSON".to_string())?;
    if payload
        .get("access_token")
        .and_then(Value::as_str)
        .is_none_or(|token| token.trim().is_empty())
    {
        return Err("OAuth provider response omitted access_token".to_string());
    }
    Ok(payload)
}

fn validate_oauth_token_url(
    default_url: &str,
    configured_url: &str,
    allowed_origins_csv: &str,
) -> Result<(), String> {
    crate::tools::security::validate_oauth_token_endpoint(
        default_url,
        configured_url,
        allowed_origins_csv,
    )
}

fn default_token_url(provider: &str) -> Option<&'static str> {
    match provider {
        "slack" => Some("https://slack.com/api/oauth.v2.access"),
        "github" => Some("https://github.com/login/oauth/access_token"),
        "google" => Some("https://oauth2.googleapis.com/token"),
        "linear" => Some("https://api.linear.app/oauth/token"),
        "notion" => Some("https://api.notion.com/v1/oauth/token"),
        _ => None,
    }
}

#[cfg(test)]
mod security_tests {
    use super::*;

    #[test]
    fn oauth_token_destination_requires_https_public_and_allowlisted_origin() {
        let default = "https://github.com/login/oauth/access_token";
        assert!(validate_oauth_token_url(default, "http://github.com/token", "").is_err());
        assert!(validate_oauth_token_url(default, "https://127.0.0.1/token", "").is_err());
        assert!(
            validate_oauth_token_url(default, "https://user:pass@github.com/token", "").is_err()
        );
        assert!(validate_oauth_token_url(default, "https://evil.example/token", "").is_err());
        assert!(validate_oauth_token_url(
            default,
            "https://oauth.example.com/token",
            "https://oauth.example.com:443"
        )
        .is_ok());
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn expired_access_token_without_refresh_token_fails_closed(pool: sqlx::PgPool) {
        let company_id: Uuid = sqlx::query_scalar(
            "INSERT INTO companies(slug,display_name) VALUES('expired-no-refresh','Expired') RETURNING id",
        )
        .fetch_one(&pool).await.unwrap();
        let account_id: Uuid = sqlx::query_scalar(
            r#"INSERT INTO connector_accounts
               (company_id,provider,account_ref,auth_state,token_expires_at)
               VALUES($1,'github','primary',$2,now()-interval '1 minute') RETURNING id"#,
        )
        .bind(company_id)
        .bind(sqlx::types::Json(
            serde_json::json!({"access_token":"expired-token"}),
        ))
        .fetch_one(&pool)
        .await
        .unwrap();
        let result = get_access_token(&pool, account_id).await;
        assert!(matches!(result, Err(CredentialError::NeedsReconsent)));
        let status: Option<String> =
            sqlx::query_scalar("SELECT token_refresh_status FROM connector_accounts WHERE id=$1")
                .bind(account_id)
                .fetch_one(&pool)
                .await
                .unwrap();
        assert_eq!(status.as_deref(), Some("needs_reconsent"));
    }
}
