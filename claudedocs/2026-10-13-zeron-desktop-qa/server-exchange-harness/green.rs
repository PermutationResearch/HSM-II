#![allow(dead_code,unused_imports)]
mod console { #[derive(Clone)] pub struct ConsoleState { pub company_db:Option<sqlx::PgPool> } impl ConsoleState { pub fn new(_:std::path::PathBuf, company_db:Option<sqlx::PgPool>)->Self { Self {company_db} } } }
mod company_os { use axum::{http::StatusCode,Json}; use serde_json::{json,Value}; use sqlx::PgPool; use uuid::Uuid;
pub fn no_db() -> (StatusCode, Json<Value>) {
    (
        StatusCode::SERVICE_UNAVAILABLE,
        Json(json!({
            "error": "Company OS database not configured",
            "hint": "Set HSM_COMPANY_OS_DATABASE_URL to a PostgreSQL URL and restart hsm_console."
        })),
    )
}
pub fn not_found(msg: &str) -> (StatusCode, Json<Value>) {
    (StatusCode::NOT_FOUND, Json(json!({ "error": msg })))
}
pub fn db_err(context: &str, e: impl std::fmt::Display) -> (StatusCode, Json<Value>) {
    let rendered = e.to_string();
    if rendered.contains(MODEL_DRIVEN_DECIDER_REFUSAL) {
        tracing::warn!(target: "hsm.company_os", context, error = %rendered, "model-driven decider refused");
        return (
            StatusCode::FORBIDDEN,
            Json(json!({
                "error": "approvals are decided by people; an agent cannot approve or reject them",
                "code": "approval_decider_not_human",
                "reason_code": "approval_decider_not_human",
            })),
        );
    }
    tracing::error!(target: "hsm.company_os", context, error = %e, "database error");
    (
        StatusCode::INTERNAL_SERVER_ERROR,
        Json(json!({ "error": "Internal database error" })),
    )
}
pub async fn verify_company(
    pool: &PgPool,
    company_id: Uuid,
) -> Result<(), (StatusCode, Json<Value>)> {
    let exists: bool = sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM companies WHERE id = $1)")
        .bind(company_id)
        .fetch_one(pool)
        .await
        .map_err(|e| db_err("verify_company", e))?;
    if exists {
        Ok(())
    } else {
        Err(not_found("company not found"))
    }
}
const MODEL_DRIVEN_DECIDER_REFUSAL:&str="approvals are decided by people";
mod http_worker { use crate::console::ConsoleState; use axum::{http::StatusCode,Json}; use serde_json::{json,Value}; use uuid::Uuid;
fn dispatch_refusal_reason(body: &Value) -> &str {
    body.get("code")
        .or_else(|| body.get("error"))
        .and_then(|v| v.as_str())
        .unwrap_or("refused")
}
pub(super) async fn record_governance_refusal(
    st: &ConsoleState,
    company_id: Uuid,
    actor: &str,
    action: &str,
    subject_type: &str,
    subject_id: String,
    status: StatusCode,
    body: &Value,
) {
    let Some(pool) = st.company_db.as_ref() else {
        return;
    };
    let result = sqlx::query(
        r#"INSERT INTO governance_events
           (company_id,actor,action,subject_type,subject_id,payload,severity,origin)
           VALUES($1,$2,$3,$4,$5,$6,'warning','system')"#,
    )
    .bind(company_id)
    .bind(actor)
    .bind(action)
    .bind(subject_type)
    .bind(&subject_id)
    .bind(sqlx::types::Json(json!({
        "reason": dispatch_refusal_reason(body),
        "http_status": status.as_u16(),
        "detail": body,
    })))
    .execute(pool)
    .await;
    if let Err(error) = result {
        tracing::warn!(%company_id, action, %error, "governance refusal receipt append failed");
    }
}
}
mod work_package_governance { pub const SCOPE_TASKS:&str="company_os:tasks";
pub fn hash_principal_token(token: &str) -> String {
    use sha2::{Digest, Sha256};
    let mut hasher = Sha256::new();
    hasher.update(token.trim().as_bytes());
    hasher
        .finalize()
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}
pub fn mint_principal_token() -> String {
    use rand::RngCore;
    let mut bytes = [0u8; 32];
    rand::thread_rng().fill_bytes(&mut bytes);
    format!(
        "hsmp_{}",
        bytes.iter().map(|b| format!("{b:02x}")).collect::<String>()
    )
}
}
mod human_access { use axum::{extract::{State,Path},http::{HeaderMap,StatusCode},Json,Router,routing::post}; use base64::{engine::general_purpose::STANDARD as BASE64, Engine as _}; use chrono::Utc; use ed25519_dalek::{Signature,Verifier,VerifyingKey}; use serde_json::{json,Value}; use sha2::{Digest,Sha256}; use sqlx::{Postgres,Row,Transaction}; use uuid::Uuid; use crate::console::ConsoleState; use super::{no_db,db_err,verify_company}; use super::work_package_governance::{hash_principal_token,mint_principal_token};
const DEVICE_ID_HEADER: &str = "x-hsm-device-id";
const DEVICE_TIME_HEADER: &str = "x-hsm-device-timestamp";
const DEVICE_NONCE_HEADER: &str = "x-hsm-device-nonce";
const DEVICE_SIGNATURE_HEADER: &str = "x-hsm-device-signature";
const PRINCIPAL_TOKEN_HEADER: &str = "x-hsm-principal-token";
const DEVICE_PROOF_MAX_SKEW_SECONDS: i64 = 300;
const HUMAN_TOKEN_MINUTES: i64 = 15;

#[derive(Clone, Debug)]
struct DevicePrincipal {
    device_id: Uuid,
    human_identity_id: Uuid,
    display_name: String,
}

fn error(
    status: StatusCode,
    code: &'static str,
    message: &'static str,
) -> (StatusCode, Json<Value>) {
    (status, Json(json!({ "error": message, "code": code })))
}
fn body_digest(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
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
#[path="/Users/cno/hyper-stigmergic-morphogenesisII/src/company_os/human_access/desktop_agent.rs"] mod desktop_agent;
fn router()->Router<ConsoleState> { Router::new() .route("/api/company/companies/:company_id/human-access/desktop-agent-exchange", post(desktop_agent::exchange_desktop_agent)) }
}}