//! Human company membership and device-bound Console authorization.
//!
//! Operator authentication remains a deployment boundary.  This module owns
//! the narrower product identity: one global human/device, explicit company
//! memberships, owner-approved device authorizations, and short-lived internal
//! principal credentials.  Browser JavaScript never receives those credentials.

use axum::{
    extract::{Path, State},
    http::{HeaderMap, StatusCode},
    routing::{get, post},
    Json, Router,
};
use base64::{engine::general_purpose::STANDARD as BASE64, Engine as _};
use chrono::Utc;
use ed25519_dalek::{Signature, Verifier, VerifyingKey};
use serde::Deserialize;
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use sqlx::{Postgres, Row, Transaction};
use uuid::Uuid;

use crate::console::ConsoleState;

use super::work_package_governance::{
    hash_principal_token, mint_principal_token, verify_principal_token_tx, SCOPE_TASKS,
};
use super::{bad_request, db_err, no_db, not_found, verify_company};

mod agent_app_grant;
mod outbox_worker;

const DEVICE_ID_HEADER: &str = "x-hsm-device-id";
const DEVICE_TIME_HEADER: &str = "x-hsm-device-timestamp";
const DEVICE_NONCE_HEADER: &str = "x-hsm-device-nonce";
const DEVICE_SIGNATURE_HEADER: &str = "x-hsm-device-signature";
const PRINCIPAL_TOKEN_HEADER: &str = "x-hsm-principal-token";
const DEVICE_PROOF_MAX_SKEW_SECONDS: i64 = 300;
const HUMAN_TOKEN_MINUTES: i64 = 15;
const DESKTOP_AGENT_TOKEN_MINUTES: i64 = 60;
const CAPTURE_AGENT_TOKEN_MINUTES: i64 = 60;

const PATH_MEMBERSHIPS: &str = "/api/company/human-access/memberships";
const PATH_ACCESS_REQUESTS: &str = "/api/company/human-access/access-requests";
const PATH_INVITATION_ACCEPT: &str = "/api/company/human-access/invitations/accept";

#[derive(Clone, Debug)]
struct DevicePrincipal {
    device_id: Uuid,
    human_identity_id: Uuid,
    display_name: String,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct RegisterDeviceBody {
    display_name: String,
    device_name: String,
    public_key_base64: String,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct AccessRequestBody {
    company_locator: String,
    #[serde(default)]
    requested_role: Option<String>,
    #[serde(default)]
    note: Option<String>,
    idempotency_key: Uuid,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct InvitationAcceptBody {
    code: String,
    idempotency_key: Uuid,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct InvitationCreateBody {
    #[serde(default)]
    target_human_identity_id: Option<Uuid>,
    #[serde(default)]
    target_email: Option<String>,
    #[serde(default)]
    proposed_role: Option<String>,
    #[serde(default)]
    expires_in_hours: Option<i64>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
struct CliGrantBody {
    idempotency_key: Uuid,
    exchange: CliGrantExchange,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
enum CliGrantExchange {
    Device {
        user_code: String,
    },
    Browser {
        code_challenge: String,
        state: String,
    },
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct ProxyRefusalBody {
    code: String,
    requested_path: String,
    #[serde(default)]
    requested_company_id: Option<Uuid>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct AccessDecisionBody {
    decision: String,
    #[serde(default)]
    role: Option<String>,
    #[serde(default)]
    reason: Option<String>,
}

pub(super) fn router() -> Router<ConsoleState> {
    Router::new()
        .route(
            "/api/company/companies/:company_id/human-access/outbox-worker-enrollments",
            get(outbox_worker::list_outbox_worker_enrollments),
        )
        .route(
            "/api/company/companies/:company_id/human-access/outbox-worker-enrollments/approve",
            post(outbox_worker::approve_outbox_worker_enrollment),
        )
        .route(
            "/api/company/human-access/devices/register",
            post(register_device),
        )
        .route(
            "/api/company/human-access/memberships",
            get(list_memberships),
        )
        .route(
            "/api/company/human-access/access-requests",
            post(request_access),
        )
        .route(
            "/api/company/human-access/invitations/accept",
            post(accept_invitation),
        )
        .route(
            "/api/company/companies/:company_id/human-access/principal-exchange",
            post(exchange_principal),
        )
        .route(
            "/api/company/companies/:company_id/human-access/desktop-agent-exchange",
            post(exchange_desktop_agent),
        )
        .route(
            "/api/company/companies/:company_id/human-access/crm-capture-agent-exchange",
            post(exchange_crm_capture_agent),
        )
        .route(
            "/api/company/companies/:company_id/human-access/adopt-owner-device",
            post(adopt_owner_device),
        )
        .route(
            "/api/company/companies/:company_id/human-access/cli-grants",
            post(issue_cli_grant),
        )
        .route(
            "/api/company/companies/:company_id/human-access/agent-app-grants",
            post(agent_app_grant::issue_agent_app_grant),
        )
        .route(
            "/api/company/companies/:company_id/human-access/proxy-refusals",
            post(record_proxy_refusal),
        )
        .route(
            "/api/company/companies/:company_id/human-access/invitations",
            post(create_invitation),
        )
        .route(
            "/api/company/companies/:company_id/human-access/requests",
            get(list_access_requests),
        )
        .route(
            "/api/company/companies/:company_id/human-access/requests/:request_id/decision",
            post(decide_access_request),
        )
}

fn error(
    status: StatusCode,
    code: &'static str,
    message: &'static str,
) -> (StatusCode, Json<Value>) {
    (status, Json(json!({ "error": message, "code": code })))
}

fn is_authority_refusal(db: &sqlx::Error) -> bool {
    db.as_database_error()
        .and_then(|database| database.code())
        .as_deref()
        == Some("42501")
}

fn body_digest(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
}

fn canonical_proof_body(domain: &str, fields: &[&str]) -> String {
    let mut canonical = String::from(domain);
    for field in fields {
        canonical.push('\n');
        canonical.push_str(&field.len().to_string());
        canonical.push(':');
        canonical.push_str(field);
    }
    canonical
}

fn header_text<'a>(
    headers: &'a HeaderMap,
    name: &'static str,
) -> Result<&'a str, (StatusCode, Json<Value>)> {
    headers
        .get(name)
        .and_then(|value| value.to_str().ok())
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .ok_or_else(|| {
            error(
                StatusCode::UNAUTHORIZED,
                "device_proof_required",
                "This device must sign in again",
            )
        })
}

fn canonical_device_proof(
    device_id: Uuid,
    timestamp: i64,
    nonce: Uuid,
    method: &str,
    path: &str,
    request_body_digest: &str,
) -> String {
    format!(
        "hsm.company_os.device_request.v1\n{device_id}\n{timestamp}\n{nonce}\n{method}\n{path}\n{request_body_digest}"
    )
}

async fn verify_device_request_tx(
    tx: &mut Transaction<'_, Postgres>,
    headers: &HeaderMap,
    method: &str,
    path: &str,
    request_body_digest: &str,
) -> Result<DevicePrincipal, (StatusCode, Json<Value>)> {
    let device_id = header_text(headers, DEVICE_ID_HEADER)?
        .parse::<Uuid>()
        .map_err(|_| {
            error(
                StatusCode::UNAUTHORIZED,
                "device_proof_invalid",
                "This device must sign in again",
            )
        })?;
    let timestamp = header_text(headers, DEVICE_TIME_HEADER)?
        .parse::<i64>()
        .map_err(|_| {
            error(
                StatusCode::UNAUTHORIZED,
                "device_proof_invalid",
                "This device must sign in again",
            )
        })?;
    let nonce = header_text(headers, DEVICE_NONCE_HEADER)?
        .parse::<Uuid>()
        .map_err(|_| {
            error(
                StatusCode::UNAUTHORIZED,
                "device_proof_invalid",
                "This device must sign in again",
            )
        })?;
    let signature_bytes = BASE64
        .decode(header_text(headers, DEVICE_SIGNATURE_HEADER)?)
        .map_err(|_| {
            error(
                StatusCode::UNAUTHORIZED,
                "device_proof_invalid",
                "This device must sign in again",
            )
        })?;
    if (Utc::now().timestamp() - timestamp).abs() > DEVICE_PROOF_MAX_SKEW_SECONDS {
        return Err(error(
            StatusCode::UNAUTHORIZED,
            "device_proof_expired",
            "This device must sign in again",
        ));
    }

    let row = sqlx::query(
        r#"SELECT device.human_identity_id,device.public_key_base64,identity.display_name
             FROM human_devices device
             JOIN human_identities identity ON identity.id=device.human_identity_id
            WHERE device.id=$1 AND device.status='active' AND identity.status='active'
            FOR UPDATE OF device"#,
    )
    .bind(device_id)
    .fetch_optional(&mut **tx)
    .await
    .map_err(|db| db_err("human access device lookup", db))?
    .ok_or_else(|| {
        error(
            StatusCode::UNAUTHORIZED,
            "device_inactive",
            "This device needs authorization",
        )
    })?;

    let key_bytes = BASE64
        .decode(row.get::<String, _>("public_key_base64"))
        .map_err(|_| {
            error(
                StatusCode::UNAUTHORIZED,
                "device_proof_invalid",
                "This device must sign in again",
            )
        })?;
    let key_array: [u8; 32] = key_bytes.try_into().map_err(|_| {
        error(
            StatusCode::UNAUTHORIZED,
            "device_proof_invalid",
            "This device must sign in again",
        )
    })?;
    let verifying_key = VerifyingKey::from_bytes(&key_array).map_err(|_| {
        error(
            StatusCode::UNAUTHORIZED,
            "device_proof_invalid",
            "This device must sign in again",
        )
    })?;
    let signature = Signature::from_slice(&signature_bytes).map_err(|_| {
        error(
            StatusCode::UNAUTHORIZED,
            "device_proof_invalid",
            "This device must sign in again",
        )
    })?;
    let canonical = canonical_device_proof(
        device_id,
        timestamp,
        nonce,
        method,
        path,
        request_body_digest,
    );
    verifying_key
        .verify(canonical.as_bytes(), &signature)
        .map_err(|_| {
            error(
                StatusCode::UNAUTHORIZED,
                "device_proof_invalid",
                "This device must sign in again",
            )
        })?;

    let nonce_insert = sqlx::query(
        "INSERT INTO human_device_request_nonces(device_id,nonce,request_digest,issued_at) VALUES($1,$2,$3,to_timestamp($4))",
    )
    .bind(device_id)
    .bind(nonce)
    .bind(body_digest(canonical.as_bytes()))
    .bind(timestamp as f64)
    .execute(&mut **tx)
    .await;
    if let Err(sqlx::Error::Database(database)) = &nonce_insert {
        if database.code().as_deref() == Some("23505") {
            return Err(error(
                StatusCode::CONFLICT,
                "device_proof_replayed",
                "That device request was already used",
            ));
        }
    }
    nonce_insert.map_err(|db| db_err("human access nonce consume", db))?;
    sqlx::query("UPDATE human_devices SET last_used_at=clock_timestamp() WHERE id=$1")
        .bind(device_id)
        .execute(&mut **tx)
        .await
        .map_err(|db| db_err("human access device use", db))?;
    Ok(DevicePrincipal {
        device_id,
        human_identity_id: row.get("human_identity_id"),
        display_name: row.get("display_name"),
    })
}

async fn register_device(
    State(st): State<ConsoleState>,
    Json(body): Json<RegisterDeviceBody>,
) -> Result<(StatusCode, Json<Value>), (StatusCode, Json<Value>)> {
    let Some(ref pool) = st.company_db else {
        return Err(no_db());
    };
    let display_name = body.display_name.trim();
    let device_name = body.device_name.trim();
    if display_name.is_empty()
        || display_name.len() > 160
        || device_name.is_empty()
        || device_name.len() > 160
    {
        return Err(bad_request(
            "displayName and deviceName are required and must be at most 160 characters",
        ));
    }
    let public_key = BASE64
        .decode(body.public_key_base64.trim())
        .map_err(|_| bad_request("publicKeyBase64 must be a base64 Ed25519 public key"))?;
    let public_key: [u8; 32] = public_key
        .try_into()
        .map_err(|_| bad_request("publicKeyBase64 must contain exactly 32 bytes"))?;
    VerifyingKey::from_bytes(&public_key)
        .map_err(|_| bad_request("publicKeyBase64 is not a valid Ed25519 public key"))?;
    let key_thumbprint = body_digest(&public_key);
    let mut tx = pool
        .begin()
        .await
        .map_err(|db| db_err("human access device register begin", db))?;
    if let Some(existing) = sqlx::query(
        "SELECT device.id,device.human_identity_id,identity.display_name FROM human_devices device JOIN human_identities identity ON identity.id=device.human_identity_id WHERE device.key_thumbprint=$1 AND device.status='active' AND identity.status='active'",
    )
    .bind(&key_thumbprint)
    .fetch_optional(&mut *tx)
    .await
    .map_err(|db| db_err("human access device existing", db))?
    {
        tx.commit().await.map_err(|db| db_err("human access device register commit", db))?;
        return Ok((StatusCode::OK, Json(json!({
            "ok": true,
            "identity": { "id": existing.get::<Uuid,_>("human_identity_id"), "displayName": existing.get::<String,_>("display_name") },
            "device": { "id": existing.get::<Uuid,_>("id"), "displayName": device_name },
        }))));
    }
    let human_identity_id: Uuid =
        sqlx::query_scalar("INSERT INTO human_identities(display_name) VALUES($1) RETURNING id")
            .bind(display_name)
            .fetch_one(&mut *tx)
            .await
            .map_err(|db| db_err("human access identity insert", db))?;
    let device_id: Uuid = sqlx::query_scalar(
        "INSERT INTO human_devices(human_identity_id,display_name,public_key_base64,key_thumbprint) VALUES($1,$2,$3,$4) RETURNING id",
    )
    .bind(human_identity_id)
    .bind(device_name)
    .bind(BASE64.encode(public_key))
    .bind(&key_thumbprint)
    .fetch_one(&mut *tx)
    .await
    .map_err(|db| db_err("human access device insert", db))?;
    sqlx::query("INSERT INTO human_access_events(human_identity_id,device_id,action,reason_code,subject_type,subject_id) VALUES($1,$2,'device_registered','device_identity_created','human_device',$2::text)")
        .bind(human_identity_id)
        .bind(device_id)
        .execute(&mut *tx)
        .await
        .map_err(|db| db_err("human access device receipt", db))?;
    tx.commit()
        .await
        .map_err(|db| db_err("human access device register commit", db))?;
    Ok((
        StatusCode::CREATED,
        Json(json!({
            "ok": true,
            "identity": { "id": human_identity_id, "displayName": display_name },
            "device": { "id": device_id, "displayName": device_name },
        })),
    ))
}

async fn list_memberships(
    State(st): State<ConsoleState>,
    headers: HeaderMap,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let Some(ref pool) = st.company_db else {
        return Err(no_db());
    };
    let mut tx = pool
        .begin()
        .await
        .map_err(|db| db_err("human access memberships begin", db))?;
    let device = verify_device_request_tx(
        &mut tx,
        &headers,
        "GET",
        PATH_MEMBERSHIPS,
        &body_digest(b""),
    )
    .await?;
    let rows = sqlx::query(
        r#"SELECT company.id,company.slug,company.display_name,company.created_at::text,membership.role,
                  device_authorization.id AS device_authorization_id
             FROM company_human_memberships membership
             JOIN companies company ON company.id=membership.company_id
             JOIN company_device_authorizations device_authorization
               ON device_authorization.company_id=membership.company_id
              AND device_authorization.membership_id=membership.id
              AND device_authorization.device_id=$2
              AND device_authorization.status='active'
              AND (device_authorization.expires_at IS NULL OR device_authorization.expires_at>clock_timestamp())
            WHERE membership.human_identity_id=$1 AND membership.status='active'
            ORDER BY company.display_name,company.id"#,
    )
    .bind(device.human_identity_id)
    .bind(device.device_id)
    .fetch_all(&mut *tx)
    .await
    .map_err(|db| db_err("human access memberships", db))?;
    let pending = sqlx::query(
        r#"SELECT request.id,request.company_id,company.display_name
             FROM company_access_requests request
             JOIN companies company ON company.id=request.company_id
            WHERE request.human_identity_id=$1 AND request.device_id=$2 AND request.status='pending'
            ORDER BY request.created_at DESC"#,
    )
    .bind(device.human_identity_id)
    .bind(device.device_id)
    .fetch_all(&mut *tx)
    .await
    .map_err(|db| db_err("human access pending memberships", db))?;
    let companies = rows
        .into_iter()
        .map(|row| {
            json!({
            "id": row.get::<Uuid,_>("id"),
            "slug": row.get::<String,_>("slug"),
            "display_name": row.get::<String,_>("display_name"),
            "created_at": row.get::<String,_>("created_at"),
                    "role": row.get::<String,_>("role"),
                    "state": "member",
                })
        })
        .collect::<Vec<_>>();
    let pending = pending
        .into_iter()
        .map(|row| {
            json!({
                "requestId": row.get::<Uuid,_>("id"),
                "companyId": row.get::<Uuid,_>("company_id"),
                "displayName": row.get::<String,_>("display_name"),
                "state": "pending",
            })
        })
        .collect::<Vec<_>>();
    tx.commit()
        .await
        .map_err(|db| db_err("human access memberships commit", db))?;
    Ok(Json(json!({
        "ok": true,
        "identity": { "id": device.human_identity_id, "displayName": device.display_name },
        "device": { "id": device.device_id },
        "companies": companies,
        "pending": pending,
    })))
}

async fn exchange_principal(
    State(st): State<ConsoleState>,
    Path(company_id): Path<Uuid>,
    headers: HeaderMap,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let Some(ref pool) = st.company_db else {
        return Err(no_db());
    };
    verify_company(pool, company_id).await?;
    let path = format!("/api/company/companies/{company_id}/human-access/principal-exchange");
    let mut tx = pool
        .begin()
        .await
        .map_err(|db| db_err("human access exchange begin", db))?;
    let device =
        verify_device_request_tx(&mut tx, &headers, "POST", &path, &body_digest(b"")).await?;
    let authorization_id: Uuid = sqlx::query_scalar(
        r#"SELECT device_authorization.id
             FROM company_device_authorizations device_authorization
             JOIN company_human_memberships membership
               ON membership.id=device_authorization.membership_id
              AND membership.company_id=device_authorization.company_id
              AND membership.status='active'
             JOIN human_identities identity
               ON identity.id=membership.human_identity_id AND identity.status='active'
            WHERE device_authorization.company_id=$1 AND device_authorization.device_id=$2
              AND membership.human_identity_id=$3
              AND device_authorization.status='active'
              AND (device_authorization.expires_at IS NULL OR device_authorization.expires_at>clock_timestamp())
            "#,
    )
    .bind(company_id)
    .bind(device.device_id)
    .bind(device.human_identity_id)
    .fetch_optional(&mut *tx)
    .await
    .map_err(|db| db_err("human access exchange authorization", db))?
    .ok_or_else(|| {
        error(
            StatusCode::FORBIDDEN,
            "device_not_authorized",
            "Request access to use this company on this device",
        )
    })?;
    sqlx::query("SELECT company_set_tenant_context($1)")
        .bind(company_id)
        .execute(&mut *tx)
        .await
        .map_err(|db| db_err("human access exchange tenant context", db))?;
    let credential = mint_principal_token();
    let issued = sqlx::query(
        "SELECT id,expires_at,principal,role FROM company_human_principal_token_issue($1,$2,$3,$4)",
    )
    .bind(company_id)
    .bind(authorization_id)
    .bind(hash_principal_token(&credential))
    .bind(HUMAN_TOKEN_MINUTES)
    .fetch_one(&mut *tx)
    .await
    .map_err(|db| db_err("human access exchange issue", db))?;
    let token_id = issued.get::<Uuid, _>("id");
    sqlx::query(
        "INSERT INTO governance_events(company_id,actor,action,subject_type,subject_id,payload,origin) VALUES($1,$2,'human_device_principal_exchanged','principal_token',$3,$4,'system')",
    )
    .bind(company_id)
    .bind(issued.get::<String,_>("principal"))
    .bind(token_id.to_string())
    .bind(sqlx::types::Json(json!({
        "device_id": device.device_id,
        "human_identity_id": device.human_identity_id,
        "device_authorization_id": authorization_id,
        "expires_at": issued.get::<Option<String>,_>("expires_at"),
    })))
    .execute(&mut *tx)
    .await
    .map_err(|db| db_err("human access exchange receipt", db))?;
    tx.commit()
        .await
        .map_err(|db| db_err("human access exchange commit", db))?;
    Ok(Json(json!({
        "ok": true,
        "company_id": company_id,
        "principal": issued.get::<String,_>("principal"),
        "role": issued.get::<String,_>("role"),
        "expires_at": issued.get::<Option<String>,_>("expires_at"),
        "credential": credential,
    })))
}

/// Mint a short-lived company-agent credential for this device's Zeron desktop
/// worker. The human principal from `exchange_principal` reads and answers
/// human-only decisions; the mutation guard admits only agent principals, so
/// governed run admission needs this second identity. One worker per device
/// authorization, `company_os:tasks` only, and CLI sessions are never touched.
async fn exchange_desktop_agent(
    State(st): State<ConsoleState>,
    Path(company_id): Path<Uuid>,
    headers: HeaderMap,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let Some(ref pool) = st.company_db else {
        return Err(no_db());
    };
    verify_company(pool, company_id).await?;
    let path = format!("/api/company/companies/{company_id}/human-access/desktop-agent-exchange");
    let mut tx = pool
        .begin()
        .await
        .map_err(|db| db_err("desktop agent exchange begin", db))?;
    let device =
        verify_device_request_tx(&mut tx, &headers, "POST", &path, &body_digest(b"")).await?;
    // No row lock here: the runtime role holds only SELECT on these tables and
    // PostgreSQL requires UPDATE privilege for FOR UPDATE/FOR SHARE. The
    // SECURITY DEFINER issuer below re-validates the authorization, expiry and
    // owner/admin role under FOR UPDATE in this same transaction.
    let authorization = sqlx::query(
        r#"SELECT device_authorization.id, membership.id AS membership_id, membership.role
             FROM company_device_authorizations device_authorization
             JOIN company_human_memberships membership
               ON membership.id=device_authorization.membership_id
              AND membership.company_id=device_authorization.company_id
              AND membership.status='active'
             JOIN human_identities identity
               ON identity.id=membership.human_identity_id AND identity.status='active'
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
    .map_err(|db| db_err("desktop agent exchange authorization", db))?;
    let Some(authorization) = authorization else {
        let refusal = error(
            StatusCode::FORBIDDEN,
            "device_not_authorized",
            "Request access to use this company on this device",
        );
        let actor = format!("human-device:{}", device.device_id);
        return Err(refuse_device_worker_exchange(
            &st,
            tx,
            "human_desktop_agent_exchange_refused",
            company_id,
            &actor,
            device.device_id,
            refusal,
        )
        .await);
    };
    let authorization_id = authorization.get::<Uuid, _>("id");
    if !matches!(
        authorization.get::<String, _>("role").as_str(),
        "owner" | "admin"
    ) {
        let refusal = error(
            StatusCode::FORBIDDEN,
            "not_owner_admin",
            "Only a company owner or administrator can run governed agents from the desktop",
        );
        let actor = format!(
            "human-membership:{}",
            authorization.get::<Uuid, _>("membership_id")
        );
        return Err(refuse_device_worker_exchange(
            &st,
            tx,
            "human_desktop_agent_exchange_refused",
            company_id,
            &actor,
            device.device_id,
            refusal,
        )
        .await);
    }
    sqlx::query("SELECT company_set_tenant_context($1)")
        .bind(company_id)
        .execute(&mut *tx)
        .await
        .map_err(|db| db_err("desktop agent exchange tenant context", db))?;
    let credential = mint_principal_token();
    let issued = sqlx::query(
        "SELECT grantor,agent_id,principal,delegation_id,token_id,expires_at,created_agent FROM company_human_desktop_agent_token_issue($1,$2,$3,$4)",
    )
    .bind(company_id)
    .bind(authorization_id)
    .bind(hash_principal_token(&credential))
    .bind(DESKTOP_AGENT_TOKEN_MINUTES)
    .fetch_one(&mut *tx)
    .await
    .map_err(|db| db_err("desktop agent exchange issue", db))?;
    let grantor = issued.get::<String, _>("grantor");
    let agent_id = issued.get::<Uuid, _>("agent_id");
    let principal = issued.get::<String, _>("principal");
    let token_id = issued.get::<Uuid, _>("token_id");
    let expires_at = issued.get::<Option<String>, _>("expires_at");
    sqlx::query(
        "INSERT INTO governance_events(company_id,actor,action,subject_type,subject_id,payload,origin) VALUES($1,$2,'human_desktop_agent_exchanged','principal_token',$3,$4,'system')",
    )
    .bind(company_id)
    .bind(&grantor)
    .bind(token_id.to_string())
    .bind(sqlx::types::Json(json!({
        "device_id": device.device_id,
        "human_identity_id": device.human_identity_id,
        "device_authorization_id": authorization_id,
        "agent_id": agent_id,
        "principal": principal,
        "delegation_id": issued.get::<Uuid, _>("delegation_id"),
        "created_agent": issued.get::<bool, _>("created_agent"),
        "scope": SCOPE_TASKS,
        "expires_at": expires_at,
    })))
    .execute(&mut *tx)
    .await
    .map_err(|db| db_err("desktop agent exchange receipt", db))?;
    tx.commit()
        .await
        .map_err(|db| db_err("desktop agent exchange commit", db))?;
    Ok(Json(json!({
        "ok": true,
        "company_id": company_id,
        "principal": principal,
        "granted_by": grantor,
        "scopes": [SCOPE_TASKS],
        "expires_at": expires_at,
        "credential": credential,
    })))
}

/// `POST .../human-access/crm-capture-agent-exchange`: the CRM email capture
/// worker's identity for this device. Same shape as the desktop agent
/// exchange: the device key signs the request, an owner or admin is required,
/// and the device authorization's own `crm-email-capture-*` worker receives a
/// `company_os:tasks` token of at most 60 minutes. Nobody issues or pastes a
/// token, and revoking the device or the membership revokes the worker.
async fn exchange_crm_capture_agent(
    State(st): State<ConsoleState>,
    Path(company_id): Path<Uuid>,
    headers: HeaderMap,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let Some(ref pool) = st.company_db else {
        return Err(no_db());
    };
    verify_company(pool, company_id).await?;
    let path =
        format!("/api/company/companies/{company_id}/human-access/crm-capture-agent-exchange");
    let mut tx = pool
        .begin()
        .await
        .map_err(|db| db_err("capture agent exchange begin", db))?;
    let device =
        verify_device_request_tx(&mut tx, &headers, "POST", &path, &body_digest(b"")).await?;
    // No row lock here: the runtime role holds only SELECT on these tables and
    // PostgreSQL requires UPDATE privilege for FOR UPDATE/FOR SHARE. The
    // SECURITY DEFINER issuer below re-validates the authorization, expiry and
    // owner/admin role under FOR UPDATE in this same transaction.
    let authorization = sqlx::query(
        r#"SELECT device_authorization.id, membership.id AS membership_id, membership.role
             FROM company_device_authorizations device_authorization
             JOIN company_human_memberships membership
               ON membership.id=device_authorization.membership_id
              AND membership.company_id=device_authorization.company_id
              AND membership.status='active'
             JOIN human_identities identity
               ON identity.id=membership.human_identity_id AND identity.status='active'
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
    .map_err(|db| db_err("capture agent exchange authorization", db))?;
    let Some(authorization) = authorization else {
        let refusal = error(
            StatusCode::FORBIDDEN,
            "device_not_authorized",
            "Request access to use this company on this device",
        );
        let actor = format!("human-device:{}", device.device_id);
        return Err(refuse_device_worker_exchange(
            &st,
            tx,
            "human_crm_capture_agent_exchange_refused",
            company_id,
            &actor,
            device.device_id,
            refusal,
        )
        .await);
    };
    let authorization_id = authorization.get::<Uuid, _>("id");
    if !matches!(
        authorization.get::<String, _>("role").as_str(),
        "owner" | "admin"
    ) {
        let refusal = error(
            StatusCode::FORBIDDEN,
            "not_owner_admin",
            "Only a company owner or administrator can turn on CRM email capture on this device",
        );
        let actor = format!(
            "human-membership:{}",
            authorization.get::<Uuid, _>("membership_id")
        );
        return Err(refuse_device_worker_exchange(
            &st,
            tx,
            "human_crm_capture_agent_exchange_refused",
            company_id,
            &actor,
            device.device_id,
            refusal,
        )
        .await);
    }
    sqlx::query("SELECT company_set_tenant_context($1)")
        .bind(company_id)
        .execute(&mut *tx)
        .await
        .map_err(|db| db_err("capture agent exchange tenant context", db))?;
    let credential = mint_principal_token();
    let issued = sqlx::query(
        "SELECT grantor,agent_id,principal,delegation_id,token_id,expires_at,created_agent FROM company_human_crm_capture_agent_token_issue($1,$2,$3,$4)",
    )
    .bind(company_id)
    .bind(authorization_id)
    .bind(hash_principal_token(&credential))
    .bind(CAPTURE_AGENT_TOKEN_MINUTES)
    .fetch_one(&mut *tx)
    .await
    .map_err(|db| db_err("capture agent exchange issue", db))?;
    let grantor = issued.get::<String, _>("grantor");
    let agent_id = issued.get::<Uuid, _>("agent_id");
    let principal = issued.get::<String, _>("principal");
    let token_id = issued.get::<Uuid, _>("token_id");
    let expires_at = issued.get::<Option<String>, _>("expires_at");
    sqlx::query(
        "INSERT INTO governance_events(company_id,actor,action,subject_type,subject_id,payload,origin) VALUES($1,$2,'human_crm_capture_agent_exchanged','principal_token',$3,$4,'system')",
    )
    .bind(company_id)
    .bind(&grantor)
    .bind(token_id.to_string())
    .bind(sqlx::types::Json(json!({
        "device_id": device.device_id,
        "human_identity_id": device.human_identity_id,
        "device_authorization_id": authorization_id,
        "agent_id": agent_id,
        "principal": principal,
        "delegation_id": issued.get::<Uuid, _>("delegation_id"),
        "created_agent": issued.get::<bool, _>("created_agent"),
        "scope": SCOPE_TASKS,
        "expires_at": expires_at,
    })))
    .execute(&mut *tx)
    .await
    .map_err(|db| db_err("capture agent exchange receipt", db))?;
    tx.commit()
        .await
        .map_err(|db| db_err("capture agent exchange commit", db))?;
    Ok(Json(json!({
        "ok": true,
        "company_id": company_id,
        "principal": principal,
        "granted_by": grantor,
        "scopes": [SCOPE_TASKS],
        "expires_at": expires_at,
        "credential": credential,
    })))
}

/// Roll back a refused device worker exchange (desktop agent or CRM capture),
/// then leave its reason-coded governance receipt outside the rolled-back
/// transaction.
async fn refuse_device_worker_exchange(
    st: &ConsoleState,
    tx: Transaction<'_, Postgres>,
    action: &str,
    company_id: Uuid,
    actor: &str,
    device_id: Uuid,
    refusal: (StatusCode, Json<Value>),
) -> (StatusCode, Json<Value>) {
    if let Err(db) = tx.rollback().await {
        tracing::warn!(%company_id, %db, action, "device worker exchange refusal rollback failed");
    }
    super::http_worker::record_governance_refusal(
        st,
        company_id,
        actor,
        action,
        "device",
        device_id.to_string(),
        refusal.0,
        &refusal.1 .0,
    )
    .await;
    refusal
}

fn cli_grant_proof_body(idempotency_key: &str, exchange: &CliGrantExchange) -> String {
    let (kind, reference, challenge, state) = match exchange {
        CliGrantExchange::Device { user_code } => ("device", user_code.as_str(), "", ""),
        CliGrantExchange::Browser {
            code_challenge,
            state,
        } => ("browser", "", code_challenge.as_str(), state.as_str()),
    };
    canonical_proof_body(
        "hsm.company_os.cli_grant.v3",
        &[idempotency_key, kind, reference, challenge, state],
    )
}

/// Stable `grant_failed` refusal. The database error is logged under a request
/// id and never returned, so no SQL text reaches the Console.
fn cli_grant_failed(
    context: &'static str,
    detail: impl std::fmt::Display,
) -> (StatusCode, Json<Value>) {
    let request_id = Uuid::new_v4();
    tracing::error!(%request_id, context, error = %detail, "human CLI grant failed");
    (
        StatusCode::INTERNAL_SERVER_ERROR,
        Json(json!({
            "error": "Company OS could not record the CLI grant",
            "code": "grant_failed",
            "request_id": request_id,
        })),
    )
}

fn stored_cli_grant_response(
    row: &sqlx::postgres::PgRow,
    replayed: bool,
    authorization_code: Option<String>,
) -> Json<Value> {
    let mut body = json!({
        "ok": true,
        "company_id": row.get::<Uuid, _>("company_id"),
        "company_slug": row.get::<String, _>("company_slug"),
        "principal": row.get::<String, _>("principal"),
        "session_id": row.get::<Uuid, _>("session_id"),
        "scopes": row.get::<Vec<String>, _>("scopes"),
        "refresh_expires_at": row.get::<String, _>("refresh_expires_at"),
        "receipt_id": row.get::<Uuid, _>("grant_receipt_id"),
        "replaced_sessions": row.get::<i32, _>("replaced_sessions"),
        "replayed": replayed,
    });
    if let Some(code) = authorization_code {
        body["authorization_code"] = json!(code);
    }
    Json(body)
}

fn cli_grant_issue_error(db: sqlx::Error) -> (StatusCode, Json<Value>) {
    match db
        .as_database_error()
        .and_then(|database| database.code())
        .as_deref()
    {
        Some("55P03") => error(
            StatusCode::CONFLICT,
            "conflict_retry",
            "An earlier request with this idempotency key is still being recorded",
        ),
        Some("HC409") => error(
            StatusCode::CONFLICT,
            "idempotency_key_conflict",
            "This idempotency key was already used from a different device",
        ),
        Some("23505") => error(
            StatusCode::CONFLICT,
            "conflict_retry",
            "This CLI authorization request is already being recorded",
        ),
        // Unreachable while the handler holds its row locks; kept as a
        // refusal rather than a failure if the routine's own re-check fires.
        Some("42501") => error(
            StatusCode::FORBIDDEN,
            "grant_refused",
            "Company OS refused this CLI grant",
        ),
        _ => cli_grant_failed("issue", db),
    }
}

/// Issue an isolated Company OS CLI session for a device-authorized
/// owner/admin human. The device signature is the credential. One database
/// routine (`company_human_cli_session_issue`) revokes the membership's
/// previous CLI session, creates the worker, grants the fixed CLI scopes, and
/// issues access/refresh credentials; one receipt attributes it to the human
/// membership. This is the only path by which a human becomes a root grantor,
/// and only to the worker it creates here.
async fn issue_cli_grant(
    State(st): State<ConsoleState>,
    Path(company_id): Path<Uuid>,
    headers: HeaderMap,
    raw_body: axum::body::Bytes,
) -> Result<(StatusCode, Json<Value>), (StatusCode, Json<Value>)> {
    let Some(ref pool) = st.company_db else {
        return Err(error(
            StatusCode::SERVICE_UNAVAILABLE,
            "cli_grants_unavailable",
            "CLI authorization is not available on this Company OS host",
        ));
    };
    let parsed: Value = serde_json::from_slice(&raw_body).map_err(|_| {
        error(
            StatusCode::BAD_REQUEST,
            "invalid_request",
            "A JSON body with idempotencyKey is required",
        )
    })?;
    if parsed.get("scopes").is_some() {
        return Err(error(
            StatusCode::BAD_REQUEST,
            "cli_scopes_not_accepted",
            "Company OS CLI sessions always receive the fixed CLI scopes",
        ));
    }
    let mut body: CliGrantBody = serde_json::from_value(parsed).map_err(|_| {
        error(
            StatusCode::BAD_REQUEST,
            "invalid_request",
            "A JSON body with idempotencyKey is required",
        )
    })?;
    match &mut body.exchange {
        CliGrantExchange::Device { user_code } => {
            *user_code = super::cli_auth::normalize_user_code(user_code).ok_or_else(|| {
                error(
                    StatusCode::BAD_REQUEST,
                    "device_code_invalid",
                    "The CLI device code is invalid or expired",
                )
            })?;
        }
        CliGrantExchange::Browser {
            code_challenge,
            state,
        } => {
            if code_challenge.len() != 43
                || !code_challenge
                    .bytes()
                    .all(|byte| byte.is_ascii_alphanumeric() || b"_-".contains(&byte))
                || !(32..=128).contains(&state.len())
                || !state
                    .bytes()
                    .all(|byte| byte.is_ascii_alphanumeric() || b"_-".contains(&byte))
            {
                return Err(error(
                    StatusCode::BAD_REQUEST,
                    "invalid_request",
                    "A valid CLI PKCE challenge and state are required",
                ));
            }
        }
    }
    verify_company(pool, company_id).await?;
    let idempotency_key = body.idempotency_key.to_string();
    let path = format!("/api/company/companies/{company_id}/human-access/cli-grants");
    let proof_body = cli_grant_proof_body(&idempotency_key, &body.exchange);
    let mut tx = pool
        .begin()
        .await
        .map_err(|db| cli_grant_failed("begin", db))?;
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
    .map_err(|db| cli_grant_failed("authorization", db))?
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
            "Only a company owner or administrator can authorize Company OS CLI access",
        ));
    }
    sqlx::query("SELECT company_set_tenant_context($1)")
        .bind(company_id)
        .execute(&mut *tx)
        .await
        .map_err(|db| cli_grant_failed("tenant context", db))?;

    sqlx::query("DELETE FROM host_cli_auth_exchanges WHERE expires_at<=clock_timestamp()")
        .execute(&mut *tx)
        .await
        .map_err(|db| cli_grant_failed("exchange cleanup", db))?;

    let (exchange_id, authorization_code) = match &body.exchange {
        CliGrantExchange::Device { user_code } => {
            let existing = sqlx::query(
                r#"SELECT * FROM host_cli_auth_exchanges
                    WHERE user_code_hash=$1 AND exchange_kind='device'
                    FOR UPDATE"#,
            )
            .bind(hash_principal_token(user_code))
            .fetch_optional(&mut *tx)
            .await
            .map_err(|db| cli_grant_failed("device exchange lookup", db))?
            .filter(|row| row.get::<chrono::DateTime<Utc>, _>("expires_at") > Utc::now());
            let Some(existing) = existing else {
                return Err(error(
                    StatusCode::GONE,
                    "device_code_expired",
                    "This CLI device request is invalid or expired",
                ));
            };
            let exchange_id = existing.get::<Uuid, _>("id");
            if existing.get::<String, _>("exchange_state") == "approved" {
                if existing.get::<Uuid, _>("company_id") != company_id
                    || existing.get::<Uuid, _>("device_authorization_id") != authorization_id
                {
                    return Err(error(
                        StatusCode::CONFLICT,
                        "device_code_already_approved",
                        "This CLI device request has already been approved",
                    ));
                }
                tx.commit()
                    .await
                    .map_err(|db| cli_grant_failed("device exchange replay commit", db))?;
                return Ok((
                    StatusCode::CREATED,
                    stored_cli_grant_response(&existing, true, None),
                ));
            }
            (exchange_id, None)
        }
        CliGrantExchange::Browser {
            code_challenge,
            state,
        } => {
            let state_hash = hash_principal_token(state);
            let existing = sqlx::query(
                r#"SELECT * FROM host_cli_auth_exchanges
                    WHERE exchange_kind='browser' AND device_authorization_id=$1
                      AND state_hash=$2
                    FOR UPDATE"#,
            )
            .bind(authorization_id)
            .bind(&state_hash)
            .fetch_optional(&mut *tx)
            .await
            .map_err(|db| cli_grant_failed("browser exchange lookup", db))?;
            if let Some(existing) = existing {
                if existing.get::<String, _>("code_challenge") != *code_challenge
                    || existing.get::<Uuid, _>("company_id") != company_id
                    || existing.get::<chrono::DateTime<Utc>, _>("expires_at") <= Utc::now()
                {
                    return Err(error(
                        StatusCode::CONFLICT,
                        "authorization_request_conflict",
                        "This CLI authorization request has already been used",
                    ));
                }
                let exchange_id = existing.get::<Uuid, _>("id");
                let code_envelope = existing.get::<String, _>("browser_code_envelope");
                let code = super::cli_auth::decrypt_exchange_payload(
                    exchange_id,
                    "browser-code",
                    &code_envelope,
                )
                .map_err(|db| cli_grant_failed("browser code decrypt", db))?;
                tx.commit()
                    .await
                    .map_err(|db| cli_grant_failed("browser exchange replay commit", db))?;
                return Ok((
                    StatusCode::CREATED,
                    stored_cli_grant_response(&existing, true, Some(code)),
                ));
            }
            sqlx::query("SELECT pg_advisory_xact_lock(hashtext('hsm.host_cli_auth_exchanges'),hashtext('capacity'))")
                .execute(&mut *tx)
                .await
                .map_err(|db| cli_grant_failed("browser exchange capacity lock", db))?;
            let live_exchanges: i64 = sqlx::query_scalar(
                "SELECT count(*) FROM host_cli_auth_exchanges WHERE expires_at>clock_timestamp()",
            )
            .fetch_one(&mut *tx)
            .await
            .map_err(|db| cli_grant_failed("browser exchange capacity", db))?;
            if live_exchanges >= super::cli_auth::MAX_PENDING_EXCHANGES {
                return Err(error(
                    StatusCode::TOO_MANY_REQUESTS,
                    "authorization_requests_full",
                    "Company OS CLI authorization is temporarily at capacity",
                ));
            }
            (
                Uuid::new_v4(),
                Some(super::cli_auth::new_authorization_code()),
            )
        }
    };

    let idempotency_reused: bool = sqlx::query_scalar(
        r#"SELECT EXISTS(SELECT 1 FROM host_cli_auth_exchanges
              WHERE device_authorization_id=$1 AND grant_idempotency_key=$2)"#,
    )
    .bind(authorization_id)
    .bind(body.idempotency_key)
    .fetch_one(&mut *tx)
    .await
    .map_err(|db| cli_grant_failed("exchange idempotency lookup", db))?;
    if idempotency_reused {
        return Err(error(
            StatusCode::CONFLICT,
            "idempotency_key_conflict",
            "This idempotency key belongs to another CLI authorization request",
        ));
    }

    let agent_name = format!(
        "companyos-cli-{}",
        &Uuid::new_v4().simple().to_string()[..20]
    );
    let access_token = mint_principal_token();
    let refresh_token = mint_principal_token();
    let issued = sqlx::query("SELECT * FROM company_human_cli_session_issue($1,$2,$3,$4,$5,$6)")
        .bind(company_id)
        .bind(authorization_id)
        .bind(&agent_name)
        .bind(body.idempotency_key)
        .bind(hash_principal_token(&access_token))
        .bind(hash_principal_token(&refresh_token))
        .fetch_one(&mut *tx)
        .await
        .map_err(cli_grant_issue_error)?;
    let grantor = issued.get::<String, _>("grantor");
    let agent_id = issued.get::<Uuid, _>("agent_id");
    let scopes = issued.get::<Vec<String>, _>("scopes");
    let delegation_ids = issued.get::<Vec<Uuid>, _>("delegation_ids");
    let access_token_id = issued.get::<Uuid, _>("access_token_id");
    let refresh_token_id = issued.get::<Uuid, _>("refresh_token_id");
    let refresh_expires_at = issued.get::<Option<String>, _>("refresh_expires_at");
    let company_slug = issued.get::<String, _>("company_slug");
    let replaced_sessions = issued.get::<i32, _>("replaced_sessions");
    let replayed = issued.get::<bool, _>("replayed");
    let original_receipt_id: Option<Uuid> = if replayed {
        sqlx::query_scalar(
            r#"SELECT id FROM governance_events
                WHERE company_id=$1 AND action='human_cli_session_granted' AND actor=$2
                  AND payload->>'idempotency_key'=$3
                ORDER BY created_at, id LIMIT 1"#,
        )
        .bind(company_id)
        .bind(&grantor)
        .bind(&idempotency_key)
        .fetch_optional(&mut *tx)
        .await
        .map_err(|db| cli_grant_failed("original receipt", db))?
    } else {
        None
    };
    let receipt_id: Uuid = sqlx::query_scalar(
        "INSERT INTO governance_events(company_id,actor,action,subject_type,subject_id,payload,origin) VALUES($1,$2,'human_cli_session_granted','company_agent',$3,$4,'system') RETURNING id",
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
        "scopes": scopes,
        "delegation_ids": delegation_ids,
        "access_token_id": access_token_id,
        "refresh_token_id": refresh_token_id,
        "refresh_expires_at": refresh_expires_at,
        "idempotency_key": idempotency_key,
        "replayed": replayed,
        "replay_of": original_receipt_id,
        "replaced_sessions": replaced_sessions,
    })))
    .fetch_one(&mut *tx)
    .await
    .map_err(|db| cli_grant_failed("receipt", db))?;
    let Some(refresh_expires_at_value) = refresh_expires_at.as_deref() else {
        return Err(cli_grant_failed(
            "refresh expiry",
            "issued CLI refresh credential has no expiry",
        ));
    };
    let grant_payload = json!({
        "access_token": access_token,
        "refresh_token": refresh_token,
        "refresh_expires_at": refresh_expires_at_value,
        "session_id": agent_id,
        "company_id": company_id,
        "company_slug": company_slug,
        "principal": agent_name,
        "scopes": scopes,
    })
    .to_string();
    let grant_envelope =
        super::cli_auth::encrypt_exchange_payload(exchange_id, "grant", &grant_payload)
            .map_err(|db| cli_grant_failed("grant response encryption", db))?;
    let mut stored_scopes = scopes.clone();
    stored_scopes.sort();
    match (&body.exchange, authorization_code.as_deref()) {
        (CliGrantExchange::Device { .. }, None) => {
            let updated = sqlx::query(
                r#"UPDATE host_cli_auth_exchanges
                      SET exchange_state='approved',company_id=$2,
                          device_authorization_id=$3,grant_idempotency_key=$4,
                          session_id=$5,company_slug=$6,principal=$7,
                          grant_receipt_id=$8,refresh_expires_at=$9,
                          replaced_sessions=$10,grant_envelope=$11
                    WHERE id=$1 AND exchange_state='pending'
                      AND expires_at>clock_timestamp()"#,
            )
            .bind(exchange_id)
            .bind(company_id)
            .bind(authorization_id)
            .bind(body.idempotency_key)
            .bind(agent_id)
            .bind(&company_slug)
            .bind(&agent_name)
            .bind(receipt_id)
            .bind(refresh_expires_at_value)
            .bind(replaced_sessions)
            .bind(grant_envelope)
            .execute(&mut *tx)
            .await
            .map_err(|db| cli_grant_failed("device exchange approve", db))?;
            if updated.rows_affected() != 1 {
                return Err(error(
                    StatusCode::GONE,
                    "device_code_expired",
                    "This CLI device request expired before approval completed",
                ));
            }
        }
        (
            CliGrantExchange::Browser {
                code_challenge,
                state,
            },
            Some(authorization_code),
        ) => {
            let code_envelope = super::cli_auth::encrypt_exchange_payload(
                exchange_id,
                "browser-code",
                authorization_code,
            )
            .map_err(|db| cli_grant_failed("browser code encryption", db))?;
            sqlx::query(
                r#"INSERT INTO host_cli_auth_exchanges(
                       id,client_id,exchange_kind,exchange_state,browser_code_hash,
                       browser_code_envelope,code_challenge,state_hash,scopes,company_id,
                       device_authorization_id,grant_idempotency_key,session_id,company_slug,
                       principal,grant_receipt_id,refresh_expires_at,replaced_sessions,
                       grant_envelope,expires_at)
                   VALUES($1,'companyos-cli','browser','approved',$2,$3,$4,$5,$6,$7,$8,$9,
                          $10,$11,$12,$13,$14,$15,$16,
                          clock_timestamp()+make_interval(mins=>$17))"#,
            )
            .bind(exchange_id)
            .bind(hash_principal_token(authorization_code))
            .bind(code_envelope)
            .bind(code_challenge)
            .bind(hash_principal_token(state))
            .bind(&stored_scopes)
            .bind(company_id)
            .bind(authorization_id)
            .bind(body.idempotency_key)
            .bind(agent_id)
            .bind(&company_slug)
            .bind(&agent_name)
            .bind(receipt_id)
            .bind(refresh_expires_at_value)
            .bind(replaced_sessions)
            .bind(grant_envelope)
            .bind(super::cli_auth::BROWSER_CODE_TTL_MINUTES)
            .execute(&mut *tx)
            .await
            .map_err(|db| cli_grant_issue_error(db))?;
        }
        _ => {
            return Err(cli_grant_failed(
                "exchange shape",
                "CLI authorization exchange changed during grant issuance",
            ));
        }
    }
    tx.commit()
        .await
        .map_err(|db| cli_grant_failed("commit", db))?;
    let mut response = json!({
        "ok": true,
        "company_id": company_id,
        "company_slug": company_slug,
        "principal": agent_name,
        "session_id": agent_id,
        "scopes": scopes,
        "refresh_expires_at": refresh_expires_at_value,
        "receipt_id": receipt_id,
        "replaced_sessions": replaced_sessions,
        "replayed": replayed,
    });
    if let Some(code) = authorization_code {
        response["authorization_code"] = json!(code);
    }
    Ok((StatusCode::CREATED, Json(response)))
}

/// Reason codes the Console proxy may ledger for a refused forward. A closed
/// set: the proxy reports which known refusal fired, never free text.
const PROXY_REFUSAL_CODES: [&str; 2] =
    ["cross_company_scope_refused", "company_credential_refused"];

/// Durable receipt for a Console-proxy refusal (hsm-refusal-receipts-g3ki: no
/// silent ledger zeros). The Next proxy is the component that observes a
/// cross-company scope mismatch or a failed device-credential exchange; it
/// reports the refusal here under the reporting device's own signature so the
/// selected company's ledger shows the denial. The receipt is an `external`
/// claim bound to a registered device — it grants nothing, and requires no
/// membership because the refusal being reported is often precisely that the
/// device holds no authority.
async fn record_proxy_refusal(
    State(st): State<ConsoleState>,
    Path(company_id): Path<Uuid>,
    headers: HeaderMap,
    Json(body): Json<ProxyRefusalBody>,
) -> Result<(StatusCode, Json<Value>), (StatusCode, Json<Value>)> {
    let Some(ref pool) = st.company_db else {
        return Err(no_db());
    };
    verify_company(pool, company_id).await?;
    let code = PROXY_REFUSAL_CODES
        .iter()
        .copied()
        .find(|known| *known == body.code)
        .ok_or_else(|| bad_request("unsupported console proxy refusal code"))?;
    let requested_path = body.requested_path.trim();
    if requested_path.is_empty()
        || requested_path.len() > 512
        || !requested_path.starts_with('/')
        || requested_path.chars().any(char::is_control)
    {
        return Err(bad_request("console proxy refusal path is invalid"));
    }
    let requested_company_id = body.requested_company_id;
    let proof_body = canonical_proof_body(
        "hsm.company_os.console_proxy_refusal.v1",
        &[
            code,
            requested_path,
            requested_company_id
                .map(|id| id.to_string())
                .as_deref()
                .unwrap_or(""),
        ],
    );
    let path = format!("/api/company/companies/{company_id}/human-access/proxy-refusals");
    let mut tx = pool
        .begin()
        .await
        .map_err(|db| db_err("console proxy refusal begin", db))?;
    let device = verify_device_request_tx(
        &mut tx,
        &headers,
        "POST",
        &path,
        &body_digest(proof_body.as_bytes()),
    )
    .await?;
    sqlx::query(
        r#"INSERT INTO governance_events
           (company_id,actor,action,subject_type,subject_id,payload,severity,origin)
           VALUES($1,$2,'console_proxy_refused','console_proxy',$3,$4,'warning','external')"#,
    )
    .bind(company_id)
    .bind(device.human_identity_id.to_string())
    .bind(code)
    .bind(sqlx::types::Json(json!({
        "schema": "hsm.company_os.console_proxy_refusal.v1",
        "code": code,
        "reason": code,
        "requested_path": requested_path,
        "requested_company_id": requested_company_id,
        "selected_company_id": company_id,
        "device_id": device.device_id,
        "human_identity_id": device.human_identity_id,
        "runtime_surface": "console_proxy",
    })))
    .execute(&mut *tx)
    .await
    .map_err(|db| db_err("console proxy refusal receipt", db))?;
    tx.commit()
        .await
        .map_err(|db| db_err("console proxy refusal commit", db))?;
    Ok((StatusCode::CREATED, Json(json!({ "ok": true }))))
}

async fn request_access(
    State(st): State<ConsoleState>,
    headers: HeaderMap,
    Json(body): Json<AccessRequestBody>,
) -> Result<(StatusCode, Json<Value>), (StatusCode, Json<Value>)> {
    let Some(ref pool) = st.company_db else {
        return Err(no_db());
    };
    let idempotency_key = body.idempotency_key.to_string();
    let proof_body = canonical_proof_body(
        "hsm.company_os.access_request.v1",
        &[
            &body.company_locator,
            body.requested_role.as_deref().unwrap_or(""),
            body.note.as_deref().unwrap_or(""),
            &idempotency_key,
        ],
    );
    let mut tx = pool
        .begin()
        .await
        .map_err(|db| db_err("human access request begin", db))?;
    let device = verify_device_request_tx(
        &mut tx,
        &headers,
        "POST",
        PATH_ACCESS_REQUESTS,
        &body_digest(proof_body.as_bytes()),
    )
    .await?;
    let role = body.requested_role.as_deref().unwrap_or("member");
    if !matches!(role, "member" | "viewer") {
        return Err(bad_request("requestedRole must be member or viewer"));
    }
    let note = body
        .note
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty());
    if note.is_some_and(|value| value.len() > 1000) {
        return Err(bad_request("note must be at most 1000 characters"));
    }
    let company = if let Ok(id) = body.company_locator.trim().parse::<Uuid>() {
        sqlx::query_scalar::<_, Uuid>("SELECT id FROM companies WHERE id=$1")
            .bind(id)
            .fetch_optional(&mut *tx)
            .await
    } else {
        sqlx::query_scalar::<_, Uuid>("SELECT id FROM companies WHERE lower(slug)=lower($1)")
            .bind(body.company_locator.trim())
            .fetch_optional(&mut *tx)
            .await
    }
    .map_err(|db| db_err("human access company locator", db))?;
    let Some(company_id) = company else {
        return Err(not_found("company not found"));
    };
    sqlx::query(
        r#"INSERT INTO company_access_requests(company_id,human_identity_id,device_id,requested_role,note,idempotency_key)
           VALUES($1,$2,$3,$4,$5,$6)
           ON CONFLICT DO NOTHING"#,
    )
    .bind(company_id).bind(device.human_identity_id).bind(device.device_id)
    .bind(role).bind(note).bind(body.idempotency_key)
    .execute(&mut *tx).await.map_err(|db| db_err("human access request insert", db))?;
    sqlx::query("INSERT INTO human_access_events(human_identity_id,device_id,company_id,action,reason_code,subject_type,subject_id) VALUES($1,$2,$3,'access_requested','request_pending','company',$4)")
        .bind(device.human_identity_id).bind(device.device_id).bind(company_id)
        .bind(body.idempotency_key.to_string()).execute(&mut *tx).await
        .map_err(|db| db_err("human access request receipt", db))?;
    tx.commit()
        .await
        .map_err(|db| db_err("human access request commit", db))?;
    Ok((
        StatusCode::ACCEPTED,
        Json(json!({ "ok": true, "state": "pending" })),
    ))
}

async fn adopt_owner_device(
    State(st): State<ConsoleState>,
    Path(company_id): Path<Uuid>,
    headers: HeaderMap,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let Some(ref pool) = st.company_db else {
        return Err(no_db());
    };
    verify_company(pool, company_id).await?;
    let path = format!("/api/company/companies/{company_id}/human-access/adopt-owner-device");
    let token = header_text(&headers, PRINCIPAL_TOKEN_HEADER)?.to_owned();
    let mut tx = company_os_core::database::begin_tenant_transaction(pool, company_id)
        .await
        .map_err(|db| db_err("human access owner adoption begin", db))?;
    let device =
        verify_device_request_tx(&mut tx, &headers, "POST", &path, &body_digest(b"")).await?;
    let (token_id, principal) = verify_principal_token_tx(&mut tx, company_id, &token)
        .await
        .map_err(|db| db_err("human access owner adoption authenticate", db))?
        .ok_or_else(|| {
            error(
                StatusCode::UNAUTHORIZED,
                "owner_credential_required",
                "Owner approval is required",
            )
        })?;
    let owner_id: Option<Uuid> = sqlx::query_scalar(
        r#"SELECT agent.id FROM company_principal_tokens token
             JOIN company_agents agent ON agent.company_id=token.company_id AND agent.id=token.principal_id
            WHERE token.company_id=$1 AND token.id=$2 AND token.principal_kind='company_agent'
              AND agent.status='active' AND lower(agent.role)='owner'
              AND agent.adapter_type IS NULL"#,
    ).bind(company_id).bind(token_id).fetch_optional(&mut *tx).await
      .map_err(|db| db_err("human access owner adoption role", db))?;
    let Some(_owner_id) = owner_id else {
        let refusal = error(
            StatusCode::FORBIDDEN,
            "owner_approval_required",
            "An owner must approve this device",
        );
        if let Err(db) = tx.rollback().await {
            tracing::warn!(%company_id, %db, "owner device adoption refusal rollback failed");
        }
        super::http_worker::record_governance_refusal(
            &st,
            company_id,
            &principal,
            "human_owner_device_adoption_refused",
            "device",
            device.device_id.to_string(),
            refusal.0,
            &refusal.1 .0,
        )
        .await;
        return Err(refusal);
    };
    let membership_id: Uuid = sqlx::query_scalar(
        "SELECT membership_id FROM company_human_owner_device_adopt($1,$2,$3,$4)",
    )
    .bind(company_id)
    .bind(device.human_identity_id)
    .bind(device.device_id)
    .bind(hash_principal_token(&token))
    .fetch_one(&mut *tx)
    .await
    .map_err(|db| db_err("human access owner device adoption", db))?;
    tx.commit()
        .await
        .map_err(|db| db_err("human access owner adoption commit", db))?;
    Ok(Json(
        json!({"ok":true,"company_id":company_id,"membership_id":membership_id,"state":"member"}),
    ))
}

async fn accept_invitation(
    State(st): State<ConsoleState>,
    headers: HeaderMap,
    Json(body): Json<InvitationAcceptBody>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let Some(ref pool) = st.company_db else {
        return Err(no_db());
    };
    let code = body.code.trim();
    if code.len() < 32 || code.len() > 512 {
        return Err(error(
            StatusCode::BAD_REQUEST,
            "invite_invalid_or_expired",
            "This invitation cannot be used",
        ));
    }
    let idempotency_key = body.idempotency_key.to_string();
    let proof_body = canonical_proof_body(
        "hsm.company_os.invitation_accept.v1",
        &[code, &idempotency_key],
    );
    let mut tx = pool
        .begin()
        .await
        .map_err(|db| db_err("human access invitation accept begin", db))?;
    let device = verify_device_request_tx(
        &mut tx,
        &headers,
        "POST",
        PATH_INVITATION_ACCEPT,
        &body_digest(proof_body.as_bytes()),
    )
    .await?;
    let row =
        sqlx::query("SELECT company_id,accepted FROM company_human_invitation_accept($1,$2,$3)")
            .bind(code)
            .bind(device.human_identity_id)
            .bind(device.device_id)
            .fetch_one(&mut *tx)
            .await
            .map_err(|db| {
                if db
                    .as_database_error()
                    .and_then(|error| error.code())
                    .as_deref()
                    == Some("42501")
                {
                    error(
                        StatusCode::BAD_REQUEST,
                        "invite_invalid_or_expired",
                        "This invitation cannot be used",
                    )
                } else {
                    db_err("human access invitation accept", db)
                }
            })?;
    let company_id: Uuid = row.get("company_id");
    let accepted: bool = row.get("accepted");
    tx.commit()
        .await
        .map_err(|db| db_err("human access invitation commit", db))?;
    if !accepted {
        return Err(error(
            StatusCode::FORBIDDEN,
            "member_reserved_owner_required",
            "An active owner must authorize this membership",
        ));
    }
    Ok(Json(
        json!({"ok":true,"company_id":company_id,"state":"member"}),
    ))
}

pub(super) async fn authenticated_company_admin(
    tx: &mut Transaction<'_, Postgres>,
    company_id: Uuid,
    headers: &HeaderMap,
) -> Result<(String, String, Uuid), (StatusCode, Json<Value>)> {
    let token = header_text(headers, PRINCIPAL_TOKEN_HEADER)?;
    let (token_id, principal) = verify_principal_token_tx(tx, company_id, token)
        .await
        .map_err(|db| db_err("human access admin authenticate", db))?
        .ok_or_else(|| {
            error(
                StatusCode::UNAUTHORIZED,
                "owner_credential_required",
                "Owner approval is required",
            )
        })?;
    if let Some(row) = sqlx::query(
        r#"SELECT 'company_agent'::text kind,agent.id FROM company_principal_tokens token
             JOIN company_agents agent ON agent.company_id=token.company_id AND agent.id=token.principal_id
            WHERE token.company_id=$1 AND token.id=$2 AND token.principal_kind='company_agent'
              AND agent.status='active' AND lower(agent.role) IN ('owner','admin')
              AND agent.adapter_type IS NULL
           UNION ALL
           SELECT 'human_membership',membership.id FROM company_principal_tokens token
             JOIN company_human_memberships membership ON membership.company_id=token.company_id AND membership.id=token.principal_id
            WHERE token.company_id=$1 AND token.id=$2 AND token.principal_kind='human_membership'
              AND membership.status='active' AND membership.role IN ('owner','admin')"#,
    ).bind(company_id).bind(token_id).fetch_optional(&mut **tx).await
      .map_err(|db| db_err("human access admin role",db))? {
        return Ok((principal,row.get("kind"),row.get("id")));
    }
    Err((
        StatusCode::FORBIDDEN,
        Json(json!({
            "code":"owner_approval_required",
            "error":"An owner or administrator must approve this action",
            "verified_principal":principal,
        })),
    ))
}

async fn authenticated_human_owner(
    tx: &mut Transaction<'_, Postgres>,
    company_id: Uuid,
    kind: &str,
    actor_id: Uuid,
) -> Result<bool, (StatusCode, Json<Value>)> {
    sqlx::query_scalar("SELECT company_human_actor_is_owner($1,$2,$3)")
        .bind(company_id)
        .bind(kind)
        .bind(actor_id)
        .fetch_one(&mut **tx)
        .await
        .map_err(|db| db_err("human access owner standing", db))
}

fn member_reserved_refusal(actor: &str) -> (StatusCode, Json<Value>) {
    (
        StatusCode::FORBIDDEN,
        Json(json!({
            "code": "member_reserved_owner_required",
            "error": "An active owner must authorize this membership",
            "verified_principal": actor,
        })),
    )
}

pub(super) async fn record_admin_refusal(
    st: &ConsoleState,
    tx: Transaction<'_, Postgres>,
    company_id: Uuid,
    subject_type: &str,
    subject_id: String,
    refusal: (StatusCode, Json<Value>),
) -> (StatusCode, Json<Value>) {
    if let Err(db) = tx.rollback().await {
        tracing::warn!(%company_id, %db, "human access admin refusal rollback failed");
    }
    if refusal.0.is_client_error() {
        let actor = refusal.1 .0["verified_principal"]
            .as_str()
            .unwrap_or("unknown");
        super::http_worker::record_governance_refusal(
            st,
            company_id,
            actor,
            "human_access_admin_refused",
            subject_type,
            subject_id,
            refusal.0,
            &refusal.1 .0,
        )
        .await;
    }
    refusal
}

async fn list_access_requests(
    State(st): State<ConsoleState>,
    Path(company_id): Path<Uuid>,
    headers: HeaderMap,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let Some(ref pool) = st.company_db else {
        return Err(no_db());
    };
    verify_company(pool, company_id).await?;
    let mut tx = company_os_core::database::begin_tenant_transaction(pool, company_id)
        .await
        .map_err(|db| db_err("human access request list begin", db))?;
    if let Err(refusal) = authenticated_company_admin(&mut tx, company_id, &headers).await {
        return Err(record_admin_refusal(
            &st,
            tx,
            company_id,
            "company",
            company_id.to_string(),
            refusal,
        )
        .await);
    }
    let rows = sqlx::query(
        r#"SELECT request.id,request.requested_role,request.note,request.created_at::text,
                  identity.display_name,device.display_name AS device_name
             FROM company_access_requests request
             JOIN human_identities identity ON identity.id=request.human_identity_id
             JOIN human_devices device ON device.id=request.device_id
            WHERE request.company_id=$1 AND request.status='pending'
            ORDER BY request.created_at,request.id"#,
    )
    .bind(company_id)
    .fetch_all(&mut *tx)
    .await
    .map_err(|db| db_err("human access request list", db))?;
    let requests = rows
        .into_iter()
        .map(|row| {
            json!({
                "id": row.get::<Uuid,_>("id"),
                "displayName": row.get::<String,_>("display_name"),
                "deviceName": row.get::<String,_>("device_name"),
                "requestedRole": row.get::<String,_>("requested_role"),
                "note": row.get::<Option<String>,_>("note"),
                "createdAt": row.get::<String,_>("created_at"),
            })
        })
        .collect::<Vec<_>>();
    tx.commit()
        .await
        .map_err(|db| db_err("human access request list commit", db))?;
    Ok(Json(json!({ "ok": true, "requests": requests })))
}

async fn create_invitation(
    State(st): State<ConsoleState>,
    Path(company_id): Path<Uuid>,
    headers: HeaderMap,
    Json(body): Json<InvitationCreateBody>,
) -> Result<(StatusCode, Json<Value>), (StatusCode, Json<Value>)> {
    let Some(ref pool) = st.company_db else {
        return Err(no_db());
    };
    verify_company(pool, company_id).await?;
    let role = body.proposed_role.as_deref().unwrap_or("member");
    if !matches!(role, "admin" | "member" | "viewer") {
        return Err(bad_request("proposedRole must be admin, member, or viewer"));
    }
    let email = body
        .target_email
        .as_deref()
        .map(str::trim)
        .filter(|v| !v.is_empty())
        .map(str::to_lowercase);
    if body.target_human_identity_id.is_none() && email.is_none() {
        return Err(bad_request(
            "an identity or verified email target is required",
        ));
    }
    let hours = body.expires_in_hours.unwrap_or(72).clamp(1, 24 * 30);
    let mut tx = company_os_core::database::begin_tenant_transaction(pool, company_id)
        .await
        .map_err(|db| db_err("human access invitation begin", db))?;
    let admin = authenticated_company_admin(&mut tx, company_id, &headers).await;
    let (actor, kind, actor_id) = match admin {
        Ok(admin) => admin,
        Err(refusal) => {
            return Err(record_admin_refusal(
                &st,
                tx,
                company_id,
                "company",
                company_id.to_string(),
                refusal,
            )
            .await);
        }
    };
    if role == "admin" && !authenticated_human_owner(&mut tx, company_id, &kind, actor_id).await? {
        return Err(record_admin_refusal(
            &st,
            tx,
            company_id,
            "membership_invitation",
            company_id.to_string(),
            member_reserved_refusal(&actor),
        )
        .await);
    }
    let code = mint_principal_token().replacen("hsmp_", "hsmi_", 1);
    let invitation_id = sqlx::query_scalar::<_, Uuid>(
        "SELECT company_human_invitation_create($1,$2,$3,$4,$5,$6,$7)",
    )
    .bind(company_id)
    .bind(hash_principal_token(&code))
    .bind(body.target_human_identity_id)
    .bind(email)
    .bind(role)
    .bind(hours)
    .bind(hash_principal_token(header_text(
        &headers,
        PRINCIPAL_TOKEN_HEADER,
    )?))
    .fetch_one(&mut *tx)
    .await;
    let invitation_id = match invitation_id {
        Ok(id) => id,
        Err(db) if is_authority_refusal(&db) => {
            return Err(record_admin_refusal(
                &st,
                tx,
                company_id,
                "membership_invitation",
                company_id.to_string(),
                member_reserved_refusal(&actor),
            )
            .await);
        }
        Err(db) => return Err(db_err("human access invitation create", db)),
    };
    tx.commit()
        .await
        .map_err(|db| db_err("human access invitation commit", db))?;
    Ok((
        StatusCode::CREATED,
        Json(json!({"ok":true,"invitation_id":invitation_id,"code":code,"expires_in_hours":hours})),
    ))
}

async fn decide_access_request(
    State(st): State<ConsoleState>,
    Path((company_id, request_id)): Path<(Uuid, Uuid)>,
    headers: HeaderMap,
    Json(body): Json<AccessDecisionBody>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let Some(ref pool) = st.company_db else {
        return Err(no_db());
    };
    verify_company(pool, company_id).await?;
    if !matches!(body.decision.as_str(), "approve" | "deny") {
        return Err(bad_request("decision must be approve or deny"));
    }
    let mut tx = company_os_core::database::begin_tenant_transaction(pool, company_id)
        .await
        .map_err(|db| db_err("human access decision begin", db))?;
    let admin = authenticated_company_admin(&mut tx, company_id, &headers).await;
    let (actor, kind, actor_id) = match admin {
        Ok(admin) => admin,
        Err(refusal) => {
            return Err(record_admin_refusal(
                &st,
                tx,
                company_id,
                "access_request",
                request_id.to_string(),
                refusal,
            )
            .await);
        }
    };
    let request=sqlx::query("SELECT human_identity_id,device_id,requested_role FROM company_access_requests WHERE id=$1 AND company_id=$2 AND status='pending'")
      .bind(request_id).bind(company_id).fetch_optional(&mut *tx).await
      .map_err(|db|db_err("human access decision request",db))?
      .ok_or_else(|| error(StatusCode::CONFLICT,"access_request_not_pending","This access request is no longer pending"))?;
    let requested_role = request.get::<String, _>("requested_role");
    let role = body.role.as_deref().unwrap_or(&requested_role);
    if !matches!(role, "admin" | "member" | "viewer") {
        return Err(bad_request("role must be admin, member, or viewer"));
    }
    let target_privileged: bool = sqlx::query_scalar(
        "SELECT EXISTS(
             SELECT 1 FROM company_human_memberships
              WHERE company_id=$1 AND human_identity_id=$2
                AND status='active' AND role IN ('owner','admin')
         )",
    )
    .bind(company_id)
    .bind(request.get::<Uuid, _>("human_identity_id"))
    .fetch_one(&mut *tx)
    .await
    .map_err(|db| db_err("human access decision target role", db))?;
    if body.decision == "approve"
        && (role == "admin" || target_privileged)
        && !authenticated_human_owner(&mut tx, company_id, &kind, actor_id).await?
    {
        return Err(record_admin_refusal(
            &st,
            tx,
            company_id,
            "access_request",
            request_id.to_string(),
            member_reserved_refusal(&actor),
        )
        .await);
    }
    let authorization_id = sqlx::query_scalar::<_, Option<Uuid>>(
        "SELECT company_human_access_request_decide($1,$2,$3,$4,$5,$6)",
    )
    .bind(company_id)
    .bind(request_id)
    .bind(&body.decision)
    .bind(role)
    .bind(body.reason.as_deref().map(str::trim))
    .bind(hash_principal_token(header_text(
        &headers,
        PRINCIPAL_TOKEN_HEADER,
    )?))
    .fetch_one(&mut *tx)
    .await;
    match authorization_id {
        Ok(_) => {}
        Err(db) if is_authority_refusal(&db) => {
            return Err(record_admin_refusal(
                &st,
                tx,
                company_id,
                "access_request",
                request_id.to_string(),
                member_reserved_refusal(&actor),
            )
            .await);
        }
        Err(db) => return Err(db_err("human access request decision", db)),
    }
    tx.commit()
        .await
        .map_err(|db| db_err("human access decision commit", db))?;
    Ok(Json(
        json!({"ok":true,"request_id":request_id,"state":if body.decision=="approve"{"member"}else{"denied"}}),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::{body::Body, http::Request};
    use ed25519_dalek::{Signer, SigningKey};
    use tower::ServiceExt;

    struct TestDevice {
        human_identity_id: Uuid,
        device_id: Uuid,
        signing_key: SigningKey,
    }

    async fn seed_test_device(
        pool: &sqlx::PgPool,
        email: Option<&str>,
        verified: bool,
    ) -> TestDevice {
        let human_identity_id: Uuid = sqlx::query_scalar(
            r#"INSERT INTO human_identities(display_name,normalized_email,email_verified_at)
               VALUES('Invitation Test Human',$1,CASE WHEN $2 THEN clock_timestamp() END)
               RETURNING id"#,
        )
        .bind(email)
        .bind(verified)
        .fetch_one(pool)
        .await
        .unwrap();
        let signing_key = SigningKey::from_bytes(&[7; 32]);
        let public_key = signing_key.verifying_key().to_bytes();
        let device_id: Uuid = sqlx::query_scalar(
            r#"INSERT INTO human_devices(
                   human_identity_id,display_name,public_key_base64,key_thumbprint
               ) VALUES($1,'Invitation Test Device',$2,$3)
               RETURNING id"#,
        )
        .bind(human_identity_id)
        .bind(BASE64.encode(public_key))
        .bind(body_digest(&public_key))
        .fetch_one(pool)
        .await
        .unwrap();
        TestDevice {
            human_identity_id,
            device_id,
            signing_key,
        }
    }

    async fn seed_email_invitation(
        pool: &sqlx::PgPool,
        slug: &str,
        target_email: &str,
    ) -> (Uuid, Uuid, String) {
        let company_id: Uuid = sqlx::query_scalar(
            "INSERT INTO companies(slug,display_name) VALUES($1,'Email Invite Binding') RETURNING id",
        )
        .bind(slug)
        .fetch_one(pool)
        .await
        .unwrap();
        let code = format!("hsmi_{slug}_target_binding_12345678901234567890");
        let invitation_id: Uuid = sqlx::query_scalar(
            r#"INSERT INTO company_membership_invitations(
                   company_id,invite_code_hash,target_normalized_email,proposed_role,
                   created_by_principal_kind,created_by_principal_id,expires_at
               ) VALUES($1,$2,$3,'member','company_agent',$4,
                        clock_timestamp()+interval '1 hour')
               RETURNING id"#,
        )
        .bind(company_id)
        .bind(hash_principal_token(&code))
        .bind(target_email)
        .bind(Uuid::new_v4())
        .fetch_one(pool)
        .await
        .unwrap();
        (company_id, invitation_id, code)
    }

    fn invitation_accept_request(
        device: &TestDevice,
        code: &str,
        idempotency_key: Uuid,
    ) -> Request<Body> {
        let idempotency_key_text = idempotency_key.to_string();
        let proof_body = canonical_proof_body(
            "hsm.company_os.invitation_accept.v1",
            &[code, &idempotency_key_text],
        );
        let timestamp = Utc::now().timestamp();
        let nonce = Uuid::new_v4();
        let canonical = canonical_device_proof(
            device.device_id,
            timestamp,
            nonce,
            "POST",
            PATH_INVITATION_ACCEPT,
            &body_digest(proof_body.as_bytes()),
        );
        let signature = device.signing_key.sign(canonical.as_bytes());
        Request::builder()
            .method("POST")
            .uri(PATH_INVITATION_ACCEPT)
            .header("content-type", "application/json")
            .header(DEVICE_ID_HEADER, device.device_id.to_string())
            .header(DEVICE_TIME_HEADER, timestamp.to_string())
            .header(DEVICE_NONCE_HEADER, nonce.to_string())
            .header(DEVICE_SIGNATURE_HEADER, BASE64.encode(signature.to_bytes()))
            .body(Body::from(
                json!({"code":code,"idempotencyKey":idempotency_key}).to_string(),
            ))
            .unwrap()
    }

    fn cli_grant_request(
        device: &TestDevice,
        company_id: Uuid,
        idempotency_key: Uuid,
        exchange: CliGrantExchange,
    ) -> Request<Body> {
        let idempotency_key_text = idempotency_key.to_string();
        let proof_body = cli_grant_proof_body(&idempotency_key_text, &exchange);
        let timestamp = Utc::now().timestamp();
        let nonce = Uuid::new_v4();
        let path = format!("/api/company/companies/{company_id}/human-access/cli-grants");
        let canonical = canonical_device_proof(
            device.device_id,
            timestamp,
            nonce,
            "POST",
            &path,
            &body_digest(proof_body.as_bytes()),
        );
        let signature = device.signing_key.sign(canonical.as_bytes());
        let exchange = match exchange {
            CliGrantExchange::Device { user_code } => {
                json!({ "kind": "device", "user_code": user_code })
            }
            CliGrantExchange::Browser {
                code_challenge,
                state,
            } => json!({
                "kind": "browser",
                "code_challenge": code_challenge,
                "state": state,
            }),
        };
        Request::builder()
            .method("POST")
            .uri(&path)
            .header("content-type", "application/json")
            .header(DEVICE_ID_HEADER, device.device_id.to_string())
            .header(DEVICE_TIME_HEADER, timestamp.to_string())
            .header(DEVICE_NONCE_HEADER, nonce.to_string())
            .header(DEVICE_SIGNATURE_HEADER, BASE64.encode(signature.to_bytes()))
            .body(Body::from(
                json!({ "idempotencyKey": idempotency_key, "exchange": exchange }).to_string(),
            ))
            .unwrap()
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
    async fn cli_grant_replay_recovers_encrypted_code_without_issuing_another_session(
        pool: sqlx::PgPool,
    ) {
        let _ = tracing_subscriber::fmt()
            .with_max_level(tracing::Level::ERROR)
            .with_test_writer()
            .try_init();
        let _credential_lock = super::super::credential_env_lock().await;
        let _credential_environment = SavedCredentialEnvironment::set(&[
            (
                "HSM_COMPANY_CREDENTIALS_KEY",
                "base64:REREREREREREREREREREREREREREREREREREREREREQ=",
            ),
            ("HSM_COMPANY_CREDENTIALS_KEY_ID", "cli-grant-exchange-test"),
        ]);
        let company_id: Uuid = sqlx::query_scalar(
            "INSERT INTO companies(slug,display_name) VALUES('cli-grant-exchange-test','CLI Grant Exchange Test') RETURNING id",
        )
        .fetch_one(&pool)
        .await
        .expect("seed CLI exchange company");
        let device = seed_test_device(&pool, None, false).await;
        let approving_principal = Uuid::new_v4();
        let membership_id: Uuid = sqlx::query_scalar(
            r#"INSERT INTO company_human_memberships(
                   company_id,human_identity_id,role,approved_by_principal_kind,approved_by_principal_id)
               VALUES($1,$2,'owner','company_agent',$3) RETURNING id"#,
        )
        .bind(company_id)
        .bind(device.human_identity_id)
        .bind(approving_principal)
        .fetch_one(&pool)
        .await
        .expect("seed owner membership");
        let authorization_id: Uuid = sqlx::query_scalar(
            r#"INSERT INTO company_device_authorizations(
                   company_id,membership_id,device_id,approved_by_principal_kind,
                   approved_by_principal_id,approval_source,expires_at)
               VALUES($1,$2,$3,'company_agent',$4,'owner_approval',clock_timestamp()+INTERVAL '30 days')
               RETURNING id"#,
        )
        .bind(company_id)
        .bind(membership_id)
        .bind(device.device_id)
        .bind(approving_principal)
        .fetch_one(&pool)
        .await
        .expect("seed owner device authorization");

        let state = ConsoleState::new("/tmp/cli-grant-exchange-test".into(), Some(pool.clone()));
        let app = super::super::cli_auth::router()
            .merge(router())
            .with_state(state);
        let idempotency_key = Uuid::new_v4();
        let state_value = "s".repeat(40);
        let verifier = "v".repeat(43);
        let challenge = base64::engine::general_purpose::URL_SAFE_NO_PAD
            .encode(Sha256::digest(verifier.as_bytes()));
        let exchange = CliGrantExchange::Browser {
            code_challenge: challenge.clone(),
            state: state_value,
        };
        let first = app
            .clone()
            .oneshot(cli_grant_request(
                &device,
                company_id,
                idempotency_key,
                exchange.clone(),
            ))
            .await
            .unwrap();
        assert_eq!(first.status(), StatusCode::CREATED);
        let first_body: Value = serde_json::from_slice(
            &axum::body::to_bytes(first.into_body(), 64 * 1024)
                .await
                .unwrap(),
        )
        .unwrap();
        assert!(first_body["authorization_code"].as_str().is_some());
        assert!(first_body["receipt_id"].as_str().is_some());
        assert!(first_body.get("access_token").is_none());
        assert!(first_body.get("refresh_token").is_none());
        assert_eq!(first_body["replayed"], false);
        assert_eq!(first_body["session_id"].as_str().is_some(), true);
        let code = first_body["authorization_code"]
            .as_str()
            .unwrap()
            .to_string();

        let replay = app
            .clone()
            .oneshot(cli_grant_request(
                &device,
                company_id,
                idempotency_key,
                exchange,
            ))
            .await
            .unwrap();
        assert_eq!(replay.status(), StatusCode::CREATED);
        let replay_body: Value = serde_json::from_slice(
            &axum::body::to_bytes(replay.into_body(), 64 * 1024)
                .await
                .unwrap(),
        )
        .unwrap();
        assert_eq!(replay_body["authorization_code"], code);
        assert_eq!(replay_body["replayed"], true);
        assert_eq!(replay_body["session_id"], first_body["session_id"]);

        let credential_exchange = json!({
            "client_id": "companyos-cli",
            "grant_type": "authorization_code",
            "code": code,
            "code_verifier": verifier,
        })
        .to_string();
        let exchange_request = || {
            Request::builder()
                .method("POST")
                .uri("/api/company/cli-auth/token-exchange")
                .header("content-type", "application/json")
                .body(Body::from(credential_exchange.clone()))
                .unwrap()
        };
        let first_token_response = app.clone().oneshot(exchange_request()).await.unwrap();
        assert_eq!(first_token_response.status(), StatusCode::OK);
        let first_tokens: Value = serde_json::from_slice(
            &axum::body::to_bytes(first_token_response.into_body(), 64 * 1024)
                .await
                .unwrap(),
        )
        .unwrap();
        let new_host = ConsoleState::new(
            "/tmp/cli-grant-exchange-restarted-host".into(),
            Some(pool.clone()),
        );
        let restarted_app = super::super::cli_auth::router()
            .merge(router())
            .with_state(new_host);
        let retry_response = restarted_app.oneshot(exchange_request()).await.unwrap();
        assert_eq!(retry_response.status(), StatusCode::OK);
        let retry_tokens: Value = serde_json::from_slice(
            &axum::body::to_bytes(retry_response.into_body(), 64 * 1024)
                .await
                .unwrap(),
        )
        .unwrap();
        assert_eq!(retry_tokens["access_token"], first_tokens["access_token"]);
        assert_eq!(retry_tokens["refresh_token"], first_tokens["refresh_token"]);

        let counts: (i64, i64, bool, bool, Uuid) = sqlx::query_as(
            r#"SELECT
                   (SELECT count(*) FROM company_agents WHERE company_id=$1 AND adapter_type='companyos-cli'),
                   (SELECT count(*) FROM governance_events WHERE company_id=$1 AND action='human_cli_session_granted'),
                   (SELECT grant_envelope LIKE 'enc:v2:%' FROM host_cli_auth_exchanges WHERE browser_code_hash=$2),
                   (SELECT browser_code_envelope LIKE 'enc:v2:%' FROM host_cli_auth_exchanges WHERE browser_code_hash=$2),
                   (SELECT device_authorization_id FROM host_cli_auth_exchanges WHERE browser_code_hash=$2)"#,
        )
        .bind(company_id)
        .bind(hash_principal_token(&code))
        .fetch_one(&pool)
        .await
        .expect("inspect the durable grant and exchange");
        assert_eq!(counts, (1, 1, true, true, authorization_id));
    }

    #[test]
    fn device_proof_is_domain_path_company_and_body_bound() {
        let device = Uuid::nil();
        let nonce = Uuid::from_u128(1);
        let left = canonical_device_proof(device, 10, nonce, "POST", "/a", &body_digest(b"one"));
        let right = canonical_device_proof(device, 10, nonce, "POST", "/b", &body_digest(b"one"));
        let changed_body =
            canonical_device_proof(device, 10, nonce, "POST", "/a", &body_digest(b"two"));
        assert_ne!(left, right);
        assert_ne!(left, changed_body);
        assert!(left.starts_with("hsm.company_os.device_request.v1\n"));
    }

    fn access_request_request(
        device: &TestDevice,
        company_locator: &str,
        idempotency_key: Uuid,
    ) -> Request<Body> {
        let idempotency_key_text = idempotency_key.to_string();
        let proof_body = canonical_proof_body(
            "hsm.company_os.access_request.v1",
            &[company_locator, "", "", &idempotency_key_text],
        );
        let timestamp = Utc::now().timestamp();
        let nonce = Uuid::new_v4();
        let canonical = canonical_device_proof(
            device.device_id,
            timestamp,
            nonce,
            "POST",
            PATH_ACCESS_REQUESTS,
            &body_digest(proof_body.as_bytes()),
        );
        let signature = device.signing_key.sign(canonical.as_bytes());
        Request::builder()
            .method("POST")
            .uri(PATH_ACCESS_REQUESTS)
            .header("content-type", "application/json")
            .header(DEVICE_ID_HEADER, device.device_id.to_string())
            .header(DEVICE_TIME_HEADER, timestamp.to_string())
            .header(DEVICE_NONCE_HEADER, nonce.to_string())
            .header(DEVICE_SIGNATURE_HEADER, BASE64.encode(signature.to_bytes()))
            .body(Body::from(
                json!({"companyLocator": company_locator, "idempotencyKey": idempotency_key})
                    .to_string(),
            ))
            .unwrap()
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn access_request_for_unknown_company_reports_the_truthful_status(pool: sqlx::PgPool) {
        let device = seed_test_device(&pool, None, false).await;
        let app = router().with_state(ConsoleState::new(
            "/tmp/hsm-access-request-unknown-company".into(),
            Some(pool.clone()),
        ));

        let response = app
            .oneshot(access_request_request(
                &device,
                "company-locator-that-does-not-exist",
                Uuid::new_v4(),
            ))
            .await
            .unwrap();

        // Before the fix this returned 202 Accepted with {"state":"pending"} even though the
        // locator never resolved and nothing was created. It must report the truthful status.
        assert_eq!(response.status(), StatusCode::NOT_FOUND);
        let body = axum::body::to_bytes(response.into_body(), 64 * 1024)
            .await
            .unwrap();
        let body: Value = serde_json::from_slice(&body).unwrap();
        assert_eq!(body["error"], "company not found");

        let audited: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM human_access_events WHERE device_id=$1 AND action='access_requested'",
        )
        .bind(device.device_id)
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(
            audited, 0,
            "no access-requested audit row should exist for a company that was never resolved"
        );
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn email_targeted_invitation_rejects_a_different_verified_identity(pool: sqlx::PgPool) {
        let device = seed_test_device(&pool, Some("other@example.com"), true).await;
        let (company_id, invitation_id, code) =
            seed_email_invitation(&pool, "email-invite-binding", "invited@example.com").await;
        let app = router().with_state(ConsoleState::new(
            "/tmp/hsm-email-invite-binding".into(),
            Some(pool.clone()),
        ));

        let response = app
            .oneshot(invitation_accept_request(&device, &code, Uuid::new_v4()))
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::BAD_REQUEST);
        let body = axum::body::to_bytes(response.into_body(), 64 * 1024)
            .await
            .unwrap();
        let body: Value = serde_json::from_slice(&body).unwrap();
        assert_eq!(body["code"], "invite_invalid_or_expired");
        assert_eq!(body["error"], "This invitation cannot be used");
        assert!(!body.to_string().contains("invited@example.com"));

        let invitation_state: (String, Option<Uuid>, Option<Uuid>) = sqlx::query_as(
            "SELECT status,accepted_by_human_identity_id,accepted_device_id FROM company_membership_invitations WHERE id=$1",
        )
        .bind(invitation_id)
        .fetch_one(&pool)
        .await
        .unwrap();
        let membership_count: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM company_human_memberships WHERE company_id=$1 AND human_identity_id=$2",
        )
        .bind(company_id)
        .bind(device.human_identity_id)
        .fetch_one(&pool)
        .await
        .unwrap();
        let accepted_receipt_count: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM governance_events WHERE company_id=$1 AND action='human_membership_invitation_accepted'",
        )
        .bind(company_id)
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(invitation_state, ("pending".into(), None, None));
        assert_eq!(membership_count, 0);
        assert_eq!(accepted_receipt_count, 0);
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn email_targeted_invitation_rejects_an_unverified_matching_email(pool: sqlx::PgPool) {
        let device = seed_test_device(&pool, Some("invited@example.com"), false).await;
        let (company_id, invitation_id, code) =
            seed_email_invitation(&pool, "email-invite-unverified", "invited@example.com").await;
        let app = router().with_state(ConsoleState::new(
            "/tmp/hsm-email-invite-unverified".into(),
            Some(pool.clone()),
        ));

        let response = app
            .oneshot(invitation_accept_request(&device, &code, Uuid::new_v4()))
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::BAD_REQUEST);
        let body = axum::body::to_bytes(response.into_body(), 64 * 1024)
            .await
            .unwrap();
        let body: Value = serde_json::from_slice(&body).unwrap();
        assert_eq!(body["code"], "invite_invalid_or_expired");
        assert_eq!(body["error"], "This invitation cannot be used");
        let invitation_state: String =
            sqlx::query_scalar("SELECT status FROM company_membership_invitations WHERE id=$1")
                .bind(invitation_id)
                .fetch_one(&pool)
                .await
                .unwrap();
        let membership_count: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM company_human_memberships WHERE company_id=$1 AND human_identity_id=$2",
        )
        .bind(company_id)
        .bind(device.human_identity_id)
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(invitation_state, "pending");
        assert_eq!(membership_count, 0);
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn email_targeted_invitation_accepts_the_verified_matching_identity(pool: sqlx::PgPool) {
        let device = seed_test_device(&pool, Some("invited@example.com"), true).await;
        let (company_id, invitation_id, code) =
            seed_email_invitation(&pool, "email-invite-match", "invited@example.com").await;
        let app = router().with_state(ConsoleState::new(
            "/tmp/hsm-email-invite-match".into(),
            Some(pool.clone()),
        ));

        let response = app
            .oneshot(invitation_accept_request(&device, &code, Uuid::new_v4()))
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::OK);
        let invitation_state: (String, Option<Uuid>, Option<Uuid>) = sqlx::query_as(
            "SELECT status,accepted_by_human_identity_id,accepted_device_id FROM company_membership_invitations WHERE id=$1",
        )
        .bind(invitation_id)
        .fetch_one(&pool)
        .await
        .unwrap();
        let authorization_count: i64 = sqlx::query_scalar(
            r#"SELECT count(*) FROM company_device_authorizations device_authorization
               JOIN company_human_memberships membership ON membership.id=device_authorization.membership_id
              WHERE device_authorization.company_id=$1
                AND membership.human_identity_id=$2
                AND device_authorization.device_id=$3
                AND device_authorization.status='active'"#,
        )
        .bind(company_id)
        .bind(device.human_identity_id)
        .bind(device.device_id)
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(
            invitation_state,
            (
                "accepted".into(),
                Some(device.human_identity_id),
                Some(device.device_id),
            )
        );
        assert_eq!(authorization_count, 1);
    }

    fn owner_device_adoption_request(
        device: &TestDevice,
        company_id: Uuid,
        principal_token: &str,
        timestamp: i64,
        nonce: Uuid,
    ) -> Request<Body> {
        let path = format!("/api/company/companies/{company_id}/human-access/adopt-owner-device");
        let canonical = canonical_device_proof(
            device.device_id,
            timestamp,
            nonce,
            "POST",
            &path,
            &body_digest(b""),
        );
        let signature = device.signing_key.sign(canonical.as_bytes());
        Request::builder()
            .method("POST")
            .uri(path)
            .header(DEVICE_ID_HEADER, device.device_id.to_string())
            .header(DEVICE_TIME_HEADER, timestamp.to_string())
            .header(DEVICE_NONCE_HEADER, nonce.to_string())
            .header(DEVICE_SIGNATURE_HEADER, BASE64.encode(signature.to_bytes()))
            .header(PRINCIPAL_TOKEN_HEADER, principal_token)
            .body(Body::empty())
            .unwrap()
    }

    /// Review finding AG-3: `role` on a model-backed agent is a job title,
    /// not authority. A company_agent wired to an adapter whose role reads
    /// `admin` must not be able to approve a device into the owner
    /// membership, even with a fully valid device signature and token.
    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn a_model_backed_admin_cannot_adopt_an_owner_device(pool: sqlx::PgPool) {
        let device = seed_test_device(&pool, None, false).await;
        let company_id: Uuid = sqlx::query_scalar(
            "INSERT INTO companies(slug,display_name) VALUES($1,$2) RETURNING id",
        )
        .bind("ag3-owner-device-adoption")
        .bind("AG3 Owner Device Adoption")
        .fetch_one(&pool)
        .await
        .unwrap();
        let principal = "model-admin";
        let principal_token = format!("hsmp_owner_adopt_model_admin_{company_id}");
        let principal_id: Uuid = sqlx::query_scalar(
            "INSERT INTO company_agents(company_id,name,role,status) VALUES($1,$2,'admin','active') RETURNING id",
        )
        .bind(company_id)
        .bind(principal)
        .fetch_one(&pool)
        .await
        .unwrap();
        sqlx::query(
            r#"INSERT INTO company_principal_tokens(company_id,principal,token_hash,created_by,principal_kind,principal_id)
               VALUES($1,$2,$3,'test','company_agent',$4)"#,
        )
        .bind(company_id)
        .bind(principal)
        .bind(hash_principal_token(&principal_token))
        .bind(principal_id)
        .execute(&pool)
        .await
        .unwrap();
        sqlx::query("UPDATE company_agents SET adapter_type='claude_code' WHERE id=$1")
            .bind(principal_id)
            .execute(&pool)
            .await
            .expect("wire the admin-titled agent to a model adapter");

        let app = router().with_state(ConsoleState::new(
            "/tmp/hsm-ag3-owner-device-adoption".into(),
            Some(pool.clone()),
        ));
        let refused = app
            .clone()
            .oneshot(owner_device_adoption_request(
                &device,
                company_id,
                &principal_token,
                Utc::now().timestamp(),
                Uuid::new_v4(),
            ))
            .await
            .unwrap();
        assert_eq!(refused.status(), StatusCode::FORBIDDEN);
        let refused_body: Value = serde_json::from_slice(
            &axum::body::to_bytes(refused.into_body(), 64 * 1024)
                .await
                .unwrap(),
        )
        .unwrap();
        assert_eq!(refused_body["code"], "owner_approval_required");
        assert_eq!(refused_body["error"], "An owner must approve this device");

        let membership_count: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM company_human_memberships WHERE company_id=$1 AND human_identity_id=$2",
        )
        .bind(company_id)
        .bind(device.human_identity_id)
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(membership_count, 0);
        let adoption_receipts: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM governance_events WHERE company_id=$1 AND action='human_owner_device_adopted'",
        )
        .bind(company_id)
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(adoption_receipts, 0);
        let refusal_reason: String = sqlx::query_scalar(
            "SELECT payload->>'reason' FROM governance_events
             WHERE company_id=$1 AND action='human_owner_device_adoption_refused'
               AND subject_id=$2 ORDER BY created_at DESC LIMIT 1",
        )
        .bind(company_id)
        .bind(device.device_id.to_string())
        .fetch_one(&pool)
        .await
        .expect("owner device adoption refusal receipt");
        assert_eq!(refusal_reason, "owner_approval_required");

        // An adapter-less admin still cannot mint an owner membership.
        sqlx::query("UPDATE company_agents SET adapter_type=NULL WHERE id=$1")
            .bind(principal_id)
            .execute(&pool)
            .await
            .unwrap();
        let admin_refused = app
            .clone()
            .oneshot(owner_device_adoption_request(
                &device,
                company_id,
                &principal_token,
                Utc::now().timestamp(),
                Uuid::new_v4(),
            ))
            .await
            .unwrap();
        assert_eq!(admin_refused.status(), StatusCode::FORBIDDEN);
        let admin_refusal_count: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM governance_events
             WHERE company_id=$1 AND action='human_owner_device_adoption_refused'
               AND subject_id=$2",
        )
        .bind(company_id)
        .bind(device.device_id.to_string())
        .fetch_one(&pool)
        .await
        .expect("adapter-less admin refusal receipt");
        assert_eq!(admin_refusal_count, 2);

        // Positive control: an adapter-less owner with the same device proof
        // and principal token can adopt the device.
        sqlx::query("UPDATE company_agents SET role='owner' WHERE id=$1")
            .bind(principal_id)
            .execute(&pool)
            .await
            .unwrap();
        let approved = app
            .oneshot(owner_device_adoption_request(
                &device,
                company_id,
                &principal_token,
                Utc::now().timestamp(),
                Uuid::new_v4(),
            ))
            .await
            .unwrap();
        assert_eq!(approved.status(), StatusCode::OK);
        let approved_body: Value = serde_json::from_slice(
            &axum::body::to_bytes(approved.into_body(), 64 * 1024)
                .await
                .unwrap(),
        )
        .unwrap();
        assert_eq!(approved_body["state"], "member");
        let membership_count_after: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM company_human_memberships WHERE company_id=$1 AND human_identity_id=$2 AND role='owner' AND status='active'",
        )
        .bind(company_id)
        .bind(device.human_identity_id)
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(membership_count_after, 1);
    }

    /// Review finding AG-3: `role` on a model-backed agent is a job title,
    /// not authority. The company_agent branch of `authenticated_company_admin`
    /// — shared by every human-access admin endpoint — must exclude an agent
    /// wired to a model adapter.
    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn a_model_backed_admin_cannot_list_access_requests(pool: sqlx::PgPool) {
        let company_id: Uuid = sqlx::query_scalar(
            "INSERT INTO companies(slug,display_name) VALUES($1,$2) RETURNING id",
        )
        .bind("ag3-admin-helper")
        .bind("AG3 Admin Helper")
        .fetch_one(&pool)
        .await
        .unwrap();
        let principal = "model-admin";
        let principal_token = format!("hsmp_admin_helper_model_admin_{company_id}");
        let principal_id: Uuid = sqlx::query_scalar(
            "INSERT INTO company_agents(company_id,name,role,status) VALUES($1,$2,'admin','active') RETURNING id",
        )
        .bind(company_id)
        .bind(principal)
        .fetch_one(&pool)
        .await
        .unwrap();
        sqlx::query(
            r#"INSERT INTO company_principal_tokens(company_id,principal,token_hash,created_by,principal_kind,principal_id)
               VALUES($1,$2,$3,'test','company_agent',$4)"#,
        )
        .bind(company_id)
        .bind(principal)
        .bind(hash_principal_token(&principal_token))
        .bind(principal_id)
        .execute(&pool)
        .await
        .unwrap();
        sqlx::query("UPDATE company_agents SET adapter_type='claude_code' WHERE id=$1")
            .bind(principal_id)
            .execute(&pool)
            .await
            .expect("wire the admin-titled agent to a model adapter");

        let uri = format!("/api/company/companies/{company_id}/human-access/requests");
        let app = router().with_state(ConsoleState::new(
            "/tmp/hsm-ag3-admin-helper".into(),
            Some(pool.clone()),
        ));
        let refused = app
            .clone()
            .oneshot(
                Request::builder()
                    .method("GET")
                    .uri(&uri)
                    .header(PRINCIPAL_TOKEN_HEADER, &principal_token)
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(refused.status(), StatusCode::FORBIDDEN);
        let refused_body: Value = serde_json::from_slice(
            &axum::body::to_bytes(refused.into_body(), 64 * 1024)
                .await
                .unwrap(),
        )
        .unwrap();
        assert_eq!(refused_body["code"], "owner_approval_required");
        assert_eq!(
            refused_body["error"],
            "An owner or administrator must approve this action"
        );
        let refusal_reason: String = sqlx::query_scalar(
            "SELECT payload->>'reason' FROM governance_events
             WHERE company_id=$1 AND action='human_access_admin_refused'
               AND subject_id=$2 ORDER BY created_at DESC LIMIT 1",
        )
        .bind(company_id)
        .bind(company_id.to_string())
        .fetch_one(&pool)
        .await
        .expect("human access admin refusal receipt");
        assert_eq!(refusal_reason, "owner_approval_required");

        // Positive control: the identical token, once the principal is no
        // longer model-backed, clears this exact gate.
        sqlx::query("UPDATE company_agents SET adapter_type=NULL WHERE id=$1")
            .bind(principal_id)
            .execute(&pool)
            .await
            .unwrap();
        let cleared = app
            .oneshot(
                Request::builder()
                    .method("GET")
                    .uri(&uri)
                    .header(PRINCIPAL_TOKEN_HEADER, &principal_token)
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(cleared.status(), StatusCode::OK);
        let cleared_body: Value = serde_json::from_slice(
            &axum::body::to_bytes(cleared.into_body(), 64 * 1024)
                .await
                .unwrap(),
        )
        .unwrap();
        assert_eq!(cleared_body["ok"], true);
        assert_eq!(cleared_body["requests"], json!([]));
    }

    fn proxy_refusal_request(
        device: &TestDevice,
        company_id: Uuid,
        code: &str,
        requested_path: &str,
        requested_company_id: Option<Uuid>,
    ) -> Request<Body> {
        let requested_company_text = requested_company_id
            .map(|id| id.to_string())
            .unwrap_or_default();
        let proof_body = canonical_proof_body(
            "hsm.company_os.console_proxy_refusal.v1",
            &[code, requested_path, &requested_company_text],
        );
        let path = format!("/api/company/companies/{company_id}/human-access/proxy-refusals");
        let timestamp = Utc::now().timestamp();
        let nonce = Uuid::new_v4();
        let canonical = canonical_device_proof(
            device.device_id,
            timestamp,
            nonce,
            "POST",
            &path,
            &body_digest(proof_body.as_bytes()),
        );
        let signature = device.signing_key.sign(canonical.as_bytes());
        Request::builder()
            .method("POST")
            .uri(path)
            .header("content-type", "application/json")
            .header(DEVICE_ID_HEADER, device.device_id.to_string())
            .header(DEVICE_TIME_HEADER, timestamp.to_string())
            .header(DEVICE_NONCE_HEADER, nonce.to_string())
            .header(DEVICE_SIGNATURE_HEADER, BASE64.encode(signature.to_bytes()))
            .body(Body::from(
                json!({
                    "code": code,
                    "requestedPath": requested_path,
                    "requestedCompanyId": requested_company_id,
                })
                .to_string(),
            ))
            .unwrap()
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn console_proxy_refusal_becomes_a_reason_coded_ledger_receipt(pool: sqlx::PgPool) {
        let device = seed_test_device(&pool, None, false).await;
        let company_id: Uuid = sqlx::query_scalar(
            "INSERT INTO companies(slug,display_name) VALUES('proxy-refusal-receipt','Proxy Refusal') RETURNING id",
        )
        .fetch_one(&pool)
        .await
        .unwrap();
        let other_company_id = Uuid::new_v4();
        let app = router().with_state(ConsoleState::new(
            "/tmp/hsm-proxy-refusal-receipt".into(),
            Some(pool.clone()),
        ));

        let response = app
            .clone()
            .oneshot(proxy_refusal_request(
                &device,
                company_id,
                "cross_company_scope_refused",
                "/tasks/00000000-0000-0000-0000-000000000000",
                Some(other_company_id),
            ))
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::CREATED);

        let (actor, subject_id, origin, severity, payload): (
            String,
            String,
            String,
            String,
            Value,
        ) = sqlx::query_as(
            r#"SELECT actor,subject_id,origin,severity,payload
                     FROM governance_events
                    WHERE company_id=$1 AND action='console_proxy_refused'"#,
        )
        .bind(company_id)
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(actor, device.human_identity_id.to_string());
        assert_eq!(subject_id, "cross_company_scope_refused");
        assert_eq!(origin, "external");
        assert_eq!(severity, "warning");
        assert_eq!(payload["schema"], "hsm.company_os.console_proxy_refusal.v1");
        assert_eq!(payload["code"], "cross_company_scope_refused");
        assert_eq!(
            payload["requested_company_id"],
            json!(other_company_id.to_string())
        );
        assert_eq!(payload["runtime_surface"], "console_proxy");

        // Free-text codes never reach the ledger.
        let rejected = app
            .oneshot(proxy_refusal_request(
                &device,
                company_id,
                "made_up_reason",
                "/tasks",
                None,
            ))
            .await
            .unwrap();
        assert_eq!(rejected.status(), StatusCode::BAD_REQUEST);
        let receipts: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM governance_events WHERE company_id=$1 AND action='console_proxy_refused'",
        )
        .bind(company_id)
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(receipts, 1);
    }
}
