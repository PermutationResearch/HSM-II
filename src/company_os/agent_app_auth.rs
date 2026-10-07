//! OAuth 2.1 authorization-server core for outside agents ("agent apps").
//!
//! An outside agent (an MCP client implementing the 2026-07-28 authorization
//! spec) is identified by a Client ID Metadata Document URL. An owner/admin
//! approves it on a device-signed consent (`human_access::agent_app_grant`),
//! which creates an isolated `agent-app-*` worker holding one delegation per
//! chosen scope (migration 20261007150000). This module owns everything after
//! consent that is not device-signed:
//!
//! * `client-metadata` — fetch and validate the client's metadata document so
//!   the Console can render consent (SSRF-guarded, cached by `Cache-Control`);
//! * `token` — the RFC 6749 token endpoint: single-use PKCE authorization
//!   codes bound to client, redirect URI and resource, and rotating refresh
//!   tokens;
//! * `revoke` — RFC 7009 revocation by refresh token (ends the session);
//! * `introspect` — RFC 7662-shaped check the MCP bridge uses to verify an
//!   access token and its audience before forwarding it to this host.
//!
//! All routes sit behind the host transport bearer: the Console and the MCP
//! bridge call them, never the outside agent directly.

use std::collections::HashMap;
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

use axum::{extract::State, http::StatusCode, routing::post, Json, Router};
use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine as _};
use serde::Deserialize;
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use sqlx::{Postgres, Row, Transaction};
use uuid::Uuid;

use crate::console::ConsoleState;

use super::work_package_governance::{hash_principal_token, mint_principal_token};

/// The scopes an agent app may be granted: the seven human-delegable CLI
/// scopes, sorted. The database CHECK enforces the same set.
pub(super) const AGENT_APP_SCOPES: [&str; 7] = [
    "company_os:connectors",
    "company_os:customers",
    "company_os:memory",
    "company_os:tasks",
    "company_os:tools",
    "company_os:validation",
    "company_os:workspace_files",
];
pub(super) const CODE_TTL_MINUTES: i32 = 5;
pub(super) const GRANT_ENVELOPE_PURPOSE: &str = "agent-app-grant";
const REFRESH_PREFIX: &str = "hsmar_";
/// Agent-app access tokens carry their own prefix so the Console CLI proxy can
/// refuse them: they are issued for the MCP bridge (their audience) only. The
/// prefix is part of the hashed secret, so it cannot be stripped to pass as a
/// CLI token.
pub(super) const ACCESS_PREFIX: &str = "hsmaa_";
const MAX_CLIENT_ID_LEN: usize = 512;
const MAX_URI_LEN: usize = 2048;
const MAX_CLIENT_NAME_LEN: usize = 200;
const MAX_REDIRECT_URIS: usize = 10;
const CIMD_MAX_BYTES: usize = 64 * 1024;
const CIMD_TIMEOUT: Duration = Duration::from_secs(5);
const CIMD_DEFAULT_CACHE: Duration = Duration::from_secs(300);
const CIMD_MAX_CACHE: Duration = Duration::from_secs(3600);
const CIMD_CACHE_ENTRIES: usize = 1024;

pub(super) fn router() -> Router<ConsoleState> {
    Router::new()
        .route(
            "/api/company/agent-app-auth/client-metadata",
            post(client_metadata),
        )
        .route("/api/company/agent-app-auth/token", post(token))
        .route("/api/company/agent-app-auth/revoke", post(revoke))
        .route("/api/company/agent-app-auth/introspect", post(introspect))
}

type ApiError = (StatusCode, Json<Value>);

/// RFC 6749 §5.2 error body.
fn oauth_error(status: StatusCode, code: &'static str, description: &str) -> ApiError {
    (
        status,
        Json(json!({ "error": code, "error_description": description })),
    )
}

fn invalid_grant() -> ApiError {
    oauth_error(
        StatusCode::BAD_REQUEST,
        "invalid_grant",
        "The authorization grant is invalid, expired, or revoked",
    )
}

fn server_error(context: &'static str, detail: impl std::fmt::Display) -> ApiError {
    let request_id = Uuid::new_v4();
    tracing::error!(%request_id, context, error = %detail, "agent app auth failed");
    (
        StatusCode::INTERNAL_SERVER_ERROR,
        Json(json!({
            "error": "server_error",
            "error_description": "Company OS could not complete the request",
            "request_id": request_id,
        })),
    )
}

fn unavailable() -> ApiError {
    oauth_error(
        StatusCode::SERVICE_UNAVAILABLE,
        "temporarily_unavailable",
        "Agent app sign-in is not available on this Company OS host",
    )
}

// ── URL and document validation (pure) ───────────────────────────────────────

fn has_dot_segment(path: &str) -> bool {
    path.split('/').any(|segment| segment == "." || segment == "..")
}

fn is_loopback_host(host: &str) -> bool {
    matches!(host, "127.0.0.1" | "localhost" | "[::1]")
}

/// A Client ID Metadata Document URL: https, a host, a path, no userinfo,
/// fragment, or dot segments (draft-ietf-oauth-client-id-metadata-document §3).
pub(super) fn validate_client_id(raw: &str) -> Result<(), &'static str> {
    if raw.is_empty() || raw.len() > MAX_CLIENT_ID_LEN || raw.chars().any(char::is_whitespace) {
        return Err("client_id must be a URL of at most 512 characters");
    }
    let after_scheme = raw
        .strip_prefix("https://")
        .ok_or("client_id must be an https URL")?;
    let (authority, path) = after_scheme
        .split_once('/')
        .ok_or("client_id must contain a path")?;
    if authority.is_empty() || authority.contains('@') {
        return Err("client_id must have a host and no userinfo");
    }
    if raw.contains('#') {
        return Err("client_id must not contain a fragment");
    }
    if has_dot_segment(path.split('?').next().unwrap_or_default()) {
        return Err("client_id must not contain dot segments");
    }
    let parsed = url::Url::parse(raw).map_err(|_| "client_id is not a valid URL")?;
    if parsed.host_str().is_none() {
        return Err("client_id must have a host");
    }
    Ok(())
}

/// An https URL, or an http URL on a loopback host (native clients). No
/// fragment or userinfo. Used for redirect URIs and resource indicators.
pub(super) fn validate_https_or_loopback(raw: &str) -> Result<(), &'static str> {
    if raw.is_empty() || raw.len() > MAX_URI_LEN || raw.chars().any(char::is_whitespace) {
        return Err("URL must be at most 2048 characters with no whitespace");
    }
    if raw.contains('#') {
        return Err("URL must not contain a fragment");
    }
    let parsed = url::Url::parse(raw).map_err(|_| "URL is not valid")?;
    if !parsed.username().is_empty() || parsed.password().is_some() {
        return Err("URL must not contain userinfo");
    }
    let host = parsed.host_str().ok_or("URL must have a host")?;
    match parsed.scheme() {
        "https" => Ok(()),
        "http" if is_loopback_host(host) => Ok(()),
        _ => Err("URL must be https, or http on a loopback host"),
    }
}

pub(super) fn is_loopback_redirect(raw: &str) -> bool {
    url::Url::parse(raw)
        .ok()
        .and_then(|parsed| parsed.host_str().map(is_loopback_host))
        .unwrap_or(false)
}

pub(super) fn redirect_host(raw: &str) -> Option<String> {
    let parsed = url::Url::parse(raw).ok()?;
    let host = parsed.host_str()?;
    Some(match parsed.port() {
        Some(port) => format!("{host}:{port}"),
        None => host.to_string(),
    })
}

/// The client metadata Company OS relies on, after validation.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct ClientMetadata {
    pub client_id: String,
    pub client_name: String,
    pub client_uri: Option<String>,
    pub logo_uri: Option<String>,
    pub redirect_uris: Vec<String>,
}

impl ClientMetadata {
    pub(super) fn allows_redirect(&self, redirect_uri: &str) -> bool {
        self.redirect_uris.iter().any(|uri| uri == redirect_uri)
    }
}

fn optional_https(doc: &Value, field: &str) -> Option<String> {
    doc.get(field)
        .and_then(Value::as_str)
        .filter(|value| value.starts_with("https://") && value.len() <= MAX_URI_LEN)
        .map(str::to_string)
}

/// Validate a fetched metadata document against the URL it was fetched from.
pub(super) fn parse_client_metadata(
    client_id: &str,
    doc: &Value,
) -> Result<ClientMetadata, &'static str> {
    if doc.get("client_id").and_then(Value::as_str) != Some(client_id) {
        return Err("metadata client_id does not match the document URL");
    }
    let client_name = doc
        .get("client_name")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|name| {
            !name.is_empty()
                && name.chars().count() <= MAX_CLIENT_NAME_LEN
                && !name.chars().any(char::is_control)
        })
        .ok_or("metadata client_name must be 1-200 printable characters")?;
    let redirect_uris = doc
        .get("redirect_uris")
        .and_then(Value::as_array)
        .filter(|uris| !uris.is_empty() && uris.len() <= MAX_REDIRECT_URIS)
        .ok_or("metadata redirect_uris must list 1-10 URIs")?
        .iter()
        .map(|uri| {
            let uri = uri.as_str().ok_or("metadata redirect_uris must be strings")?;
            validate_https_or_loopback(uri)?;
            Ok(uri.to_string())
        })
        .collect::<Result<Vec<_>, &'static str>>()?;
    if let Some(method) = doc.get("token_endpoint_auth_method") {
        if method.as_str() != Some("none") {
            return Err("only public clients (token_endpoint_auth_method none) are supported");
        }
    }
    if let Some(grants) = doc.get("grant_types") {
        let grants = grants
            .as_array()
            .ok_or("metadata grant_types must be an array")?;
        if !grants
            .iter()
            .any(|grant| grant.as_str() == Some("authorization_code"))
        {
            return Err("metadata grant_types must include authorization_code");
        }
    }
    Ok(ClientMetadata {
        client_id: client_id.to_string(),
        client_name: client_name.to_string(),
        client_uri: optional_https(doc, "client_uri"),
        logo_uri: optional_https(doc, "logo_uri"),
        redirect_uris,
    })
}

/// `max-age` from a Cache-Control header, capped; `no-store`/`no-cache` → none.
fn cache_lifetime(cache_control: Option<&str>) -> Option<Duration> {
    let Some(header) = cache_control else {
        return Some(CIMD_DEFAULT_CACHE);
    };
    let mut lifetime = Some(CIMD_DEFAULT_CACHE);
    for directive in header.split(',').map(str::trim) {
        let lower = directive.to_ascii_lowercase();
        if lower == "no-store" || lower == "no-cache" {
            return None;
        }
        if let Some(seconds) = lower.strip_prefix("max-age=") {
            lifetime = seconds
                .trim()
                .parse::<u64>()
                .ok()
                .map(|seconds| Duration::from_secs(seconds).min(CIMD_MAX_CACHE))
                .filter(|duration| !duration.is_zero());
        }
    }
    lifetime
}

/// Normalize a requested scope list: trimmed, deduplicated, sorted, non-empty,
/// and inside `AGENT_APP_SCOPES`.
pub(super) fn normalize_scopes(requested: &[String]) -> Result<Vec<String>, &'static str> {
    let mut scopes: Vec<String> = requested
        .iter()
        .map(|scope| scope.trim().to_string())
        .filter(|scope| !scope.is_empty())
        .collect();
    scopes.sort();
    scopes.dedup();
    if scopes.is_empty() {
        return Err("choose at least one scope");
    }
    if scopes
        .iter()
        .any(|scope| !AGENT_APP_SCOPES.contains(&scope.as_str()))
    {
        return Err("a requested scope is not available to agent apps");
    }
    Ok(scopes)
}

pub(super) fn valid_code_challenge(challenge: &str) -> bool {
    challenge.len() == 43
        && challenge
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || b"-_".contains(&byte))
}

fn valid_code_verifier(verifier: &str) -> bool {
    (43..=128).contains(&verifier.len())
        && verifier
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || b"-._~".contains(&byte))
}

fn s256(verifier: &str) -> String {
    URL_SAFE_NO_PAD.encode(Sha256::digest(verifier.as_bytes()))
}

/// The outside agent never learns company ids, so the refresh token carries
/// its company: `hsmar_<company simple uuid>_<principal token>`. Only the
/// inner principal token's hash is stored.
pub(super) fn mint_agent_app_access_token() -> String {
    let raw = mint_principal_token();
    format!(
        "{ACCESS_PREFIX}{}",
        raw.strip_prefix("hsmp_").unwrap_or(&raw)
    )
}

pub(super) fn encode_refresh_token(company_id: Uuid, raw: &str) -> String {
    format!("{REFRESH_PREFIX}{}_{raw}", company_id.simple())
}

fn decode_refresh_token(presented: &str) -> Option<(Uuid, &str)> {
    let rest = presented.trim().strip_prefix(REFRESH_PREFIX)?;
    let (company, raw) = rest.split_once('_')?;
    if company.len() != 32 || !(32..=512).contains(&raw.len()) {
        return None;
    }
    Some((Uuid::parse_str(company).ok()?, raw))
}

// ── Client ID Metadata Document fetch ────────────────────────────────────────

fn metadata_cache() -> &'static Mutex<HashMap<String, (Instant, ClientMetadata)>> {
    static CACHE: OnceLock<Mutex<HashMap<String, (Instant, ClientMetadata)>>> = OnceLock::new();
    CACHE.get_or_init(|| Mutex::new(HashMap::new()))
}

fn cached_metadata(client_id: &str) -> Option<ClientMetadata> {
    let cache = metadata_cache().lock().ok()?;
    cache
        .get(client_id)
        .filter(|(expires, _)| *expires > Instant::now())
        .map(|(_, metadata)| metadata.clone())
}

fn store_metadata(metadata: &ClientMetadata, lifetime: Duration) {
    if let Ok(mut cache) = metadata_cache().lock() {
        let now = Instant::now();
        cache.retain(|_, (expires, _)| *expires > now);
        if cache.len() >= CIMD_CACHE_ENTRIES {
            return;
        }
        cache.insert(metadata.client_id.clone(), (now + lifetime, metadata.clone()));
    }
}

#[cfg(test)]
pub(super) fn seed_client_metadata_for_tests(metadata: ClientMetadata) {
    store_metadata(&metadata, CIMD_MAX_CACHE);
}

/// Fetch (or reuse a cached copy of) a client's metadata document. Failures
/// are never cached. The request is pinned to a vetted public address, does
/// not follow redirects, and reads at most 64 KiB.
pub(super) async fn resolve_client_metadata(client_id: &str) -> Result<ClientMetadata, String> {
    validate_client_id(client_id).map_err(str::to_string)?;
    if let Some(metadata) = cached_metadata(client_id) {
        return Ok(metadata);
    }
    let client = crate::tools::security::public_internet_client(client_id, CIMD_TIMEOUT).await?;
    let mut response = client
        .get(client_id)
        .header(reqwest::header::ACCEPT, "application/json")
        .send()
        .await
        .map_err(|error| format!("client metadata fetch failed: {error}"))?;
    if response.status() != reqwest::StatusCode::OK {
        return Err(format!(
            "client metadata fetch returned HTTP {}",
            response.status().as_u16()
        ));
    }
    let lifetime = cache_lifetime(
        response
            .headers()
            .get(reqwest::header::CACHE_CONTROL)
            .and_then(|value| value.to_str().ok()),
    );
    let mut body = Vec::new();
    while let Some(chunk) = response
        .chunk()
        .await
        .map_err(|error| format!("client metadata read failed: {error}"))?
    {
        if body.len() + chunk.len() > CIMD_MAX_BYTES {
            return Err("client metadata document exceeds 64 KiB".to_string());
        }
        body.extend_from_slice(&chunk);
    }
    let doc: Value = serde_json::from_slice(&body)
        .map_err(|_| "client metadata document is not JSON".to_string())?;
    let metadata = parse_client_metadata(client_id, &doc).map_err(str::to_string)?;
    if let Some(lifetime) = lifetime {
        store_metadata(&metadata, lifetime);
    }
    Ok(metadata)
}

#[derive(Deserialize)]
struct ClientMetadataBody {
    client_id: String,
    redirect_uri: String,
}

/// Consent preview for the Console: the client's name and where it will
/// redirect, after exact-match validation of the redirect URI.
async fn client_metadata(Json(body): Json<ClientMetadataBody>) -> Result<Json<Value>, ApiError> {
    let metadata = resolve_client_metadata(&body.client_id)
        .await
        .map_err(|reason| {
            tracing::warn!(client_id = %body.client_id, %reason, "agent app client metadata refused");
            oauth_error(
                StatusCode::BAD_REQUEST,
                "invalid_client",
                "The client's metadata document could not be used",
            )
        })?;
    if !metadata.allows_redirect(&body.redirect_uri) {
        return Err(oauth_error(
            StatusCode::BAD_REQUEST,
            "invalid_request",
            "redirect_uri is not registered in the client's metadata document",
        ));
    }
    Ok(Json(json!({
        "client_id": metadata.client_id,
        "client_name": metadata.client_name,
        "client_uri": metadata.client_uri,
        "logo_uri": metadata.logo_uri,
        "redirect_uri": body.redirect_uri,
        "redirect_host": redirect_host(&body.redirect_uri),
        "loopback_redirect": is_loopback_redirect(&body.redirect_uri),
        "scopes_available": AGENT_APP_SCOPES,
    })))
}

// ── Session helpers shared by token, revoke, introspect ──────────────────────

struct AgentAppSession {
    agent_id: Uuid,
    principal: String,
    client_id: String,
    resource: String,
}

/// Lock the session's worker before any token row (the lock order every CLI
/// and agent-app lifecycle routine uses).
async fn lock_agent_app_session_tx(
    tx: &mut Transaction<'_, Postgres>,
    company_id: Uuid,
    principal: &str,
) -> Result<Option<AgentAppSession>, sqlx::Error> {
    Ok(sqlx::query(
        r#"SELECT id, name, adapter_config->>'client_id' AS client_id,
                  adapter_config->>'resource' AS resource
             FROM company_agents
            WHERE company_id=$1 AND name=$2 AND adapter_type='agent-app'
              AND role='worker' AND status='active'
            FOR UPDATE"#,
    )
    .bind(company_id)
    .bind(principal)
    .fetch_optional(&mut **tx)
    .await?
    .map(|row| AgentAppSession {
        agent_id: row.get("id"),
        principal: row.get("name"),
        client_id: row.get::<Option<String>, _>("client_id").unwrap_or_default(),
        resource: row.get::<Option<String>, _>("resource").unwrap_or_default(),
    }))
}

async fn live_scopes_tx(
    tx: &mut Transaction<'_, Postgres>,
    company_id: Uuid,
    agent_id: Uuid,
) -> Result<Vec<String>, sqlx::Error> {
    sqlx::query_scalar(
        r#"SELECT DISTINCT action_scope FROM company_delegations
            WHERE company_id=$1 AND grantee_kind='company_agent' AND grantee_id=$2
              AND status='active' AND expires_at>clock_timestamp()
              AND grantor_kind='human_membership'
              AND company_human_cli_delegation_root_is_live(company_id, id)
            ORDER BY action_scope"#,
    )
    .bind(company_id)
    .bind(agent_id)
    .fetch_all(&mut **tx)
    .await
}

/// Resolve a presented refresh token to its company, token id and session.
async fn authenticate_refresh_tx(
    tx: &mut Transaction<'_, Postgres>,
    company_id: Uuid,
    raw: &str,
) -> Result<Option<(Uuid, AgentAppSession)>, sqlx::Error> {
    let refresh: Option<(Uuid, String)> = sqlx::query_as(
        "SELECT token_id, principal FROM company_cli_authenticate_refresh_token($1,$2,FALSE)",
    )
    .bind(company_id)
    .bind(hash_principal_token(raw))
    .fetch_optional(&mut **tx)
    .await?;
    let Some((token_id, principal)) = refresh else {
        return Ok(None);
    };
    Ok(lock_agent_app_session_tx(tx, company_id, &principal)
        .await?
        .map(|session| (token_id, session)))
}

/// Revoke every active token of the session (refresh last) and deactivate the
/// worker, authenticated by the session's own refresh token.
async fn end_session_tx(
    tx: &mut Transaction<'_, Postgres>,
    company_id: Uuid,
    session: &AgentAppSession,
    refresh_id: Uuid,
    refresh_raw: &str,
) -> Result<(), sqlx::Error> {
    let caller_hash = hash_principal_token(refresh_raw);
    let candidates: Vec<Uuid> = sqlx::query_scalar(
        r#"SELECT id FROM company_principal_tokens
            WHERE company_id=$1 AND principal_kind='company_agent' AND principal_id=$2
              AND status='active' AND (expires_at IS NULL OR expires_at>now())
            ORDER BY (id=$3), created_at"#,
    )
    .bind(company_id)
    .bind(session.agent_id)
    .bind(refresh_id)
    .fetch_all(&mut **tx)
    .await?;
    let mut locked = Vec::with_capacity(candidates.len());
    for token_id in candidates {
        let lock: Option<String> =
            sqlx::query_scalar("SELECT company_principal_token_lock_for_rotation($1,$2)")
                .bind(company_id)
                .bind(token_id)
                .fetch_one(&mut **tx)
                .await?;
        if lock.is_some() {
            locked.push(token_id);
        }
    }
    locked.sort_by_key(|id| *id == refresh_id);
    for token_id in locked {
        let _: i64 = sqlx::query_scalar(
            "SELECT company_cli_session_token_revoke_authenticated($1,$2,'cli_logout',$3,$4)",
        )
        .bind(company_id)
        .bind(token_id)
        .bind(&session.principal)
        .bind(&caller_hash)
        .fetch_one(&mut **tx)
        .await?;
    }
    sqlx::query(
        "UPDATE company_agents SET status='inactive',updated_at=now() WHERE company_id=$1 AND id=$2",
    )
    .bind(company_id)
    .bind(session.agent_id)
    .execute(&mut **tx)
    .await?;
    Ok(())
}

// ── Token endpoint ───────────────────────────────────────────────────────────

#[derive(Deserialize)]
struct TokenBody {
    grant_type: String,
    client_id: String,
    #[serde(default)]
    code: Option<String>,
    #[serde(default)]
    code_verifier: Option<String>,
    #[serde(default)]
    redirect_uri: Option<String>,
    #[serde(default)]
    resource: Option<String>,
    #[serde(default)]
    refresh_token: Option<String>,
}

async fn token(
    State(st): State<ConsoleState>,
    Json(body): Json<TokenBody>,
) -> Result<Json<Value>, ApiError> {
    let Some(ref pool) = st.company_db else {
        return Err(unavailable());
    };
    if validate_client_id(&body.client_id).is_err() {
        return Err(oauth_error(
            StatusCode::UNAUTHORIZED,
            "invalid_client",
            "client_id must be the client's metadata document URL",
        ));
    }
    match body.grant_type.as_str() {
        "authorization_code" => exchange_code(pool, &body).await,
        "refresh_token" => rotate_refresh(pool, &body).await,
        _ => Err(oauth_error(
            StatusCode::BAD_REQUEST,
            "unsupported_grant_type",
            "Supported grant types: authorization_code, refresh_token",
        )),
    }
}

fn token_response(
    access_token: &str,
    expires_in: i64,
    refresh_token: &str,
    scopes: &[String],
) -> Json<Value> {
    Json(json!({
        "access_token": access_token,
        "token_type": "Bearer",
        "expires_in": expires_in.max(0),
        "refresh_token": refresh_token,
        "scope": scopes.join(" "),
    }))
}

async fn access_expires_in_tx(
    tx: &mut Transaction<'_, Postgres>,
    company_id: Uuid,
    access_token_id: Uuid,
) -> Result<i64, sqlx::Error> {
    sqlx::query_scalar(
        r#"SELECT COALESCE(GREATEST(0, floor(extract(epoch FROM expires_at-clock_timestamp())))::bigint, 0)
             FROM company_principal_tokens WHERE company_id=$1 AND id=$2"#,
    )
    .bind(company_id)
    .bind(access_token_id)
    .fetch_optional(&mut **tx)
    .await
    .map(Option::unwrap_or_default)
}

async fn exchange_code(pool: &sqlx::PgPool, body: &TokenBody) -> Result<Json<Value>, ApiError> {
    let (Some(code), Some(verifier), Some(redirect_uri)) = (
        body.code.as_deref(),
        body.code_verifier.as_deref(),
        body.redirect_uri.as_deref(),
    ) else {
        return Err(oauth_error(
            StatusCode::BAD_REQUEST,
            "invalid_request",
            "code, code_verifier and redirect_uri are required",
        ));
    };
    if !valid_code_verifier(verifier) {
        return Err(invalid_grant());
    }
    let mut tx = pool.begin().await.map_err(|db| server_error("begin", db))?;
    let row = sqlx::query(
        r#"SELECT id, client_id, redirect_uri, resource, code_challenge, company_id,
                  grant_envelope, exchanged_at IS NOT NULL AS exchanged,
                  expires_at>clock_timestamp() AS live
             FROM host_agent_app_auth_exchanges WHERE code_hash=$1 FOR UPDATE"#,
    )
    .bind(hash_principal_token(code))
    .fetch_optional(&mut *tx)
    .await
    .map_err(|db| server_error("code lookup", db))?
    .ok_or_else(invalid_grant)?;
    let exchange_id = row.get::<Uuid, _>("id");
    let company_id = row.get::<Uuid, _>("company_id");
    let stored_resource = row.get::<String, _>("resource");
    if !row.get::<bool, _>("live")
        || row.get::<String, _>("client_id") != body.client_id
        || row.get::<String, _>("redirect_uri") != redirect_uri
        || s256(verifier) != row.get::<String, _>("code_challenge")
    {
        return Err(invalid_grant());
    }
    // RFC 8707: MCP clients send the resource on the token request too.
    if body.resource.as_deref() != Some(stored_resource.as_str()) {
        return Err(oauth_error(
            StatusCode::BAD_REQUEST,
            "invalid_target",
            "resource must match the resource the user approved",
        ));
    }
    let payload = super::cli_auth::decrypt_exchange_payload(
        exchange_id,
        GRANT_ENVELOPE_PURPOSE,
        &row.get::<String, _>("grant_envelope"),
    )
    .map_err(|error| server_error("grant decrypt", error))?;
    let grant: Value =
        serde_json::from_str(&payload).map_err(|error| server_error("grant payload", error))?;
    let field = |name: &str| grant.get(name).and_then(Value::as_str).map(str::to_string);
    let (Some(access_token), Some(refresh_raw)) = (field("access_token"), field("refresh_token"))
    else {
        return Err(server_error("grant payload", "missing credentials"));
    };
    let access_token_id = field("access_token_id")
        .and_then(|id| Uuid::parse_str(&id).ok())
        .ok_or_else(|| server_error("grant payload", "missing access token id"))?;
    sqlx::query("SELECT company_set_tenant_context($1)")
        .bind(company_id)
        .execute(&mut *tx)
        .await
        .map_err(|db| server_error("tenant context", db))?;
    if row.get::<bool, _>("exchanged") {
        // OAuth 2.1 §4.1.3: a reused code means it leaked. Revoke the session it
        // minted, even if its refresh token has rotated since.
        let revoked: i32 = sqlx::query_scalar("SELECT company_agent_app_code_replay_revoke($1)")
            .bind(exchange_id)
            .fetch_one(&mut *tx)
            .await
            .map_err(|db| server_error("replayed code revoke", db))?;
        tracing::warn!(%company_id, revoked, "agent app authorization code replayed; session revoked");
        tx.commit()
            .await
            .map_err(|db| server_error("replay commit", db))?;
        return Err(invalid_grant());
    }
    let Some((_, session)) = authenticate_refresh_tx(&mut tx, company_id, &refresh_raw)
        .await
        .map_err(|db| server_error("session lookup", db))?
    else {
        return Err(invalid_grant());
    };
    let scopes = live_scopes_tx(&mut tx, company_id, session.agent_id)
        .await
        .map_err(|db| server_error("scopes", db))?;
    if scopes.is_empty() {
        return Err(invalid_grant());
    }
    let expires_in = access_expires_in_tx(&mut tx, company_id, access_token_id)
        .await
        .map_err(|db| server_error("access expiry", db))?;
    sqlx::query("UPDATE host_agent_app_auth_exchanges SET exchanged_at=clock_timestamp() WHERE id=$1")
        .bind(exchange_id)
        .execute(&mut *tx)
        .await
        .map_err(|db| server_error("code consume", db))?;
    tx.commit().await.map_err(|db| server_error("commit", db))?;
    Ok(token_response(
        &access_token,
        expires_in,
        &encode_refresh_token(company_id, &refresh_raw),
        &scopes,
    ))
}

async fn rotate_refresh(pool: &sqlx::PgPool, body: &TokenBody) -> Result<Json<Value>, ApiError> {
    let presented = body.refresh_token.as_deref().ok_or_else(|| {
        oauth_error(
            StatusCode::BAD_REQUEST,
            "invalid_request",
            "refresh_token is required",
        )
    })?;
    let (company_id, raw) = decode_refresh_token(presented).ok_or_else(invalid_grant)?;
    let mut tx = company_os_core::database::begin_tenant_transaction(pool, company_id)
        .await
        .map_err(|_| invalid_grant())?;
    let (refresh_id, session) = authenticate_refresh_tx(&mut tx, company_id, raw)
        .await
        .map_err(|db| server_error("refresh lookup", db))?
        .ok_or_else(invalid_grant)?;
    if session.client_id != body.client_id {
        return Err(invalid_grant());
    }
    if let Some(resource) = body.resource.as_deref() {
        if resource != session.resource {
            return Err(oauth_error(
                StatusCode::BAD_REQUEST,
                "invalid_target",
                "resource must match the resource the user approved",
            ));
        }
    }
    let scopes = live_scopes_tx(&mut tx, company_id, session.agent_id)
        .await
        .map_err(|db| server_error("scopes", db))?;
    if scopes.is_empty() {
        return Err(invalid_grant());
    }
    let caller_hash = hash_principal_token(raw);
    let old_access: Vec<Uuid> = sqlx::query_scalar(
        r#"SELECT id FROM company_principal_tokens
            WHERE company_id=$1 AND principal_kind='company_agent' AND principal_id=$2
              AND id<>$3 AND status='active' AND (expires_at IS NULL OR expires_at>now())
            ORDER BY created_at,id"#,
    )
    .bind(company_id)
    .bind(session.agent_id)
    .bind(refresh_id)
    .fetch_all(&mut *tx)
    .await
    .map_err(|db| server_error("old access lookup", db))?;
    for token_id in old_access {
        let locked: Option<String> =
            sqlx::query_scalar("SELECT company_principal_token_lock_for_rotation($1,$2)")
                .bind(company_id)
                .bind(token_id)
                .fetch_one(&mut *tx)
                .await
                .map_err(|db| server_error("old access lock", db))?;
        if locked.is_none() {
            continue;
        }
        let _: i64 = sqlx::query_scalar(
            "SELECT company_cli_session_token_revoke_authenticated($1,$2,'cli_access_replaced',$3,$4)",
        )
        .bind(company_id)
        .bind(token_id)
        .bind(&session.principal)
        .bind(&caller_hash)
        .fetch_one(&mut *tx)
        .await
        .map_err(|db| server_error("old access revoke", db))?;
    }
    let access_token = mint_agent_app_access_token();
    let access_id: Uuid = sqlx::query_scalar(
        "SELECT id FROM company_cli_access_token_issue_authenticated($1,$2,$3,$4)",
    )
    .bind(company_id)
    .bind(&session.principal)
    .bind(hash_principal_token(&access_token))
    .bind(&caller_hash)
    .fetch_one(&mut *tx)
    .await
    .map_err(|db| server_error("access issue", db))?;
    let new_refresh = mint_principal_token();
    sqlx::query("SELECT id FROM company_cli_refresh_token_rotate_authenticated($1,$2,$3,$4,$5)")
        .bind(company_id)
        .bind(refresh_id)
        .bind(hash_principal_token(&new_refresh))
        .bind(&session.principal)
        .bind(&caller_hash)
        .fetch_one(&mut *tx)
        .await
        .map_err(|db| server_error("refresh rotation", db))?;
    let expires_in = access_expires_in_tx(&mut tx, company_id, access_id)
        .await
        .map_err(|db| server_error("access expiry", db))?;
    tx.commit().await.map_err(|db| server_error("commit", db))?;
    Ok(token_response(
        &access_token,
        expires_in,
        &encode_refresh_token(company_id, &new_refresh),
        &scopes,
    ))
}

// ── Revocation (RFC 7009) ────────────────────────────────────────────────────

#[derive(Deserialize)]
struct RevokeBody {
    token: String,
    client_id: String,
}

/// Revoke by refresh token, ending the whole session. RFC 7009 §2.2: the
/// response is 200 whether or not the token was valid. Access tokens expire
/// within an hour and are not accepted here (their company is not encoded).
async fn revoke(
    State(st): State<ConsoleState>,
    Json(body): Json<RevokeBody>,
) -> Result<Json<Value>, ApiError> {
    let Some(ref pool) = st.company_db else {
        return Err(unavailable());
    };
    let Some((company_id, raw)) = decode_refresh_token(&body.token) else {
        return Ok(Json(json!({})));
    };
    let Ok(mut tx) = company_os_core::database::begin_tenant_transaction(pool, company_id).await
    else {
        return Ok(Json(json!({})));
    };
    let found = authenticate_refresh_tx(&mut tx, company_id, raw)
        .await
        .map_err(|db| server_error("revoke lookup", db))?;
    if let Some((refresh_id, session)) = found {
        if session.client_id == body.client_id {
            end_session_tx(&mut tx, company_id, &session, refresh_id, raw)
                .await
                .map_err(|db| server_error("revoke", db))?;
            tx.commit()
                .await
                .map_err(|db| server_error("revoke commit", db))?;
        }
    }
    Ok(Json(json!({})))
}

// ── Introspection for the MCP bridge ─────────────────────────────────────────

#[derive(Deserialize)]
struct IntrospectBody {
    company_id: Uuid,
    token: String,
    resource: String,
}

/// RFC 7662-shaped: `{active:false}` for anything that is not a live agent-app
/// access token issued for exactly this resource.
async fn introspect(
    State(st): State<ConsoleState>,
    Json(body): Json<IntrospectBody>,
) -> Result<Json<Value>, ApiError> {
    let Some(ref pool) = st.company_db else {
        return Err(unavailable());
    };
    let inactive = || Json(json!({ "active": false }));
    let token = body.token.trim();
    if !(32..=512).contains(&token.len()) {
        return Ok(inactive());
    }
    let mut tx = company_os_core::database::begin_tenant_transaction(pool, body.company_id)
        .await
        .map_err(|db| server_error("introspect begin", db))?;
    // Refresh tokens are excluded by this routine (refresh-purpose registry).
    let matched: Option<(Uuid, String)> = sqlx::query_as(
        "SELECT token_id, principal FROM company_authenticate_principal_token($1,$2,FALSE)",
    )
    .bind(body.company_id)
    .bind(hash_principal_token(token))
    .fetch_optional(&mut *tx)
    .await
    .map_err(|db| server_error("introspect token", db))?;
    let Some((token_id, principal)) = matched else {
        return Ok(inactive());
    };
    let row = sqlx::query(
        r#"SELECT agent.id, agent.adapter_config->>'client_id' AS client_id,
                  agent.adapter_config->>'client_name' AS client_name,
                  agent.adapter_config->>'resource' AS resource,
                  agent.adapter_config->>'granted_by' AS granted_by,
                  floor(extract(epoch FROM token.expires_at))::bigint AS exp
             FROM company_principal_tokens token
             JOIN company_agents agent
               ON agent.company_id=token.company_id AND agent.id=token.principal_id
            WHERE token.company_id=$1 AND token.id=$2 AND token.principal_kind='company_agent'
              AND agent.name=$3 AND agent.adapter_type='agent-app'
              AND agent.role='worker' AND agent.status='active'"#,
    )
    .bind(body.company_id)
    .bind(token_id)
    .bind(&principal)
    .fetch_optional(&mut *tx)
    .await
    .map_err(|db| server_error("introspect session", db))?;
    let Some(row) = row else {
        return Ok(inactive());
    };
    if row.get::<Option<String>, _>("resource").as_deref() != Some(body.resource.as_str()) {
        return Ok(inactive());
    }
    let agent_id = row.get::<Uuid, _>("id");
    let scopes = live_scopes_tx(&mut tx, body.company_id, agent_id)
        .await
        .map_err(|db| server_error("introspect scopes", db))?;
    tx.commit()
        .await
        .map_err(|db| server_error("introspect commit", db))?;
    if scopes.is_empty() {
        return Ok(inactive());
    }
    Ok(Json(json!({
        "active": true,
        "token_type": "Bearer",
        "sub": principal,
        "session_id": agent_id,
        "company_id": body.company_id,
        "client_id": row.get::<Option<String>, _>("client_id"),
        "client_name": row.get::<Option<String>, _>("client_name"),
        "act": row.get::<Option<String>, _>("granted_by"),
        "aud": body.resource,
        "scope": scopes.join(" "),
        "exp": row.get::<Option<i64>, _>("exp"),
    })))
}

#[cfg(test)]
mod tests;
