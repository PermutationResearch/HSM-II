//! Device-issued desktop agent principals
//! (`POST .../human-access/desktop-agent-exchange`).
//!
//! These drive the served `console_router` against a migrated database, so the
//! device-signature check, the mutation guard, the database CHECK, the issuance
//! routine, the scope resolver, and the lapse cascade are the real gates.

use axum::{
    body::Body,
    http::{Request, StatusCode},
    Router,
};
use base64::{engine::general_purpose::STANDARD as BASE64, Engine as _};
use ed25519_dalek::{Signer, SigningKey};
use hyper_stigmergy::company_os::host_model_binding::{
    HostModelBinding, HOST_MODEL_BINDING_META_KEY, SOURCE_ZERON_SELECTED,
};
use hyper_stigmergy::console::{console_router, ConsoleState};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use sqlx::PgPool;
use tower::ServiceExt;
use uuid::Uuid;

const TRANSPORT_TOKEN: &str = "human-desktop-agent-exchange-transport-token";
const DESKTOP_PREFIX: &str = "zeron-desktop-";
const DESKTOP_SCOPES: [&str; 2] = ["company_os:tasks", "company_os:assignments"];
const RUN_CAPABILITY_SIGNING_KEY: &str = "base64:MDEyMzQ1Njc4OWFiY2RlZjAxMjM0NTY3ODlhYmNkZWY=";

struct Human {
    company_id: Uuid,
    membership_id: Uuid,
    device_id: Uuid,
    device_authorization_id: Uuid,
    signing_key: SigningKey,
}

fn app(pool: &PgPool) -> Router {
    // Every test in this binary uses the same values, so concurrent tests agree.
    std::env::set_var("HSM_COMPANY_API_BEARER_TOKEN", TRANSPORT_TOKEN);
    // Admitting a run signs its run-capability grant.
    std::env::set_var("HSM_RUN_CAPABILITY_SIGNING_KEY", RUN_CAPABILITY_SIGNING_KEY);
    console_router(ConsoleState::new(
        std::path::PathBuf::from("/tmp/hsm-human-desktop-agent-exchange"),
        Some(pool.clone()),
    ))
}

fn sha256_hex(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
}

/// One company with a human-backed owner agent and one human whose device is
/// authorized for the company with the given membership role.
async fn seed(pool: &PgPool, slug: &str, role: &str) -> Human {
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
    let human_id: Uuid = sqlx::query_scalar(
        "INSERT INTO human_identities(display_name) VALUES('Desktop Human') RETURNING id",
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
    // One key per device: a key can be registered only once.
    let signing_key = SigningKey::from_bytes(&Sha256::digest(slug).into());
    let public_key = signing_key.verifying_key().to_bytes();
    let device_id: Uuid = sqlx::query_scalar(
        r#"INSERT INTO human_devices(human_identity_id,display_name,public_key_base64,key_thumbprint)
           VALUES($1,'Zeron Mac',$2,$3) RETURNING id"#,
    )
    .bind(human_id)
    .bind(BASE64.encode(public_key))
    .bind(sha256_hex(&public_key))
    .fetch_one(pool)
    .await
    .expect("device");
    let device_authorization_id: Uuid = sqlx::query_scalar(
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
    .expect("device authorization");
    Human {
        company_id,
        membership_id,
        device_id,
        device_authorization_id,
        signing_key,
    }
}

/// A device-signed POST with an empty body, the wire contract of both
/// `principal-exchange` and `desktop-agent-exchange`.
fn device_post(human: &Human, route: &str) -> Request<Body> {
    let path = format!(
        "/api/company/companies/{}/human-access/{route}",
        human.company_id
    );
    let timestamp = chrono::Utc::now().timestamp();
    let nonce = Uuid::new_v4();
    let canonical = format!(
        "hsm.company_os.device_request.v1\n{}\n{timestamp}\n{nonce}\nPOST\n{path}\n{}",
        human.device_id,
        sha256_hex(b"")
    );
    let signature = human.signing_key.sign(canonical.as_bytes());
    Request::builder()
        .method("POST")
        .uri(&path)
        .header("authorization", format!("Bearer {TRANSPORT_TOKEN}"))
        .header("x-hsm-device-id", human.device_id.to_string())
        .header("x-hsm-device-timestamp", timestamp.to_string())
        .header("x-hsm-device-nonce", nonce.to_string())
        .header(
            "x-hsm-device-signature",
            BASE64.encode(signature.to_bytes()),
        )
        .body(Body::empty())
        .unwrap()
}

/// The desktop's governed run admission: a principal token, its company
/// binding, an external run id, the Zeron-selected model binding a
/// `zeron-desktop` run must carry (`host_model_binding_required` otherwise),
/// and the exact workspace root governed admission requires.
fn admit_run(company_id: Uuid, principal_token: &str) -> Request<Body> {
    let external_run_id = format!("zeron-desktop:{}", Uuid::new_v4());
    let binding = HostModelBinding::host_selected(
        SOURCE_ZERON_SELECTED,
        "omp",
        "openrouter/stealth/ox-alpha",
        &external_run_id,
    )
    .expect("host model binding");
    Request::builder()
        .method("POST")
        .uri(format!("/api/company/companies/{company_id}/agent-runs"))
        .header("content-type", "application/json")
        .header("authorization", format!("Bearer {TRANSPORT_TOKEN}"))
        .header("x-hsm-principal-token", principal_token)
        .header("x-hsm-principal-company-id", company_id.to_string())
        .body(Body::from(
            json!({
                "external_run_id": external_run_id,
                "external_system": "zeron-desktop",
                "meta": {
                    "execution_mode": "worker",
                    "provider": "omp",
                    "model": "openrouter/stealth/ox-alpha",
                    "requested_workspace_roots": ["/workspace/project"],
                    HOST_MODEL_BINDING_META_KEY: binding,
                },
            })
            .to_string(),
        ))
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

async fn resolved_scope_count(pool: &PgPool, company_id: Uuid, actor: &str, scope: &str) -> i64 {
    sqlx::query_scalar("SELECT count(*) FROM company_active_delegation($1,$2,$3,false)")
        .bind(company_id)
        .bind(actor)
        .bind(scope)
        .fetch_one(pool)
        .await
        .unwrap()
}

/// Reason-coded refusal receipts the route left for this company.
async fn refusal_receipts(pool: &PgPool, company_id: Uuid, code: &str) -> i64 {
    sqlx::query_scalar(
        "SELECT count(*) FROM governance_events WHERE company_id=$1 AND action='human_desktop_agent_exchange_refused' AND payload->'detail'->>'code'=$2",
    )
    .bind(company_id)
    .bind(code)
    .fetch_one(pool)
    .await
    .unwrap()
}

async fn live_desktop_workers(pool: &PgPool, company_id: Uuid) -> i64 {
    sqlx::query_scalar(
        "SELECT count(*) FROM company_agents WHERE company_id=$1 AND adapter_type='zeron-desktop' AND status='active'",
    )
    .bind(company_id)
    .fetch_one(pool)
    .await
    .unwrap()
}

#[sqlx::test(migrations = "./migrations")]
async fn desktop_agent_admits_a_run_a_member_principal_cannot(pool: PgPool) {
    let human = seed(&pool, "desktop-agent-admits", "owner").await;
    let app = app(&pool);

    // A signed-in person changes company state as an owner or admin only
    // (migration 20261008020000), so a member's own token starts no run.
    let member = seed(&pool, "desktop-agent-admits-member", "member").await;
    let (status, exchanged) = send(&app, device_post(&member, "principal-exchange")).await;
    assert_eq!(
        status,
        StatusCode::OK,
        "human exchange refused: {exchanged}"
    );
    let member_token = exchanged["credential"].as_str().expect("human credential");
    let (status, refused) = send(&app, admit_run(member.company_id, member_token)).await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{refused}");
    assert_eq!(
        refused["code"], "human_owner_or_admin_required",
        "{refused}"
    );
    let member_runs: i64 =
        sqlx::query_scalar("SELECT count(*) FROM agent_runs WHERE company_id=$1")
            .bind(member.company_id)
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(member_runs, 0, "a refused admission must leave no run");

    let (status, desktop) = send(&app, device_post(&human, "desktop-agent-exchange")).await;
    assert_eq!(
        status,
        StatusCode::OK,
        "desktop exchange refused: {desktop}"
    );
    let principal = desktop["principal"].as_str().expect("principal");
    assert!(principal.starts_with(DESKTOP_PREFIX), "{principal}");
    assert_eq!(
        desktop["granted_by"],
        format!("human-membership:{}", human.membership_id)
    );
    assert_eq!(desktop["scopes"], json!(DESKTOP_SCOPES));
    let agent_token = desktop["credential"].as_str().expect("agent credential");

    let (status, run) = send(&app, admit_run(human.company_id, agent_token)).await;
    assert!(
        status.is_success(),
        "the desktop agent must admit a run: {status} {run}"
    );

    // Renewal reuses the device's one worker instead of minting another.
    let (status, renewed) = send(&app, device_post(&human, "desktop-agent-exchange")).await;
    assert_eq!(status, StatusCode::OK, "{renewed}");
    assert_eq!(renewed["principal"], principal);
    assert_ne!(renewed["credential"], desktop["credential"]);
    assert_eq!(live_desktop_workers(&pool, human.company_id).await, 1);
    let live_delegations: i64 = sqlx::query_scalar(
        r#"SELECT count(*) FROM company_delegations
            WHERE company_id=$1 AND grantee=$2 AND status='active'"#,
    )
    .bind(human.company_id)
    .bind(principal)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(
        live_delegations,
        DESKTOP_SCOPES.len() as i64,
        "renewal must reuse the one live delegation per scope"
    );

    // Least privilege: tasks, and assigning them (migration 20261013020100).
    for scope in DESKTOP_SCOPES {
        assert_eq!(
            resolved_scope_count(&pool, human.company_id, principal, scope).await,
            1,
            "{scope}"
        );
    }
    for scope in ["company_os:tools", "company_os:memory", "company_os:policy"] {
        assert_eq!(
            resolved_scope_count(&pool, human.company_id, principal, scope).await,
            0,
            "{scope}"
        );
    }

    // The receipt is attributed to the human and carries no credential.
    let receipt: String = sqlx::query_scalar(
        "SELECT payload::text FROM governance_events WHERE company_id=$1 AND action='human_desktop_agent_exchanged' AND actor=$2 ORDER BY created_at LIMIT 1",
    )
    .bind(human.company_id)
    .bind(format!("human-membership:{}", human.membership_id))
    .fetch_one(&pool)
    .await
    .expect("receipt");
    assert!(
        !receipt.contains(agent_token),
        "receipt leaked the credential"
    );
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
async fn desktop_exchange_works_as_the_runtime_role(pool: PgPool) {
    let human = seed(&pool, "desktop-agent-runtime-role", "owner").await;
    let app = app(&runtime_role_pool(&pool).await);

    let (status, desktop) = send(&app, device_post(&human, "desktop-agent-exchange")).await;
    assert_eq!(
        status,
        StatusCode::OK,
        "the runtime role must be able to exchange a desktop agent: {desktop}"
    );
    assert!(desktop["principal"]
        .as_str()
        .is_some_and(|principal| principal.starts_with(DESKTOP_PREFIX)));
}

#[sqlx::test(migrations = "./migrations")]
async fn desktop_exchange_leaves_the_terminal_cli_session_signed_in(pool: PgPool) {
    let human = seed(&pool, "desktop-agent-cli", "owner").await;
    let app = app(&pool);

    // A live terminal CLI session issued through the CLI grant routine.
    let cli_access = "hsmp_terminal_cli_access_token_for_desktop_test_0001";
    let cli_refresh = "hsmp_terminal_cli_refresh_token_for_desktop_test_0001";
    sqlx::query("SELECT company_set_tenant_context($1)")
        .bind(human.company_id)
        .execute(&pool)
        .await
        .unwrap();
    sqlx::query(
        "SELECT * FROM company_human_cli_session_issue($1,$2,'companyos-cli-0123456789abcdef0123',$3,$4,$5)",
    )
    .bind(human.company_id)
    .bind(human.device_authorization_id)
    .bind(Uuid::new_v4())
    .bind(sha256_hex(cli_access.as_bytes()))
    .bind(sha256_hex(cli_refresh.as_bytes()))
    .execute(&pool)
    .await
    .expect("terminal CLI session");

    let (status, body) = send(&app, device_post(&human, "desktop-agent-exchange")).await;
    assert_eq!(status, StatusCode::OK, "{body}");

    let live_cli: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM company_agents WHERE company_id=$1 AND adapter_type='companyos-cli' AND status='active'",
    )
    .bind(human.company_id)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(
        live_cli, 1,
        "a desktop exchange must not lapse the CLI session"
    );
    assert_eq!(
        resolved_scope_count(
            &pool,
            human.company_id,
            "companyos-cli-0123456789abcdef0123",
            "company_os:tools"
        )
        .await,
        1
    );
}

#[sqlx::test(migrations = "./migrations")]
async fn member_role_gets_not_owner_admin(pool: PgPool) {
    let human = seed(&pool, "desktop-agent-member", "member").await;
    let (status, body) = send(&app(&pool), device_post(&human, "desktop-agent-exchange")).await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{body}");
    assert_eq!(body["code"], "not_owner_admin", "{body}");
    assert!(body.get("credential").is_none(), "{body}");
    assert_eq!(live_desktop_workers(&pool, human.company_id).await, 0);
    assert_eq!(
        refusal_receipts(&pool, human.company_id, "not_owner_admin").await,
        1,
        "the refusal must leave a reason-coded receipt"
    );
}

#[sqlx::test(migrations = "./migrations")]
async fn lapsed_device_authorization_voids_the_desktop_agent(pool: PgPool) {
    let human = seed(&pool, "desktop-agent-lapse", "owner").await;
    let app = app(&pool);
    let (status, body) = send(&app, device_post(&human, "desktop-agent-exchange")).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let principal = body["principal"].as_str().unwrap().to_owned();
    let agent_token = body["credential"].as_str().unwrap().to_owned();

    sqlx::query(
        "UPDATE company_device_authorizations SET status='revoked', revoked_at=clock_timestamp() WHERE id=$1",
    )
    .bind(human.device_authorization_id)
    .execute(&pool)
    .await
    .unwrap();

    assert_eq!(
        resolved_scope_count(&pool, human.company_id, &principal, "company_os:tasks").await,
        0
    );
    assert_eq!(live_desktop_workers(&pool, human.company_id).await, 0);
    let (status, refused) = send(&app, admit_run(human.company_id, &agent_token)).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED, "{refused}");
    let (status, refused) = send(&app, device_post(&human, "desktop-agent-exchange")).await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{refused}");
    assert!(refused.get("credential").is_none(), "{refused}");
    assert_eq!(
        refusal_receipts(&pool, human.company_id, "device_not_authorized").await,
        1,
        "the refusal must leave a reason-coded receipt"
    );
}

#[sqlx::test(migrations = "./migrations")]
async fn a_desktop_root_cannot_carry_another_scope_or_another_worker(pool: PgPool) {
    let human = seed(&pool, "desktop-agent-shape", "owner").await;
    let worker_id: Uuid = sqlx::query_scalar(
        "INSERT INTO company_agents(company_id,name,role,status) VALUES($1,'plain-worker','worker','active') RETURNING id",
    )
    .bind(human.company_id)
    .fetch_one(&pool)
    .await
    .unwrap();
    let grantor = format!("human-membership:{}", human.membership_id);

    // The CHECK limits a desktop root to the tasks scope.
    let wider = sqlx::query(
        r#"INSERT INTO company_delegations
           (company_id,grantor,grantee,action_scope,expires_at,metadata,
            grantor_kind,grantor_id,grantee_kind,grantee_id)
           VALUES($1,$2,'plain-worker','company_os:tools',now()+interval '1 hour',
                  '{"grant_source":"human_desktop_agent"}','human_membership',$3,'company_agent',$4)"#,
    )
    .bind(human.company_id)
    .bind(&grantor)
    .bind(human.membership_id)
    .bind(worker_id)
    .execute(&pool)
    .await;
    assert!(
        wider.is_err(),
        "CHECK accepted a desktop root wider than tasks"
    );

    // A correctly shaped desktop root is ignored unless its grantee is the
    // device authorization's zeron-desktop worker.
    sqlx::query(
        r#"INSERT INTO company_delegations
           (company_id,grantor,grantee,action_scope,expires_at,metadata,
            grantor_kind,grantor_id,grantee_kind,grantee_id)
           VALUES($1,$2,'plain-worker','company_os:tasks',now()+interval '1 hour',
                  jsonb_build_object('grant_source','human_desktop_agent',
                                     'device_authorization_id',$5::text),
                  'human_membership',$3,'company_agent',$4)"#,
    )
    .bind(human.company_id)
    .bind(&grantor)
    .bind(human.membership_id)
    .bind(worker_id)
    .bind(human.device_authorization_id)
    .execute(&pool)
    .await
    .expect("superuser seed of a crafted desktop root");
    assert_eq!(
        resolved_scope_count(&pool, human.company_id, "plain-worker", "company_os:tasks").await,
        0
    );
}
