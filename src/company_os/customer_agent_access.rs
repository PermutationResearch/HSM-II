//! Customer personal-agent access: OAuth 2.0 authorization code + PKCE for
//! external agents acting on behalf of one of the company's customers.
//!
//! Three parties, three authorities:
//! - an owner/admin registers each external client and issues a one-time,
//!   expiring consent invite for one customer record (`/customer-agent/admin/*`);
//! - the customer redeems that invite on the Console consent page, which records
//!   a consent and hands the agent a single-use code (`/customer-agent/oauth/*`);
//! - the agent exchanges the code (with its PKCE verifier) for a one-hour access
//!   token and reads only that customer's request status (`/customer-agent/v1/*`).
//!
//! Every route sits behind the Company API transport bearer; the Console is the
//! public face. Customer-agent credentials are never company principals: they
//! live in `company_customer_agent_tokens`, carry their own prefixes, and are
//! only accepted by [`requests`], so no principal, delegation, or mutation gate
//! can admit them.

use axum::{
    extract::{Path, Query, State},
    http::{HeaderMap, StatusCode},
    routing::{get, post},
    Json, Router,
};
use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine as _};
use chrono::{DateTime, Duration, Utc};
use serde::Deserialize;
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use sqlx::{PgPool, Postgres, Row, Transaction};
use uuid::Uuid;

use crate::console::ConsoleState;

use super::human_access::{authenticated_company_admin, record_admin_refusal};
use super::work_package_governance::{hash_principal_token, mint_principal_token};
use super::{bad_request, db_err, no_db, not_found, verify_company};

pub(crate) const SCOPE_REQUESTS_READ: &str = "customer:requests.read";
pub(crate) const SUPPORTED_SCOPES: [&str; 1] = [SCOPE_REQUESTS_READ];
pub(crate) const CUSTOMER_AGENT_TOKEN_HEADER: &str = "x-hsm-customer-agent-token";

const ACCESS_TOKEN_SECONDS: i64 = 3600;
const REFRESH_TOKEN_DAYS: i64 = 30;
const CONSENT_DAYS: i64 = 90;
const CODE_TTL_SECONDS: i64 = 300;
const INVITE_DEFAULT_HOURS: i64 = 24;
const INVITE_MAX_HOURS: i64 = 72;
const MAX_REDIRECT_URIS: usize = 5;
const MAX_REDIRECT_URI_LEN: usize = 512;
const MAX_STATE_LEN: usize = 512;
const MAX_REQUESTS: i64 = 100;

const ACCESS_PREFIX: &str = "hsmca_";
const REFRESH_PREFIX: &str = "hsmcr_";
const INVITE_PREFIX: &str = "hsmci_";
const CODE_PREFIX: &str = "hsmcc_";

type ApiError = (StatusCode, Json<Value>);

pub(super) fn router() -> Router<ConsoleState> {
    Router::new()
        .route(
            "/api/company/companies/:company_id/customer-agent/admin/clients",
            get(list_clients).post(register_client),
        )
        .route(
            "/api/company/companies/:company_id/customer-agent/admin/clients/:client_row_id/revoke",
            post(revoke_client),
        )
        .route(
            "/api/company/companies/:company_id/customer-agent/admin/invites",
            post(issue_invite),
        )
        .route(
            "/api/company/companies/:company_id/customer-agent/admin/consents",
            get(list_consents),
        )
        .route(
            "/api/company/companies/:company_id/customer-agent/admin/consents/:consent_id/revoke",
            post(revoke_consent),
        )
        .route(
            "/api/company/companies/:company_id/customer-agent/oauth/client-preview",
            post(client_preview),
        )
        .route(
            "/api/company/companies/:company_id/customer-agent/oauth/invite-check",
            post(invite_check),
        )
        .route(
            "/api/company/companies/:company_id/customer-agent/oauth/authorize",
            post(authorize),
        )
        .route(
            "/api/company/companies/:company_id/customer-agent/oauth/token",
            post(token),
        )
        .route(
            "/api/company/companies/:company_id/customer-agent/oauth/revoke",
            post(revoke_token),
        )
        .route(
            "/api/company/companies/:company_id/customer-agent/v1/requests",
            get(requests),
        )
}

// ---------------------------------------------------------------------------
// Shared helpers
// ---------------------------------------------------------------------------

fn api_error(status: StatusCode, code: &'static str, message: &str) -> ApiError {
    (status, Json(json!({ "error": message, "code": code })))
}

/// RFC 6749 §5.2 error body. Descriptions never echo submitted secrets.
fn oauth_error(code: &'static str, description: &str) -> ApiError {
    (
        StatusCode::BAD_REQUEST,
        Json(json!({ "error": code, "error_description": description })),
    )
}

fn mint(prefix: &str) -> String {
    mint_principal_token().replacen("hsmp_", prefix, 1)
}

fn mint_client_id() -> String {
    let raw = mint_principal_token();
    format!("pa_{}", &raw["hsmp_".len().."hsmp_".len() + 32])
}

/// Exact-match redirect URIs: https, or http only for loopback hosts used by
/// native agents. Fragments and embedded credentials are refused.
fn validate_redirect_uri(raw: &str) -> Result<String, &'static str> {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.len() > MAX_REDIRECT_URI_LEN {
        return Err("redirect URI must be 1-512 characters");
    }
    let parsed = url::Url::parse(trimmed).map_err(|_| "redirect URI is not a valid URL")?;
    if parsed.fragment().is_some() {
        return Err("redirect URI must not contain a fragment");
    }
    if !parsed.username().is_empty() || parsed.password().is_some() {
        return Err("redirect URI must not contain credentials");
    }
    let loopback = matches!(
        parsed.host_str(),
        Some("localhost") | Some("127.0.0.1") | Some("[::1]")
    );
    match parsed.scheme() {
        "https" if parsed.host_str().is_some() => Ok(trimmed.to_string()),
        "http" if loopback => Ok(trimmed.to_string()),
        _ => Err("redirect URI must use https (http is allowed only for loopback hosts)"),
    }
}

/// Space-delimited OAuth scope string → sorted, de-duplicated supported scopes.
/// An absent scope means the only scope this server supports.
fn parse_scopes(raw: Option<&str>) -> Result<Vec<String>, &'static str> {
    let mut scopes: Vec<String> = raw
        .filter(|s| !s.trim().is_empty())
        .unwrap_or(SCOPE_REQUESTS_READ)
        .split_whitespace()
        .map(str::to_string)
        .collect();
    scopes.sort();
    scopes.dedup();
    if scopes.is_empty()
        || scopes
            .iter()
            .any(|s| !SUPPORTED_SCOPES.contains(&s.as_str()))
    {
        return Err("unsupported scope");
    }
    Ok(scopes)
}

/// RFC 7636 S256: BASE64URL(SHA256(verifier)), verifier 43-128 unreserved chars.
fn pkce_challenge(verifier: &str) -> Option<String> {
    let valid = (43..=128).contains(&verifier.len())
        && verifier
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'.' | b'_' | b'~'));
    valid.then(|| URL_SAFE_NO_PAD.encode(Sha256::digest(verifier.as_bytes())))
}

fn valid_code_challenge(challenge: &str) -> bool {
    challenge.len() == 43
        && challenge
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
}

fn constant_time_eq(left: &str, right: &str) -> bool {
    left.len() == right.len()
        && left
            .bytes()
            .zip(right.bytes())
            .fold(0u8, |acc, (a, b)| acc | (a ^ b))
            == 0
}

/// Append `code` and `state` to the registered redirect URI, keeping any query
/// it already carries.
fn redirect_with_code(redirect_uri: &str, code: &str, state: Option<&str>) -> String {
    let mut url =
        url::Url::parse(redirect_uri).expect("redirect URI was validated at registration");
    {
        let mut pairs = url.query_pairs_mut();
        pairs.append_pair("code", code);
        if let Some(state) = state {
            pairs.append_pair("state", state);
        }
    }
    url.to_string()
}

struct Receipt<'a> {
    actor: &'a str,
    action: &'a str,
    subject_type: &'a str,
    subject_id: Uuid,
    origin: &'a str,
    payload: Value,
}

async fn receipt_tx(
    tx: &mut Transaction<'_, Postgres>,
    company_id: Uuid,
    receipt: Receipt<'_>,
) -> Result<(), ApiError> {
    sqlx::query(
        "INSERT INTO governance_events(company_id,actor,action,subject_type,subject_id,payload,origin) VALUES($1,$2,$3,$4,$5,$6,$7)",
    )
    .bind(company_id)
    .bind(receipt.actor)
    .bind(receipt.action)
    .bind(receipt.subject_type)
    .bind(receipt.subject_id.to_string())
    .bind(sqlx::types::Json(receipt.payload))
    .bind(receipt.origin)
    .execute(&mut **tx)
    .await
    .map_err(|db| db_err("customer agent receipt", db))?;
    Ok(())
}

fn pool(st: &ConsoleState) -> Result<&PgPool, ApiError> {
    st.company_db.as_ref().ok_or_else(no_db)
}

async fn begin<'a>(
    pool: &'a PgPool,
    company_id: Uuid,
) -> Result<Transaction<'a, Postgres>, ApiError> {
    verify_company(pool, company_id).await?;
    company_os_core::database::begin_tenant_transaction(pool, company_id)
        .await
        .map_err(|db| db_err("customer agent begin", db))
}

async fn commit(tx: Transaction<'_, Postgres>) -> Result<(), ApiError> {
    tx.commit()
        .await
        .map_err(|db| db_err("customer agent commit", db))
}

struct Admin<'a> {
    tx: Transaction<'a, Postgres>,
    actor: String,
    kind: String,
    id: Uuid,
}

/// Owner/admin gate shared by every `/admin/*` route. A refusal is recorded in
/// the company's governance ledger by `record_admin_refusal`.
async fn admin<'a>(
    st: &ConsoleState,
    pool: &'a PgPool,
    company_id: Uuid,
    headers: &HeaderMap,
) -> Result<Admin<'a>, ApiError> {
    let mut tx = begin(pool, company_id).await?;
    match authenticated_company_admin(&mut tx, company_id, headers).await {
        Ok((actor, kind, id)) => Ok(Admin {
            tx,
            actor,
            kind,
            id,
        }),
        Err(refusal) => Err(record_admin_refusal(
            st,
            tx,
            company_id,
            "company",
            company_id.to_string(),
            refusal,
        )
        .await),
    }
}

/// Revoke a consent and every token minted under it, inside `tx`.
async fn revoke_consent_tx(
    tx: &mut Transaction<'_, Postgres>,
    company_id: Uuid,
    consent_id: Uuid,
    revoked_by: &str,
    reason: &str,
) -> Result<(), ApiError> {
    sqlx::query(
        r#"UPDATE company_customer_agent_consents
              SET status='revoked',revoked_at=clock_timestamp(),revoked_by=$3,revocation_reason=$4
            WHERE company_id=$1 AND id=$2 AND status='active'"#,
    )
    .bind(company_id)
    .bind(consent_id)
    .bind(revoked_by)
    .bind(reason)
    .execute(&mut **tx)
    .await
    .map_err(|db| db_err("customer agent consent revoke", db))?;
    revoke_consent_tokens_tx(tx, company_id, consent_id).await
}

async fn revoke_consent_tokens_tx(
    tx: &mut Transaction<'_, Postgres>,
    company_id: Uuid,
    consent_id: Uuid,
) -> Result<(), ApiError> {
    sqlx::query(
        r#"UPDATE company_customer_agent_tokens SET revoked_at=clock_timestamp()
            WHERE company_id=$1 AND consent_id=$2 AND revoked_at IS NULL"#,
    )
    .bind(company_id)
    .bind(consent_id)
    .execute(&mut **tx)
    .await
    .map_err(|db| db_err("customer agent token revoke", db))?;
    Ok(())
}

/// A registered, active client whose redirect URI and requested scopes match.
struct ClientMatch {
    row_id: Uuid,
    display_name: String,
    scopes: Vec<String>,
}

async fn match_client_tx(
    tx: &mut Transaction<'_, Postgres>,
    company_id: Uuid,
    client_id: &str,
    redirect_uri: &str,
    scope: Option<&str>,
) -> Result<ClientMatch, ApiError> {
    let row = sqlx::query(
        r#"SELECT id,display_name,redirect_uris,allowed_scopes
             FROM company_customer_agent_clients
            WHERE company_id=$1 AND client_id=$2 AND status='active'"#,
    )
    .bind(company_id)
    .bind(client_id)
    .fetch_optional(&mut **tx)
    .await
    .map_err(|db| db_err("customer agent client lookup", db))?
    .ok_or_else(|| oauth_error("invalid_client", "unknown or revoked client"))?;
    let redirect_uris: Vec<String> = row.get("redirect_uris");
    if !redirect_uris.iter().any(|uri| uri == redirect_uri) {
        return Err(oauth_error(
            "invalid_request",
            "redirect_uri is not registered for this client",
        ));
    }
    let scopes = parse_scopes(scope).map_err(|m| oauth_error("invalid_scope", m))?;
    let allowed: Vec<String> = row.get("allowed_scopes");
    if scopes.iter().any(|s| !allowed.contains(s)) {
        return Err(oauth_error(
            "invalid_scope",
            "scope exceeds what the company allows this client",
        ));
    }
    Ok(ClientMatch {
        row_id: row.get("id"),
        display_name: row.get("display_name"),
        scopes,
    })
}

async fn company_name_tx(
    tx: &mut Transaction<'_, Postgres>,
    company_id: Uuid,
) -> Result<String, ApiError> {
    sqlx::query_scalar("SELECT display_name FROM companies WHERE id=$1")
        .bind(company_id)
        .fetch_one(&mut **tx)
        .await
        .map_err(|db| db_err("customer agent company name", db))
}

// ---------------------------------------------------------------------------
// Admin routes (owner/admin principal)
// ---------------------------------------------------------------------------

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
struct RegisterClientBody {
    display_name: String,
    redirect_uris: Vec<String>,
    #[serde(default)]
    scopes: Option<Vec<String>>,
}

async fn register_client(
    State(st): State<ConsoleState>,
    Path(company_id): Path<Uuid>,
    headers: HeaderMap,
    Json(body): Json<RegisterClientBody>,
) -> Result<(StatusCode, Json<Value>), ApiError> {
    let display_name = body.display_name.trim().to_string();
    if display_name.is_empty() || display_name.chars().count() > 120 {
        return Err(bad_request("displayName must be 1-120 characters"));
    }
    if body.redirect_uris.is_empty() || body.redirect_uris.len() > MAX_REDIRECT_URIS {
        return Err(bad_request("redirectUris must list 1-5 URIs"));
    }
    let mut redirect_uris = Vec::with_capacity(body.redirect_uris.len());
    for raw in &body.redirect_uris {
        let uri = validate_redirect_uri(raw).map_err(bad_request)?;
        if !redirect_uris.contains(&uri) {
            redirect_uris.push(uri);
        }
    }
    let scopes = parse_scopes(body.scopes.map(|s| s.join(" ")).as_deref())
        .map_err(|_| bad_request("scopes must be a subset of the supported customer scopes"))?;

    let pool = pool(&st)?;
    let Admin {
        mut tx,
        actor,
        kind,
        id,
    } = admin(&st, pool, company_id, &headers).await?;
    let client_id = mint_client_id();
    let row_id: Uuid = sqlx::query_scalar(
        r#"INSERT INTO company_customer_agent_clients
             (company_id,client_id,display_name,redirect_uris,allowed_scopes,created_by_principal_kind,created_by_principal_id)
           VALUES($1,$2,$3,$4,$5,$6,$7) RETURNING id"#,
    )
    .bind(company_id)
    .bind(&client_id)
    .bind(&display_name)
    .bind(&redirect_uris)
    .bind(&scopes)
    .bind(&kind)
    .bind(id)
    .fetch_one(&mut *tx)
    .await
    .map_err(|db| db_err("customer agent client insert", db))?;
    receipt_tx(
        &mut tx,
        company_id,
        Receipt {
            actor: &actor,
            action: "customer_agent_client_registered",
            subject_type: "customer_agent_client",
            subject_id: row_id,
            origin: "external",
            payload: json!({
                "client_id": client_id,
                "display_name": display_name,
                "redirect_uris": redirect_uris,
                "scopes": scopes,
            }),
        },
    )
    .await?;
    commit(tx).await?;
    Ok((
        StatusCode::CREATED,
        Json(json!({
            "ok": true,
            "client": {
                "id": row_id,
                "clientId": client_id,
                "displayName": display_name,
                "redirectUris": redirect_uris,
                "scopes": scopes,
                "status": "active",
            }
        })),
    ))
}

async fn list_clients(
    State(st): State<ConsoleState>,
    Path(company_id): Path<Uuid>,
    headers: HeaderMap,
) -> Result<Json<Value>, ApiError> {
    let pool = pool(&st)?;
    let Admin { mut tx, .. } = admin(&st, pool, company_id, &headers).await?;
    let rows = sqlx::query(
        r#"SELECT id,client_id,display_name,redirect_uris,allowed_scopes,status,created_at
             FROM company_customer_agent_clients
            WHERE company_id=$1 ORDER BY created_at DESC,id"#,
    )
    .bind(company_id)
    .fetch_all(&mut *tx)
    .await
    .map_err(|db| db_err("customer agent client list", db))?;
    commit(tx).await?;
    let clients = rows
        .into_iter()
        .map(|row| {
            json!({
                "id": row.get::<Uuid, _>("id"),
                "clientId": row.get::<String, _>("client_id"),
                "displayName": row.get::<String, _>("display_name"),
                "redirectUris": row.get::<Vec<String>, _>("redirect_uris"),
                "scopes": row.get::<Vec<String>, _>("allowed_scopes"),
                "status": row.get::<String, _>("status"),
                "createdAt": row.get::<DateTime<Utc>, _>("created_at"),
            })
        })
        .collect::<Vec<_>>();
    Ok(Json(json!({ "ok": true, "clients": clients })))
}

async fn revoke_client(
    State(st): State<ConsoleState>,
    Path((company_id, client_row_id)): Path<(Uuid, Uuid)>,
    headers: HeaderMap,
) -> Result<Json<Value>, ApiError> {
    let pool = pool(&st)?;
    let Admin { mut tx, actor, .. } = admin(&st, pool, company_id, &headers).await?;
    let updated = sqlx::query(
        r#"UPDATE company_customer_agent_clients SET status='revoked',revoked_at=clock_timestamp()
            WHERE company_id=$1 AND id=$2 AND status='active'"#,
    )
    .bind(company_id)
    .bind(client_row_id)
    .execute(&mut *tx)
    .await
    .map_err(|db| db_err("customer agent client revoke", db))?
    .rows_affected();
    if updated == 0 {
        return Err(not_found("active client not found"));
    }
    let consent_ids: Vec<Uuid> = sqlx::query_scalar(
        "SELECT id FROM company_customer_agent_consents WHERE company_id=$1 AND client_row_id=$2 AND status='active'",
    )
    .bind(company_id)
    .bind(client_row_id)
    .fetch_all(&mut *tx)
    .await
    .map_err(|db| db_err("customer agent client consents", db))?;
    for consent_id in &consent_ids {
        revoke_consent_tx(&mut tx, company_id, *consent_id, &actor, "client_revoked").await?;
    }
    receipt_tx(
        &mut tx,
        company_id,
        Receipt {
            actor: &actor,
            action: "customer_agent_client_revoked",
            subject_type: "customer_agent_client",
            subject_id: client_row_id,
            origin: "external",
            payload: json!({ "revoked_consents": consent_ids.len() }),
        },
    )
    .await?;
    commit(tx).await?;
    Ok(Json(
        json!({ "ok": true, "revokedConsents": consent_ids.len() }),
    ))
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
struct IssueInviteBody {
    customer_id: Uuid,
    #[serde(default)]
    expires_in_hours: Option<i64>,
}

async fn issue_invite(
    State(st): State<ConsoleState>,
    Path(company_id): Path<Uuid>,
    headers: HeaderMap,
    Json(body): Json<IssueInviteBody>,
) -> Result<(StatusCode, Json<Value>), ApiError> {
    let hours = body
        .expires_in_hours
        .unwrap_or(INVITE_DEFAULT_HOURS)
        .clamp(1, INVITE_MAX_HOURS);
    let pool = pool(&st)?;
    let Admin {
        mut tx,
        actor,
        kind,
        id,
    } = admin(&st, pool, company_id, &headers).await?;
    let customer_name: String = sqlx::query_scalar(
        "SELECT name FROM company_customers WHERE company_id=$1 AND id=$2 AND status IN ('active','prospect')",
    )
    .bind(company_id)
    .bind(body.customer_id)
    .fetch_optional(&mut *tx)
    .await
    .map_err(|db| db_err("customer agent invite customer", db))?
    .ok_or_else(|| not_found("active customer not found"))?;
    let code = mint(INVITE_PREFIX);
    let row = sqlx::query(
        r#"INSERT INTO company_customer_agent_invites
             (company_id,customer_id,invite_code_hash,created_by_principal_kind,created_by_principal_id,created_at,expires_at)
           SELECT $1,$2,$3,$4,$5,issued.at,issued.at+($6*interval '1 hour')
             FROM (SELECT clock_timestamp() AS at) issued
           RETURNING id,expires_at"#,
    )
    .bind(company_id)
    .bind(body.customer_id)
    .bind(hash_principal_token(&code))
    .bind(&kind)
    .bind(id)
    .bind(hours as f64)
    .fetch_one(&mut *tx)
    .await
    .map_err(|db| db_err("customer agent invite insert", db))?;
    let invite_id: Uuid = row.get("id");
    let expires_at: DateTime<Utc> = row.get("expires_at");
    receipt_tx(
        &mut tx,
        company_id,
        Receipt {
            actor: &actor,
            action: "customer_agent_invite_issued",
            subject_type: "customer_agent_invite",
            subject_id: invite_id,
            origin: "external",
            payload: json!({ "customer_id": body.customer_id, "expires_in_hours": hours }),
        },
    )
    .await?;
    commit(tx).await?;
    Ok((
        StatusCode::CREATED,
        Json(json!({
            "ok": true,
            "inviteId": invite_id,
            "code": code,
            "customerName": customer_name,
            "expiresAt": expires_at,
        })),
    ))
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct ListConsentsQuery {
    #[serde(default)]
    customer_id: Option<Uuid>,
}

async fn list_consents(
    State(st): State<ConsoleState>,
    Path(company_id): Path<Uuid>,
    Query(query): Query<ListConsentsQuery>,
    headers: HeaderMap,
) -> Result<Json<Value>, ApiError> {
    let pool = pool(&st)?;
    let Admin { mut tx, .. } = admin(&st, pool, company_id, &headers).await?;
    let rows = sqlx::query(
        r#"SELECT consent.id,consent.customer_id,customer.name AS customer_name,
                  client.client_id,client.display_name AS client_name,consent.scopes,
                  consent.status,consent.granted_at,consent.expires_at,consent.revoked_at,
                  consent.revoked_by,consent.revocation_reason
             FROM company_customer_agent_consents consent
             JOIN company_customers customer
               ON customer.company_id=consent.company_id AND customer.id=consent.customer_id
             JOIN company_customer_agent_clients client
               ON client.company_id=consent.company_id AND client.id=consent.client_row_id
            WHERE consent.company_id=$1 AND ($2::uuid IS NULL OR consent.customer_id=$2)
            ORDER BY consent.granted_at DESC,consent.id
            LIMIT 500"#,
    )
    .bind(company_id)
    .bind(query.customer_id)
    .fetch_all(&mut *tx)
    .await
    .map_err(|db| db_err("customer agent consent list", db))?;
    commit(tx).await?;
    let now = Utc::now();
    let consents = rows
        .into_iter()
        .map(|row| {
            let status: String = row.get("status");
            let expires_at: DateTime<Utc> = row.get("expires_at");
            let effective = if status == "active" && expires_at <= now {
                "expired".to_string()
            } else {
                status
            };
            json!({
                "id": row.get::<Uuid, _>("id"),
                "customerId": row.get::<Uuid, _>("customer_id"),
                "customerName": row.get::<String, _>("customer_name"),
                "clientId": row.get::<String, _>("client_id"),
                "clientName": row.get::<String, _>("client_name"),
                "scopes": row.get::<Vec<String>, _>("scopes"),
                "status": effective,
                "grantedAt": row.get::<DateTime<Utc>, _>("granted_at"),
                "expiresAt": expires_at,
                "revokedAt": row.get::<Option<DateTime<Utc>>, _>("revoked_at"),
                "revokedBy": row.get::<Option<String>, _>("revoked_by"),
                "revocationReason": row.get::<Option<String>, _>("revocation_reason"),
            })
        })
        .collect::<Vec<_>>();
    Ok(Json(json!({ "ok": true, "consents": consents })))
}

#[derive(Debug, Default, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
struct RevokeConsentBody {
    #[serde(default)]
    reason: Option<String>,
}

async fn revoke_consent(
    State(st): State<ConsoleState>,
    Path((company_id, consent_id)): Path<(Uuid, Uuid)>,
    headers: HeaderMap,
    body: Option<Json<RevokeConsentBody>>,
) -> Result<Json<Value>, ApiError> {
    let reason = body
        .and_then(|Json(body)| body.reason)
        .map(|r| r.trim().chars().take(500).collect::<String>())
        .filter(|r| !r.is_empty())
        .unwrap_or_else(|| "revoked_by_company".to_string());
    let pool = pool(&st)?;
    let Admin { mut tx, actor, .. } = admin(&st, pool, company_id, &headers).await?;
    let active: bool = sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM company_customer_agent_consents WHERE company_id=$1 AND id=$2 AND status='active')",
    )
    .bind(company_id)
    .bind(consent_id)
    .fetch_one(&mut *tx)
    .await
    .map_err(|db| db_err("customer agent consent lookup", db))?;
    if !active {
        return Err(not_found("active consent not found"));
    }
    revoke_consent_tx(&mut tx, company_id, consent_id, &actor, &reason).await?;
    receipt_tx(
        &mut tx,
        company_id,
        Receipt {
            actor: &actor,
            action: "customer_agent_consent_revoked",
            subject_type: "customer_agent_consent",
            subject_id: consent_id,
            origin: "external",
            payload: json!({ "reason": reason }),
        },
    )
    .await?;
    commit(tx).await?;
    Ok(Json(json!({ "ok": true })))
}

// ---------------------------------------------------------------------------
// OAuth routes (reached only through the Console's public OAuth endpoints)
// ---------------------------------------------------------------------------

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
struct ClientPreviewBody {
    client_id: String,
    redirect_uri: String,
    #[serde(default)]
    scope: Option<String>,
}

/// Validates an authorization request before the Console renders consent or
/// redirects anywhere. Only a request that passes this may be bounced back to
/// its `redirect_uri` with an error.
async fn client_preview(
    State(st): State<ConsoleState>,
    Path(company_id): Path<Uuid>,
    Json(body): Json<ClientPreviewBody>,
) -> Result<Json<Value>, ApiError> {
    let pool = pool(&st)?;
    let mut tx = begin(pool, company_id).await?;
    let client = match_client_tx(
        &mut tx,
        company_id,
        &body.client_id,
        &body.redirect_uri,
        body.scope.as_deref(),
    )
    .await?;
    let company_name = company_name_tx(&mut tx, company_id).await?;
    commit(tx).await?;
    Ok(Json(json!({
        "ok": true,
        "companyName": company_name,
        "clientName": client.display_name,
        "scopes": client.scopes,
    })))
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
struct InviteCheckBody {
    invite_code: String,
}

fn invite_invalid() -> ApiError {
    api_error(
        StatusCode::BAD_REQUEST,
        "invite_invalid_or_expired",
        "This invitation cannot be used",
    )
}

fn plausible_secret(value: &str, prefix: &str) -> bool {
    value.len() == prefix.len() + 64 && value.starts_with(prefix)
}

async fn invite_check(
    State(st): State<ConsoleState>,
    Path(company_id): Path<Uuid>,
    Json(body): Json<InviteCheckBody>,
) -> Result<Json<Value>, ApiError> {
    let code = body.invite_code.trim();
    if !plausible_secret(code, INVITE_PREFIX) {
        return Err(invite_invalid());
    }
    let pool = pool(&st)?;
    let mut tx = begin(pool, company_id).await?;
    let row = sqlx::query(
        r#"SELECT invite.expires_at,customer.name
             FROM company_customer_agent_invites invite
             JOIN company_customers customer
               ON customer.company_id=invite.company_id AND customer.id=invite.customer_id
            WHERE invite.company_id=$1 AND invite.invite_code_hash=$2
              AND invite.status='pending' AND invite.expires_at>clock_timestamp()"#,
    )
    .bind(company_id)
    .bind(hash_principal_token(code))
    .fetch_optional(&mut *tx)
    .await
    .map_err(|db| db_err("customer agent invite check", db))?
    .ok_or_else(invite_invalid)?;
    let company_name = company_name_tx(&mut tx, company_id).await?;
    commit(tx).await?;
    Ok(Json(json!({
        "ok": true,
        "companyName": company_name,
        "customerName": row.get::<String, _>("name"),
        "expiresAt": row.get::<DateTime<Utc>, _>("expires_at"),
    })))
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
struct AuthorizeBody {
    client_id: String,
    redirect_uri: String,
    #[serde(default)]
    scope: Option<String>,
    #[serde(default)]
    state: Option<String>,
    code_challenge: String,
    code_challenge_method: String,
    invite_code: String,
}

/// The customer's approval: consumes the invite, records the consent, and
/// mints a five-minute, single-use code bound to the PKCE challenge.
async fn authorize(
    State(st): State<ConsoleState>,
    Path(company_id): Path<Uuid>,
    Json(body): Json<AuthorizeBody>,
) -> Result<Json<Value>, ApiError> {
    if body.code_challenge_method != "S256" || !valid_code_challenge(&body.code_challenge) {
        return Err(oauth_error(
            "invalid_request",
            "PKCE with code_challenge_method=S256 is required",
        ));
    }
    if body
        .state
        .as_deref()
        .is_some_and(|s| s.len() > MAX_STATE_LEN)
    {
        return Err(oauth_error("invalid_request", "state is too long"));
    }
    let invite_code = body.invite_code.trim();
    if !plausible_secret(invite_code, INVITE_PREFIX) {
        return Err(invite_invalid());
    }
    let pool = pool(&st)?;
    let mut tx = begin(pool, company_id).await?;
    let client = match_client_tx(
        &mut tx,
        company_id,
        &body.client_id,
        &body.redirect_uri,
        body.scope.as_deref(),
    )
    .await?;
    let invite = sqlx::query(
        r#"SELECT id,customer_id FROM company_customer_agent_invites
            WHERE company_id=$1 AND invite_code_hash=$2
              AND status='pending' AND expires_at>clock_timestamp()
            FOR UPDATE"#,
    )
    .bind(company_id)
    .bind(hash_principal_token(invite_code))
    .fetch_optional(&mut *tx)
    .await
    .map_err(|db| db_err("customer agent invite lookup", db))?
    .ok_or_else(invite_invalid)?;
    let invite_id: Uuid = invite.get("id");
    let customer_id: Uuid = invite.get("customer_id");
    sqlx::query(
        "UPDATE company_customer_agent_invites SET status='consumed',consumed_at=clock_timestamp() WHERE company_id=$1 AND id=$2",
    )
    .bind(company_id)
    .bind(invite_id)
    .execute(&mut *tx)
    .await
    .map_err(|db| db_err("customer agent invite consume", db))?;
    let consent_id: Uuid = sqlx::query_scalar(
        r#"INSERT INTO company_customer_agent_consents
             (company_id,customer_id,client_row_id,invite_id,scopes,granted_at,expires_at)
           SELECT $1,$2,$3,$4,$5,granted.at,granted.at+($6*interval '1 day')
             FROM (SELECT clock_timestamp() AS at) granted
           RETURNING id"#,
    )
    .bind(company_id)
    .bind(customer_id)
    .bind(client.row_id)
    .bind(invite_id)
    .bind(&client.scopes)
    .bind(CONSENT_DAYS as f64)
    .fetch_one(&mut *tx)
    .await
    .map_err(|db| db_err("customer agent consent insert", db))?;
    let code = mint(CODE_PREFIX);
    sqlx::query(
        r#"INSERT INTO company_customer_agent_codes
             (company_id,consent_id,code_hash,code_challenge,redirect_uri,created_at,expires_at)
           SELECT $1,$2,$3,$4,$5,issued.at,issued.at+($6*interval '1 second')
             FROM (SELECT clock_timestamp() AS at) issued"#,
    )
    .bind(company_id)
    .bind(consent_id)
    .bind(hash_principal_token(&code))
    .bind(&body.code_challenge)
    .bind(&body.redirect_uri)
    .bind(CODE_TTL_SECONDS as f64)
    .execute(&mut *tx)
    .await
    .map_err(|db| db_err("customer agent code insert", db))?;
    receipt_tx(
        &mut tx,
        company_id,
        Receipt {
            actor: &format!("customer:{customer_id}"),
            action: "customer_agent_consent_granted",
            subject_type: "customer_agent_consent",
            subject_id: consent_id,
            origin: "external",
            payload: json!({
                "customer_id": customer_id,
                "client_id": body.client_id,
                "scopes": client.scopes,
                "invite_id": invite_id,
                "expires_in_days": CONSENT_DAYS,
            }),
        },
    )
    .await?;
    commit(tx).await?;
    Ok(Json(json!({
        "ok": true,
        "redirectTo": redirect_with_code(&body.redirect_uri, &code, body.state.as_deref()),
    })))
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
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
    refresh_token: Option<String>,
}

struct IssuedTokens {
    access_token: String,
    refresh_token: String,
    scopes: Vec<String>,
}

impl IssuedTokens {
    fn response(self) -> Json<Value> {
        Json(json!({
            "access_token": self.access_token,
            "token_type": "Bearer",
            "expires_in": ACCESS_TOKEN_SECONDS,
            "refresh_token": self.refresh_token,
            "scope": self.scopes.join(" "),
        }))
    }
}

async fn issue_tokens_tx(
    tx: &mut Transaction<'_, Postgres>,
    company_id: Uuid,
    consent_id: Uuid,
    consent_expires_at: DateTime<Utc>,
    scopes: Vec<String>,
) -> Result<IssuedTokens, ApiError> {
    let now = Utc::now();
    let access_expires = (now + Duration::seconds(ACCESS_TOKEN_SECONDS)).min(consent_expires_at);
    let refresh_expires = (now + Duration::days(REFRESH_TOKEN_DAYS)).min(consent_expires_at);
    let access_token = mint(ACCESS_PREFIX);
    let refresh_token = mint(REFRESH_PREFIX);
    for (kind, token, expires) in [
        ("access", &access_token, access_expires),
        ("refresh", &refresh_token, refresh_expires),
    ] {
        sqlx::query(
            r#"INSERT INTO company_customer_agent_tokens
                 (company_id,consent_id,token_kind,token_hash,created_at,expires_at)
               VALUES($1,$2,$3,$4,$5,$6)"#,
        )
        .bind(company_id)
        .bind(consent_id)
        .bind(kind)
        .bind(hash_principal_token(token))
        .bind(now)
        .bind(expires)
        .execute(&mut **tx)
        .await
        .map_err(|db| db_err("customer agent token insert", db))?;
    }
    Ok(IssuedTokens {
        access_token,
        refresh_token,
        scopes,
    })
}

async fn token(
    State(st): State<ConsoleState>,
    Path(company_id): Path<Uuid>,
    Json(body): Json<TokenBody>,
) -> Result<Json<Value>, ApiError> {
    let pool = pool(&st)?;
    match body.grant_type.as_str() {
        "authorization_code" => exchange_code(pool, company_id, body).await,
        "refresh_token" => rotate_refresh(pool, company_id, body).await,
        _ => Err(oauth_error(
            "unsupported_grant_type",
            "grant_type must be authorization_code or refresh_token",
        )),
    }
}

async fn exchange_code(
    pool: &PgPool,
    company_id: Uuid,
    body: TokenBody,
) -> Result<Json<Value>, ApiError> {
    let (Some(code), Some(verifier), Some(redirect_uri)) = (
        body.code.as_deref().map(str::trim),
        body.code_verifier.as_deref(),
        body.redirect_uri.as_deref(),
    ) else {
        return Err(oauth_error(
            "invalid_request",
            "code, code_verifier, and redirect_uri are required",
        ));
    };
    if !plausible_secret(code, CODE_PREFIX) {
        return Err(oauth_error(
            "invalid_grant",
            "authorization code is invalid",
        ));
    }
    let mut tx = begin(pool, company_id).await?;
    let row = sqlx::query(
        r#"SELECT code.id,code.consent_id,code.code_challenge,code.redirect_uri,
                  code.used_at IS NOT NULL AS used,code.expires_at>clock_timestamp() AS live,
                  consent.status='active' AND consent.expires_at>clock_timestamp() AS consent_live,
                  consent.expires_at AS consent_expires_at,consent.scopes,client.client_id
             FROM company_customer_agent_codes code
             JOIN company_customer_agent_consents consent
               ON consent.company_id=code.company_id AND consent.id=code.consent_id
             JOIN company_customer_agent_clients client
               ON client.company_id=consent.company_id AND client.id=consent.client_row_id
              AND client.status='active'
            WHERE code.company_id=$1 AND code.code_hash=$2
            FOR UPDATE OF code"#,
    )
    .bind(company_id)
    .bind(hash_principal_token(code))
    .fetch_optional(&mut *tx)
    .await
    .map_err(|db| db_err("customer agent code lookup", db))?
    .ok_or_else(|| oauth_error("invalid_grant", "authorization code is invalid"))?;
    let consent_id: Uuid = row.get("consent_id");
    if row.get::<String, _>("client_id") != body.client_id {
        return Err(oauth_error(
            "invalid_grant",
            "authorization code is invalid",
        ));
    }
    if row.get::<bool, _>("used") {
        // RFC 6749 §4.1.2: a replayed code revokes what it already issued.
        revoke_consent_tokens_tx(&mut tx, company_id, consent_id).await?;
        commit(tx).await?;
        return Err(oauth_error(
            "invalid_grant",
            "authorization code was already used",
        ));
    }
    if !row.get::<bool, _>("live") || !row.get::<bool, _>("consent_live") {
        return Err(oauth_error(
            "invalid_grant",
            "authorization code has expired",
        ));
    }
    if row.get::<String, _>("redirect_uri") != redirect_uri {
        return Err(oauth_error("invalid_grant", "redirect_uri does not match"));
    }
    let expected = row.get::<String, _>("code_challenge");
    if !pkce_challenge(verifier).is_some_and(|actual| constant_time_eq(&actual, &expected)) {
        return Err(oauth_error("invalid_grant", "code_verifier does not match"));
    }
    sqlx::query("UPDATE company_customer_agent_codes SET used_at=clock_timestamp() WHERE company_id=$1 AND id=$2")
        .bind(company_id)
        .bind(row.get::<Uuid, _>("id"))
        .execute(&mut *tx)
        .await
        .map_err(|db| db_err("customer agent code consume", db))?;
    let issued = issue_tokens_tx(
        &mut tx,
        company_id,
        consent_id,
        row.get("consent_expires_at"),
        row.get("scopes"),
    )
    .await?;
    commit(tx).await?;
    Ok(issued.response())
}

async fn rotate_refresh(
    pool: &PgPool,
    company_id: Uuid,
    body: TokenBody,
) -> Result<Json<Value>, ApiError> {
    let Some(refresh_token) = body.refresh_token.as_deref().map(str::trim) else {
        return Err(oauth_error("invalid_request", "refresh_token is required"));
    };
    if !plausible_secret(refresh_token, REFRESH_PREFIX) {
        return Err(oauth_error("invalid_grant", "refresh token is invalid"));
    }
    let mut tx = begin(pool, company_id).await?;
    let row = sqlx::query(
        r#"SELECT token.id,token.consent_id,token.revoked_at IS NOT NULL AS revoked,
                  token.expires_at>clock_timestamp() AS live,
                  consent.status='active' AND consent.expires_at>clock_timestamp() AS consent_live,
                  consent.expires_at AS consent_expires_at,consent.scopes,
                  client.client_id,client.status='active' AS client_live
             FROM company_customer_agent_tokens token
             JOIN company_customer_agent_consents consent
               ON consent.company_id=token.company_id AND consent.id=token.consent_id
             JOIN company_customer_agent_clients client
               ON client.company_id=consent.company_id AND client.id=consent.client_row_id
            WHERE token.company_id=$1 AND token.token_hash=$2 AND token.token_kind='refresh'
            FOR UPDATE OF token"#,
    )
    .bind(company_id)
    .bind(hash_principal_token(refresh_token))
    .fetch_optional(&mut *tx)
    .await
    .map_err(|db| db_err("customer agent refresh lookup", db))?
    .ok_or_else(|| oauth_error("invalid_grant", "refresh token is invalid"))?;
    let consent_id: Uuid = row.get("consent_id");
    if row.get::<String, _>("client_id") != body.client_id {
        return Err(oauth_error("invalid_grant", "refresh token is invalid"));
    }
    if row.get::<bool, _>("revoked") {
        // A rotated-away refresh token came back: assume theft and end the grant.
        revoke_consent_tx(
            &mut tx,
            company_id,
            consent_id,
            "system:refresh_reuse",
            "refresh_token_reuse_detected",
        )
        .await?;
        receipt_tx(
            &mut tx,
            company_id,
            Receipt {
                actor: "system:customer_agent_oauth",
                action: "customer_agent_refresh_reuse_detected",
                subject_type: "customer_agent_consent",
                subject_id: consent_id,
                origin: "system",
                payload: json!({ "client_id": body.client_id }),
            },
        )
        .await?;
        commit(tx).await?;
        return Err(oauth_error("invalid_grant", "refresh token is invalid"));
    }
    if !row.get::<bool, _>("live")
        || !row.get::<bool, _>("consent_live")
        || !row.get::<bool, _>("client_live")
    {
        return Err(oauth_error(
            "invalid_grant",
            "refresh token has expired or was revoked",
        ));
    }
    sqlx::query("UPDATE company_customer_agent_tokens SET revoked_at=clock_timestamp() WHERE company_id=$1 AND id=$2")
        .bind(company_id)
        .bind(row.get::<Uuid, _>("id"))
        .execute(&mut *tx)
        .await
        .map_err(|db| db_err("customer agent refresh rotate", db))?;
    let issued = issue_tokens_tx(
        &mut tx,
        company_id,
        consent_id,
        row.get("consent_expires_at"),
        row.get("scopes"),
    )
    .await?;
    commit(tx).await?;
    Ok(issued.response())
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
struct RevokeTokenBody {
    token: String,
    client_id: String,
}

/// RFC 7009: always 200, whether or not the token was known. A refresh token
/// revocation is the agent disconnecting, so the whole consent ends.
async fn revoke_token(
    State(st): State<ConsoleState>,
    Path(company_id): Path<Uuid>,
    Json(body): Json<RevokeTokenBody>,
) -> Result<Json<Value>, ApiError> {
    let token = body.token.trim();
    if !(plausible_secret(token, ACCESS_PREFIX) || plausible_secret(token, REFRESH_PREFIX)) {
        return Ok(Json(json!({})));
    }
    let pool = pool(&st)?;
    let mut tx = begin(pool, company_id).await?;
    let row = sqlx::query(
        r#"SELECT token.id,token.token_kind,token.consent_id
             FROM company_customer_agent_tokens token
             JOIN company_customer_agent_consents consent
               ON consent.company_id=token.company_id AND consent.id=token.consent_id
             JOIN company_customer_agent_clients client
               ON client.company_id=consent.company_id AND client.id=consent.client_row_id
            WHERE token.company_id=$1 AND token.token_hash=$2 AND client.client_id=$3
            FOR UPDATE OF token"#,
    )
    .bind(company_id)
    .bind(hash_principal_token(token))
    .bind(&body.client_id)
    .fetch_optional(&mut *tx)
    .await
    .map_err(|db| db_err("customer agent revoke lookup", db))?;
    if let Some(row) = row {
        let consent_id: Uuid = row.get("consent_id");
        if row.get::<String, _>("token_kind") == "refresh" {
            let actor = format!("client:{}", body.client_id);
            revoke_consent_tx(
                &mut tx,
                company_id,
                consent_id,
                &actor,
                "client_disconnected",
            )
            .await?;
            receipt_tx(
                &mut tx,
                company_id,
                Receipt {
                    actor: &actor,
                    action: "customer_agent_consent_revoked",
                    subject_type: "customer_agent_consent",
                    subject_id: consent_id,
                    origin: "external",
                    payload: json!({ "reason": "client_disconnected" }),
                },
            )
            .await?;
        } else {
            sqlx::query("UPDATE company_customer_agent_tokens SET revoked_at=COALESCE(revoked_at,clock_timestamp()) WHERE company_id=$1 AND id=$2")
                .bind(company_id)
                .bind(row.get::<Uuid, _>("id"))
                .execute(&mut *tx)
                .await
                .map_err(|db| db_err("customer agent access revoke", db))?;
        }
    }
    commit(tx).await?;
    Ok(Json(json!({})))
}

// ---------------------------------------------------------------------------
// Resource routes (customer-agent access token)
// ---------------------------------------------------------------------------

fn invalid_token() -> ApiError {
    (
        StatusCode::UNAUTHORIZED,
        Json(json!({
            "error": "invalid_token",
            "error_description": "The access token is missing, expired, or revoked",
        })),
    )
}

/// The consent behind a live access token, if the token grants `scope`.
struct AgentGrant {
    customer_id: Uuid,
}

async fn verify_access_tx(
    tx: &mut Transaction<'_, Postgres>,
    company_id: Uuid,
    headers: &HeaderMap,
    scope: &str,
) -> Result<AgentGrant, ApiError> {
    let token = headers
        .get(CUSTOMER_AGENT_TOKEN_HEADER)
        .and_then(|value| value.to_str().ok())
        .map(str::trim)
        .filter(|token| plausible_secret(token, ACCESS_PREFIX))
        .ok_or_else(invalid_token)?;
    let row = sqlx::query(
        r#"SELECT consent.customer_id,consent.scopes
             FROM company_customer_agent_tokens token
             JOIN company_customer_agent_consents consent
               ON consent.company_id=token.company_id AND consent.id=token.consent_id
             JOIN company_customer_agent_clients client
               ON client.company_id=consent.company_id AND client.id=consent.client_row_id
            WHERE token.company_id=$1 AND token.token_hash=$2 AND token.token_kind='access'
              AND token.revoked_at IS NULL AND token.expires_at>clock_timestamp()
              AND consent.status='active' AND consent.expires_at>clock_timestamp()
              AND client.status='active'"#,
    )
    .bind(company_id)
    .bind(hash_principal_token(token))
    .fetch_optional(&mut **tx)
    .await
    .map_err(|db| db_err("customer agent access verify", db))?
    .ok_or_else(invalid_token)?;
    let scopes: Vec<String> = row.get("scopes");
    if !scopes.iter().any(|granted| granted == scope) {
        return Err((
            StatusCode::FORBIDDEN,
            Json(json!({
                "error": "insufficient_scope",
                "error_description": "The consent does not include this scope",
                "scope": scope,
            })),
        ));
    }
    Ok(AgentGrant {
        customer_id: row.get("customer_id"),
    })
}

/// The consenting customer's own requests and the state of any linked task.
/// Internal fields (body, evidence, intake metadata, assignees) never leave.
async fn requests(
    State(st): State<ConsoleState>,
    Path(company_id): Path<Uuid>,
    headers: HeaderMap,
) -> Result<Json<Value>, ApiError> {
    let pool = pool(&st)?;
    let mut tx = begin(pool, company_id).await?;
    let grant = verify_access_tx(&mut tx, company_id, &headers, SCOPE_REQUESTS_READ).await?;
    let customer_name: String =
        sqlx::query_scalar("SELECT name FROM company_customers WHERE company_id=$1 AND id=$2")
            .bind(company_id)
            .bind(grant.customer_id)
            .fetch_one(&mut *tx)
            .await
            .map_err(|db| db_err("customer agent customer", db))?;
    let rows = sqlx::query(
        r#"SELECT request.id,request.title,request.request_type,request.status,
                  request.created_at,request.updated_at,
                  task.state AS task_state,task.updated_at AS task_updated_at,
                  field_outcome.created_at AS field_outcome_attested_at
             FROM customer_requests request
             LEFT JOIN tasks task
               ON task.company_id=request.company_id AND task.id=request.task_id
             LEFT JOIN LATERAL (
                 SELECT event.created_at
                   FROM company_terminal_receipts terminal
                   JOIN governance_events event ON event.company_id=terminal.company_id
                    AND event.subject_type='customer_request' AND event.subject_id=request.id::text
                    AND event.origin='system' AND event.action='customer_request_field_outcome_attested'
                    AND event.payload->>'terminal_receipt_id'=terminal.id::text
                    AND event.payload->'task_state_version'=(
                         SELECT to_jsonb(max(state_event.aggregate_version))
                           FROM company_task_state_events state_event
                          WHERE state_event.company_id=task.company_id AND state_event.task_id=task.id)
                  WHERE terminal.company_id=task.company_id AND terminal.task_id=task.id
                    AND terminal.terminal_generation=task.terminal_generation
                    AND terminal.terminal_state=task.state
                    AND terminal.run_id IS NOT DISTINCT FROM task.terminal_run_id
                    AND terminal.receipt_kind='terminal_settled' AND task.state='done'
                    AND request.status='linked'
                  ORDER BY event.created_at DESC
                  LIMIT 1
             ) field_outcome ON true
            WHERE request.company_id=$1 AND request.customer_id=$2
            ORDER BY request.created_at DESC,request.id
            LIMIT $3"#,
    )
    .bind(company_id)
    .bind(grant.customer_id)
    .bind(MAX_REQUESTS)
    .fetch_all(&mut *tx)
    .await
    .map_err(|db| db_err("customer agent requests", db))?;
    commit(tx).await?;
    let requests = rows
        .into_iter()
        .map(|row| {
            let task_state: Option<String> = row.get("task_state");
            let attested_at: Option<DateTime<Utc>> = row.get("field_outcome_attested_at");
            json!({
                "id": row.get::<Uuid, _>("id"),
                "title": row.get::<String, _>("title"),
                "requestType": row.get::<String, _>("request_type"),
                "status": row.get::<String, _>("status"),
                "createdAt": row.get::<DateTime<Utc>, _>("created_at"),
                "updatedAt": row.get::<DateTime<Utc>, _>("updated_at"),
                "fieldOutcome": attested_at.map(|at| json!({ "status": "attested", "attestedAt": at })),
                "work": task_state.map(|state| json!({
                    "state": state,
                    "updatedAt": row.get::<Option<DateTime<Utc>>, _>("task_updated_at"),
                })),
            })
        })
        .collect::<Vec<_>>();
    Ok(Json(json!({
        "customer": { "name": customer_name },
        "requests": requests,
    })))
}

#[cfg(test)]
mod tests;
