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
use base64::{
    engine::general_purpose::{STANDARD as BASE64, URL_SAFE_NO_PAD},
    Engine as _,
};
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
    membership_id: Uuid,
    device_id: Uuid,
    device_authorization_id: Option<Uuid>,
    signing_key: SigningKey,
    owner_id: Uuid,
    human_id: Uuid,
}

fn app(pool: &PgPool) -> Router {
    // Every test in this binary uses the same value, so concurrent tests agree.
    std::env::set_var("HSM_COMPANY_API_BEARER_TOKEN", TRANSPORT_TOKEN);
    // The host seals the authorization code and the credentials behind it.
    std::env::set_var(
        "HSM_COMPANY_CREDENTIALS_KEY",
        format!("base64:{}", BASE64.encode([0x44; 32])),
    );
    std::env::set_var("HSM_COMPANY_CREDENTIALS_KEY_ID", "cli-session-grants-test");
    console_router(ConsoleState::new(
        std::path::PathBuf::from("/tmp/hsm-human-cli-session-grants"),
        Some(pool.clone()),
    ))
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
        membership_id,
        device_id,
        device_authorization_id,
        signing_key,
        owner_id,
        human_id,
    }
}

/// A second authorized device for the same human and membership.
async fn second_device(pool: &PgPool, human: &Human) -> Human {
    let signing_key = SigningKey::from_bytes(&[12; 32]);
    let public_key = signing_key.verifying_key().to_bytes();
    let device_id: Uuid = sqlx::query_scalar(
        r#"INSERT INTO human_devices(human_identity_id,display_name,public_key_base64,key_thumbprint)
           VALUES($1,'CLI Laptop',$2,$3) RETURNING id"#,
    )
    .bind(human.human_id)
    .bind(BASE64.encode(public_key))
    .bind(sha256_hex(&public_key))
    .fetch_one(pool)
    .await
    .expect("second device");
    let device_authorization_id: Uuid = sqlx::query_scalar(
        r#"INSERT INTO company_device_authorizations
           (company_id,membership_id,device_id,approved_by_principal_kind,approved_by_principal_id,approval_source)
           VALUES($1,$2,$3,'company_agent',$4,'owner_approval') RETURNING id"#,
    )
    .bind(human.company_id)
    .bind(human.membership_id)
    .bind(device_id)
    .bind(human.owner_id)
    .fetch_one(pool)
    .await
    .expect("second device authorization");
    Human {
        company_id: human.company_id,
        membership_id: human.membership_id,
        device_id,
        device_authorization_id: Some(device_authorization_id),
        signing_key,
        owner_id: human.owner_id,
        human_id: human.human_id,
    }
}

/// One `companyos login`: the PKCE verifier stays with the CLI, its challenge
/// and the state travel through the browser.
struct Login {
    verifier: String,
    state: String,
}

impl Login {
    fn new() -> Self {
        let random = || format!("{}{}", Uuid::new_v4().simple(), Uuid::new_v4().simple());
        Self {
            verifier: random(),
            state: random(),
        }
    }

    fn code_challenge(&self) -> String {
        URL_SAFE_NO_PAD.encode(Sha256::digest(self.verifier.as_bytes()))
    }

    fn grant_body(&self, key: Uuid) -> Value {
        json!({
            "idempotencyKey": key,
            "exchange": {
                "kind": "browser",
                "code_challenge": self.code_challenge(),
                "state": self.state,
            },
        })
    }
}

/// The wire contract the Console broker signs: the proof body is the
/// length-prefixed key and exchange under `hsm.company_os.cli_grant.v3`. The
/// request carries no scope list.
fn signed_request(
    human: &Human,
    key: Uuid,
    login: &Login,
    timestamp: i64,
    nonce: Uuid,
) -> Request<Body> {
    let path = format!(
        "/api/company/companies/{}/human-access/cli-grants",
        human.company_id
    );
    let key_text = key.to_string();
    let code_challenge = login.code_challenge();
    let mut proof_body = String::from("hsm.company_os.cli_grant.v3");
    for field in [
        key_text.as_str(),
        "browser",
        "",
        &code_challenge,
        &login.state,
    ] {
        proof_body.push_str(&format!("\n{}:{field}", field.len()));
    }
    let canonical = format!(
        "hsm.company_os.device_request.v1\n{}\n{timestamp}\n{nonce}\nPOST\n{path}\n{}",
        human.device_id,
        sha256_hex(proof_body.as_bytes())
    );
    let signature = human.signing_key.sign(canonical.as_bytes());
    Request::builder()
        .method("POST")
        .uri(&path)
        .header("content-type", "application/json")
        .header("authorization", format!("Bearer {TRANSPORT_TOKEN}"))
        .header("x-hsm-device-id", human.device_id.to_string())
        .header("x-hsm-device-timestamp", timestamp.to_string())
        .header("x-hsm-device-nonce", nonce.to_string())
        .header(
            "x-hsm-device-signature",
            BASE64.encode(signature.to_bytes()),
        )
        .body(Body::from(login.grant_body(key).to_string()))
        .unwrap()
}

fn grant_request(human: &Human, key: Uuid, login: &Login) -> Request<Body> {
    signed_request(
        human,
        key,
        login,
        chrono::Utc::now().timestamp(),
        Uuid::new_v4(),
    )
}

fn fresh_request(human: &Human, key: Uuid) -> Request<Body> {
    grant_request(human, key, &Login::new())
}

/// What the CLI does with the code it gets back from the browser.
async fn redeem(app: &Router, grant: &Value, verifier: &str) -> (StatusCode, Value) {
    let request = Request::builder()
        .method("POST")
        .uri("/api/company/cli-auth/token-exchange")
        .header("content-type", "application/json")
        .header("authorization", format!("Bearer {TRANSPORT_TOKEN}"))
        .body(Body::from(
            json!({
                "grant_type": "authorization_code",
                "client_id": "companyos-cli",
                "code": grant["authorization_code"],
                "code_verifier": verifier,
            })
            .to_string(),
        ))
        .unwrap();
    send(app, request).await
}

/// Approve a login on `human`'s device and redeem it: the grant response and
/// the credentials the CLI ends up with.
async fn sign_in(app: &Router, human: &Human, key: Uuid) -> (Value, Value) {
    let login = Login::new();
    let (status, grant) = send(app, grant_request(human, key, &login)).await;
    assert_eq!(status, StatusCode::CREATED, "{grant}");
    let (status, credentials) = redeem(app, &grant, &login.verifier).await;
    assert_eq!(status, StatusCode::OK, "{credentials}");
    (grant, credentials)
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

fn cli_auth_request(path: &str, company_id: Uuid, refresh_token: &str) -> Request<Body> {
    Request::builder()
        .method("POST")
        .uri(path)
        .header("content-type", "application/json")
        .header("authorization", format!("Bearer {TRANSPORT_TOKEN}"))
        .body(Body::from(
            json!({ "company_id": company_id, "refresh_token": refresh_token }).to_string(),
        ))
        .unwrap()
}

async fn resolved_scope_count(pool: &PgPool, company_id: Uuid, actor: &str, scope: &str) -> i64 {
    sqlx::query_scalar("SELECT count(*) FROM company_active_delegation($1,$2,$3,false)")
        .bind(company_id)
        .bind(actor)
        .bind(scope)
        .fetch_one(pool)
        .await
        .unwrap()
}

async fn live_cli_workers(pool: &PgPool, company_id: Uuid) -> i64 {
    sqlx::query_scalar(
        "SELECT count(*) FROM company_agents WHERE company_id=$1 AND name LIKE 'companyos-cli-%' AND status='active'",
    )
    .bind(company_id)
    .fetch_one(pool)
    .await
    .unwrap()
}

fn assert_refusal(status: StatusCode, body: &Value, expected: StatusCode, code: &str) {
    assert_eq!(status, expected, "{body}");
    assert_eq!(body["code"], code, "{body}");
    assert!(
        ["access_token", "refresh_token", "authorization_code"]
            .iter()
            .all(|field| body.get(field).is_none()),
        "a refusal must carry no credentials: {body}"
    );
}

#[sqlx::test(migrations = "./migrations")]
async fn owner_device_issues_cli_session_after_legacy_owner_credential_lapsed(pool: PgPool) {
    let human = seed(&pool, "cli-grant-owner", "owner", true).await;
    let app = app(&pool);

    let login = Login::new();
    let (status, body) = send(&app, grant_request(&human, Uuid::new_v4(), &login)).await;
    assert_eq!(status, StatusCode::CREATED, "issuance refused: {body}");
    let principal = body["principal"].as_str().expect("principal");
    assert!(principal.starts_with(CLI_PREFIX), "{principal}");
    // The browser only ever sees a code, and the code is worth nothing without
    // the verifier that stayed in the CLI.
    assert!(
        body.get("access_token").is_none() && body.get("refresh_token").is_none(),
        "the browser response must carry no credentials: {body}"
    );
    let (status, stolen) = redeem(&app, &body, &Login::new().verifier).await;
    assert_refusal(status, &stolen, StatusCode::BAD_REQUEST, "invalid_grant");
    let (status, credentials) = redeem(&app, &body, &login.verifier).await;
    assert_eq!(status, StatusCode::OK, "redemption refused: {credentials}");
    assert_eq!(credentials["principal"], principal);
    let refresh_token = credentials["refresh_token"]
        .as_str()
        .expect("refresh token");
    let access_token = credentials["access_token"].as_str().expect("access token");
    // The contract is the scope set; the host's array order is not part of it.
    let mut granted: Vec<&str> = body["scopes"]
        .as_array()
        .expect("scopes array")
        .iter()
        .map(|scope| scope.as_str().expect("scope string"))
        .collect();
    granted.sort_unstable();
    assert_eq!(granted, CLI_SCOPES, "always exactly the fixed CLI scopes");
    assert_eq!(body["company_slug"], "cli-grant-owner");
    assert_eq!(body["replaced_sessions"], 0);

    for scope in CLI_SCOPES {
        assert_eq!(
            resolved_scope_count(&pool, human.company_id, principal, scope).await,
            1,
            "{scope}"
        );
    }
    assert_eq!(
        resolved_scope_count(&pool, human.company_id, principal, "company_os:policy").await,
        0
    );

    // The CLI lifecycle works on the human-rooted grant.
    let (status, session) = send(
        &app,
        cli_auth_request(
            "/api/company/cli-auth/session",
            human.company_id,
            refresh_token,
        ),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "session refused: {session}");
    assert_eq!(session["principal"], principal);
    let (status, refreshed) = send(
        &app,
        cli_auth_request(
            "/api/company/cli-auth/refresh",
            human.company_id,
            refresh_token,
        ),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "refresh refused: {refreshed}");

    // The returned receipt is the committed ledger row, attributed to the
    // human, and it carries no credential material.
    let receipt_id: Uuid = body["receipt_id"]
        .as_str()
        .expect("receipt id")
        .parse()
        .unwrap();
    let receipt: (String, String) = sqlx::query_as(
        "SELECT actor, payload::text FROM governance_events WHERE id=$1 AND action='human_cli_session_granted'",
    )
    .bind(receipt_id)
    .fetch_one(&pool)
    .await
    .expect("receipt row");
    assert_eq!(
        receipt.0,
        format!("human-membership:{}", human.membership_id)
    );
    let code = body["authorization_code"].as_str().expect("code");
    for secret in [access_token, refresh_token, code] {
        assert!(!receipt.1.contains(secret), "receipt leaked a credential");
    }
}

/// A pool whose every connection has assumed the runtime role, i.e. what the
/// served `hsm_console` actually runs as. The `sqlx::test` pool is a
/// superuser, which hides missing grants.
async fn runtime_role_pool(pool: &PgPool) -> PgPool {
    use sqlx::Executor as _;
    sqlx::postgres::PgPoolOptions::new()
        .max_connections(4)
        .after_connect(|conn, _| {
            Box::pin(async move {
                conn.execute("SET ROLE hsm_company_runtime").await?;
                Ok(())
            })
        })
        .connect_with((*pool.connect_options()).clone())
        .await
        .expect("runtime-role pool")
}

#[sqlx::test(migrations = "./migrations")]
async fn cli_grant_works_as_the_runtime_role(pool: PgPool) {
    let human = seed(&pool, "cli-grant-runtime-role", "owner", true).await;
    let app = app(&runtime_role_pool(&pool).await);

    let (status, body) = send(&app, fresh_request(&human, Uuid::new_v4())).await;
    assert_eq!(
        status,
        StatusCode::CREATED,
        "the runtime role must be able to issue a CLI grant: {body}"
    );
    assert!(body["authorization_code"].is_string(), "{body}");
}

#[sqlx::test(migrations = "./migrations")]
async fn member_role_gets_not_owner_admin(pool: PgPool) {
    let human = seed(&pool, "cli-grant-member", "member", true).await;
    let (status, body) = send(&app(&pool), fresh_request(&human, Uuid::new_v4())).await;
    assert_refusal(status, &body, StatusCode::FORBIDDEN, "not_owner_admin");
    assert_eq!(live_cli_workers(&pool, human.company_id).await, 0);
}

#[sqlx::test(migrations = "./migrations")]
async fn suspended_membership_with_active_device_gets_membership_inactive(pool: PgPool) {
    let human = seed(&pool, "cli-grant-suspended", "owner", true).await;
    sqlx::query("UPDATE company_human_memberships SET status='suspended' WHERE id=$1")
        .bind(human.membership_id)
        .execute(&pool)
        .await
        .unwrap();
    let (status, body) = send(&app(&pool), fresh_request(&human, Uuid::new_v4())).await;
    assert_refusal(status, &body, StatusCode::FORBIDDEN, "membership_inactive");
    assert_eq!(live_cli_workers(&pool, human.company_id).await, 0);
}

#[sqlx::test(migrations = "./migrations")]
async fn unauthorized_device_gets_device_not_authorized(pool: PgPool) {
    let human = seed(&pool, "cli-grant-no-device", "owner", false).await;
    let (status, body) = send(&app(&pool), fresh_request(&human, Uuid::new_v4())).await;
    assert_refusal(
        status,
        &body,
        StatusCode::FORBIDDEN,
        "device_not_authorized",
    );
    assert_eq!(live_cli_workers(&pool, human.company_id).await, 0);
}

#[sqlx::test(migrations = "./migrations")]
async fn any_client_scope_list_is_refused(pool: PgPool) {
    let human = seed(&pool, "cli-grant-scope", "owner", true).await;
    let (key, login) = (Uuid::new_v4(), Login::new());
    let mut request = grant_request(&human, key, &login);
    let mut scoped = login.grant_body(key);
    scoped["scopes"] = json!(CLI_SCOPES);
    *request.body_mut() = Body::from(scoped.to_string());
    let (status, body) = send(&app(&pool), request).await;
    assert_refusal(
        status,
        &body,
        StatusCode::BAD_REQUEST,
        "cli_scopes_not_accepted",
    );
    assert_eq!(live_cli_workers(&pool, human.company_id).await, 0);
}

#[sqlx::test(migrations = "./migrations")]
async fn a_second_grant_replaces_the_first_session(pool: PgPool) {
    let human = seed(&pool, "cli-grant-replace", "owner", true).await;
    let app = app(&pool);
    let (_, first) = sign_in(&app, &human, Uuid::new_v4()).await;
    let (grant, second) = sign_in(&app, &human, Uuid::new_v4()).await;
    assert_eq!(grant["replaced_sessions"], 1);
    assert_eq!(live_cli_workers(&pool, human.company_id).await, 1);

    let (status, _) = send(
        &app,
        cli_auth_request(
            "/api/company/cli-auth/refresh",
            human.company_id,
            first["refresh_token"].as_str().unwrap(),
        ),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::UNAUTHORIZED,
        "the replaced session must not refresh"
    );
    let (status, _) = send(
        &app,
        cli_auth_request(
            "/api/company/cli-auth/session",
            human.company_id,
            second["refresh_token"].as_str().unwrap(),
        ),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
}

#[sqlx::test(migrations = "./migrations")]
async fn same_idempotency_key_keeps_one_live_session_and_the_original_receipt(pool: PgPool) {
    let human = seed(&pool, "cli-grant-idempotent", "owner", true).await;
    let app = app(&pool);
    let key = Uuid::new_v4();
    let login = Login::new();
    let (status, first) = send(&app, grant_request(&human, key, &login)).await;
    assert_eq!(status, StatusCode::CREATED, "{first}");
    assert_eq!(first["replayed"], false);
    // A retry after a lost response gets the same answer back.
    let (status, replay) = send(&app, grant_request(&human, key, &login)).await;
    assert_eq!(status, StatusCode::CREATED, "{replay}");
    assert_eq!(replay["replayed"], true);
    for field in [
        "receipt_id",
        "principal",
        "session_id",
        "authorization_code",
    ] {
        assert_eq!(replay[field], first[field], "{field}");
    }
    // The key cannot be spent on a second login.
    let (status, body) = send(&app, fresh_request(&human, key)).await;
    assert_refusal(
        status,
        &body,
        StatusCode::CONFLICT,
        "idempotency_key_conflict",
    );
    assert_eq!(live_cli_workers(&pool, human.company_id).await, 1);
    let receipts: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM governance_events WHERE company_id=$1 AND action='human_cli_session_granted'",
    )
    .bind(human.company_id)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(receipts, 1, "one session, one receipt");
    let (status, credentials) = redeem(&app, &replay, &login.verifier).await;
    assert_eq!(status, StatusCode::OK, "{credentials}");
}

#[sqlx::test(migrations = "./migrations")]
async fn an_in_flight_idempotency_key_gets_conflict_retry(pool: PgPool) {
    let human = seed(&pool, "cli-grant-in-flight", "owner", true).await;
    let key = Uuid::new_v4();
    // Another request with this key holds its lock on a second connection.
    let mut in_flight = pool.begin().await.unwrap();
    sqlx::query("SELECT pg_advisory_xact_lock(hashtext($1), hashtext($2))")
        .bind(format!("hsm.human_cli_grant:{}", human.company_id))
        .bind(key.to_string())
        .execute(&mut *in_flight)
        .await
        .unwrap();
    let (status, body) = send(&app(&pool), fresh_request(&human, key)).await;
    assert_refusal(status, &body, StatusCode::CONFLICT, "conflict_retry");
    in_flight.rollback().await.unwrap();
    assert_eq!(live_cli_workers(&pool, human.company_id).await, 0);
}

#[sqlx::test(migrations = "./migrations")]
async fn a_key_reused_from_another_device_conflicts_without_touching_the_live_session(
    pool: PgPool,
) {
    let human = seed(&pool, "cli-grant-key-device", "owner", true).await;
    let laptop = second_device(&pool, &human).await;
    let app = app(&pool);
    let key = Uuid::new_v4();
    let (_, first) = sign_in(&app, &human, key).await;
    let (status, body) = send(&app, fresh_request(&laptop, key)).await;
    assert_refusal(
        status,
        &body,
        StatusCode::CONFLICT,
        "idempotency_key_conflict",
    );
    let (status, _) = send(
        &app,
        cli_auth_request(
            "/api/company/cli-auth/session",
            human.company_id,
            first["refresh_token"].as_str().unwrap(),
        ),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::OK,
        "the refused request must not revoke the live session"
    );
}

#[sqlx::test(migrations = "./migrations")]
async fn a_replayed_signed_request_never_reissues_credentials(pool: PgPool) {
    let human = seed(&pool, "cli-grant-nonce", "owner", true).await;
    let app = app(&pool);
    let key = Uuid::new_v4();
    let timestamp = chrono::Utc::now().timestamp();
    let nonce = Uuid::new_v4();
    let login = Login::new();
    let (first, _) = send(&app, signed_request(&human, key, &login, timestamp, nonce)).await;
    assert_eq!(first, StatusCode::CREATED);
    let (status, body) = send(&app, signed_request(&human, key, &login, timestamp, nonce)).await;
    assert_refusal(status, &body, StatusCode::CONFLICT, "device_proof_replayed");
    // A signature cannot be re-pointed at another idempotency key or login.
    for other in [
        login.grant_body(Uuid::new_v4()),
        Login::new().grant_body(key),
    ] {
        let mut tampered = signed_request(&human, key, &login, timestamp, Uuid::new_v4());
        *tampered.body_mut() = Body::from(other.to_string());
        let (status, body) = send(&app, tampered).await;
        assert_eq!(status, StatusCode::UNAUTHORIZED, "{body}");
    }
    assert_eq!(live_cli_workers(&pool, human.company_id).await, 1);
}

#[sqlx::test(migrations = "./migrations")]
async fn a_database_failure_is_grant_failed_without_sql_text(pool: PgPool) {
    let human = seed(&pool, "cli-grant-failure", "owner", true).await;
    sqlx::query("DROP FUNCTION company_human_cli_session_issue(uuid,uuid,text,uuid,text,text)")
        .execute(&pool)
        .await
        .unwrap();
    let (status, body) = send(&app(&pool), fresh_request(&human, Uuid::new_v4())).await;
    assert_refusal(
        status,
        &body,
        StatusCode::INTERNAL_SERVER_ERROR,
        "grant_failed",
    );
    assert!(body["request_id"].is_string(), "{body}");
    let text = body.to_string();
    assert!(
        !text.contains("company_human_cli_session_issue") && !text.contains("function"),
        "{text}"
    );
}

#[sqlx::test(migrations = "./migrations")]
async fn lapsed_device_authorization_voids_the_issued_session(pool: PgPool) {
    let human = seed(&pool, "cli-grant-lapse", "owner", true).await;
    let app = app(&pool);
    let login = Login::new();
    let (status, body) = send(&app, grant_request(&human, Uuid::new_v4(), &login)).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let (status, credentials) = redeem(&app, &body, &login.verifier).await;
    assert_eq!(status, StatusCode::OK, "{credentials}");
    let principal = body["principal"].as_str().unwrap().to_owned();
    let refresh_token = credentials["refresh_token"].as_str().unwrap().to_owned();

    sqlx::query(
        "UPDATE company_device_authorizations SET status='revoked', revoked_at=clock_timestamp() WHERE id=$1",
    )
    .bind(human.device_authorization_id.unwrap())
    .execute(&pool)
    .await
    .unwrap();

    assert_eq!(
        resolved_scope_count(&pool, human.company_id, &principal, "company_os:tasks").await,
        0,
        "the resolver must re-check the human chain live"
    );
    let (status, _) = send(
        &app,
        cli_auth_request(
            "/api/company/cli-auth/refresh",
            human.company_id,
            &refresh_token,
        ),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::UNAUTHORIZED,
        "a lapsed session must not refresh"
    );
    let (status, late) = redeem(&app, &body, &login.verifier).await;
    assert_refusal(status, &late, StatusCode::BAD_REQUEST, "invalid_grant");
    assert_eq!(live_cli_workers(&pool, human.company_id).await, 0);
    let live_tokens: i64 = sqlx::query_scalar(
        r#"SELECT count(*) FROM company_principal_tokens token
             JOIN company_agents agent ON agent.id=token.principal_id
            WHERE agent.company_id=$1 AND agent.name=$2 AND token.status='active'"#,
    )
    .bind(human.company_id)
    .bind(&principal)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(live_tokens, 0);
}

#[sqlx::test(migrations = "./migrations")]
async fn a_human_still_cannot_root_a_grant_for_any_other_principal(pool: PgPool) {
    let human = seed(&pool, "cli-grant-other", "owner", true).await;
    let worker_id: Uuid = sqlx::query_scalar(
        "INSERT INTO company_agents(company_id,name,role,status) VALUES($1,'plain-worker','worker','active') RETURNING id",
    )
    .bind(human.company_id)
    .fetch_one(&pool)
    .await
    .unwrap();
    let grantor = format!("human-membership:{}", human.membership_id);

    // The general grant routine still refuses every human grantor.
    let refused = sqlx::query(
        "SELECT * FROM company_delegation_grant($1,$2,'plain-worker','company_os:tasks',1,'{}'::jsonb,'human_membership',$3,'company_agent',$4)",
    )
    .bind(human.company_id)
    .bind(&grantor)
    .bind(human.membership_id)
    .bind(worker_id)
    .execute(&pool)
    .await;
    assert!(refused.is_err(), "general grant accepted a human grantor");

    // The CHECK refuses a human root for any non-CLI scope.
    let non_cli_scope = sqlx::query(
        r#"INSERT INTO company_delegations
           (company_id,grantor,grantee,action_scope,expires_at,metadata,
            grantor_kind,grantor_id,grantee_kind,grantee_id)
           VALUES($1,$2,'plain-worker','company_os:policy',now()+interval '1 hour',
                  '{"grant_source":"human_cli_session"}','human_membership',$3,'company_agent',$4)"#,
    )
    .bind(human.company_id)
    .bind(&grantor)
    .bind(human.membership_id)
    .bind(worker_id)
    .execute(&pool)
    .await;
    assert!(
        non_cli_scope.is_err(),
        "CHECK accepted a non-CLI human root"
    );

    // A missing grant_source must not slip through as a NULL comparison.
    let no_source = sqlx::query(
        r#"INSERT INTO company_delegations
           (company_id,grantor,grantee,action_scope,expires_at,metadata,
            grantor_kind,grantor_id,grantee_kind,grantee_id)
           VALUES($1,$2,'plain-worker','company_os:tasks',now()+interval '1 hour',
                  '{}','human_membership',$3,'company_agent',$4)"#,
    )
    .bind(human.company_id)
    .bind(&grantor)
    .bind(human.membership_id)
    .bind(worker_id)
    .execute(&pool)
    .await;
    assert!(
        no_source.is_err(),
        "CHECK accepted a human root without grant_source"
    );

    // Even a correctly shaped human root is ignored unless its grantee is the
    // isolated CLI worker the issuance routine creates.
    sqlx::query(
        r#"INSERT INTO company_delegations
           (company_id,grantor,grantee,action_scope,expires_at,metadata,
            grantor_kind,grantor_id,grantee_kind,grantee_id)
           VALUES($1,$2,'plain-worker','company_os:tasks',now()+interval '1 hour',
                  jsonb_build_object('grant_source','human_cli_session',
                                     'device_authorization_id',$5::text),
                  'human_membership',$3,'company_agent',$4)"#,
    )
    .bind(human.company_id)
    .bind(&grantor)
    .bind(human.membership_id)
    .bind(worker_id)
    .bind(human.device_authorization_id.unwrap())
    .execute(&pool)
    .await
    .expect("superuser seed of a crafted human root");
    assert_eq!(
        resolved_scope_count(&pool, human.company_id, "plain-worker", "company_os:tasks").await,
        0
    );
}
