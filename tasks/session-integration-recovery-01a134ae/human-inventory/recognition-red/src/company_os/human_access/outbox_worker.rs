//! Beads outbox worker enrollment: the human half (hsm-r1bi).
//!
//! A device-authorized owner/admin lists the pending enrollment requests the
//! host's outbox worker opened and approves the one whose code the worker
//! printed. Approval creates the worker's own delegation-free identity; the
//! worker then collects its credentials on the executor lane
//! (`bead_outbox::enrollment`). No secret passes through a person.

use axum::{
    extract::{Path, State},
    http::{HeaderMap, StatusCode},
    Json,
};
use serde::Deserialize;
use serde_json::{json, Value};
use sqlx::{Postgres, Row, Transaction};
use uuid::Uuid;

use crate::console::ConsoleState;

use super::{
    body_digest, canonical_proof_body, db_err, error, no_db, verify_company,
    verify_device_request_tx,
};

fn approve_proof_body(enrollment_id: Uuid, user_code: &str) -> String {
    canonical_proof_body(
        "hsm.company_os.outbox_worker_approve.v1",
        &[&enrollment_id.to_string(), user_code],
    )
}

/// The signed-in device's live authorization for this company, required to be
/// owner/admin. A plain read: since 20261003020000 the runtime role holds no
/// UPDATE on memberships or device authorizations, so `FOR UPDATE` here is a
/// permission error. The approval itself is re-verified under row locks by the
/// SECURITY DEFINER `company_outbox_worker_enrollment_approve`.
async fn owner_admin_authorization_tx(
    tx: &mut Transaction<'_, Postgres>,
    company_id: Uuid,
    device_id: Uuid,
    human_identity_id: Uuid,
) -> Result<Uuid, (StatusCode, Json<Value>)> {
    let authorization = sqlx::query(
        r#"SELECT device_authorization.id, membership.role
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
    .bind(device_id)
    .bind(human_identity_id)
    .fetch_optional(&mut **tx)
    .await
    .map_err(|db| db_err("outbox worker enrollment authorization", db))?
    .ok_or_else(|| {
        error(
            StatusCode::FORBIDDEN,
            "device_not_authorized",
            "Request access to use this company on this device",
        )
    })?;
    if !matches!(
        authorization.get::<String, _>("role").as_str(),
        "owner" | "admin"
    ) {
        return Err(error(
            StatusCode::FORBIDDEN,
            "not_owner_admin",
            "Only a company owner or administrator can enroll the Beads outbox worker",
        ));
    }
    sqlx::query("SELECT company_set_tenant_context($1)")
        .bind(company_id)
        .execute(&mut **tx)
        .await
        .map_err(|db| db_err("outbox worker enrollment tenant context", db))?;
    Ok(authorization.get::<Uuid, _>("id"))
}

pub(super) async fn list_outbox_worker_enrollments(
    State(st): State<ConsoleState>,
    Path(company_id): Path<Uuid>,
    headers: HeaderMap,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let Some(ref pool) = st.company_db else {
        return Err(no_db());
    };
    verify_company(pool, company_id).await?;
    let path =
        format!("/api/company/companies/{company_id}/human-access/outbox-worker-enrollments");
    let mut tx = pool
        .begin()
        .await
        .map_err(|db| db_err("outbox worker enrollment list begin", db))?;
    let device =
        verify_device_request_tx(&mut tx, &headers, "GET", &path, &body_digest(b"")).await?;
    owner_admin_authorization_tx(
        &mut tx,
        company_id,
        device.device_id,
        device.human_identity_id,
    )
    .await?;
    let pending = sqlx::query(
        r#"SELECT id,user_code,host_label,requested_at::text AS requested_at,expires_at::text AS expires_at
             FROM company_outbox_worker_enrollments
            WHERE company_id=$1 AND status='pending' AND expires_at>clock_timestamp()
            ORDER BY requested_at DESC LIMIT 5"#,
    )
    .bind(company_id)
    .fetch_all(&mut *tx)
    .await
    .map_err(|db| db_err("outbox worker enrollment list", db))?
    .into_iter()
    .map(|row| {
        json!({
            "enrollment_id": row.get::<Uuid, _>("id"),
            "user_code": row.get::<String, _>("user_code"),
            "host_label": row.get::<String, _>("host_label"),
            "requested_at": row.get::<String, _>("requested_at"),
            "expires_at": row.get::<String, _>("expires_at"),
        })
    })
    .collect::<Vec<_>>();
    let worker = sqlx::query(
        r#"SELECT name,adapter_config->>'host_label' AS host_label,
                  adapter_config->>'approved_by' AS approved_by,created_at::text AS approved_at
             FROM company_agents
            WHERE company_id=$1 AND adapter_type='beads-outbox-worker' AND status='active'
            ORDER BY created_at DESC LIMIT 1"#,
    )
    .bind(company_id)
    .fetch_optional(&mut *tx)
    .await
    .map_err(|db| db_err("outbox worker lookup", db))?
    .map(|row| {
        json!({
            "principal": row.get::<String, _>("name"),
            "host_label": row.get::<Option<String>, _>("host_label"),
            "approved_by": row.get::<Option<String>, _>("approved_by"),
            "approved_at": row.get::<String, _>("approved_at"),
        })
    });
    // The device proof consumed a nonce; commit it.
    tx.commit()
        .await
        .map_err(|db| db_err("outbox worker enrollment list commit", db))?;
    Ok(Json(json!({
        "schema": "company_os.beads_outbox_worker_enrollments.v1",
        "company_id": company_id,
        "pending": pending,
        "worker": worker,
    })))
}

#[derive(Deserialize)]
struct ApproveBody {
    enrollment_id: Uuid,
    user_code: String,
}

fn approve_error(db: sqlx::Error) -> (StatusCode, Json<Value>) {
    match db
        .as_database_error()
        .and_then(|database| database.code())
        .as_deref()
    {
        Some("42501") => error(
            StatusCode::FORBIDDEN,
            "not_owner_admin",
            "Only a company owner or administrator can enroll the Beads outbox worker",
        ),
        Some("P0002") => error(
            StatusCode::CONFLICT,
            "enrollment_not_pending",
            "That enrollment request is no longer waiting; restart the outbox worker for a new code",
        ),
        Some("22023") => error(
            StatusCode::BAD_REQUEST,
            "enrollment_code_mismatch",
            "That code does not match the enrollment request",
        ),
        _ => db_err("outbox worker enrollment approve", db),
    }
}

pub(super) async fn approve_outbox_worker_enrollment(
    State(st): State<ConsoleState>,
    Path(company_id): Path<Uuid>,
    headers: HeaderMap,
    raw_body: axum::body::Bytes,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let Some(ref pool) = st.company_db else {
        return Err(no_db());
    };
    let body: ApproveBody = serde_json::from_slice(&raw_body).map_err(|_| {
        error(
            StatusCode::BAD_REQUEST,
            "invalid_request",
            "A JSON body with enrollment_id and user_code is required",
        )
    })?;
    let user_code =
        crate::company_os::cli_auth::normalize_user_code(&body.user_code).ok_or_else(|| {
            error(
                StatusCode::BAD_REQUEST,
                "enrollment_code_mismatch",
                "That code does not match the enrollment request",
            )
        })?;
    verify_company(pool, company_id).await?;
    let path = format!(
        "/api/company/companies/{company_id}/human-access/outbox-worker-enrollments/approve"
    );
    let proof_body = approve_proof_body(body.enrollment_id, &user_code);
    let mut tx = pool
        .begin()
        .await
        .map_err(|db| db_err("outbox worker enrollment approve begin", db))?;
    let device = verify_device_request_tx(
        &mut tx,
        &headers,
        "POST",
        &path,
        &body_digest(proof_body.as_bytes()),
    )
    .await?;
    let authorization_id = owner_admin_authorization_tx(
        &mut tx,
        company_id,
        device.device_id,
        device.human_identity_id,
    )
    .await?;
    let approved = sqlx::query(
        "SELECT approver,agent_id,principal,replaced_workers FROM company_outbox_worker_enrollment_approve($1,$2,$3,$4)",
    )
    .bind(company_id)
    .bind(authorization_id)
    .bind(body.enrollment_id)
    .bind(&user_code)
    .fetch_one(&mut *tx)
    .await
    .map_err(approve_error)?;
    let approver = approved.get::<String, _>("approver");
    let agent_id = approved.get::<Uuid, _>("agent_id");
    let principal = approved.get::<String, _>("principal");
    let replaced_workers = approved.get::<i64, _>("replaced_workers");
    sqlx::query(
        "INSERT INTO governance_events(company_id,actor,action,subject_type,subject_id,payload,origin) VALUES($1,$2,'beads_outbox_worker_enrollment_approved','company_agent',$3,$4,'system')",
    )
    .bind(company_id)
    .bind(&approver)
    .bind(agent_id.to_string())
    .bind(sqlx::types::Json(json!({
        "enrollment_id": body.enrollment_id,
        "device_id": device.device_id,
        "human_identity_id": device.human_identity_id,
        "device_authorization_id": authorization_id,
        "principal": principal,
        "replaced_workers": replaced_workers,
    })))
    .execute(&mut *tx)
    .await
    .map_err(|db| db_err("outbox worker enrollment receipt", db))?;
    tx.commit()
        .await
        .map_err(|db| db_err("outbox worker enrollment approve commit", db))?;
    Ok(Json(json!({
        "ok": true,
        "company_id": company_id,
        "enrollment_id": body.enrollment_id,
        "principal": principal,
        "approved_by": approver,
        "replaced_workers": replaced_workers,
    })))
}
