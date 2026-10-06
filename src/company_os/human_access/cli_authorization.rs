//! Durable CLI authorization codes. The signed human approval records intent;
//! only a locked, one-time redemption creates the worker and its credentials.

use super::*;
use axum::extract::Query;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use rand::RngCore;
use std::collections::HashMap;

const CLI_SCOPES: [&str; 7] = [
    "company_os:tasks",
    "company_os:memory",
    "company_os:customers",
    "company_os:connectors",
    "company_os:tools",
    "company_os:workspace_files",
    "company_os:validation",
];
const CLIENT_ID: &str = "companyos-cli";
const DEVICE_GRANT: &str = "urn:ietf:params:oauth:grant-type:device_code";

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct DeviceCodeBody {
    client_id: String,
    scopes: Vec<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub(super) struct ApprovalBody {
    idempotency_key: Uuid,
    user_code: Option<String>,
    code_challenge: Option<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct RedeemBody {
    client_id: String,
    grant_type: String,
    code: Option<String>,
    code_verifier: Option<String>,
    device_code: Option<String>,
}

fn opaque() -> String {
    let mut bytes = [0u8; 32];
    rand::thread_rng().fill_bytes(&mut bytes);
    URL_SAFE_NO_PAD.encode(bytes)
}

fn user_code() -> String {
    const ALPHABET: &[u8] = b"ABCDEFGHJKLMNPQRSTUVWXYZ23456789";
    let mut bytes = [0u8; 8];
    rand::thread_rng().fill_bytes(&mut bytes);
    let chars: String = bytes
        .iter()
        .map(|byte| ALPHABET[(*byte as usize) % ALPHABET.len()] as char)
        .collect();
    format!("{}-{}", &chars[..4], &chars[4..])
}

fn fixed_scopes(scopes: &[String]) -> bool {
    scopes.len() == CLI_SCOPES.len()
        && CLI_SCOPES
            .iter()
            .all(|scope| scopes.iter().filter(|s| s.as_str() == *scope).count() == 1)
}

fn exchange_pool(st: &ConsoleState) -> Result<&sqlx::PgPool, (StatusCode, Json<Value>)> {
    st.company_db_human_exchange.as_ref().ok_or_else(|| {
        error(
            StatusCode::SERVICE_UNAVAILABLE,
            "cli_auth_unavailable",
            "CLI authorization is not available on this Company OS host",
        )
    })
}

fn oauth_error(status: StatusCode, code: &'static str) -> (StatusCode, Json<Value>) {
    (status, Json(json!({"error":code,"code":code})))
}

fn approval_insert_error(db: sqlx::Error) -> (StatusCode, Json<Value>) {
    if db.as_database_error().and_then(|e| e.code()).as_deref() == Some("23505") {
        return error(
            StatusCode::CONFLICT,
            "idempotency_key_conflict",
            "This CLI authorization request was already recorded",
        );
    }
    cli_grant_failed("approval insert", db)
}

pub(super) async fn create_device_code(
    State(st): State<ConsoleState>,
    Json(body): Json<DeviceCodeBody>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    if body.client_id != CLIENT_ID || !fixed_scopes(&body.scopes) {
        return Err(error(
            StatusCode::BAD_REQUEST,
            "invalid_request",
            "The fixed Company OS CLI scopes are required",
        ));
    }
    let pool = exchange_pool(&st)?;
    let mut tx = pool
        .begin()
        .await
        .map_err(|db| cli_grant_failed("device code begin", db))?;
    // The cap bounds outstanding public work across all Console processes.
    sqlx::query("SELECT pg_advisory_xact_lock(hashtext('hsm.cli_device_code_capacity'))")
        .execute(&mut *tx)
        .await
        .map_err(|db| cli_grant_failed("device code capacity lock", db))?;
    sqlx::query("DELETE FROM company_cli_authorization_intents WHERE expires_at<clock_timestamp()-interval '1 day'")
        .execute(&mut *tx).await.map_err(|db| cli_grant_failed("device code cleanup", db))?;
    let active: i64 = sqlx::query_scalar("SELECT count(*) FROM company_cli_authorization_intents WHERE expires_at>clock_timestamp() AND status<>'consumed'")
        .fetch_one(&mut *tx).await.map_err(|db| cli_grant_failed("device code capacity", db))?;
    if active >= 10_000 {
        return Err(error(
            StatusCode::SERVICE_UNAVAILABLE,
            "cli_auth_capacity",
            "CLI authorization is temporarily full",
        ));
    }
    let code = opaque();
    let user = user_code();
    sqlx::query("INSERT INTO company_cli_authorization_intents(kind,code_hash,user_code_hash,expires_at) VALUES('device',$1,$2,clock_timestamp()+interval '10 minutes')")
        .bind(body_digest(code.as_bytes())).bind(body_digest(user.as_bytes()))
        .execute(&mut *tx).await.map_err(|db| cli_grant_failed("device code insert", db))?;
    tx.commit()
        .await
        .map_err(|db| cli_grant_failed("device code commit", db))?;
    Ok(Json(
        json!({"device_code":code,"user_code":user,"expires_in":600,"interval":5}),
    ))
}

pub(super) async fn device_code_scopes(
    State(st): State<ConsoleState>,
    Query(query): Query<HashMap<String, String>>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let user = query
        .get("user_code")
        .map(|s| s.to_ascii_uppercase())
        .unwrap_or_default();
    if user.len() != 9 || user.as_bytes()[4] != b'-' {
        return Err(error(
            StatusCode::NOT_FOUND,
            "device_code_invalid",
            "Device code is invalid or expired",
        ));
    }
    let pool = exchange_pool(&st)?;
    let found: Option<i64> = sqlx::query_scalar("SELECT 1::bigint FROM company_cli_authorization_intents WHERE user_code_hash=$1 AND kind='device' AND status='pending' AND expires_at>clock_timestamp()")
        .bind(body_digest(user.as_bytes())).fetch_optional(pool).await
        .map_err(|db| cli_grant_failed("device code lookup", db))?;
    if found.is_none() {
        return Err(error(
            StatusCode::NOT_FOUND,
            "device_code_invalid",
            "Device code is invalid or expired",
        ));
    }
    Ok(Json(json!({"scopes":CLI_SCOPES})))
}

pub(super) async fn approve_cli_grant(
    State(st): State<ConsoleState>,
    Path(company_id): Path<Uuid>,
    headers: HeaderMap,
    raw_body: axum::body::Bytes,
) -> Result<(StatusCode, Json<Value>), (StatusCode, Json<Value>)> {
    let body: ApprovalBody = serde_json::from_slice(&raw_body).map_err(|_| {
        error(
            StatusCode::BAD_REQUEST,
            "invalid_request",
            "A CLI authorization request is required",
        )
    })?;
    let (kind, proof_value) = match (&body.user_code, &body.code_challenge) {
        (Some(user), None) if user.len() == 9 && user.as_bytes()[4] == b'-' => {
            ("device", user.to_ascii_uppercase())
        }
        (None, Some(challenge))
            if challenge.len() == 43
                && challenge
                    .bytes()
                    .all(|c| c.is_ascii_alphanumeric() || c == b'_' || c == b'-') =>
        {
            ("loopback", challenge.clone())
        }
        _ => {
            return Err(error(
                StatusCode::BAD_REQUEST,
                "invalid_request",
                "Choose one valid CLI authorization method",
            ))
        }
    };
    let pool = exchange_pool(&st)?;
    let runtime = st.company_db.as_ref().ok_or_else(no_db)?;
    verify_company(runtime, company_id).await?;
    let path = format!("/api/company/companies/{company_id}/human-access/cli-grants");
    let key = body.idempotency_key.to_string();
    let proof = canonical_proof_body("hsm.company_os.cli_grant.v3", &[&key, kind, &proof_value]);
    let mut tx = pool
        .begin()
        .await
        .map_err(|db| cli_grant_failed("approval begin", db))?;
    let device = verify_device_request_tx(
        &mut tx,
        &headers,
        "POST",
        &path,
        &body_digest(proof.as_bytes()),
    )
    .await?;
    // Both approval retries and redemption lock the intent before touching
    // company authority. Keep that order to avoid an auth-row/intent deadlock.
    let device_intent = if kind == "device" {
        Some(sqlx::query("SELECT id,status,company_id,device_authorization_id,idempotency_key,receipt_id FROM company_cli_authorization_intents WHERE user_code_hash=$1 AND kind='device' AND expires_at>clock_timestamp() FOR UPDATE")
            .bind(body_digest(proof_value.as_bytes()))
            .fetch_optional(&mut *tx).await.map_err(|db| cli_grant_failed("device approval lookup", db))?
            .ok_or_else(|| error(StatusCode::GONE, "device_code_expired", "Device code is invalid or expired"))?)
    } else {
        None
    };
    let authorization = sqlx::query(
        "SELECT a.id,m.role FROM company_device_authorizations a JOIN company_human_memberships m ON m.id=a.membership_id AND m.company_id=a.company_id JOIN human_identities h ON h.id=m.human_identity_id WHERE a.company_id=$1 AND a.device_id=$2 AND m.human_identity_id=$3 AND a.status='active' AND (a.expires_at IS NULL OR a.expires_at>clock_timestamp()) AND m.status='active' AND h.status='active' FOR SHARE OF a,m,h"
    ).bind(company_id).bind(device.device_id).bind(device.human_identity_id)
        .fetch_optional(&mut *tx).await.map_err(|db| cli_grant_failed("approval authorization", db))?
        .ok_or_else(|| error(StatusCode::FORBIDDEN, "device_not_authorized", "This device is not authorized for the company"))?;
    let role = authorization.get::<String, _>("role");
    if role != "owner" && role != "admin" {
        return Err(error(
            StatusCode::FORBIDDEN,
            "not_owner_admin",
            "Only an owner or administrator can authorize the CLI",
        ));
    }
    let authorization_id = authorization.get::<Uuid, _>("id");
    sqlx::query("SELECT company_set_tenant_context($1)")
        .bind(company_id)
        .execute(&mut *tx)
        .await
        .map_err(|db| cli_grant_failed("approval tenant", db))?;
    let intent_id = if kind == "device" {
        let pending = device_intent.expect("device intent was locked above");
        let id = pending.get::<Uuid, _>("id");
        let status = pending.get::<String, _>("status");
        if status == "consumed" {
            return Err(error(
                StatusCode::CONFLICT,
                "authorization_already_redeemed",
                "This device authorization was already redeemed",
            ));
        }
        if status == "approved" {
            if pending.get::<Option<Uuid>, _>("company_id") != Some(company_id)
                || pending.get::<Option<Uuid>, _>("device_authorization_id")
                    != Some(authorization_id)
                || pending.get::<Option<Uuid>, _>("idempotency_key") != Some(body.idempotency_key)
            {
                return Err(error(
                    StatusCode::CONFLICT,
                    "idempotency_key_conflict",
                    "This device code was approved by a different request",
                ));
            }
            let receipt = pending.get::<Uuid, _>("receipt_id");
            (id, receipt, None)
        } else {
            let receipt = record_approval(
                &mut tx,
                company_id,
                &device,
                authorization_id,
                id,
                body.idempotency_key,
            )
            .await?;
            sqlx::query("UPDATE company_cli_authorization_intents SET status='approved',company_id=$2,device_authorization_id=$3,idempotency_key=$4,approved_at=clock_timestamp(),receipt_id=$5 WHERE id=$1")
            .bind(id).bind(company_id).bind(authorization_id).bind(body.idempotency_key).bind(receipt)
            .execute(&mut *tx).await.map_err(approval_insert_error)?;
            (id, receipt, None)
        }
    } else {
        let code = opaque();
        let id = Uuid::new_v4();
        let receipt = record_approval(
            &mut tx,
            company_id,
            &device,
            authorization_id,
            id,
            body.idempotency_key,
        )
        .await?;
        sqlx::query("INSERT INTO company_cli_authorization_intents(id,kind,code_hash,code_challenge,status,company_id,device_authorization_id,idempotency_key,receipt_id,expires_at,approved_at) VALUES($1,'loopback',$2,$3,'approved',$4,$5,$6,$7,clock_timestamp()+interval '5 minutes',clock_timestamp())")
            .bind(id).bind(body_digest(code.as_bytes())).bind(&proof_value).bind(company_id)
            .bind(authorization_id).bind(body.idempotency_key).bind(receipt)
            .execute(&mut *tx).await.map_err(approval_insert_error)?;
        (id, receipt, Some(code))
    };
    let (_, receipt, code) = intent_id;
    tx.commit()
        .await
        .map_err(|db| cli_grant_failed("approval commit", db))?;
    let slug: String = sqlx::query_scalar("SELECT slug FROM companies WHERE id=$1")
        .bind(company_id)
        .fetch_one(runtime)
        .await
        .map_err(|db| cli_grant_failed("company slug", db))?;
    let mut response = json!({"receipt_id":receipt,"company_id":company_id,"company_slug":slug,"scopes":CLI_SCOPES});
    if let Some(code) = code {
        response["code"] = json!(code);
    }
    Ok((StatusCode::CREATED, Json(response)))
}

async fn record_approval(
    tx: &mut Transaction<'_, Postgres>,
    company_id: Uuid,
    device: &DevicePrincipal,
    authorization_id: Uuid,
    intent_id: Uuid,
    idempotency_key: Uuid,
) -> Result<Uuid, (StatusCode, Json<Value>)> {
    let receipt: Uuid = sqlx::query_scalar("INSERT INTO governance_events(company_id,actor,action,subject_type,subject_id,payload,origin) VALUES($1,$2,'human_cli_authorization_approved','cli_authorization_intent',$3,$4,'system') RETURNING id")
        .bind(company_id).bind(format!("human-identity:{}",device.human_identity_id))
        .bind(intent_id.to_string()).bind(sqlx::types::Json(json!({"device_id":device.device_id,"device_authorization_id":authorization_id,"idempotency_key":idempotency_key})))
        .fetch_one(&mut **tx).await.map_err(|db| cli_grant_failed("approval receipt", db))?;
    Ok(receipt)
}

pub(super) async fn redeem_cli_code(
    State(st): State<ConsoleState>,
    Json(body): Json<RedeemBody>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    if body.client_id != CLIENT_ID {
        return Err(oauth_error(StatusCode::BAD_REQUEST, "invalid_client"));
    }
    let (kind, code) = match body.grant_type.as_str() {
        "authorization_code" if body.device_code.is_none() && body.code_verifier.is_some() => {
            ("loopback", body.code.as_deref())
        }
        DEVICE_GRANT if body.code.is_none() && body.code_verifier.is_none() => {
            ("device", body.device_code.as_deref())
        }
        _ => return Err(oauth_error(StatusCode::BAD_REQUEST, "invalid_request")),
    };
    let code = code
        .filter(|s| s.len() >= 32 && s.len() <= 128)
        .ok_or_else(|| oauth_error(StatusCode::BAD_REQUEST, "invalid_grant"))?;
    let pool = exchange_pool(&st)?;
    let mut tx = pool
        .begin()
        .await
        .map_err(|db| cli_grant_failed("redeem begin", db))?;
    let intent = sqlx::query("SELECT id,status,company_id,device_authorization_id,idempotency_key,code_challenge,next_poll_at,poll_count FROM company_cli_authorization_intents WHERE code_hash=$1 AND kind=$2 AND expires_at>clock_timestamp() FOR UPDATE")
        .bind(body_digest(code.as_bytes())).bind(kind).fetch_optional(&mut *tx).await
        .map_err(|db| cli_grant_failed("redeem lookup", db))?
        .ok_or_else(|| oauth_error(StatusCode::BAD_REQUEST,"invalid_grant"))?;
    let id = intent.get::<Uuid, _>("id");
    let status = intent.get::<String, _>("status");
    if status == "pending" && kind == "device" {
        let next = intent.get::<chrono::DateTime<Utc>, _>("next_poll_at");
        if Utc::now() < next {
            return Err(oauth_error(StatusCode::TOO_MANY_REQUESTS, "slow_down"));
        }
        sqlx::query("UPDATE company_cli_authorization_intents SET next_poll_at=clock_timestamp()+interval '5 seconds',poll_count=poll_count+1 WHERE id=$1")
            .bind(id).execute(&mut *tx).await.map_err(|db| cli_grant_failed("poll update", db))?;
        tx.commit()
            .await
            .map_err(|db| cli_grant_failed("poll commit", db))?;
        return Err(oauth_error(
            StatusCode::from_u16(428).expect("status"),
            "authorization_pending",
        ));
    }
    if status != "approved" {
        return Err(oauth_error(StatusCode::BAD_REQUEST, "invalid_grant"));
    }
    if kind == "loopback" {
        let verifier = body.code_verifier.as_deref().unwrap_or_default();
        if !(43..=128).contains(&verifier.len())
            || !verifier
                .bytes()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'-' | b'_' | b'.' | b'~'))
        {
            return Err(oauth_error(StatusCode::BAD_REQUEST, "invalid_grant"));
        }
        let challenge = URL_SAFE_NO_PAD.encode(Sha256::digest(verifier.as_bytes()));
        if intent.get::<Option<String>, _>("code_challenge").as_deref() != Some(challenge.as_str())
        {
            return Err(oauth_error(StatusCode::BAD_REQUEST, "invalid_grant"));
        }
    }
    let company_id = intent.get::<Uuid, _>("company_id");
    let authorization_id = intent.get::<Uuid, _>("device_authorization_id");
    let idempotency_key = intent.get::<Uuid, _>("idempotency_key");
    sqlx::query("SELECT company_set_tenant_context($1)")
        .bind(company_id)
        .execute(&mut *tx)
        .await
        .map_err(|db| cli_grant_failed("redeem tenant", db))?;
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
        .bind(idempotency_key)
        .bind(hash_principal_token(&access_token))
        .bind(hash_principal_token(&refresh_token))
        .fetch_one(&mut *tx)
        .await
        .map_err(cli_grant_issue_error)?;
    let agent_id = issued.get::<Uuid, _>("agent_id");
    sqlx::query("SELECT company_cli_refresh_mark_issued($1,$2,$3,$4)")
        .bind(company_id)
        .bind(agent_id)
        .bind(issued.get::<Uuid, _>("access_token_id"))
        .bind(issued.get::<Uuid, _>("refresh_token_id"))
        .execute(&mut *tx)
        .await
        .map_err(|db| cli_grant_failed("refresh credential classification", db))?;
    let grantor = issued.get::<String, _>("grantor");
    let scopes = issued.get::<Vec<String>, _>("scopes");
    let receipt_id: Uuid = sqlx::query_scalar("INSERT INTO governance_events(company_id,actor,action,subject_type,subject_id,payload,origin) VALUES($1,$2,'human_cli_session_granted','company_agent',$3,$4,'system') RETURNING id")
        .bind(company_id).bind(&grantor).bind(agent_id.to_string())
        .bind(sqlx::types::Json(json!({"authorization_intent_id":id,"device_authorization_id":authorization_id,"idempotency_key":idempotency_key,"access_token_id":issued.get::<Uuid,_>("access_token_id"),"refresh_token_id":issued.get::<Uuid,_>("refresh_token_id"),"replaced_sessions":issued.get::<i32,_>("replaced_sessions")})))
        .fetch_one(&mut *tx).await.map_err(|db| cli_grant_failed("redeem receipt", db))?;
    sqlx::query("UPDATE company_cli_authorization_intents SET status='consumed',consumed_at=clock_timestamp() WHERE id=$1")
        .bind(id).execute(&mut *tx).await.map_err(|db| cli_grant_failed("consume intent", db))?;
    tx.commit()
        .await
        .map_err(|db| cli_grant_failed("redeem commit", db))?;
    Ok(Json(
        json!({"token_type":"Bearer","expires_in":3600,"access_token":access_token,
        "refresh_token":refresh_token,"refresh_expires_at":issued.get::<Option<String>,_>("refresh_expires_at"),
        "session_id":agent_id,"company_id":company_id,"company_slug":issued.get::<String,_>("company_slug"),
        "principal":agent_name,"scopes":scopes,"receipt_id":receipt_id}),
    ))
}
