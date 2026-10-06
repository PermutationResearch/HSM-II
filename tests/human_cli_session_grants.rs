//! Human-owned Company OS CLI sessions (`POST .../human-access/cli-grants`).
//!
//! These drive the served `console_router` against a migrated database, so the
//! device-signature check, the database CHECK, the issuance routine, the scope
//! resolver, the CLI refresh lifecycle, and the lapse cascade are all the real
//! gates rather than stand-ins.

use axum::{
    body::Body,
    http::{Request, StatusCode},
    Router,
};
use base64::{engine::general_purpose::STANDARD as BASE64, Engine as _};
use ed25519_dalek::{Signer, SigningKey};
use hyper_stigmergy::{
    company_os::work_package_governance::hash_principal_token,
    console::{console_router, ConsoleState},
};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use sqlx::PgPool;
use tower::ServiceExt;
use uuid::Uuid;

const TRANSPORT_TOKEN: &str = "human-cli-session-grants-transport-token";
const CLI_PREFIX: &str = "companyos-cli-";
const CLI_SCOPES: [&str; 7] = [
    "company_os:connectors",
    "company_os:customers",
    "company_os:memory",
    "company_os:tasks",
    "company_os:tools",
    "company_os:validation",
    "company_os:workspace_files",
];

struct Human {
    company_id: Uuid,
    device_id: Uuid,
    device_authorization_id: Option<Uuid>,
    signing_key: SigningKey,
}

fn app(pool: &PgPool) -> Router {
    // Every test in this binary uses the same value, so concurrent tests agree.
    std::env::set_var("HSM_COMPANY_API_BEARER_TOKEN", TRANSPORT_TOKEN);
    let state = ConsoleState::new(
        std::path::PathBuf::from("/tmp/hsm-human-cli-session-grants"),
        Some(pool.clone()),
    );
    console_router(state)
}

fn sha256_hex(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
}

/// Seed a company whose only owner/admin credential has lapsed (the state that
/// strands the legacy CLI path), plus one human with a registered device.
async fn seed(pool: &PgPool, slug: &str, role: &str, authorize_device: bool) -> Human {
    let company_id: Uuid =
        sqlx::query_scalar("INSERT INTO companies(slug,display_name) VALUES($1,$1) RETURNING id")
            .bind(slug)
            .fetch_one(pool)
            .await
            .expect("company");
    let owner_id: Uuid = sqlx::query_scalar(
        "INSERT INTO company_agents(company_id,name,role,status) VALUES($1,'owner','owner','active') RETURNING id",
    )
    .bind(company_id)
    .fetch_one(pool)
    .await
    .expect("owner agent");
    sqlx::query(
        r#"INSERT INTO company_principal_tokens
           (company_id,principal,token_hash,created_by,principal_kind,principal_id,expires_at)
           VALUES($1,'owner',$2,'owner','company_agent',$3,now()-interval '1 day')"#,
    )
    .bind(company_id)
    .bind(hash_principal_token(&format!("hsmp_lapsed_owner_{slug}")))
    .bind(owner_id)
    .execute(pool)
    .await
    .expect("lapsed owner token");
    let human_id: Uuid = sqlx::query_scalar(
        "INSERT INTO human_identities(display_name) VALUES('CLI Human') RETURNING id",
    )
    .fetch_one(pool)
    .await
    .expect("human");
    let membership_id: Uuid = sqlx::query_scalar(
        r#"INSERT INTO company_human_memberships
           (company_id,human_identity_id,role,approved_by_principal_kind,approved_by_principal_id)
           VALUES($1,$2,$3,'company_agent',$4) RETURNING id"#,
    )
    .bind(company_id)
    .bind(human_id)
    .bind(role)
    .bind(owner_id)
    .fetch_one(pool)
    .await
    .expect("membership");
    let signing_key = SigningKey::from_bytes(&[11; 32]);
    let public_key = signing_key.verifying_key().to_bytes();
    let device_id: Uuid = sqlx::query_scalar(
        r#"INSERT INTO human_devices(human_identity_id,display_name,public_key_base64,key_thumbprint)
           VALUES($1,'CLI Desk',$2,$3) RETURNING id"#,
    )
    .bind(human_id)
    .bind(BASE64.encode(public_key))
    .bind(sha256_hex(&public_key))
    .fetch_one(pool)
    .await
    .expect("device");
    let device_authorization_id = if authorize_device {
        Some(
            sqlx::query_scalar(
                r#"INSERT INTO company_device_authorizations
                   (company_id,membership_id,device_id,approved_by_principal_kind,approved_by_principal_id,approval_source)
                   VALUES($1,$2,$3,'company_agent',$4,'owner_approval') RETURNING id"#,
            )
            .bind(company_id)
            .bind(membership_id)
            .bind(device_id)
            .bind(owner_id)
            .fetch_one(pool)
            .await
            .expect("device authorization"),
        )
    } else {
        None
    };
    Human {
        company_id,
        device_id,
        device_authorization_id,
        signing_key,
    }
}

fn signed_approval(human: &Human, key: Uuid, kind: &str, value: &str) -> Request<Body> {
    let path = format!(
        "/api/company/companies/{}/human-access/cli-grants",
        human.company_id
    );
    let key_text = key.to_string();
    let proof = format!(
        "hsm.company_os.cli_grant.v3\n{}:{key_text}\n{}:{kind}\n{}:{value}",
        key_text.len(),
        kind.len(),
        value.len()
    );
    let timestamp = chrono::Utc::now().timestamp();
    let nonce = Uuid::new_v4();
    let canonical = format!(
        "hsm.company_os.device_request.v1\n{}\n{timestamp}\n{nonce}\nPOST\n{path}\n{}",
        human.device_id,
        sha256_hex(proof.as_bytes())
    );
    let signature = human.signing_key.sign(canonical.as_bytes());
    let field = if kind == "device" {
        "userCode"
    } else {
        "codeChallenge"
    };
    let mut payload = json!({"idempotencyKey":key});
    payload[field] = json!(value);
    Request::builder()
        .method("POST")
        .uri(path)
        .header("content-type", "application/json")
        .header("authorization", format!("Bearer {TRANSPORT_TOKEN}"))
        .header("x-hsm-device-id", human.device_id.to_string())
        .header("x-hsm-device-timestamp", timestamp.to_string())
        .header("x-hsm-device-nonce", nonce.to_string())
        .header(
            "x-hsm-device-signature",
            BASE64.encode(signature.to_bytes()),
        )
        .body(Body::from(payload.to_string()))
        .unwrap()
}

fn api_post(path: &str, body: Value) -> Request<Body> {
    Request::builder()
        .method("POST")
        .uri(path)
        .header("content-type", "application/json")
        .header("authorization", format!("Bearer {TRANSPORT_TOKEN}"))
        .body(Body::from(body.to_string()))
        .unwrap()
}

async fn send(app: &Router, request: Request<Body>) -> (StatusCode, Value) {
    let response = app.clone().oneshot(request).await.unwrap();
    let status = response.status();
    let bytes = axum::body::to_bytes(response.into_body(), 256 * 1024)
        .await
        .unwrap();
    (
        status,
        serde_json::from_slice(&bytes).unwrap_or(Value::Null),
    )
}

async fn live_cli_workers(pool: &PgPool, company_id: Uuid) -> i64 {
    sqlx::query_scalar("SELECT count(*) FROM company_agents WHERE company_id=$1 AND adapter_type='companyos-cli' AND status='active'")
        .bind(company_id).fetch_one(pool).await.unwrap()
}

#[sqlx::test(migrations = "./migrations")]
async fn loopback_approval_mints_nothing_until_one_time_pkce_redemption(pool: PgPool) {
    let human = seed(&pool, "cli-intent-loopback", "owner", true).await;
    let app = app(&pool);
    let verifier = "v".repeat(43);
    let challenge = base64::engine::general_purpose::URL_SAFE_NO_PAD
        .encode(Sha256::digest(verifier.as_bytes()));
    let key = Uuid::new_v4();
    let (status, approval) = send(&app, signed_approval(&human, key, "loopback", &challenge)).await;
    assert_eq!(status, StatusCode::CREATED, "{approval}");
    assert!(approval["receipt_id"].is_string());
    assert!(approval.get("access_token").is_none() && approval.get("refresh_token").is_none());
    assert_eq!(live_cli_workers(&pool, human.company_id).await, 0);
    let count: i64 = sqlx::query_scalar("SELECT count(*) FROM company_principal_tokens WHERE company_id=$1 AND principal LIKE 'companyos-cli-%'")
        .bind(human.company_id).fetch_one(&pool).await.unwrap();
    assert_eq!(count, 0, "approval issued a credential before redemption");

    let code = approval["code"].as_str().unwrap();
    let redeem = |verifier: &str| {
        api_post(
            "/api/company/cli-auth/token",
            json!({
                "client_id":"companyos-cli","grant_type":"authorization_code","code":code,"code_verifier":verifier
            }),
        )
    };
    let (status, bad) = send(&app, redeem(&"x".repeat(43))).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{bad}");
    assert_eq!(bad["error"], "invalid_grant");
    assert_eq!(live_cli_workers(&pool, human.company_id).await, 0);
    let (status, grant) = send(&app, redeem(&verifier)).await;
    assert_eq!(status, StatusCode::OK, "{grant}");
    assert_eq!(grant["company_id"], human.company_id.to_string());
    assert!(grant["principal"].as_str().unwrap().starts_with(CLI_PREFIX));
    let access = grant["access_token"].as_str().unwrap();
    let refresh = grant["refresh_token"].as_str().unwrap();
    assert_eq!(live_cli_workers(&pool, human.company_id).await, 1);
    let (status, replay) = send(&app, redeem(&verifier)).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{replay}");
    assert_eq!(replay["error"], "invalid_grant");
    let receipt: String = sqlx::query_scalar("SELECT payload::text FROM governance_events WHERE id=$1 AND action='human_cli_session_granted'")
        .bind(grant["receipt_id"].as_str().unwrap().parse::<Uuid>().unwrap())
        .fetch_one(&pool).await.unwrap();
    assert!(
        !receipt.contains(access) && !receipt.contains(refresh),
        "receipt leaked bearer material"
    );
}

#[sqlx::test(migrations = "./migrations")]
async fn device_code_persists_across_routers_and_retries_return_one_receipt(pool: PgPool) {
    let human = seed(&pool, "cli-intent-device", "admin", true).await;
    let app_one = app(&pool);
    let app_two = app(&pool);
    let (status, device) = send(
        &app_one,
        api_post(
            "/api/company/cli-auth/device",
            json!({
                "client_id":"companyos-cli","scopes":CLI_SCOPES
            }),
        ),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{device}");
    let user_code = device["user_code"].as_str().unwrap();
    let device_code = device["device_code"].as_str().unwrap();
    let (status, lookup) = send(
        &app_two,
        Request::builder()
            .uri(format!(
                "/api/company/cli-auth/device?user_code={user_code}"
            ))
            .header("authorization", format!("Bearer {TRANSPORT_TOKEN}"))
            .body(Body::empty())
            .unwrap(),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{lookup}");
    let key = Uuid::new_v4();
    let (status, approval) =
        send(&app_one, signed_approval(&human, key, "device", user_code)).await;
    assert_eq!(status, StatusCode::CREATED, "{approval}");
    let (status, retry) = send(&app_two, signed_approval(&human, key, "device", user_code)).await;
    assert_eq!(status, StatusCode::CREATED, "{retry}");
    assert_eq!(retry["receipt_id"], approval["receipt_id"]);
    assert_eq!(live_cli_workers(&pool, human.company_id).await, 0);
    let request = || {
        api_post(
            "/api/company/cli-auth/token",
            json!({
                "client_id":"companyos-cli","grant_type":"urn:ietf:params:oauth:grant-type:device_code","device_code":device_code
            }),
        )
    };
    let (status, grant) = send(&app_two, request()).await;
    assert_eq!(status, StatusCode::OK, "{grant}");
    let (status, replay) = send(&app_one, request()).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{replay}");
    assert_eq!(replay["error"], "invalid_grant");
}

#[sqlx::test(migrations = "./migrations")]
async fn member_cannot_approve_and_revocation_before_redeem_prevents_issue(pool: PgPool) {
    let member = seed(&pool, "cli-intent-member", "member", true).await;
    let app = app(&pool);
    let verifier = "v".repeat(43);
    let challenge = base64::engine::general_purpose::URL_SAFE_NO_PAD
        .encode(Sha256::digest(verifier.as_bytes()));
    let (status, refused) = send(
        &app,
        signed_approval(&member, Uuid::new_v4(), "loopback", &challenge),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{refused}");
    assert_eq!(refused["code"], "not_owner_admin");
    assert_eq!(live_cli_workers(&pool, member.company_id).await, 0);

    let owner = seed(&pool, "cli-intent-revoke", "owner", true).await;
    let (status, approval) = send(
        &app,
        signed_approval(&owner, Uuid::new_v4(), "loopback", &challenge),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{approval}");
    sqlx::query("UPDATE company_device_authorizations SET status='revoked',revoked_at=clock_timestamp() WHERE id=$1")
        .bind(owner.device_authorization_id.unwrap()).execute(&pool).await.unwrap();
    let code = approval["code"].as_str().unwrap();
    let (status, refused) = send(&app, api_post("/api/company/cli-auth/token",json!({
        "client_id":"companyos-cli","grant_type":"authorization_code","code":code,"code_verifier":verifier
    }))).await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{refused}");
    assert_eq!(live_cli_workers(&pool, owner.company_id).await, 0);
}

#[sqlx::test(migrations = "./migrations")]
async fn runtime_lane_cannot_call_human_cli_issuer(pool: PgPool) {
    let allowed: bool = sqlx::query_scalar("SELECT has_function_privilege('hsm_company_runtime','public.company_human_cli_session_issue(uuid,uuid,text,uuid,text,text)','EXECUTE')")
        .fetch_one(&pool).await.unwrap();
    assert!(
        !allowed,
        "runtime lane can mint human-rooted CLI sessions directly"
    );
}
