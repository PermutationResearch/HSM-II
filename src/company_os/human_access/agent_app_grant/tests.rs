use super::super::super::agent_app_auth::{self, ClientMetadata};
use super::super::{
    canonical_device_proof, BASE64, DEVICE_ID_HEADER, DEVICE_NONCE_HEADER, DEVICE_SIGNATURE_HEADER,
    DEVICE_TIME_HEADER,
};
use super::*;
use axum::{body::Body, http::Request, Router};
use base64::Engine as _;
use chrono::Utc;
use ed25519_dalek::{Signer, SigningKey};
use sha2::{Digest, Sha256};
use tower::ServiceExt;

const CLIENT_ID: &str = "https://agent.example/oauth/client.json";
const REDIRECT: &str = "http://127.0.0.1:33418/callback";
const RESOURCE: &str = "https://mcp.example.test/mcp";

struct Approver {
    company_id: Uuid,
    device_id: Uuid,
    signing_key: SigningKey,
    membership_id: Uuid,
}

async fn seed_approver(pool: &sqlx::PgPool, slug: &str, role: &str, key: u8) -> Approver {
    let company_id: Uuid =
        sqlx::query_scalar("INSERT INTO companies(slug,display_name) VALUES($1,$1) RETURNING id")
            .bind(slug)
            .fetch_one(pool)
            .await
            .unwrap();
    let human: Uuid = sqlx::query_scalar(
        "INSERT INTO human_identities(display_name) VALUES('Agent App Approver') RETURNING id",
    )
    .fetch_one(pool)
    .await
    .unwrap();
    let approver = Uuid::new_v4();
    let membership_id: Uuid = sqlx::query_scalar(
        r#"INSERT INTO company_human_memberships(
               company_id,human_identity_id,role,approved_by_principal_kind,approved_by_principal_id)
           VALUES($1,$2,$3,'company_agent',$4) RETURNING id"#,
    )
    .bind(company_id)
    .bind(human)
    .bind(role)
    .bind(approver)
    .fetch_one(pool)
    .await
    .unwrap();
    let signing_key = SigningKey::from_bytes(&[key; 32]);
    let public_key = signing_key.verifying_key().to_bytes();
    let device_id: Uuid = sqlx::query_scalar(
        r#"INSERT INTO human_devices(human_identity_id,display_name,public_key_base64,key_thumbprint)
           VALUES($1,'Agent App Desk',$2,$3) RETURNING id"#,
    )
    .bind(human)
    .bind(BASE64.encode(public_key))
    .bind(body_digest(&public_key))
    .fetch_one(pool)
    .await
    .unwrap();
    sqlx::query(
        r#"INSERT INTO company_device_authorizations(
               company_id,membership_id,device_id,approved_by_principal_kind,
               approved_by_principal_id,approval_source,expires_at)
           VALUES($1,$2,$3,'company_agent',$4,'owner_approval',clock_timestamp()+INTERVAL '30 days')"#,
    )
    .bind(company_id)
    .bind(membership_id)
    .bind(device_id)
    .bind(approver)
    .execute(pool)
    .await
    .unwrap();
    Approver {
        company_id,
        device_id,
        signing_key,
        membership_id,
    }
}

fn grant_request(
    approver: &Approver,
    key: Uuid,
    scopes: &[&str],
    redirect_uri: &str,
    challenge: &str,
) -> Request<Body> {
    let scopes: Vec<String> = scopes.iter().map(|scope| scope.to_string()).collect();
    let normalized = normalize_scopes(&scopes).unwrap_or_default();
    let proof = agent_app_grant_proof_body(
        &key.to_string(),
        CLIENT_ID,
        redirect_uri,
        RESOURCE,
        &normalized,
        challenge,
    );
    let path = format!(
        "/api/company/companies/{}/human-access/agent-app-grants",
        approver.company_id
    );
    let timestamp = Utc::now().timestamp();
    let nonce = Uuid::new_v4();
    let canonical = canonical_device_proof(
        approver.device_id,
        timestamp,
        nonce,
        "POST",
        &path,
        &body_digest(proof.as_bytes()),
    );
    let signature = approver.signing_key.sign(canonical.as_bytes());
    Request::builder()
        .method("POST")
        .uri(path)
        .header("content-type", "application/json")
        .header(DEVICE_ID_HEADER, approver.device_id.to_string())
        .header(DEVICE_TIME_HEADER, timestamp.to_string())
        .header(DEVICE_NONCE_HEADER, nonce.to_string())
        .header(DEVICE_SIGNATURE_HEADER, BASE64.encode(signature.to_bytes()))
        .body(Body::from(
            json!({
                "idempotencyKey": key,
                "client_id": CLIENT_ID,
                "redirect_uri": redirect_uri,
                "resource": RESOURCE,
                "scopes": scopes,
                "code_challenge": challenge,
                "code_challenge_method": "S256",
            })
            .to_string(),
        ))
        .unwrap()
}

fn post(path: &str, body: Value) -> Request<Body> {
    Request::builder()
        .method("POST")
        .uri(path)
        .header("content-type", "application/json")
        .body(Body::from(body.to_string()))
        .unwrap()
}

async fn call(app: &Router, request: Request<Body>) -> (StatusCode, Value) {
    let response = app.clone().oneshot(request).await.unwrap();
    let status = response.status();
    let bytes = axum::body::to_bytes(response.into_body(), 64 * 1024)
        .await
        .unwrap();
    (
        status,
        serde_json::from_slice(&bytes).unwrap_or(Value::Null),
    )
}

fn app(pool: &sqlx::PgPool) -> Router {
    agent_app_auth::seed_client_metadata_for_tests(ClientMetadata {
        client_id: CLIENT_ID.to_string(),
        client_name: "Example Agent".to_string(),
        client_uri: None,
        logo_uri: None,
        redirect_uris: vec![REDIRECT.to_string()],
    });
    let state = ConsoleState::new("/tmp/agent-app-grant-test".into(), Some(pool.clone()));
    super::super::router()
        .merge(agent_app_auth::router())
        .with_state(state)
}

struct CredentialEnvironment(Vec<(&'static str, Option<String>)>);

impl CredentialEnvironment {
    fn set() -> Self {
        let values = [
            // 32 bytes of 0x55. A 64-character hex string is valid base64
            // for 48 bytes, which the key decoder rejects.
            (
                "HSM_COMPANY_CREDENTIALS_KEY",
                "base64:VVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVU=",
            ),
            ("HSM_COMPANY_CREDENTIALS_KEY_ID", "agent-app-grant-test"),
        ];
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

impl Drop for CredentialEnvironment {
    fn drop(&mut self) {
        for (name, value) in &self.0 {
            match value {
                Some(value) => std::env::set_var(name, value),
                None => std::env::remove_var(name),
            }
        }
    }
}

fn challenge_for(verifier: &str) -> String {
    base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(Sha256::digest(verifier.as_bytes()))
}

async fn introspect(app: &Router, company_id: Uuid, token: &str, resource: &str) -> Value {
    call(
        app,
        post(
            "/api/company/agent-app-auth/introspect",
            json!({ "company_id": company_id, "token": token, "resource": resource }),
        ),
    )
    .await
    .1
}

fn exchange(code: &str, verifier: &str, resource: &str) -> Request<Body> {
    post(
        "/api/company/agent-app-auth/token",
        json!({
            "grant_type": "authorization_code",
            "client_id": CLIENT_ID,
            "code": code,
            "code_verifier": verifier,
            "redirect_uri": REDIRECT,
            "resource": resource,
        }),
    )
}

fn refresh_request(token: &str) -> Request<Body> {
    post(
        "/api/company/agent-app-auth/token",
        json!({
            "grant_type": "refresh_token",
            "client_id": CLIENT_ID,
            "refresh_token": token,
            "resource": RESOURCE,
        }),
    )
}

#[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
async fn consented_agent_app_exchanges_code_introspects_for_its_resource_and_rotates_refresh(
    pool: sqlx::PgPool,
) {
    let _lock = super::super::super::credential_env_lock().await;
    let _env = CredentialEnvironment::set();
    let approver = seed_approver(&pool, "agent-app-flow", "owner", 21).await;
    let app = app(&pool);
    let verifier = "a".repeat(43);
    let (status, granted) = call(
        &app,
        grant_request(
            &approver,
            Uuid::new_v4(),
            &["company_os:tasks", "company_os:customers"],
            REDIRECT,
            &challenge_for(&verifier),
        ),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "consent refused: {granted}");
    assert!(
        granted.get("access_token").is_none(),
        "consent never returns tokens"
    );
    let code = granted["authorization_code"].as_str().unwrap().to_string();

    let (status, wrong_verifier) = call(&app, exchange(&code, &"b".repeat(43), RESOURCE)).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(wrong_verifier["error"], "invalid_grant");
    let (status, wrong_resource) = call(
        &app,
        exchange(&code, &verifier, "https://other.example/mcp"),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(wrong_resource["error"], "invalid_target");

    let (status, tokens) = call(&app, exchange(&code, &verifier, RESOURCE)).await;
    assert_eq!(status, StatusCode::OK, "code exchange failed: {tokens}");
    assert_eq!(tokens["token_type"], "Bearer");
    assert_eq!(tokens["scope"], "company_os:customers company_os:tasks");
    assert!(tokens["expires_in"].as_i64().unwrap() > 3000);
    let access = tokens["access_token"].as_str().unwrap().to_string();
    let refresh = tokens["refresh_token"].as_str().unwrap().to_string();
    assert!(refresh.starts_with("hsmar_"));
    assert!(
        access.starts_with("hsmaa_"),
        "agent-app access tokens are refusable by prefix"
    );

    let active = introspect(&app, approver.company_id, &access, RESOURCE).await;
    assert_eq!(active["active"], true, "{active}");
    assert_eq!(active["client_id"], CLIENT_ID);
    assert_eq!(active["aud"], RESOURCE);
    assert_eq!(
        active["act"],
        format!("human-membership:{}", approver.membership_id)
    );
    assert_eq!(
        introspect(
            &app,
            approver.company_id,
            &access,
            "https://other.example/mcp"
        )
        .await["active"],
        false,
        "a token is only active for the resource it was issued to"
    );
    let raw_refresh = refresh.splitn(3, '_').nth(2).unwrap().to_string();
    assert_eq!(
        introspect(&app, approver.company_id, &raw_refresh, RESOURCE).await["active"],
        false,
        "a refresh token is never an access token"
    );

    let (status, rotated) = call(&app, refresh_request(&refresh)).await;
    assert_eq!(status, StatusCode::OK, "refresh failed: {rotated}");
    let new_access = rotated["access_token"].as_str().unwrap().to_string();
    assert_ne!(new_access, access);
    assert!(
        new_access.starts_with("hsmaa_"),
        "rotation keeps the prefix"
    );
    assert_eq!(
        introspect(&app, approver.company_id, &access, RESOURCE).await["active"],
        false,
        "refresh retires the previous access token"
    );
    assert_eq!(
        introspect(&app, approver.company_id, &new_access, RESOURCE).await["active"],
        true
    );
    let (status, reused) = call(&app, refresh_request(&refresh)).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(
        reused["error"], "invalid_grant",
        "a rotated refresh token is spent"
    );

    let (status, replay) = call(&app, exchange(&code, &verifier, RESOURCE)).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(replay["error"], "invalid_grant");
    assert_eq!(
        introspect(&app, approver.company_id, &new_access, RESOURCE).await["active"],
        false,
        "a replayed code revokes the session it minted"
    );
}

/// A pool whose every connection has assumed the runtime role, i.e. what the
/// served `hsm_console` actually runs as. The `sqlx::test` pool is a
/// superuser, which hides missing grants.
async fn runtime_role_pool(pool: &sqlx::PgPool) -> sqlx::PgPool {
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

#[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
async fn consent_works_as_the_runtime_role(pool: sqlx::PgPool) {
    let _lock = super::super::super::credential_env_lock().await;
    let _env = CredentialEnvironment::set();
    let approver = seed_approver(&pool, "agent-app-runtime-role", "owner", 24).await;
    let app = app(&runtime_role_pool(&pool).await);
    let (status, granted) = call(
        &app,
        grant_request(
            &approver,
            Uuid::new_v4(),
            &["company_os:tasks"],
            REDIRECT,
            &challenge_for(&"c".repeat(43)),
        ),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::CREATED,
        "the runtime role must be able to grant an agent app: {granted}"
    );
    assert!(granted["authorization_code"].is_string(), "{granted}");
}

#[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
async fn consent_refuses_members_unregistered_redirects_and_unavailable_scopes(pool: sqlx::PgPool) {
    let _lock = super::super::super::credential_env_lock().await;
    let _env = CredentialEnvironment::set();
    let challenge = challenge_for(&"c".repeat(43));
    let member = seed_approver(&pool, "agent-app-member", "member", 22).await;
    let app = app(&pool);
    let (status, refused) = call(
        &app,
        grant_request(
            &member,
            Uuid::new_v4(),
            &["company_os:tasks"],
            REDIRECT,
            &challenge,
        ),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    assert_eq!(refused["code"], "not_owner_admin");

    let owner = seed_approver(&pool, "agent-app-owner", "owner", 23).await;
    let (status, refused) = call(
        &app,
        grant_request(
            &owner,
            Uuid::new_v4(),
            &["company_os:tasks"],
            "http://127.0.0.1:9/elsewhere",
            &challenge,
        ),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(refused["code"], "invalid_redirect_uri");

    let (status, refused) = call(
        &app,
        grant_request(
            &owner,
            Uuid::new_v4(),
            &["company_os:policy"],
            REDIRECT,
            &challenge,
        ),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(refused["code"], "invalid_scope");
    let sessions: i64 =
        sqlx::query_scalar("SELECT count(*) FROM company_agents WHERE adapter_type='agent-app'")
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(sessions, 0, "no refused consent creates a session");
}
