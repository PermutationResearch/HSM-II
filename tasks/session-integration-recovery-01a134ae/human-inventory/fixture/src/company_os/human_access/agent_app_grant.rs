//! Device-signed consent for an outside agent ("agent app").
//!
//! An owner/admin approves an OAuth client on the Console consent screen. The
//! Console signs the request with the human's device key; this handler
//! re-verifies the client's metadata document server-side, issues an isolated
//! `agent-app-*` session for exactly the chosen scopes
//! (`company_human_agent_app_session_issue`), writes a receipt, and stores a
//! single-use PKCE authorization code the client redeems at
//! `/api/company/agent-app-auth/token`.

use axum::{
    extract::{Path, State},
    http::{HeaderMap, StatusCode},
    Json,
};
use serde::Deserialize;
use serde_json::{json, Value};
use sqlx::Row;
use uuid::Uuid;

use crate::console::ConsoleState;

use super::super::agent_app_auth::{
    self, normalize_scopes, resolve_client_metadata, valid_code_challenge, validate_client_id,
    validate_https_or_loopback, CODE_TTL_MINUTES, GRANT_ENVELOPE_PURPOSE,
};
use super::{
    body_digest, canonical_proof_body, error, hash_principal_token, mint_principal_token,
    verify_company, verify_device_request_tx,
};

/// `idempotencyKey` matches the CLI grant body; the OAuth fields keep their
/// RFC 6749 spelling.
#[derive(Deserialize)]
pub(super) struct AgentAppGrantBody {
    #[serde(rename = "idempotencyKey")]
    idempotency_key: Uuid,
    client_id: String,
    redirect_uri: String,
    resource: String,
    scopes: Vec<String>,
    code_challenge: String,
    code_challenge_method: String,
}

/// The signed fields, in order. Scopes are signed in normalized form so the
/// Console and host agree on exactly what was approved.
pub(super) fn agent_app_grant_proof_body(
    idempotency_key: &str,
    client_id: &str,
    redirect_uri: &str,
    resource: &str,
    scopes: &[String],
    code_challenge: &str,
) -> String {
    canonical_proof_body(
        "hsm.company_os.agent_app_grant.v1",
        &[
            idempotency_key,
            client_id,
            redirect_uri,
            resource,
            &scopes.join(" "),
            code_challenge,
        ],
    )
}

fn grant_failed(
    context: &'static str,
    detail: impl std::fmt::Display,
) -> (StatusCode, Json<Value>) {
    let request_id = Uuid::new_v4();
    tracing::error!(%request_id, context, error = %detail, "agent app grant failed");
    (
        StatusCode::INTERNAL_SERVER_ERROR,
        Json(json!({
            "error": "Company OS could not record the agent app grant",
            "code": "grant_failed",
            "request_id": request_id,
        })),
    )
}

fn grant_issue_error(db: sqlx::Error) -> (StatusCode, Json<Value>) {
    match db
        .as_database_error()
        .and_then(|database| database.code())
        .as_deref()
    {
        Some("55P03") | Some("23505") => error(
            StatusCode::CONFLICT,
            "conflict_retry",
            "An earlier request with this idempotency key is still being recorded",
        ),
        Some("HC409") => error(
            StatusCode::CONFLICT,
            "idempotency_key_conflict",
            "This idempotency key was already used for another device or client",
        ),
        Some("22023") => error(
            StatusCode::BAD_REQUEST,
            "invalid_request",
            "Company OS refused the agent app request as malformed",
        ),
        Some("42501") => error(
            StatusCode::FORBIDDEN,
            "grant_refused",
            "Company OS refused this agent app grant",
        ),
        _ => grant_failed("issue", db),
    }
}

fn bad_request(code: &'static str, message: &'static str) -> (StatusCode, Json<Value>) {
    error(StatusCode::BAD_REQUEST, code, message)
}

pub(super) async fn issue_agent_app_grant(
    State(st): State<ConsoleState>,
    Path(company_id): Path<Uuid>,
    headers: HeaderMap,
    Json(body): Json<AgentAppGrantBody>,
) -> Result<(StatusCode, Json<Value>), (StatusCode, Json<Value>)> {
    let Some(ref pool) = st.company_db else {
        return Err(error(
            StatusCode::SERVICE_UNAVAILABLE,
            "agent_app_grants_unavailable",
            "Agent app sign-in is not available on this Company OS host",
        ));
    };
    validate_client_id(&body.client_id)
        .map_err(|_| bad_request("invalid_client", "client_id must be an https metadata URL"))?;
    validate_https_or_loopback(&body.redirect_uri).map_err(|_| {
        bad_request(
            "invalid_redirect_uri",
            "redirect_uri must be https or loopback http",
        )
    })?;
    validate_https_or_loopback(&body.resource)
        .map_err(|_| bad_request("invalid_target", "resource must be https or loopback http"))?;
    let scopes = normalize_scopes(&body.scopes)
        .map_err(|_| bad_request("invalid_scope", "Choose one or more available scopes"))?;
    if body.code_challenge_method != "S256" || !valid_code_challenge(&body.code_challenge) {
        return Err(bad_request(
            "invalid_request",
            "A PKCE S256 code_challenge is required",
        ));
    }
    // Re-verify the client server-side; never trust a Console-supplied name.
    let metadata = resolve_client_metadata(&body.client_id).await.map_err(|reason| {
        tracing::warn!(client_id = %body.client_id, %reason, "agent app client metadata refused");
        bad_request(
            "invalid_client",
            "The client's metadata document could not be used",
        )
    })?;
    if !metadata.allows_redirect(&body.redirect_uri) {
        return Err(bad_request(
            "invalid_redirect_uri",
            "redirect_uri is not registered in the client's metadata document",
        ));
    }

    verify_company(pool, company_id).await?;
    let idempotency_key = body.idempotency_key.to_string();
    let path = format!("/api/company/companies/{company_id}/human-access/agent-app-grants");
    let proof_body = agent_app_grant_proof_body(
        &idempotency_key,
        &body.client_id,
        &body.redirect_uri,
        &body.resource,
        &scopes,
        &body.code_challenge,
    );
    let mut tx = pool.begin().await.map_err(|db| grant_failed("begin", db))?;
    let device = verify_device_request_tx(
        &mut tx,
        &headers,
        "POST",
        &path,
        &body_digest(proof_body.as_bytes()),
    )
    .await?;
    // No row lock here: the runtime role holds only SELECT on these tables and
    // PostgreSQL requires UPDATE privilege for FOR UPDATE/FOR SHARE. The
    // SECURITY DEFINER issuer below re-validates the authorization, expiry,
    // membership and owner/admin role under FOR UPDATE in this same
    // transaction, and every use of the session re-checks the identity.
    let authorization = sqlx::query(
        r#"SELECT device_authorization.id, membership.role, membership.status AS membership_status,
                  identity.status AS identity_status
             FROM company_device_authorizations device_authorization
             JOIN company_human_memberships membership
               ON membership.id=device_authorization.membership_id
              AND membership.company_id=device_authorization.company_id
             JOIN human_identities identity ON identity.id=membership.human_identity_id
            WHERE device_authorization.company_id=$1 AND device_authorization.device_id=$2
              AND membership.human_identity_id=$3
              AND device_authorization.status='active'
              AND (device_authorization.expires_at IS NULL OR device_authorization.expires_at>clock_timestamp())"#,
    )
    .bind(company_id)
    .bind(device.device_id)
    .bind(device.human_identity_id)
    .fetch_optional(&mut *tx)
    .await
    .map_err(|db| grant_failed("authorization", db))?
    .ok_or_else(|| {
        error(
            StatusCode::FORBIDDEN,
            "device_not_authorized",
            "Request access to use this company on this device",
        )
    })?;
    let authorization_id = authorization.get::<Uuid, _>("id");
    let role = authorization.get::<String, _>("role");
    if authorization.get::<String, _>("membership_status") != "active"
        || authorization.get::<String, _>("identity_status") != "active"
    {
        return Err(error(
            StatusCode::FORBIDDEN,
            "membership_inactive",
            "Your membership in this company is not active",
        ));
    }
    if !matches!(role.as_str(), "owner" | "admin") {
        return Err(error(
            StatusCode::FORBIDDEN,
            "not_owner_admin",
            "Only a company owner or administrator can connect an outside agent",
        ));
    }
    sqlx::query("SELECT company_set_tenant_context($1)")
        .bind(company_id)
        .execute(&mut *tx)
        .await
        .map_err(|db| grant_failed("tenant context", db))?;
    sqlx::query("DELETE FROM host_agent_app_auth_exchanges WHERE expires_at<=clock_timestamp()")
        .execute(&mut *tx)
        .await
        .map_err(|db| grant_failed("exchange cleanup", db))?;

    // Only code hashes are stored, so a retried approval cannot return the
    // original code: an unredeemed earlier code for the same key is dropped and
    // the session routine replays (replacing that session). A redeemed one is
    // a conflict.
    let earlier_redeemed: Option<bool> = sqlx::query_scalar(
        r#"DELETE FROM host_agent_app_auth_exchanges
            WHERE device_authorization_id=$1 AND grant_idempotency_key=$2
              AND exchanged_at IS NULL
        RETURNING FALSE"#,
    )
    .bind(authorization_id)
    .bind(body.idempotency_key)
    .fetch_optional(&mut *tx)
    .await
    .map_err(|db| grant_failed("exchange replay", db))?;
    if earlier_redeemed.is_none() {
        let redeemed: bool = sqlx::query_scalar(
            r#"SELECT EXISTS(SELECT 1 FROM host_agent_app_auth_exchanges
                  WHERE device_authorization_id=$1 AND grant_idempotency_key=$2)"#,
        )
        .bind(authorization_id)
        .bind(body.idempotency_key)
        .fetch_one(&mut *tx)
        .await
        .map_err(|db| grant_failed("exchange idempotency", db))?;
        if redeemed {
            return Err(error(
                StatusCode::CONFLICT,
                "idempotency_key_conflict",
                "This approval was already completed; start a new sign-in",
            ));
        }
    }
    sqlx::query(
        "SELECT pg_advisory_xact_lock(hashtext('hsm.host_agent_app_auth_exchanges'),hashtext('capacity'))",
    )
    .execute(&mut *tx)
    .await
    .map_err(|db| grant_failed("exchange capacity lock", db))?;
    let live: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM host_agent_app_auth_exchanges WHERE expires_at>clock_timestamp()",
    )
    .fetch_one(&mut *tx)
    .await
    .map_err(|db| grant_failed("exchange capacity", db))?;
    if live >= super::super::cli_auth::MAX_PENDING_EXCHANGES {
        return Err(error(
            StatusCode::TOO_MANY_REQUESTS,
            "authorization_requests_full",
            "Agent app sign-in is temporarily at capacity",
        ));
    }

    let agent_name = format!("agent-app-{}", &Uuid::new_v4().simple().to_string()[..20]);
    let access_token = agent_app_auth::mint_agent_app_access_token();
    let refresh_token = mint_principal_token();
    let issued = sqlx::query(
        "SELECT * FROM company_human_agent_app_session_issue($1,$2,$3,$4,$5,$6,$7,$8,$9,$10,$11)",
    )
    .bind(company_id)
    .bind(authorization_id)
    .bind(&agent_name)
    .bind(body.idempotency_key)
    .bind(&body.client_id)
    .bind(&metadata.client_name)
    .bind(&body.redirect_uri)
    .bind(&body.resource)
    .bind(&scopes)
    .bind(hash_principal_token(&access_token))
    .bind(hash_principal_token(&refresh_token))
    .fetch_one(&mut *tx)
    .await
    .map_err(grant_issue_error)?;
    let grantor = issued.get::<String, _>("grantor");
    let agent_id = issued.get::<Uuid, _>("agent_id");
    let granted_scopes = issued.get::<Vec<String>, _>("scopes");
    let delegation_ids = issued.get::<Vec<Uuid>, _>("delegation_ids");
    let access_token_id = issued.get::<Uuid, _>("access_token_id");
    let refresh_token_id = issued.get::<Uuid, _>("refresh_token_id");
    let refresh_expires_at = issued.get::<Option<String>, _>("refresh_expires_at");
    let replaced_sessions = issued.get::<i32, _>("replaced_sessions");
    let replayed = issued.get::<bool, _>("replayed");
    let receipt_id: Uuid = sqlx::query_scalar(
        "INSERT INTO governance_events(company_id,actor,action,subject_type,subject_id,payload,origin) VALUES($1,$2,'human_agent_app_session_granted','company_agent',$3,$4,'system') RETURNING id",
    )
    .bind(company_id)
    .bind(&grantor)
    .bind(agent_id.to_string())
    .bind(sqlx::types::Json(json!({
        "device_id": device.device_id,
        "human_identity_id": device.human_identity_id,
        "device_authorization_id": authorization_id,
        "membership_role": role,
        "principal": agent_name,
        "client_id": body.client_id,
        "client_name": metadata.client_name,
        "redirect_uri": body.redirect_uri,
        "resource": body.resource,
        "scopes": granted_scopes,
        "delegation_ids": delegation_ids,
        "access_token_id": access_token_id,
        "refresh_token_id": refresh_token_id,
        "refresh_expires_at": refresh_expires_at,
        "idempotency_key": idempotency_key,
        "replayed": replayed,
        "replaced_sessions": replaced_sessions,
    })))
    .fetch_one(&mut *tx)
    .await
    .map_err(|db| grant_failed("receipt", db))?;

    let exchange_id = Uuid::new_v4();
    let code = super::super::cli_auth::new_authorization_code();
    let payload = json!({
        "access_token": access_token,
        "access_token_id": access_token_id,
        "refresh_token": refresh_token,
        "session_id": agent_id,
        "company_id": company_id,
        "principal": agent_name,
        "scopes": granted_scopes,
    })
    .to_string();
    let envelope = super::super::cli_auth::encrypt_exchange_payload(
        exchange_id,
        GRANT_ENVELOPE_PURPOSE,
        &payload,
    )
    .map_err(|error| grant_failed("grant encryption", error))?;
    sqlx::query(
        r#"INSERT INTO host_agent_app_auth_exchanges(
               id,client_id,redirect_uri,resource,code_hash,code_challenge,scopes,company_id,
               device_authorization_id,grant_idempotency_key,session_id,grant_receipt_id,
               grant_envelope,expires_at)
           VALUES($1,$2,$3,$4,$5,$6,$7,$8,$9,$10,$11,$12,$13,
                  clock_timestamp()+make_interval(mins=>$14))"#,
    )
    .bind(exchange_id)
    .bind(&body.client_id)
    .bind(&body.redirect_uri)
    .bind(&body.resource)
    .bind(hash_principal_token(&code))
    .bind(&body.code_challenge)
    .bind(&granted_scopes)
    .bind(company_id)
    .bind(authorization_id)
    .bind(body.idempotency_key)
    .bind(agent_id)
    .bind(receipt_id)
    .bind(envelope)
    .bind(CODE_TTL_MINUTES)
    .execute(&mut *tx)
    .await
    .map_err(grant_issue_error)?;
    tx.commit().await.map_err(|db| grant_failed("commit", db))?;
    Ok((
        StatusCode::CREATED,
        Json(json!({
            "ok": true,
            "authorization_code": code,
            "session_id": agent_id,
            "principal": agent_name,
            "client_id": body.client_id,
            "client_name": metadata.client_name,
            "scopes": granted_scopes,
            "receipt_id": receipt_id,
            "replaced_sessions": replaced_sessions,
            "replayed": replayed,
        })),
    ))
}

#[cfg(test)]
mod tests;
