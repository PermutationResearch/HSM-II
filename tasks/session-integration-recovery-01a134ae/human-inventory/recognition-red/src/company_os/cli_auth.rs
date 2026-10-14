//! Short-lived access and rotating refresh lifecycle for browser-authorized CLI principals.

use axum::{extract::State, http::StatusCode, routing::post, Json, Router};
use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine as _};
use serde::Deserialize;
use serde_json::{json, Value};
use sqlx::Row;
use std::time::Instant;
use uuid::Uuid;

use crate::console::ConsoleState;

use super::work_package_governance::{hash_principal_token, mint_principal_token};
use super::{db_err, no_db};

const ACCESS_HOURS: i64 = 1;
const DEVICE_REQUEST_TTL_MINUTES: i32 = 10;
pub(super) const BROWSER_CODE_TTL_MINUTES: i32 = 5;
pub(super) const MAX_PENDING_EXCHANGES: i64 = 10_000;
const CLI_SCOPES: [&str; 7] = [
    "company_os:connectors",
    "company_os:customers",
    "company_os:memory",
    "company_os:tasks",
    "company_os:tools",
    "company_os:validation",
    "company_os:workspace_files",
];

#[derive(Debug, Deserialize)]
struct RefreshBody {
    company_id: Uuid,
    refresh_token: String,
}

#[derive(Deserialize)]
struct DeviceAuthorizationBody {
    client_id: String,
    scopes: Vec<String>,
}

#[derive(Deserialize)]
struct DeviceAuthorizationLookupBody {
    user_code: String,
}

#[derive(Clone, Deserialize)]
struct TokenExchangeBody {
    client_id: String,
    grant_type: String,
    #[serde(default)]
    code: Option<String>,
    #[serde(default)]
    code_verifier: Option<String>,
    #[serde(default)]
    device_code: Option<String>,
}

pub(super) fn router() -> Router<ConsoleState> {
    Router::new()
        .route(
            "/api/company/cli-auth/device-authorizations",
            post(create_device_authorization),
        )
        .route(
            "/api/company/cli-auth/device-authorizations/lookup",
            post(lookup_device_authorization),
        )
        .route(
            "/api/company/cli-auth/token-exchange",
            post(exchange_authorization),
        )
        .route("/api/company/cli-auth/refresh", post(refresh))
        .route(
            "/api/company/cli-auth/mcp-credential",
            post(issue_mcp_credential),
        )
        .route("/api/company/cli-auth/session", post(status))
        .route("/api/company/cli-auth/revoke", post(revoke))
}

fn cli_auth_error(status: StatusCode, code: &'static str) -> (StatusCode, Json<Value>) {
    let state = match code {
        "authorization_pending" | "slow_down" => "pending",
        "cli_grants_unavailable" => "unavailable",
        "host_unreachable" => "unknown",
        _ => "failed",
    };
    (
        status,
        Json(json!({ "state": state, "error": code, "code": code })),
    )
}

fn opaque_cli_code(bytes: usize) -> String {
    use rand::RngCore;
    let mut random = vec![0; bytes];
    rand::thread_rng().fill_bytes(&mut random);
    URL_SAFE_NO_PAD.encode(random)
}

pub(super) fn new_authorization_code() -> String {
    opaque_cli_code(32)
}

pub(crate) fn new_user_code() -> String {
    use rand::RngCore;
    const ALPHABET: &[u8; 32] = b"ABCDEFGHJKLMNPQRSTUVWXYZ23456789";
    let mut random = [0; 8];
    rand::thread_rng().fill_bytes(&mut random);
    let code: String = random
        .iter()
        .map(|byte| ALPHABET[(byte & 31) as usize] as char)
        .collect();
    format!("{}-{}", &code[..4], &code[4..])
}

pub(super) fn normalize_user_code(code: &str) -> Option<String> {
    let normalized: String = code
        .trim()
        .chars()
        .filter(|character| *character != '-')
        .map(|character| character.to_ascii_uppercase())
        .collect();
    if normalized.len() != 8
        || !normalized
            .bytes()
            .all(|character| b"ABCDEFGHJKLMNPQRSTUVWXYZ23456789".contains(&character))
    {
        return None;
    }
    Some(format!("{}-{}", &normalized[..4], &normalized[4..]))
}

fn fixed_cli_scopes(mut scopes: Vec<String>) -> Option<Vec<String>> {
    scopes
        .iter_mut()
        .for_each(|scope| *scope = scope.trim().to_string());
    scopes.sort();
    scopes.dedup();
    (scopes.iter().map(String::as_str).eq(CLI_SCOPES)).then_some(scopes)
}

fn exchange_context(id: Uuid, purpose: &str) -> String {
    format!("host-cli-auth-exchange:v1:{id}:{purpose}")
}

pub(super) fn encrypt_exchange_payload(
    id: Uuid,
    purpose: &str,
    payload: &str,
) -> Result<String, String> {
    super::workspace_catalog::encrypt_credential_secret_for(&exchange_context(id, purpose), payload)
}

pub(super) fn decrypt_exchange_payload(
    id: Uuid,
    purpose: &str,
    envelope: &str,
) -> Result<String, String> {
    super::workspace_catalog::decrypt_company_secret_stored_for(
        &exchange_context(id, purpose),
        envelope,
    )
}

async fn create_device_authorization(
    State(st): State<ConsoleState>,
    Json(body): Json<DeviceAuthorizationBody>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let Some(ref pool) = st.company_db else {
        return Err(cli_auth_error(
            StatusCode::SERVICE_UNAVAILABLE,
            "cli_grants_unavailable",
        ));
    };
    if body.client_id != "companyos-cli" {
        return Err(cli_auth_error(
            StatusCode::BAD_REQUEST,
            "invalid_client_or_scope",
        ));
    }
    let Some(scopes) = fixed_cli_scopes(body.scopes) else {
        return Err(cli_auth_error(
            StatusCode::BAD_REQUEST,
            "invalid_client_or_scope",
        ));
    };
    let device_code = opaque_cli_code(32);
    let device_code_hash = hash_principal_token(&device_code);
    let mut tx = pool
        .begin()
        .await
        .map_err(|error| db_err("cli auth device authorization begin", error))?;
    sqlx::query("SELECT pg_advisory_xact_lock(hashtext('hsm.host_cli_auth_exchanges'),hashtext('capacity'))")
        .execute(&mut *tx)
        .await
        .map_err(|error| db_err("cli auth device authorization capacity lock", error))?;
    sqlx::query("DELETE FROM host_cli_auth_exchanges WHERE expires_at<=clock_timestamp()")
        .execute(&mut *tx)
        .await
        .map_err(|error| db_err("cli auth device authorization cleanup", error))?;
    let active: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM host_cli_auth_exchanges WHERE expires_at>clock_timestamp()",
    )
    .fetch_one(&mut *tx)
    .await
    .map_err(|error| db_err("cli auth device authorization bound", error))?;
    if active >= MAX_PENDING_EXCHANGES {
        return Err(cli_auth_error(
            StatusCode::TOO_MANY_REQUESTS,
            "authorization_requests_full",
        ));
    }
    let mut user_code = None;
    for _ in 0..3 {
        let candidate = new_user_code();
        let inserted = sqlx::query(
            r#"INSERT INTO host_cli_auth_exchanges(
                   client_id,exchange_kind,exchange_state,device_code_hash,user_code_hash,scopes,expires_at)
               VALUES($1,'device','pending',$2,$3,$4,clock_timestamp()+make_interval(mins=>$5))
               ON CONFLICT DO NOTHING"#,
        )
        .bind(&body.client_id)
        .bind(&device_code_hash)
        .bind(hash_principal_token(&candidate))
        .bind(&scopes)
        .bind(DEVICE_REQUEST_TTL_MINUTES)
        .execute(&mut *tx)
        .await
        .map_err(|error| db_err("cli auth device authorization create", error))?;
        if inserted.rows_affected() == 1 {
            user_code = Some(candidate);
            break;
        }
    }
    let Some(user_code) = user_code else {
        return Err(cli_auth_error(
            StatusCode::SERVICE_UNAVAILABLE,
            "authorization_code_generation_failed",
        ));
    };
    tx.commit()
        .await
        .map_err(|error| db_err("cli auth device authorization commit", error))?;
    Ok(Json(json!({
        "device_code": device_code,
        "user_code": user_code,
        "expires_in": DEVICE_REQUEST_TTL_MINUTES * 60,
        "interval": 5,
    })))
}

async fn lookup_device_authorization(
    State(st): State<ConsoleState>,
    Json(body): Json<DeviceAuthorizationLookupBody>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let Some(ref pool) = st.company_db else {
        return Err(cli_auth_error(
            StatusCode::SERVICE_UNAVAILABLE,
            "cli_grants_unavailable",
        ));
    };
    let Some(user_code) = normalize_user_code(&body.user_code) else {
        return Err(cli_auth_error(StatusCode::NOT_FOUND, "device_code_invalid"));
    };
    let mut tx = pool
        .begin()
        .await
        .map_err(|error| db_err("cli auth device lookup begin", error))?;
    let pending = sqlx::query(
        r#"UPDATE host_cli_auth_exchanges
              SET review_attempts=review_attempts+1
            WHERE user_code_hash=$1 AND exchange_kind='device'
              AND exchange_state='pending' AND expires_at>clock_timestamp()
              AND review_attempts<20
          RETURNING scopes"#,
    )
    .bind(hash_principal_token(&user_code))
    .fetch_optional(&mut *tx)
    .await
    .map_err(|error| db_err("cli auth device lookup", error))?;
    if let Some(row) = pending {
        let scopes = row.get::<Vec<String>, _>("scopes");
        tx.commit()
            .await
            .map_err(|error| db_err("cli auth device lookup commit", error))?;
        return Ok(Json(json!({ "state": "pending", "scopes": scopes })));
    }
    let approved = sqlx::query_scalar::<_, bool>(
        r#"SELECT EXISTS(SELECT 1 FROM host_cli_auth_exchanges
              WHERE user_code_hash=$1 AND exchange_kind='device'
                AND exchange_state='approved' AND expires_at>clock_timestamp())"#,
    )
    .bind(hash_principal_token(&user_code))
    .fetch_one(&mut *tx)
    .await
    .map_err(|error| db_err("cli auth device lookup status", error))?;
    if approved {
        tx.commit()
            .await
            .map_err(|error| db_err("cli auth device lookup status commit", error))?;
        return Ok(Json(json!({ "state": "approved", "scopes": CLI_SCOPES })));
    }
    let expired: bool = sqlx::query_scalar(
        r#"SELECT EXISTS(SELECT 1 FROM host_cli_auth_exchanges
              WHERE user_code_hash=$1 AND exchange_kind='device'
                AND expires_at<=clock_timestamp())"#,
    )
    .bind(hash_principal_token(&user_code))
    .fetch_one(&mut *tx)
    .await
    .map_err(|error| db_err("cli auth device lookup expiry", error))?;
    tx.commit()
        .await
        .map_err(|error| db_err("cli auth device lookup status commit", error))?;
    if expired {
        Err(cli_auth_error(StatusCode::GONE, "device_code_expired"))
    } else {
        Err(cli_auth_error(StatusCode::NOT_FOUND, "device_code_invalid"))
    }
}

async fn exchange_authorization(
    State(st): State<ConsoleState>,
    Json(body): Json<TokenExchangeBody>,
) -> Result<(StatusCode, Json<Value>), (StatusCode, Json<Value>)> {
    let Some(ref pool) = st.company_db else {
        return Err(cli_auth_error(
            StatusCode::SERVICE_UNAVAILABLE,
            "cli_grants_unavailable",
        ));
    };
    if body.client_id != "companyos-cli" {
        return Err(cli_auth_error(StatusCode::BAD_REQUEST, "invalid_client"));
    }
    let mut tx = pool
        .begin()
        .await
        .map_err(|error| db_err("cli auth exchange begin", error))?;
    let row = match body.grant_type.as_str() {
        "authorization_code" => {
            let (Some(code), Some(verifier)) =
                (body.code.as_deref(), body.code_verifier.as_deref())
            else {
                return Err(cli_auth_error(StatusCode::BAD_REQUEST, "invalid_request"));
            };
            if !(43..=128).contains(&verifier.len())
                || !verifier
                    .bytes()
                    .all(|byte| byte.is_ascii_alphanumeric() || b"-._~".contains(&byte))
            {
                return Err(cli_auth_error(StatusCode::BAD_REQUEST, "invalid_grant"));
            }
            sqlx::query(
                r#"SELECT id,code_challenge,exchange_state,company_id,session_id,
                          grant_envelope,expires_at>clock_timestamp() AS live
                     FROM host_cli_auth_exchanges
                    WHERE browser_code_hash=$1 AND exchange_kind='browser'
                    FOR UPDATE"#,
            )
            .bind(hash_principal_token(code))
            .fetch_optional(&mut *tx)
            .await
            .map_err(|error| db_err("cli auth browser exchange lookup", error))?
            .filter(|row| {
                if !row.get::<bool, _>("live")
                    || row.get::<String, _>("exchange_state") != "approved"
                {
                    return false;
                }
                let expected = row.get::<String, _>("code_challenge");
                use sha2::Digest;
                let actual = URL_SAFE_NO_PAD.encode(sha2::Sha256::digest(verifier.as_bytes()));
                actual == expected
            })
        }
        "urn:ietf:params:oauth:grant-type:device_code" => {
            let Some(device_code) = body.device_code.as_deref() else {
                return Err(cli_auth_error(StatusCode::BAD_REQUEST, "invalid_request"));
            };
            let row = sqlx::query(
                r#"SELECT id,exchange_state,company_id,session_id,grant_envelope,
                          expires_at>clock_timestamp() AS live
                     FROM host_cli_auth_exchanges
                    WHERE device_code_hash=$1 AND exchange_kind='device'
                    FOR UPDATE"#,
            )
            .bind(hash_principal_token(device_code))
            .fetch_optional(&mut *tx)
            .await
            .map_err(|error| db_err("cli auth device exchange lookup", error))?;
            let Some(row) = row.filter(|row| row.get::<bool, _>("live")) else {
                return Err(cli_auth_error(StatusCode::BAD_REQUEST, "invalid_grant"));
            };
            if row.get::<String, _>("exchange_state") == "pending" {
                let id = row.get::<Uuid, _>("id");
                let polled = sqlx::query_scalar::<_, bool>(
                    r#"UPDATE host_cli_auth_exchanges
                          SET poll_count=poll_count+1,last_polled_at=clock_timestamp()
                        WHERE id=$1 AND poll_count<600
                          AND (last_polled_at IS NULL
                               OR last_polled_at<=clock_timestamp()-INTERVAL '4 seconds')
                    RETURNING TRUE"#,
                )
                .bind(id)
                .fetch_optional(&mut *tx)
                .await
                .map_err(|error| db_err("cli auth device poll bound", error))?
                .unwrap_or(false);
                tx.commit()
                    .await
                    .map_err(|error| db_err("cli auth pending poll commit", error))?;
                if polled {
                    return Err(cli_auth_error(
                        StatusCode::PRECONDITION_REQUIRED,
                        "authorization_pending",
                    ));
                }
                return Err(cli_auth_error(StatusCode::TOO_MANY_REQUESTS, "slow_down"));
            }
            Some(row)
        }
        _ => {
            return Err(cli_auth_error(
                StatusCode::BAD_REQUEST,
                "unsupported_grant_type",
            ));
        }
    };
    let Some(row) = row else {
        return Err(cli_auth_error(StatusCode::BAD_REQUEST, "invalid_grant"));
    };
    let id = row.get::<Uuid, _>("id");
    let company_id = row.get::<Uuid, _>("company_id");
    let session_id = row.get::<Uuid, _>("session_id");
    let envelope = row.get::<String, _>("grant_envelope");
    let payload = decrypt_exchange_payload(id, "grant", &envelope)
        .map_err(|error| db_err("cli auth exchange decrypt", error))?;
    let grant: Value = serde_json::from_str(&payload)
        .map_err(|error| db_err("cli auth exchange payload", error))?;
    let refresh_token = grant
        .get("refresh_token")
        .and_then(Value::as_str)
        .ok_or_else(|| cli_auth_error(StatusCode::BAD_REQUEST, "invalid_grant"))?;
    sqlx::query("SELECT company_set_tenant_context($1)")
        .bind(company_id)
        .execute(&mut *tx)
        .await
        .map_err(|error| db_err("cli auth exchange tenant context", error))?;
    if resolve_cli_principal(&mut tx, company_id, refresh_token)
        .await
        .is_err()
    {
        return Err(cli_auth_error(StatusCode::BAD_REQUEST, "invalid_grant"));
    }
    sqlx::query(
        "UPDATE host_cli_auth_exchanges SET exchanged_at=COALESCE(exchanged_at,clock_timestamp()) WHERE id=$1",
    )
    .bind(id)
    .execute(&mut *tx)
    .await
    .map_err(|error| db_err("cli auth exchange receipt state", error))?;
    tx.commit()
        .await
        .map_err(|error| db_err("cli auth exchange commit", error))?;
    let mut grant = grant;
    if let Some(object) = grant.as_object_mut() {
        object.insert("token_type".into(), json!("Bearer"));
        object.insert("expires_in".into(), json!(ACCESS_HOURS * 3600));
        object.insert("session_id".into(), json!(session_id));
    }
    Ok((StatusCode::OK, Json(grant)))
}

fn bad_request(message: &str) -> (StatusCode, Json<Value>) {
    (StatusCode::BAD_REQUEST, Json(json!({ "error": message })))
}

async fn resolve_cli_principal(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    company_id: Uuid,
    token: &str,
) -> Result<(Uuid, Uuid, String, String, Vec<String>), (StatusCode, Json<Value>)> {
    if token.len() < 32 || token.len() > 512 {
        return Err(bad_request("invalid CLI refresh credential"));
    }
    sqlx::query("SELECT company_set_tenant_context($1)")
        .bind(company_id)
        .execute(&mut **tx)
        .await
        .map_err(|error| db_err("cli auth tenant context", error))?;
    let refresh: Option<(Uuid, String)> = sqlx::query_as(
        "SELECT token_id,principal FROM company_cli_authenticate_refresh_token($1,$2,FALSE)",
    )
    .bind(company_id)
    .bind(hash_principal_token(token))
    .fetch_optional(&mut **tx)
    .await
    .map_err(|error| db_err("cli auth refresh-purpose verification", error))?;
    let Some((token_id, principal)) = refresh else {
        return Err((
            StatusCode::UNAUTHORIZED,
            Json(json!({ "error": "invalid, expired, or revoked CLI refresh credential" })),
        ));
    };
    let identity = sqlx::query(
        r#"SELECT agent.id, company.slug
             FROM company_principal_tokens token
             JOIN company_agents agent
               ON agent.company_id=token.company_id
              AND agent.id=token.principal_id
              AND token.principal_kind='company_agent'
              AND agent.status='active'
              AND agent.role='worker'
              AND agent.adapter_type='companyos-cli'
             JOIN companies company ON company.id=token.company_id
            WHERE token.company_id=$1 AND token.id=$2
              AND agent.name=$3 AND agent.name LIKE 'companyos-cli-%'"#,
    )
    .bind(company_id)
    .bind(token_id)
    .bind(&principal)
    .fetch_optional(&mut **tx)
    .await
    .map_err(|error| db_err("cli auth isolated principal", error))?
    .ok_or_else(|| {
        (
            StatusCode::FORBIDDEN,
            Json(json!({ "error": "credential is not an isolated Company OS CLI session" })),
        )
    })?;
    let agent_id = identity.get::<Uuid, _>("id");
    let company_slug = identity.get::<String, _>("slug");
    let scopes = sqlx::query_scalar::<_, String>(
        r#"SELECT action_scope FROM company_delegations
            WHERE company_id=$1 AND grantee_kind='company_agent' AND grantee_id=$2
              AND status='active' AND expires_at>now()
              AND (grantor_kind<>'human_membership'
                   OR company_human_cli_delegation_root_is_live(company_id, id))
            ORDER BY action_scope"#,
    )
    .bind(company_id)
    .bind(agent_id)
    .fetch_all(&mut **tx)
    .await
    .map_err(|error| db_err("cli auth scopes", error))?;
    if scopes.is_empty() {
        return Err((
            StatusCode::FORBIDDEN,
            Json(json!({ "error": "CLI session has no active delegated scopes" })),
        ));
    }
    Ok((token_id, agent_id, principal, company_slug, scopes))
}

async fn lock_cli_session_tx(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    company_id: Uuid,
    agent_id: Uuid,
) -> Result<(), (StatusCode, Json<Value>)> {
    // Every lifecycle mutation takes the principal lock before any token row.
    // The database routines repeat this lock when they bind the refresh actor;
    // taking it here first prevents refresh/logout and owner-driven lapse from
    // deadlocking while they revoke the session's token set.
    let active: Option<Uuid> = sqlx::query_scalar(
        r#"SELECT id FROM company_agents
            WHERE company_id=$1 AND id=$2 AND adapter_type='companyos-cli'
              AND role='worker' AND status='active'
            FOR UPDATE"#,
    )
    .bind(company_id)
    .bind(agent_id)
    .fetch_optional(&mut **tx)
    .await
    .map_err(|error| db_err("lock CLI session authority", error))?;
    if active.is_none() {
        return Err((
            StatusCode::UNAUTHORIZED,
            Json(json!({ "error": "invalid, expired, or revoked CLI refresh credential" })),
        ));
    }
    Ok(())
}

async fn status(
    State(st): State<ConsoleState>,
    Json(body): Json<RefreshBody>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let Some(ref pool) = st.company_db else {
        return Err(no_db());
    };
    let mut tx = pool
        .begin()
        .await
        .map_err(|error| db_err("cli auth status", error))?;
    let (token_id, agent_id, principal, company_slug, scopes) =
        resolve_cli_principal(&mut tx, body.company_id, body.refresh_token.trim()).await?;
    let refresh_expires_at: Option<String> = sqlx::query_scalar(
        "SELECT expires_at::text FROM company_principal_tokens WHERE company_id=$1 AND id=$2",
    )
    .bind(body.company_id)
    .bind(token_id)
    .fetch_optional(&mut *tx)
    .await
    .map_err(|error| db_err("cli auth status expiry", error))?
    .flatten();
    tx.commit()
        .await
        .map_err(|error| db_err("cli auth status commit", error))?;
    Ok(Json(json!({
        "authenticated": true,
        "session_id": agent_id,
        "company_id": body.company_id,
        "company_slug": company_slug,
        "principal": principal,
        "scopes": scopes,
        "refresh_expires_at": refresh_expires_at,
    })))
}

async fn refresh(
    State(st): State<ConsoleState>,
    Json(body): Json<RefreshBody>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let Some(ref pool) = st.company_db else {
        return Err(no_db());
    };
    let started_at = chrono::Utc::now();
    let started = Instant::now();
    let company_id = body.company_id;
    let refresh_token = body.refresh_token.trim();
    let caller_hash = hash_principal_token(refresh_token);
    let mut tx = company_os_core::database::begin_tenant_transaction(pool, body.company_id)
        .await
        .map_err(|error| db_err("cli auth refresh", error))?;
    let mcp_credential_id: Option<Uuid> =
        sqlx::query_scalar("SELECT company_cli_mcp_refresh_identity($1,$2)")
            .bind(body.company_id)
            .bind(&caller_hash)
            .fetch_one(&mut *tx)
            .await
            .map_err(|error| db_err("cli auth MCP credential identity", error))?;
    let result: Result<Json<Value>, (StatusCode, Json<Value>)> = async move {
    let (refresh_id, agent_id, principal, company_slug, scopes) =
        resolve_cli_principal(&mut tx, body.company_id, refresh_token).await?;
    lock_cli_session_tx(&mut tx, body.company_id, agent_id).await?;

    let old_access_candidates = sqlx::query_scalar::<_, Uuid>(
        r#"SELECT id FROM company_principal_tokens
            WHERE company_id=$1 AND principal_kind='company_agent' AND principal_id=$2
              AND id<>$3 AND status='active' AND (expires_at IS NULL OR expires_at>now())
              AND NOT company_cli_is_refresh_token($1,id)
            ORDER BY created_at,id"#,
    )
    .bind(body.company_id)
    .bind(agent_id)
    .bind(refresh_id)
    .fetch_all(&mut *tx)
    .await
    .map_err(|error| db_err("cli auth old access lookup", error))?;
    for token_id in old_access_candidates {
        // The runtime role can read token metadata but cannot take row locks
        // directly. This definer function takes the same transaction-scoped
        // lock and rechecks that the token is still active.
        let locked: Option<String> =
            sqlx::query_scalar("SELECT company_principal_token_lock_for_rotation($1,$2)")
                .bind(body.company_id)
                .bind(token_id)
                .fetch_one(&mut *tx)
                .await
                .map_err(|error| db_err("cli auth old access lock", error))?;
        if locked.is_none() {
            continue;
        }
        let _: i64 = sqlx::query_scalar(
            "SELECT company_cli_session_token_revoke_authenticated($1,$2,'cli_access_replaced',$3,$4)",
        )
        .bind(body.company_id)
        .bind(token_id)
        .bind(&principal)
        .bind(&caller_hash)
        .fetch_one(&mut *tx)
        .await
        .map_err(|error| db_err("cli auth old access revoke", error))?;
    }

    let access_token = mint_principal_token();
    let access = sqlx::query(
        "SELECT id, expires_at FROM company_cli_access_token_issue_authenticated($1,$2,$3,$4)",
    )
    .bind(body.company_id)
    .bind(&principal)
    .bind(hash_principal_token(&access_token))
    .bind(&caller_hash)
    .fetch_one(&mut *tx)
    .await
    .map_err(|error| db_err("cli auth access issue", error))?;

    let new_refresh_token = mint_principal_token();
    let rotated = sqlx::query(
        "SELECT id, expires_at FROM company_cli_refresh_token_rotate_authenticated($1,$2,$3,$4,$5)",
    )
    .bind(body.company_id)
    .bind(refresh_id)
    .bind(hash_principal_token(&new_refresh_token))
    .bind(&principal)
    .bind(&caller_hash)
    .fetch_one(&mut *tx)
    .await
    .map_err(|error| db_err("cli auth refresh rotation", error))?;
    tx.commit()
        .await
        .map_err(|error| db_err("cli auth refresh commit", error))?;

    Ok(Json(json!({
        "token_type": "Bearer",
        "access_token": access_token,
        "expires_in": ACCESS_HOURS * 3600,
        "access_expires_at": access.get::<Option<String>, _>("expires_at"),
        "refresh_token": new_refresh_token,
        "refresh_expires_at": rotated.get::<Option<String>, _>("expires_at"),
        "session_id": agent_id,
        "company_id": body.company_id,
        "company_slug": company_slug,
        "principal": principal,
        "scopes": scopes,
    })))
    }.await;
    if let Some(credential_id) = mcp_credential_id {
        let outcome = if result.is_ok() { "success" } else { "failure" };
        let reason = result.as_ref().err().map(|error| match error.0 {
            StatusCode::UNAUTHORIZED => "credential_rejected",
            StatusCode::FORBIDDEN => "authority_revoked",
            StatusCode::BAD_REQUEST => "invalid_request",
            _ => "refresh_failed",
        });
        if let Err(error) = record_mcp_refresh_attempt(
            pool,
            company_id,
            credential_id,
            outcome,
            reason,
            started_at,
            started.elapsed(),
        )
        .await
        {
            tracing::warn!(%error, "MCP refresh outcome recording unavailable");
        }
    }
    result
}

async fn record_mcp_refresh_attempt(
    pool: &sqlx::PgPool,
    company_id: Uuid,
    credential_id: Uuid,
    outcome: &str,
    reason_code: Option<&str>,
    started_at: chrono::DateTime<chrono::Utc>,
    elapsed: std::time::Duration,
) -> Result<(), sqlx::Error> {
    let mut tx = company_os_core::database::begin_tenant_transaction(pool, company_id).await?;
    let rejected_credential = matches!(
        reason_code,
        Some("credential_rejected" | "authority_revoked")
    );
    // A rejected or replayed generation is recorded once; a transient server
    // failure can be retried and each completed attempt still counts.
    let attempt_id = if rejected_credential {
        credential_id
    } else {
        Uuid::new_v4()
    };
    sqlx::query(
        "INSERT INTO company_operational_refresh_attempts
         (attempt_id,company_id,source,provider,account_id,outcome,reason_code,duration_ms,started_at)
         SELECT $1,$2,'company_os_mcp_client','company_os',$3,$4,$5,$6,$7
         WHERE NOT $8 OR NOT EXISTS (
           SELECT 1 FROM company_operational_refresh_attempts
           WHERE company_id=$2 AND source='company_os_mcp_client'
             AND account_id=$3 AND outcome='success')
           AND NOT EXISTS (
             SELECT 1 FROM company_principal_tokens
             WHERE company_id=$2 AND rotated_from=$3)
         ON CONFLICT (attempt_id) DO NOTHING",
    )
    .bind(attempt_id)
    .bind(company_id)
    .bind(credential_id)
    .bind(outcome)
    .bind(reason_code)
    .bind(elapsed.as_millis().min(i32::MAX as u128) as i32)
    .bind(started_at)
    .bind(rejected_credential)
    .execute(&mut *tx)
    .await?;
    sqlx::query("DELETE FROM company_operational_refresh_attempts WHERE company_id=$1 AND finished_at < now()-interval '90 days'")
        .bind(company_id).execute(&mut *tx).await?;
    tx.commit().await
}

async fn issue_mcp_credential(
    State(st): State<ConsoleState>,
    Json(body): Json<RefreshBody>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let Some(ref pool) = st.company_db else {
        return Err(no_db());
    };
    let refresh_token = body.refresh_token.trim();
    let caller_hash = hash_principal_token(refresh_token);
    let mut tx = company_os_core::database::begin_tenant_transaction(pool, body.company_id)
        .await
        .map_err(|error| db_err("MCP credential begin", error))?;
    let (_, agent_id, principal, company_slug, scopes) =
        resolve_cli_principal(&mut tx, body.company_id, refresh_token).await?;
    lock_cli_session_tx(&mut tx, body.company_id, agent_id).await?;
    let new_refresh_token = mint_principal_token();
    let row = sqlx::query(
        "SELECT id, expires_at FROM company_cli_mcp_refresh_token_issue_authenticated($1,$2,$3,$4)",
    )
    .bind(body.company_id)
    .bind(&principal)
    .bind(&caller_hash)
    .bind(hash_principal_token(&new_refresh_token))
    .fetch_one(&mut *tx)
    .await
    .map_err(|error| db_err("MCP credential issue", error))?;
    tx.commit()
        .await
        .map_err(|error| db_err("MCP credential commit", error))?;
    Ok(Json(json!({
        "refresh_token": new_refresh_token,
        "refresh_expires_at": row.get::<Option<String>, _>("expires_at"),
        "session_id": agent_id, "company_id": body.company_id,
        "company_slug": company_slug, "principal": principal, "scopes": scopes,
    })))
}

async fn revoke(
    State(st): State<ConsoleState>,
    Json(body): Json<RefreshBody>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let Some(ref pool) = st.company_db else {
        return Err(no_db());
    };
    let refresh_token = body.refresh_token.trim();
    let caller_hash = hash_principal_token(refresh_token);
    let mut tx = company_os_core::database::begin_tenant_transaction(pool, body.company_id)
        .await
        .map_err(|error| db_err("cli auth revoke", error))?;
    let (refresh_id, agent_id, principal, _, _) =
        resolve_cli_principal(&mut tx, body.company_id, refresh_token).await?;
    lock_cli_session_tx(&mut tx, body.company_id, agent_id).await?;
    let token_candidates = sqlx::query_scalar::<_, Uuid>(
        r#"SELECT id FROM company_principal_tokens
            WHERE company_id=$1 AND principal_kind='company_agent' AND principal_id=$2
              AND status='active' AND (expires_at IS NULL OR expires_at>now())
            ORDER BY (id=$3), created_at"#,
    )
    .bind(body.company_id)
    .bind(agent_id)
    .bind(refresh_id)
    .fetch_all(&mut *tx)
    .await
    .map_err(|error| db_err("cli auth revoke lookup", error))?;
    let mut token_ids = Vec::with_capacity(token_candidates.len());
    for token_id in token_candidates {
        let locked: Option<String> =
            sqlx::query_scalar("SELECT company_principal_token_lock_for_rotation($1,$2)")
                .bind(body.company_id)
                .bind(token_id)
                .fetch_one(&mut *tx)
                .await
                .map_err(|error| db_err("cli auth revoke lock", error))?;
        if locked.is_some() {
            token_ids.push(token_id);
        }
    }
    token_ids.sort_by_key(|id| *id == refresh_id);
    for token_id in token_ids {
        let _: i64 = sqlx::query_scalar(
            "SELECT company_cli_session_token_revoke_authenticated($1,$2,'cli_logout',$3,$4)",
        )
        .bind(body.company_id)
        .bind(token_id)
        .bind(&principal)
        .bind(&caller_hash)
        .fetch_one(&mut *tx)
        .await
        .map_err(|error| db_err("cli auth token revoke", error))?;
    }
    sqlx::query("UPDATE company_agents SET status='inactive',updated_at=now() WHERE company_id=$1 AND id=$2")
        .bind(body.company_id)
        .bind(agent_id)
        .execute(&mut *tx)
        .await
        .map_err(|error| db_err("cli auth principal retire", error))?;
    tx.commit()
        .await
        .map_err(|error| db_err("cli auth revoke commit", error))?;
    Ok(Json(json!({ "revoked": true, "session_id": agent_id })))
}

#[cfg(test)]
mod tests {
    use super::*;
    use sha2::Digest;

    struct SeededCliSession {
        company_id: Uuid,
        other_company_id: Uuid,
        agent_id: Uuid,
        refresh_id: Uuid,
        refresh_token: String,
        access_id: Uuid,
        access_token: String,
        owner_token_id: Uuid,
        state: ConsoleState,
    }

    async fn seed_cli_session(pool: &sqlx::PgPool, slug: &str) -> SeededCliSession {
        let company_id: Uuid = sqlx::query_scalar(
            "INSERT INTO companies(slug,display_name) VALUES($1,$2) RETURNING id",
        )
        .bind(slug)
        .bind(format!("{slug} company"))
        .fetch_one(pool)
        .await
        .expect("seed CLI company");
        let other_company_id: Uuid = sqlx::query_scalar(
            "INSERT INTO companies(slug,display_name) VALUES($1,$2) RETURNING id",
        )
        .bind(format!("{slug}-other"))
        .bind(format!("{slug} other company"))
        .fetch_one(pool)
        .await
        .expect("seed other company");
        let owner_id: Uuid = sqlx::query_scalar(
            "INSERT INTO company_agents(company_id,name,role,status) VALUES($1,'owner','owner','active') RETURNING id",
        )
        .bind(company_id)
        .fetch_one(pool)
        .await
        .expect("seed CLI owner");
        let agent_id: Uuid = sqlx::query_scalar(
            "INSERT INTO company_agents(company_id,name,role,status,adapter_type,adapter_config) VALUES($1,$2,'worker','active','companyos-cli',$3) RETURNING id",
        )
        .bind(company_id)
        .bind(format!("companyos-cli-{slug}"))
        .bind(json!({ "ephemeral_session": true }))
        .fetch_one(pool)
        .await
        .expect("seed isolated CLI principal");
        sqlx::query(
            r#"INSERT INTO company_delegations
               (company_id,grantor,grantee,action_scope,expires_at,
                grantor_kind,grantor_id,grantee_kind,grantee_id)
               VALUES($1,'owner',$2,'company_os:tasks',now()+interval '90 days',
                      'company_agent',$3,'company_agent',$4)"#,
        )
        .bind(company_id)
        .bind(format!("companyos-cli-{slug}"))
        .bind(owner_id)
        .bind(agent_id)
        .execute(pool)
        .await
        .expect("seed CLI scope");

        let refresh_token = format!("hsmp_cli_refresh_{slug}_{}", "r".repeat(48));
        let refresh_id: Uuid = sqlx::query_scalar(
            r#"INSERT INTO company_principal_tokens
               (company_id,principal,token_hash,status,expires_at,created_by,principal_kind,principal_id)
               VALUES($1,$2,$3,'active',now()+interval '90 days','owner','company_agent',$4)
               RETURNING id"#,
        )
        .bind(company_id)
        .bind(format!("companyos-cli-{slug}"))
        .bind(hash_principal_token(&refresh_token))
        .bind(agent_id)
        .fetch_one(pool)
        .await
        .expect("seed CLI refresh token");
        let access_token = format!("hsmp_cli_access_{slug}_{}", "a".repeat(48));
        let access_id: Uuid = sqlx::query_scalar(
            r#"INSERT INTO company_principal_tokens
               (company_id,principal,token_hash,status,expires_at,created_by,principal_kind,principal_id)
               VALUES($1,$2,$3,'active',now()+interval '1 hour','owner','company_agent',$4)
               RETURNING id"#,
        )
        .bind(company_id)
        .bind(format!("companyos-cli-{slug}"))
        .bind(hash_principal_token(&access_token))
        .bind(agent_id)
        .fetch_one(pool)
        .await
        .expect("seed CLI access token");
        sqlx::query(
            "INSERT INTO company_cli_refresh_credentials(token_id,company_id) VALUES($1,$2)",
        )
        .bind(refresh_id)
        .bind(company_id)
        .execute(pool)
        .await
        .expect("mark CLI refresh purpose");
        let owner_token_id: Uuid = sqlx::query_scalar(
            r#"INSERT INTO company_principal_tokens
               (company_id,principal,token_hash,status,expires_at,created_by,principal_kind,principal_id)
               VALUES($1,'owner',$2,'active',now()+interval '90 days','owner','company_agent',$3)
               RETURNING id"#,
        )
        .bind(company_id)
        .bind(hash_principal_token(&format!(
            "hsmp_cli_owner_{slug}_{}",
            "o".repeat(48)
        )))
        .bind(owner_id)
        .fetch_one(pool)
        .await
        .expect("seed unrelated owner token");

        SeededCliSession {
            company_id,
            other_company_id,
            agent_id,
            refresh_id,
            refresh_token,
            access_id,
            access_token,
            owner_token_id,
            state: ConsoleState::new(
                std::path::PathBuf::from(format!("/tmp/{slug}")),
                Some(pool.clone()),
            ),
        }
    }

    struct SavedCredentialEnvironment(Vec<(&'static str, Option<String>)>);

    impl SavedCredentialEnvironment {
        fn set(values: &[(&'static str, &'static str)]) -> Self {
            let saved = values
                .iter()
                .map(|(name, _)| (*name, std::env::var(name).ok()))
                .collect();
            for (name, value) in values {
                std::env::set_var(name, value);
            }
            Self(saved)
        }
    }

    impl Drop for SavedCredentialEnvironment {
        fn drop(&mut self) {
            for (name, value) in &self.0 {
                if let Some(value) = value {
                    std::env::set_var(name, value);
                } else {
                    std::env::remove_var(name);
                }
            }
        }
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn host_device_exchange_persists_pending_state_and_bounds_polling(pool: sqlx::PgPool) {
        let seeded = seed_cli_session(&pool, "cli-device-exchange").await;
        let started = create_device_authorization(
            State(seeded.state.clone()),
            Json(DeviceAuthorizationBody {
                client_id: "companyos-cli".into(),
                scopes: CLI_SCOPES
                    .iter()
                    .map(|scope| (*scope).to_string())
                    .collect(),
            }),
        )
        .await
        .expect("host creates the device authorization")
        .0;
        let device_code = started["device_code"].as_str().unwrap().to_string();
        let user_code = started["user_code"].as_str().unwrap().to_string();
        assert_eq!(started["expires_in"], DEVICE_REQUEST_TTL_MINUTES * 60);

        let lookup = lookup_device_authorization(
            State(seeded.state.clone()),
            Json(DeviceAuthorizationLookupBody {
                user_code: user_code.to_lowercase(),
            }),
        )
        .await
        .expect("host finds the pending request")
        .0;
        assert_eq!(lookup["state"], "pending");
        assert_eq!(lookup["scopes"].as_array().unwrap().len(), CLI_SCOPES.len());

        let pending = exchange_authorization(
            State(seeded.state.clone()),
            Json(TokenExchangeBody {
                client_id: "companyos-cli".into(),
                grant_type: "urn:ietf:params:oauth:grant-type:device_code".into(),
                code: None,
                code_verifier: None,
                device_code: Some(device_code.clone()),
            }),
        )
        .await
        .expect_err("unapproved device exchange remains pending");
        assert_eq!(pending.0, StatusCode::PRECONDITION_REQUIRED);
        assert_eq!(pending.1 .0["error"], "authorization_pending");

        let too_soon = exchange_authorization(
            State(seeded.state.clone()),
            Json(TokenExchangeBody {
                client_id: "companyos-cli".into(),
                grant_type: "urn:ietf:params:oauth:grant-type:device_code".into(),
                code: None,
                code_verifier: None,
                device_code: Some(device_code.clone()),
            }),
        )
        .await
        .expect_err("polling faster than the advertised interval is bounded");
        assert_eq!(too_soon.0, StatusCode::TOO_MANY_REQUESTS);
        assert_eq!(too_soon.1 .0["error"], "slow_down");

        let stored: (String, String, i32) = sqlx::query_as(
            "SELECT exchange_state,device_code_hash,poll_count FROM host_cli_auth_exchanges WHERE user_code_hash=$1",
        )
        .bind(hash_principal_token(&user_code))
        .fetch_one(&pool)
        .await
        .expect("device authorization remains persisted");
        assert_eq!(stored.0, "pending");
        assert_eq!(stored.1, hash_principal_token(&device_code));
        assert_eq!(stored.2, 1);

        sqlx::query("UPDATE host_cli_auth_exchanges SET created_at=clock_timestamp()-INTERVAL '2 minutes', expires_at=clock_timestamp()-INTERVAL '1 second' WHERE user_code_hash=$1")
            .bind(hash_principal_token(&user_code))
            .execute(&pool)
            .await
            .expect("expire the exchange");
        let expired = lookup_device_authorization(
            State(seeded.state),
            Json(DeviceAuthorizationLookupBody { user_code }),
        )
        .await
        .expect_err("expired device codes are no longer reviewable");
        assert_eq!(expired.0, StatusCode::GONE);
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn encrypted_cli_exchange_survives_host_recreation_and_retries_after_response_loss(
        pool: sqlx::PgPool,
    ) {
        let _credential_lock = super::super::credential_env_lock().await;
        let _credential_environment = SavedCredentialEnvironment::set(&[
            (
                "HSM_COMPANY_CREDENTIALS_KEY",
                "base64:REREREREREREREREREREREREREREREREREREREREREQ=",
            ),
            ("HSM_COMPANY_CREDENTIALS_KEY_ID", "cli-exchange-test"),
        ]);
        let seeded = seed_cli_session(&pool, "cli-exchange-retry").await;
        let code = new_authorization_code();
        let verifier = "v".repeat(43);
        let challenge = URL_SAFE_NO_PAD.encode(sha2::Sha256::digest(verifier.as_bytes()));
        let exchange_id = Uuid::new_v4();
        let code_envelope = encrypt_exchange_payload(exchange_id, "browser-code", &code)
            .expect("authorization code is encrypted at rest");
        let grant_payload = json!({
            "access_token": &seeded.access_token,
            "refresh_token": &seeded.refresh_token,
            "refresh_expires_at": "2026-12-29 12:00:00+00",
            "session_id": seeded.agent_id,
            "company_id": seeded.company_id,
            "company_slug": "cli-exchange-retry",
            "principal": format!("companyos-cli-cli-exchange-retry"),
            "scopes": ["company_os:tasks"],
        })
        .to_string();
        let grant_envelope = encrypt_exchange_payload(exchange_id, "grant", &grant_payload)
            .expect("credential response is encrypted at rest");
        let state_hash = hash_principal_token(&"s".repeat(40));
        let authorization_id = Uuid::new_v4();
        sqlx::query(
            r#"INSERT INTO host_cli_auth_exchanges(
                   id,client_id,exchange_kind,exchange_state,browser_code_hash,
                   browser_code_envelope,code_challenge,state_hash,scopes,company_id,
                   device_authorization_id,grant_idempotency_key,session_id,company_slug,
                   principal,grant_receipt_id,refresh_expires_at,replaced_sessions,
                   grant_envelope,expires_at)
               VALUES($1,'companyos-cli','browser','approved',$2,$3,$4,$5,$6,$7,$8,$9,
                      $10,$11,$12,$13,$14,0,$15,clock_timestamp()+INTERVAL '5 minutes')"#,
        )
        .bind(exchange_id)
        .bind(hash_principal_token(&code))
        .bind(code_envelope)
        .bind(&challenge)
        .bind(state_hash)
        .bind(
            CLI_SCOPES
                .iter()
                .map(|scope| (*scope).to_string())
                .collect::<Vec<_>>(),
        )
        .bind(seeded.company_id)
        .bind(authorization_id)
        .bind(Uuid::new_v4())
        .bind(seeded.agent_id)
        .bind("cli-exchange-retry")
        .bind("companyos-cli-cli-exchange-retry")
        .bind(Uuid::new_v4())
        .bind("2026-12-29 12:00:00+00")
        .bind(grant_envelope)
        .execute(&pool)
        .await
        .expect("encrypted exchange is persisted by the host");

        let stored: (String, String) = sqlx::query_as(
            "SELECT browser_code_envelope,grant_envelope FROM host_cli_auth_exchanges WHERE id=$1",
        )
        .bind(exchange_id)
        .fetch_one(&pool)
        .await
        .expect("read durable envelopes");
        assert!(!stored.0.contains(&code));
        assert!(!stored.1.contains(&seeded.refresh_token));

        let wrong = exchange_authorization(
            State(seeded.state.clone()),
            Json(TokenExchangeBody {
                client_id: "companyos-cli".into(),
                grant_type: "authorization_code".into(),
                code: Some(code.clone()),
                code_verifier: Some("x".repeat(43)),
                device_code: None,
            }),
        )
        .await
        .expect_err("the PKCE verifier is required");
        assert_eq!(wrong.0, StatusCode::BAD_REQUEST);
        assert_eq!(wrong.1 .0["code"], "invalid_grant");

        let exchange = TokenExchangeBody {
            client_id: "companyos-cli".into(),
            grant_type: "authorization_code".into(),
            code: Some(code),
            code_verifier: Some(verifier),
            device_code: None,
        };
        let first_host =
            ConsoleState::new("/tmp/cli-exchange-first-host".into(), Some(pool.clone()));
        let first = exchange_authorization(State(first_host), Json(exchange.clone()))
            .await
            .expect("PKCE exchange succeeds");
        let second_host = ConsoleState::new(
            "/tmp/cli-exchange-restarted-host".into(),
            Some(pool.clone()),
        );
        let second = exchange_authorization(State(second_host), Json(exchange))
            .await
            .expect("host recreation returns the committed response after a lost reply");
        assert_eq!(first.0, StatusCode::OK);
        assert_eq!(second.0, StatusCode::OK);
        assert_eq!(first.1 .0["refresh_token"], second.1 .0["refresh_token"]);
        assert_eq!(first.1 .0["access_token"], second.1 .0["access_token"]);
        let exchange_count: i64 = sqlx::query_scalar("SELECT count(*) FROM company_agents WHERE company_id=$1 AND adapter_type='companyos-cli'")
            .bind(seeded.company_id)
            .fetch_one(&pool)
            .await
            .expect("count CLI sessions");
        assert_eq!(
            exchange_count, 1,
            "retry reads one session instead of minting another"
        );
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn refresh_purpose_registry_and_actor_binding_helper_are_not_runtime_capabilities(
        pool: sqlx::PgPool,
    ) {
        let helper_executable: bool = sqlx::query_scalar(
            "SELECT has_function_privilege('hsm_company_runtime','public.company_cli_bind_refresh_actor(uuid,text,text)','EXECUTE')",
        )
        .fetch_one(&pool)
        .await
        .expect("inspect runtime helper privilege");
        assert!(
            !helper_executable,
            "only the CLI lifecycle SECURITY DEFINER routines may mint a bound refresh actor"
        );

        let registry_access: bool = sqlx::query_scalar(
            r#"SELECT has_table_privilege('hsm_company_runtime','public.company_cli_refresh_credentials','SELECT')
                    OR has_table_privilege('hsm_company_runtime','public.company_cli_refresh_credentials','INSERT')
                    OR has_table_privilege('hsm_company_runtime','public.company_cli_refresh_credentials','UPDATE')
                    OR has_table_privilege('hsm_company_runtime','public.company_cli_refresh_credentials','DELETE')"#,
        )
        .fetch_one(&pool)
        .await
        .expect("inspect runtime refresh-purpose registry privileges");
        assert!(
            !registry_access,
            "refresh purpose must only be changed or observed through scoped database functions"
        );
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn refresh_waits_for_session_authority_before_locking_access_tokens(pool: sqlx::PgPool) {
        let seeded = seed_cli_session(&pool, "cli-lock-order").await;
        let mut authority_holder =
            company_os_core::database::begin_tenant_transaction(&pool, seeded.company_id)
                .await
                .expect("begin authority-lock holder");
        let locked_agent: Uuid = sqlx::query_scalar(
            "SELECT id FROM company_agents WHERE company_id=$1 AND id=$2 FOR UPDATE",
        )
        .bind(seeded.company_id)
        .bind(seeded.agent_id)
        .fetch_one(&mut *authority_holder)
        .await
        .expect("lock CLI session authority");
        assert_eq!(locked_agent, seeded.agent_id);

        let state = seeded.state.clone();
        let company_id = seeded.company_id;
        let refresh_token = seeded.refresh_token.clone();
        let refresh_task = tokio::spawn(async move {
            refresh(
                State(state),
                Json(RefreshBody {
                    company_id,
                    refresh_token,
                }),
            )
            .await
        });

        let mut waiting_for_authority = false;
        for _ in 0..100 {
            let waiting: bool = sqlx::query_scalar(
                "SELECT EXISTS(SELECT 1 FROM pg_stat_activity WHERE pid<>pg_backend_pid() AND datname=current_database() AND state='active' AND wait_event_type='Lock' AND query ILIKE '%FROM company_agents%')",
            )
            .fetch_one(&pool)
            .await
            .expect("inspect refresh lock wait");
            if waiting {
                waiting_for_authority = true;
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
        assert!(
            waiting_for_authority,
            "refresh reached the held session lock"
        );

        let mut access_probe =
            company_os_core::database::begin_tenant_transaction(&pool, seeded.company_id)
                .await
                .expect("begin access-token lock probe");
        let access_lock: Result<Uuid, sqlx::Error> = sqlx::query_scalar(
            "SELECT id FROM company_principal_tokens WHERE id=$1 FOR UPDATE NOWAIT",
        )
        .bind(seeded.access_id)
        .fetch_one(&mut *access_probe)
        .await;
        access_probe
            .rollback()
            .await
            .expect("finish access-token lock probe");

        authority_holder
            .commit()
            .await
            .expect("release session authority lock");
        let refresh_result = tokio::time::timeout(std::time::Duration::from_secs(5), refresh_task)
            .await
            .expect("refresh completed after authority lock release")
            .expect("refresh task joined");
        refresh_result.expect("refresh succeeds after authority lock release");
        assert!(
            access_lock.is_ok(),
            "refresh must not lock token rows while waiting to revalidate session authority"
        );
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn refresh_rotates_once_and_preserves_company_scope(pool: sqlx::PgPool) {
        let seeded = seed_cli_session(&pool, "cli-refresh").await;
        let access_as_refresh = status(
            State(seeded.state.clone()),
            Json(RefreshBody {
                company_id: seeded.company_id,
                refresh_token: seeded.access_token.clone(),
            }),
        )
        .await
        .expect_err("an access credential cannot enter the refresh lifecycle");
        assert_eq!(access_as_refresh.0, StatusCode::UNAUTHORIZED);

        let mut bearer_tx =
            company_os_core::database::begin_tenant_transaction(&pool, seeded.company_id)
                .await
                .expect("begin ordinary bearer verification");
        let refresh_as_bearer: Option<(Uuid, String)> = sqlx::query_as(
            "SELECT token_id,principal FROM company_authenticate_principal_token($1,$2,FALSE)",
        )
        .bind(seeded.company_id)
        .bind(hash_principal_token(&seeded.refresh_token))
        .fetch_optional(&mut *bearer_tx)
        .await
        .expect("verify refresh credential at the ordinary bearer seam");
        assert!(
            refresh_as_bearer.is_none(),
            "a refresh credential cannot authenticate ordinary bearer authority"
        );
        let access_as_bearer: Option<(Uuid, String)> = sqlx::query_as(
            "SELECT token_id,principal FROM company_authenticate_principal_token($1,$2,FALSE)",
        )
        .bind(seeded.company_id)
        .bind(hash_principal_token(&seeded.access_token))
        .fetch_optional(&mut *bearer_tx)
        .await
        .expect("verify access credential at the ordinary bearer seam");
        assert_eq!(
            access_as_bearer,
            Some((seeded.access_id, format!("companyos-cli-cli-refresh"))),
            "an access credential retains ordinary bearer authority"
        );
        bearer_tx
            .commit()
            .await
            .expect("finish bearer verification");

        let refreshed = refresh(
            State(seeded.state.clone()),
            Json(RefreshBody {
                company_id: seeded.company_id,
                refresh_token: seeded.refresh_token.clone(),
            }),
        )
        .await
        .expect("refresh succeeds")
        .0;
        assert_eq!(refreshed["expires_in"], 3600);
        assert_eq!(refreshed["company_id"], json!(seeded.company_id));
        assert_eq!(refreshed["scopes"], json!(["company_os:tasks"]));
        let rotated = refreshed["refresh_token"]
            .as_str()
            .expect("rotated refresh returned")
            .to_string();
        assert_ne!(rotated, seeded.refresh_token);

        let old_status = status(
            State(seeded.state.clone()),
            Json(RefreshBody {
                company_id: seeded.company_id,
                refresh_token: seeded.refresh_token,
            }),
        )
        .await
        .expect_err("rotated refresh is single use");
        assert_eq!(old_status.0, StatusCode::UNAUTHORIZED);

        let current = status(
            State(seeded.state.clone()),
            Json(RefreshBody {
                company_id: seeded.company_id,
                refresh_token: rotated.clone(),
            }),
        )
        .await
        .expect("rotated refresh remains active")
        .0;
        assert_eq!(current["scopes"], json!(["company_os:tasks"]));

        let cross_tenant = status(
            State(seeded.state.clone()),
            Json(RefreshBody {
                company_id: seeded.other_company_id,
                refresh_token: rotated.clone(),
            }),
        )
        .await
        .expect_err("refresh cannot cross company boundary");
        assert_eq!(cross_tenant.0, StatusCode::UNAUTHORIZED);

        let (old_refresh_status, old_access_status): (String, String) = sqlx::query_as(
            "SELECT r.status,a.status FROM company_principal_tokens r JOIN company_principal_tokens a ON a.id=$2 WHERE r.id=$1",
        )
        .bind(seeded.refresh_id)
        .bind(seeded.access_id)
        .fetch_one(&pool)
        .await
        .expect("read replaced token states");
        assert_eq!(old_refresh_status, "revoked");
        assert_eq!(old_access_status, "revoked");
        let rotated_from: Option<Uuid> = sqlx::query_scalar(
            "SELECT rotated_from FROM company_principal_tokens WHERE company_id=$1 AND token_hash=$2",
        )
        .bind(seeded.company_id)
        .bind(hash_principal_token(&rotated))
        .fetch_one(&pool)
        .await
        .expect("read rotated token lineage");
        assert_eq!(rotated_from, Some(seeded.refresh_id));
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn logout_revokes_only_the_isolated_cli_session(pool: sqlx::PgPool) {
        let seeded = seed_cli_session(&pool, "cli-logout").await;
        let revoked = revoke(
            State(seeded.state.clone()),
            Json(RefreshBody {
                company_id: seeded.company_id,
                refresh_token: seeded.refresh_token.clone(),
            }),
        )
        .await
        .expect("logout succeeds")
        .0;
        assert_eq!(revoked["revoked"], true);
        assert_eq!(revoked["session_id"], json!(seeded.agent_id));

        let after_logout = status(
            State(seeded.state),
            Json(RefreshBody {
                company_id: seeded.company_id,
                refresh_token: seeded.refresh_token,
            }),
        )
        .await
        .expect_err("logged-out refresh is rejected");
        assert_eq!(after_logout.0, StatusCode::UNAUTHORIZED);

        let active_cli_tokens: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM company_principal_tokens WHERE company_id=$1 AND principal_id=$2 AND status='active'",
        )
        .bind(seeded.company_id)
        .bind(seeded.agent_id)
        .fetch_one(&pool)
        .await
        .expect("count active CLI tokens");
        assert_eq!(active_cli_tokens, 0);
        let agent_status: String =
            sqlx::query_scalar("SELECT status FROM company_agents WHERE id=$1")
                .bind(seeded.agent_id)
                .fetch_one(&pool)
                .await
                .expect("read retired CLI principal");
        assert_eq!(agent_status, "inactive");
        let owner_token_status: String =
            sqlx::query_scalar("SELECT status FROM company_principal_tokens WHERE id=$1")
                .bind(seeded.owner_token_id)
                .fetch_one(&pool)
                .await
                .expect("read unrelated owner token");
        assert_eq!(owner_token_status, "active");
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn mcp_refresh_uses_immutable_child_purpose_and_preserves_cli_sibling(
        pool: sqlx::PgPool,
    ) {
        let seeded = seed_cli_session(&pool, "mcp-purpose").await;
        let issued = issue_mcp_credential(
            State(seeded.state.clone()),
            Json(RefreshBody {
                company_id: seeded.company_id,
                refresh_token: seeded.refresh_token.clone(),
            }),
        )
        .await
        .expect("issue MCP child credential")
        .0;
        let child_token = issued["refresh_token"].as_str().unwrap().to_owned();
        let cli_rotated = refresh(
            State(seeded.state.clone()),
            Json(RefreshBody {
                company_id: seeded.company_id,
                refresh_token: seeded.refresh_token,
            }),
        )
        .await
        .expect("CLI refresh leaves MCP child active")
        .0;
        let child_refreshed = refresh(
            State(seeded.state.clone()),
            Json(RefreshBody {
                company_id: seeded.company_id,
                refresh_token: child_token.clone(),
            }),
        )
        .await
        .expect("MCP child refresh succeeds")
        .0;
        assert_eq!(child_refreshed["company_id"], json!(seeded.company_id));
        let cross_tenant = refresh(
            State(seeded.state.clone()),
            Json(RefreshBody {
                company_id: seeded.other_company_id,
                refresh_token: child_refreshed["refresh_token"]
                    .as_str()
                    .unwrap()
                    .to_owned(),
            }),
        )
        .await
        .expect_err("MCP child cannot authenticate another company");
        assert_eq!(cross_tenant.0, StatusCode::UNAUTHORIZED);
        let child_id: Uuid = sqlx::query_scalar(
            "SELECT token_id FROM company_cli_refresh_credentials WHERE company_id=$1 AND client_kind='company_os_mcp_client' ORDER BY created_at DESC LIMIT 1",
        ).bind(seeded.company_id).fetch_one(&pool).await.unwrap();
        let purpose: String = sqlx::query_scalar(
            "SELECT client_kind FROM company_cli_refresh_credentials WHERE token_id=$1",
        )
        .bind(child_id)
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(purpose, "company_os_mcp_client");
        let attempts: (i64, i64) = sqlx::query_as(
            "SELECT count(*)::bigint, count(*) FILTER (WHERE outcome='success')::bigint FROM company_operational_refresh_attempts WHERE company_id=$1 AND source='company_os_mcp_client'",
        ).bind(seeded.company_id).fetch_one(&pool).await.unwrap();
        assert_eq!(attempts, (1, 1));
        let replay = refresh(
            State(seeded.state.clone()),
            Json(RefreshBody {
                company_id: seeded.company_id,
                refresh_token: child_token,
            }),
        )
        .await
        .expect_err("rotated MCP token is single use");
        assert_eq!(replay.0, StatusCode::UNAUTHORIZED);
        let attempts_after_replay: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM company_operational_refresh_attempts WHERE company_id=$1 AND source='company_os_mcp_client'",
        ).bind(seeded.company_id).fetch_one(&pool).await.unwrap();
        assert_eq!(
            attempts_after_replay, 1,
            "replay must not inflate the rate denominator"
        );
        revoke(
            State(seeded.state.clone()),
            Json(RefreshBody {
                company_id: seeded.company_id,
                refresh_token: cli_rotated["refresh_token"].as_str().unwrap().to_owned(),
            }),
        )
        .await
        .expect("CLI logout revokes the child too");
        let revoked_child_token = child_refreshed["refresh_token"]
            .as_str()
            .unwrap()
            .to_owned();
        let after_logout = status(
            State(seeded.state.clone()),
            Json(RefreshBody {
                company_id: seeded.company_id,
                refresh_token: revoked_child_token.clone(),
            }),
        )
        .await
        .expect_err("MCP child is revoked with CLI parent");
        assert_eq!(after_logout.0, StatusCode::UNAUTHORIZED);
        let failed_refresh = refresh(
            State(seeded.state.clone()),
            Json(RefreshBody {
                company_id: seeded.company_id,
                refresh_token: revoked_child_token,
            }),
        )
        .await
        .expect_err("revoked MCP child refresh is rejected");
        assert_eq!(failed_refresh.0, StatusCode::UNAUTHORIZED);
        let attempts_after_failure: (i64, i64) = sqlx::query_as(
            "SELECT count(*)::bigint, count(*) FILTER (WHERE outcome='success')::bigint FROM company_operational_refresh_attempts WHERE company_id=$1 AND source='company_os_mcp_client'",
        ).bind(seeded.company_id).fetch_one(&pool).await.unwrap();
        assert_eq!(attempts_after_failure, (2, 1));
    }
}
