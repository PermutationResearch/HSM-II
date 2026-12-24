//! Beads outbox worker enrollment: the executor-lane half (hsm-r1bi).
//!
//! The headless worker proves it runs beside this host by presenting the
//! host-held executor credential. With it, and nothing else, the worker can
//! open an enrollment request, redeem an approved request once, and rotate its
//! own refresh credential. A human approves the request through the
//! device-signed `human-access/outbox-worker-enrollments` routes. The worker
//! identity those routes create holds no delegations, so outside the executor
//! lane its access token authorizes nothing.

use axum::{
    extract::{Path, State},
    http::{HeaderMap, StatusCode},
    routing::post,
    Json, Router,
};
use serde::Deserialize;
use serde_json::{json, Value};
use sqlx::Row;
use uuid::Uuid;

use super::{api_error, trusted_executor_for_company};
use crate::company_os::cli_auth::new_user_code;
use crate::company_os::no_db;
use crate::company_os::work_package_governance::{hash_principal_token, mint_principal_token};
use crate::console::ConsoleState;

/// `company_agents.adapter_type` of an enrolled outbox worker.
pub(super) const WORKER_ADAPTER: &str = "beads-outbox-worker";

/// Whether `principal` is this company's active enrolled worker.
pub(super) async fn is_active_worker_tx(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    company_id: Uuid,
    principal: &str,
) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar(
        r#"SELECT EXISTS(SELECT 1 FROM company_agents WHERE company_id=$1 AND name=$2
             AND status='active' AND role='worker' AND adapter_type=$3)"#,
    )
    .bind(company_id)
    .bind(principal)
    .bind(WORKER_ADAPTER)
    .fetch_one(&mut **tx)
    .await
}

/// Whether some worker could still sign in: it is active and holds a token,
/// access or refresh, that has not lapsed. False means a person must approve a
/// new enrollment before any Beads sync can run.
pub(crate) async fn worker_is_enrolled_tx(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    company_id: Uuid,
) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar(
        r#"SELECT EXISTS(
               SELECT 1 FROM company_agents agent
               JOIN company_principal_tokens token
                 ON token.company_id=agent.company_id AND token.principal_id=agent.id
                AND token.principal_kind='company_agent'
              WHERE agent.company_id=$1 AND agent.status='active'
                AND agent.role='worker' AND agent.adapter_type=$2
                AND token.status='active'
                AND (token.expires_at IS NULL OR token.expires_at > now()))"#,
    )
    .bind(company_id)
    .bind(WORKER_ADAPTER)
    .fetch_one(&mut **tx)
    .await
}

const ENROLLMENT_TTL_MINUTES: i32 = 15;
const ACCESS_MINUTES: i32 = 60;
const REFRESH_DAYS: i32 = 90;
const POLL_INTERVAL_SECONDS: u64 = 5;
/// Where an owner/admin approves a pending request in the Console.
const APPROVE_PATH: &str = "/workspace/governance";

fn require_executor(
    headers: &HeaderMap,
    company_id: Uuid,
) -> Result<(), (StatusCode, Json<Value>)> {
    if trusted_executor_for_company(headers, company_id) {
        Ok(())
    } else {
        Err(api_error(
            StatusCode::UNAUTHORIZED,
            "company-bound Beads executor credential required",
        ))
    }
}

/// Database failures are logged, never returned: SQL text stays on the host.
fn enrollment_db_error(stage: &'static str, error: sqlx::Error) -> (StatusCode, Json<Value>) {
    let code = error
        .as_database_error()
        .and_then(|database| database.code())
        .map(|code| code.into_owned());
    if code.as_deref() == Some("42501") {
        return (
            StatusCode::UNAUTHORIZED,
            Json(json!({
                "error": "this outbox worker enrollment is no longer authorized",
                "code": "enrollment_required",
            })),
        );
    }
    tracing::warn!(stage, %error, "beads outbox worker enrollment database failure");
    api_error(
        StatusCode::INTERNAL_SERVER_ERROR,
        "outbox worker enrollment failed",
    )
}

fn bounded_label(value: &str) -> Option<&str> {
    let label = value.trim();
    (!label.is_empty() && label.chars().count() <= 128 && !label.chars().any(char::is_control))
        .then_some(label)
}

/// Accept only what `mint_principal_token` produces, so arbitrary input never
/// reaches a hash lookup.
fn minted_secret(value: &str) -> Option<&str> {
    let secret = value.trim();
    secret
        .strip_prefix("hsmp_")
        .is_some_and(|hex| hex.len() == 64 && hex.bytes().all(|byte| byte.is_ascii_hexdigit()))
        .then_some(secret)
}

#[derive(Deserialize)]
struct EnrollmentRequestBody {
    host_label: String,
}

async fn post_enrollment_request(
    State(st): State<ConsoleState>,
    Path(company_id): Path<Uuid>,
    headers: HeaderMap,
    Json(body): Json<EnrollmentRequestBody>,
) -> Result<(StatusCode, Json<Value>), (StatusCode, Json<Value>)> {
    require_executor(&headers, company_id)?;
    let host_label = bounded_label(&body.host_label).ok_or_else(|| {
        api_error(
            StatusCode::BAD_REQUEST,
            "host_label must be 1-128 printable characters",
        )
    })?;
    let Some(pool) = st.company_db.as_ref() else {
        return Err(no_db());
    };
    let device_code = mint_principal_token();
    let user_code = new_user_code();
    let mut tx = company_os_core::database::begin_tenant_transaction(pool, company_id)
        .await
        .map_err(|error| enrollment_db_error("request begin", error))?;
    let row = sqlx::query(
        "SELECT enrollment_id,expires_at,superseded FROM company_outbox_worker_enrollment_request($1,$2,$3,$4,$5)",
    )
    .bind(company_id)
    .bind(hash_principal_token(&device_code))
    .bind(&user_code)
    .bind(host_label)
    .bind(ENROLLMENT_TTL_MINUTES)
    .fetch_one(&mut *tx)
    .await
    .map_err(|error| enrollment_db_error("request", error))?;
    let enrollment_id = row.get::<Uuid, _>("enrollment_id");
    let expires_at = row.get::<String, _>("expires_at");
    sqlx::query(
        "INSERT INTO governance_events(company_id,actor,action,subject_type,subject_id,payload,origin) VALUES($1,'beads-outbox-executor','beads_outbox_worker_enrollment_requested','outbox_worker_enrollment',$2,$3,'system')",
    )
    .bind(company_id)
    .bind(enrollment_id.to_string())
    .bind(sqlx::types::Json(json!({
        "user_code": user_code,
        "host_label": host_label,
        "expires_at": expires_at,
        "superseded": row.get::<i64, _>("superseded"),
    })))
    .execute(&mut *tx)
    .await
    .map_err(|error| enrollment_db_error("request receipt", error))?;
    tx.commit()
        .await
        .map_err(|error| enrollment_db_error("request commit", error))?;
    Ok((
        StatusCode::CREATED,
        Json(json!({
            "schema": "company_os.beads_outbox_worker_enrollment.v1",
            "company_id": company_id,
            "enrollment_id": enrollment_id,
            "user_code": user_code,
            "device_code": device_code,
            "expires_at": expires_at,
            "interval_seconds": POLL_INTERVAL_SECONDS,
            "approve_path": APPROVE_PATH,
        })),
    ))
}

#[derive(Deserialize)]
struct EnrollmentRedeemBody {
    device_code: String,
}

async fn post_enrollment_redeem(
    State(st): State<ConsoleState>,
    Path(company_id): Path<Uuid>,
    headers: HeaderMap,
    Json(body): Json<EnrollmentRedeemBody>,
) -> Result<(StatusCode, Json<Value>), (StatusCode, Json<Value>)> {
    require_executor(&headers, company_id)?;
    let device_code = minted_secret(&body.device_code)
        .ok_or_else(|| api_error(StatusCode::BAD_REQUEST, "a device_code is required"))?;
    let Some(pool) = st.company_db.as_ref() else {
        return Err(no_db());
    };
    let access_token = mint_principal_token();
    let refresh_token = mint_principal_token();
    let mut tx = company_os_core::database::begin_tenant_transaction(pool, company_id)
        .await
        .map_err(|error| enrollment_db_error("redeem begin", error))?;
    let row = sqlx::query(
        "SELECT status,principal,agent_id,access_token_id,access_expires_at,refresh_expires_at FROM company_outbox_worker_enrollment_redeem($1,$2,$3,$4,$5,$6)",
    )
    .bind(company_id)
    .bind(hash_principal_token(device_code))
    .bind(hash_principal_token(&access_token))
    .bind(hash_principal_token(&refresh_token))
    .bind(ACCESS_MINUTES)
    .bind(REFRESH_DAYS)
    .fetch_one(&mut *tx)
    .await
    .map_err(|error| enrollment_db_error("redeem", error))?;
    let status = row.get::<String, _>("status");
    if status != "issued" {
        // An expired request is marked expired in this transaction.
        tx.commit()
            .await
            .map_err(|error| enrollment_db_error("redeem commit", error))?;
        let http_status = if status == "pending" {
            StatusCode::ACCEPTED
        } else {
            StatusCode::GONE
        };
        return Ok((
            http_status,
            Json(json!({
                "schema": "company_os.beads_outbox_worker_enrollment_redeem.v1",
                "status": status,
            })),
        ));
    }
    let principal = row.get::<String, _>("principal");
    let agent_id = row.get::<Uuid, _>("agent_id");
    sqlx::query(
        "INSERT INTO governance_events(company_id,actor,action,subject_type,subject_id,payload,origin) VALUES($1,$2,'beads_outbox_worker_enrolled','company_agent',$3,$4,'system')",
    )
    .bind(company_id)
    .bind(&principal)
    .bind(agent_id.to_string())
    .bind(sqlx::types::Json(json!({
        "principal": principal,
        "access_token_id": row.get::<Uuid, _>("access_token_id"),
        "refresh_expires_at": row.get::<String, _>("refresh_expires_at"),
    })))
    .execute(&mut *tx)
    .await
    .map_err(|error| enrollment_db_error("redeem receipt", error))?;
    tx.commit()
        .await
        .map_err(|error| enrollment_db_error("redeem commit", error))?;
    Ok((
        StatusCode::OK,
        Json(json!({
            "schema": "company_os.beads_outbox_worker_enrollment_redeem.v1",
            "status": "issued",
            "company_id": company_id,
            "principal": principal,
            "access_token": access_token,
            "access_expires_at": row.get::<String, _>("access_expires_at"),
            "refresh_token": refresh_token,
            "refresh_expires_at": row.get::<String, _>("refresh_expires_at"),
        })),
    ))
}

#[derive(Deserialize)]
struct WorkerRefreshBody {
    refresh_token: String,
}

async fn post_worker_refresh(
    State(st): State<ConsoleState>,
    Path(company_id): Path<Uuid>,
    headers: HeaderMap,
    Json(body): Json<WorkerRefreshBody>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    require_executor(&headers, company_id)?;
    let presented = minted_secret(&body.refresh_token)
        .ok_or_else(|| api_error(StatusCode::BAD_REQUEST, "a refresh_token is required"))?;
    let Some(pool) = st.company_db.as_ref() else {
        return Err(no_db());
    };
    let access_token = mint_principal_token();
    let refresh_token = mint_principal_token();
    let mut tx = company_os_core::database::begin_tenant_transaction(pool, company_id)
        .await
        .map_err(|error| enrollment_db_error("refresh begin", error))?;
    let row = sqlx::query(
        "SELECT principal,access_expires_at,refresh_expires_at FROM company_outbox_worker_refresh($1,$2,$3,$4,$5)",
    )
    .bind(company_id)
    .bind(hash_principal_token(presented))
    .bind(hash_principal_token(&access_token))
    .bind(hash_principal_token(&refresh_token))
    .bind(ACCESS_MINUTES)
    .fetch_one(&mut *tx)
    .await
    .map_err(|error| enrollment_db_error("refresh", error))?;
    tx.commit()
        .await
        .map_err(|error| enrollment_db_error("refresh commit", error))?;
    Ok(Json(json!({
        "schema": "company_os.beads_outbox_worker_refresh.v1",
        "company_id": company_id,
        "principal": row.get::<String, _>("principal"),
        "access_token": access_token,
        "access_expires_at": row.get::<String, _>("access_expires_at"),
        "refresh_token": refresh_token,
        "refresh_expires_at": row.get::<String, _>("refresh_expires_at"),
    })))
}

pub(super) fn router() -> Router<ConsoleState> {
    Router::new()
        .route(
            "/api/company/companies/:company_id/beads/outbox/enrollment/request",
            post(post_enrollment_request),
        )
        .route(
            "/api/company/companies/:company_id/beads/outbox/enrollment/redeem",
            post(post_enrollment_redeem),
        )
        .route(
            "/api/company/companies/:company_id/beads/outbox/enrollment/refresh",
            post(post_worker_refresh),
        )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_minted_secrets_reach_a_hash_lookup() {
        let minted = mint_principal_token();
        assert_eq!(minted_secret(&minted), Some(minted.as_str()));
        assert_eq!(
            minted_secret(&format!("  {minted}\n")),
            Some(minted.as_str())
        );
        assert_eq!(minted_secret("hsmp_short"), None);
        assert_eq!(minted_secret(&minted.replace("hsmp_", "hsmx_")), None);
        assert_eq!(minted_secret(""), None);
    }

    #[test]
    fn host_labels_are_bounded_and_printable() {
        assert_eq!(bounded_label("  mac-studio  "), Some("mac-studio"));
        assert_eq!(bounded_label(""), None);
        assert_eq!(bounded_label("host\nname"), None);
        assert_eq!(bounded_label(&"x".repeat(129)), None);
    }
}
