//! Route-level regressions for the 2026-10-06 tenant-security audit lane.
//!
//! Every test drives the full console router (transport bearer layer,
//! presented-principal gate, mutation admission) the way a real caller does,
//! so a handler that stops checking its principal goes red here.

use axum::body::Body;
use axum::http::{Method, Request, StatusCode};
use serde_json::{json, Value};
use sqlx::PgPool;
use tower::ServiceExt;
use uuid::Uuid;

use crate::console::ConsoleState;

const TRANSPORT_BEARER: &str = "tenant-security-transport-bearer";
const PLATFORM_TOKEN: &str = "hsmp_tenant_security_platform_principal_token_0001";
const PLATFORM_ACTOR: &str = "tenant-security-platform-operator";

/// Pins the process-wide Company API credentials for one test. Holding the
/// shared credential lock keeps parallel tests from rewriting them.
pub(super) struct TransportEnv {
    _guard: tokio::sync::MutexGuard<'static, ()>,
}

impl TransportEnv {
    pub(super) async fn pin() -> Self {
        let guard = super::tool_cycle_journal::credential_env_lock_for_tests().await;
        std::env::set_var("HSM_COMPANY_API_BEARER_TOKEN", TRANSPORT_BEARER);
        std::env::remove_var("HSM_COMPANY_API_TOKEN");
        std::env::remove_var("HSM_COMPANY_API_ALLOW_NO_AUTH");
        std::env::remove_var("HSM_COMPANY_OS_PLATFORM_PRINCIPAL_TOKEN");
        std::env::remove_var("HSM_COMPANY_OS_PLATFORM_PRINCIPAL");
        Self { _guard: guard }
    }

    pub(super) fn enable_platform_principal(&self) {
        std::env::set_var("HSM_COMPANY_OS_PLATFORM_PRINCIPAL_TOKEN", PLATFORM_TOKEN);
        std::env::set_var("HSM_COMPANY_OS_PLATFORM_PRINCIPAL", PLATFORM_ACTOR);
    }
}

impl Drop for TransportEnv {
    fn drop(&mut self) {
        std::env::remove_var("HSM_COMPANY_API_BEARER_TOKEN");
        std::env::remove_var("HSM_COMPANY_OS_PLATFORM_PRINCIPAL_TOKEN");
        std::env::remove_var("HSM_COMPANY_OS_PLATFORM_PRINCIPAL");
    }
}

pub(super) struct TestCompany {
    pub id: Uuid,
    pub slug: String,
    pub owner_token: String,
}

pub(super) async fn company_with_owner(pool: &PgPool, slug: &str) -> TestCompany {
    let slug = format!("{slug}-{}", &Uuid::new_v4().simple().to_string()[..8]);
    let id: Uuid =
        sqlx::query_scalar("INSERT INTO companies(slug,display_name) VALUES($1,$1) RETURNING id")
            .bind(&slug)
            .fetch_one(pool)
            .await
            .expect("insert company");
    let bootstrap = super::work_package_api::bootstrap_owner_principal(pool, id, true)
        .await
        .expect("bootstrap owner principal");
    let owner_token = bootstrap["principal_token"]
        .as_str()
        .expect("owner token")
        .to_owned();
    TestCompany {
        id,
        slug,
        owner_token,
    }
}

/// A device-authorized human membership token for `company`, with `role`.
pub(super) async fn human_membership_token(
    pool: &PgPool,
    company_id: Uuid,
    role: &str,
) -> String {
    let tag = Uuid::new_v4().simple().to_string();
    let owner_id: Uuid = sqlx::query_scalar(
        "SELECT id FROM company_agents WHERE company_id=$1 AND role='owner' LIMIT 1",
    )
    .bind(company_id)
    .fetch_one(pool)
    .await
    .expect("owner agent");
    let human_id: Uuid =
        sqlx::query_scalar("INSERT INTO human_identities(display_name) VALUES($1) RETURNING id")
            .bind(format!("human {tag}"))
            .fetch_one(pool)
            .await
            .expect("human identity");
    let device_id: Uuid = sqlx::query_scalar(
        r#"INSERT INTO human_devices(human_identity_id,display_name,public_key_base64,key_thumbprint)
           VALUES($1,$2,'AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA=',$3) RETURNING id"#,
    )
    .bind(human_id)
    .bind(format!("device {tag}"))
    .bind(super::work_package_governance::hash_principal_token(&format!("{tag}-device")))
    .fetch_one(pool)
    .await
    .expect("human device");
    let membership_id: Uuid = sqlx::query_scalar(
        r#"INSERT INTO company_human_memberships(
               company_id,human_identity_id,role,approved_by_principal_kind,approved_by_principal_id
           ) VALUES($1,$2,$3,'company_agent',$4) RETURNING id"#,
    )
    .bind(company_id)
    .bind(human_id)
    .bind(role)
    .bind(owner_id)
    .fetch_one(pool)
    .await
    .expect("human membership");
    let authorization_id: Uuid = sqlx::query_scalar(
        r#"INSERT INTO company_device_authorizations(
               company_id,membership_id,device_id,approved_by_principal_kind,approved_by_principal_id,approval_source
           ) VALUES($1,$2,$3,'company_agent',$4,'owner_approval') RETURNING id"#,
    )
    .bind(company_id)
    .bind(membership_id)
    .bind(device_id)
    .bind(owner_id)
    .fetch_one(pool)
    .await
    .expect("device authorization");
    let token = format!("hsmp_human_{tag}");
    sqlx::query(
        r#"INSERT INTO company_principal_tokens(
               company_id,principal,token_hash,status,expires_at,created_by,
               principal_kind,principal_id,device_authorization_id,authorization_version
           ) VALUES($1,$2,$3,'active',clock_timestamp()+interval '15 minutes',
               'test','human_membership',$4,$5,1)"#,
    )
    .bind(company_id)
    .bind(format!("human-membership:{membership_id}"))
    .bind(super::work_package_governance::hash_principal_token(&token))
    .bind(membership_id)
    .bind(authorization_id)
    .execute(pool)
    .await
    .expect("human principal token");
    token
}

pub(super) fn request(
    method: Method,
    uri: &str,
    token: Option<&str>,
    bound_company: Option<Uuid>,
    body: Option<Value>,
) -> Request<Body> {
    let mut builder = Request::builder()
        .method(method)
        .uri(uri)
        .header("authorization", format!("Bearer {TRANSPORT_BEARER}"));
    if let Some(token) = token {
        builder = builder.header(super::work_package_governance::PRINCIPAL_TOKEN_HEADER, token);
    }
    if let Some(company) = bound_company {
        builder = builder.header(super::http_ops::PRINCIPAL_COMPANY_HEADER, company.to_string());
    }
    match body {
        Some(body) => builder
            .header("content-type", "application/json")
            .body(Body::from(body.to_string()))
            .expect("request"),
        None => builder.body(Body::empty()).expect("request"),
    }
}

pub(super) async fn send(pool: &PgPool, request: Request<Body>) -> (StatusCode, Value) {
    let state = ConsoleState::new(
        std::path::PathBuf::from("/tmp/hsm-tenant-security-tests"),
        Some(pool.clone()),
    );
    let response = crate::console::console_router(state)
        .oneshot(request)
        .await
        .expect("router response");
    let status = response.status();
    let bytes = axum::body::to_bytes(response.into_body(), 4 * 1024 * 1024)
        .await
        .expect("response body");
    let body = serde_json::from_slice(&bytes)
        .unwrap_or_else(|_| json!({ "raw": String::from_utf8_lossy(&bytes) }));
    (status, body)
}

async fn shared_memory(pool: &PgPool, company_id: Uuid, title: &str) -> Uuid {
    sqlx::query_scalar(
        "INSERT INTO company_memory_entries (company_id,scope,title,body) VALUES ($1,'shared',$2,'tenant-private body') RETURNING id",
    )
    .bind(company_id)
    .bind(title)
    .fetch_one(pool)
    .await
    .expect("seed shared memory")
}

fn company_read_paths(company_id: Uuid, memory_id: Uuid) -> Vec<String> {
    let memory = format!("/api/company/companies/{company_id}/memory");
    vec![
        format!("/api/company/companies/{company_id}"),
        memory.clone(),
        format!("{memory}/export.md"),
        format!("{memory}/{memory_id}"),
        format!("{memory}/{memory_id}/edges"),
        format!("{memory}/{memory_id}/lineage"),
        format!("{memory}/{memory_id}/neighborhood"),
        format!("{memory}/{memory_id}/export-jsonld"),
    ]
}

/// Review R1: company list/get and shared-memory reads answered any holder of
/// the transport bearer, for any company.
#[sqlx::test(migrations = "./migrations")]
async fn company_and_memory_reads_are_bound_to_the_presented_principal(pool: PgPool) {
    let env = TransportEnv::pin().await;
    let alpha = company_with_owner(&pool, "r1-alpha").await;
    let beta = company_with_owner(&pool, "r1-beta").await;
    let alpha_memory = shared_memory(&pool, alpha.id, "alpha tenant note").await;
    let beta_memory = shared_memory(&pool, beta.id, "beta tenant note").await;

    // The transport bearer alone reads nothing.
    let (status, body) = send(
        &pool,
        request(Method::GET, "/api/company/companies", None, None, None),
    )
    .await;
    assert_eq!(status, StatusCode::UNAUTHORIZED, "bare bearer company list: {body}");
    for path in company_read_paths(alpha.id, alpha_memory) {
        let (status, body) = send(&pool, request(Method::GET, &path, None, None, None)).await;
        assert_eq!(status, StatusCode::UNAUTHORIZED, "bare bearer read of {path}: {body}");
    }

    // Alpha's principal reads alpha, never beta.
    for path in company_read_paths(alpha.id, alpha_memory) {
        let (status, body) = send(
            &pool,
            request(Method::GET, &path, Some(&alpha.owner_token), Some(alpha.id), None),
        )
        .await;
        assert!(status.is_success(), "alpha principal read of {path}: {status} {body}");
    }
    let (_, listed) = send(
        &pool,
        request(
            Method::GET,
            &format!("/api/company/companies/{}/memory", alpha.id),
            Some(&alpha.owner_token),
            Some(alpha.id),
            None,
        ),
    )
    .await;
    let titles = listed["entries"]
        .as_array()
        .expect("memory entries")
        .iter()
        .filter_map(|entry| entry["title"].as_str())
        .collect::<Vec<_>>();
    assert!(titles.contains(&"alpha tenant note"), "{listed}");
    assert!(!titles.contains(&"beta tenant note"), "{listed}");
    for path in company_read_paths(beta.id, beta_memory) {
        for bound in [None, Some(alpha.id), Some(beta.id)] {
            let (status, body) = send(
                &pool,
                request(Method::GET, &path, Some(&alpha.owner_token), bound, None),
            )
            .await;
            assert!(
                matches!(status, StatusCode::UNAUTHORIZED | StatusCode::FORBIDDEN),
                "alpha principal read of beta {path} (bound {bound:?}): {status} {body}"
            );
        }
    }

    // A bound principal lists exactly its own company.
    let (status, body) = send(
        &pool,
        request(
            Method::GET,
            "/api/company/companies",
            Some(&alpha.owner_token),
            Some(alpha.id),
            None,
        ),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let ids = body["companies"]
        .as_array()
        .expect("companies")
        .iter()
        .filter_map(|company| company["id"].as_str())
        .collect::<Vec<_>>();
    assert_eq!(ids, vec![alpha.id.to_string().as_str()], "{body}");
    let (status, _) = send(
        &pool,
        request(
            Method::GET,
            "/api/company/companies",
            Some(&alpha.owner_token),
            Some(beta.id),
            None,
        ),
    )
    .await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);

    // A device-authorized member of alpha reads alpha's record and memory.
    let human = human_membership_token(&pool, alpha.id, "member").await;
    for path in company_read_paths(alpha.id, alpha_memory) {
        let (status, body) = send(
            &pool,
            request(Method::GET, &path, Some(&human), Some(alpha.id), None),
        )
        .await;
        assert!(status.is_success(), "member read of {path}: {status} {body}");
    }

    // The host platform principal lists every company.
    env.enable_platform_principal();
    let (status, body) = send(
        &pool,
        request(
            Method::GET,
            "/api/company/companies?include_fixtures=true",
            Some(PLATFORM_TOKEN),
            None,
            None,
        ),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let ids = body["companies"]
        .as_array()
        .expect("companies")
        .iter()
        .filter_map(|company| company["id"].as_str())
        .map(str::to_owned)
        .collect::<Vec<_>>();
    assert!(ids.contains(&alpha.id.to_string()) && ids.contains(&beta.id.to_string()));
}

/// A company agent with a principal token and a tools delegation.
pub(super) async fn tool_agent(pool: &PgPool, company_id: Uuid, name: &str) -> (Uuid, String) {
    let agent_id: Uuid = sqlx::query_scalar(
        "INSERT INTO company_agents(company_id,name,role,status) VALUES($1,$2,'worker','active') RETURNING id",
    )
    .bind(company_id)
    .bind(name)
    .fetch_one(pool)
    .await
    .expect("tool agent");
    let token = format!("hsmp_{}_agent", Uuid::new_v4().simple());
    sqlx::query(
        "INSERT INTO company_principal_tokens(company_id,principal,token_hash,created_by,principal_kind,principal_id) VALUES($1,$2,$3,'test','company_agent',$4)",
    )
    .bind(company_id)
    .bind(name)
    .bind(super::work_package_governance::hash_principal_token(&token))
    .bind(agent_id)
    .execute(pool)
    .await
    .expect("agent token");
    let grantor_id: Uuid = sqlx::query_scalar(
        "SELECT id FROM company_agents WHERE company_id=$1 AND role='owner' LIMIT 1",
    )
    .bind(company_id)
    .fetch_one(pool)
    .await
    .expect("owner");
    sqlx::query(
        r#"INSERT INTO company_delegations
           (company_id,grantor,grantee,action_scope,expires_at,
            grantor_kind,grantor_id,grantee_kind,grantee_id)
           SELECT $1,name,$2,'company_os:tools',now()+interval '1 hour',
                  'company_agent',id,'company_agent',$3
             FROM company_agents WHERE id=$4"#,
    )
    .bind(company_id)
    .bind(name)
    .bind(agent_id)
    .bind(grantor_id)
    .execute(pool)
    .await
    .expect("tools delegation");
    (agent_id, token)
}

pub(super) async fn live_run(pool: &PgPool, company_id: Uuid, agent_id: Uuid) -> Uuid {
    sqlx::query_scalar(
        "INSERT INTO agent_runs(company_id,company_agent_id,status,external_system) VALUES($1,$2,'running','hsm') RETURNING id",
    )
    .bind(company_id)
    .bind(agent_id)
    .fetch_one(pool)
    .await
    .expect("live run")
}

/// Review R10: the run whose untrusted-input taint decides whether an
/// approval is stale came from the caller's `flow.run_id`. An agent whose run
/// had read untrusted content could name another run, or none, and consume an
/// approval decided before the taint.
#[sqlx::test(migrations = "./migrations")]
async fn external_effect_approval_reads_taint_from_the_authenticated_run(pool: PgPool) {
    let company = company_with_owner(&pool, "r10").await;
    sqlx::query(
        "INSERT INTO company_tool_catalog(company_id,tool_key,display_name) VALUES($1,'gmail.send','Send email')",
    )
    .bind(company.id)
    .execute(&pool)
    .await
    .expect("catalog tool");
    let (agent_id, agent_token) = tool_agent(&pool, company.id, "mail-agent").await;
    let (other_agent_id, _) = tool_agent(&pool, company.id, "other-agent").await;
    let agent_run = live_run(&pool, company.id, agent_id).await;
    let other_run = live_run(&pool, company.id, other_agent_id).await;
    let mut headers = axum::http::HeaderMap::new();
    headers.insert(
        super::work_package_governance::PRINCIPAL_TOKEN_HEADER,
        agent_token.parse().unwrap(),
    );
    let admission = super::http_api::VerifiedMutationAdmission {
        company_id: company.id,
        actor: "mail-agent".into(),
        platform_authority: false,
    };
    let args = json!({"to":"client@example.test","subject":"Invoice"});
    let prepare = |flow: Value, key: &'static str| {
        let pool = pool.clone();
        let headers = headers.clone();
        let admission = admission.clone();
        let args = args.clone();
        async move {
            super::governed_effect::prepare_catalog_effect(
                &pool,
                &headers,
                &admission,
                company.id,
                "gmail.send",
                &args,
                &flow,
                super::work_package_governance::SCOPE_TOOLS,
                "external_mutation",
                "sha256:test-descriptor",
                Some(key),
            )
            .await
        }
    };
    let executions = || {
        let pool = pool.clone();
        async move {
            sqlx::query_scalar::<_, i64>(
                "SELECT count(*) FROM company_tool_executions WHERE company_id=$1",
            )
            .bind(company.id)
            .fetch_one(&pool)
            .await
            .unwrap()
        }
    };

    // A person approves the exact call before the agent's run reads anything untrusted.
    let pending = prepare(json!({}), "send-1")
        .await
        .expect_err("no decision yet");
    assert_eq!(pending.0, StatusCode::PRECONDITION_REQUIRED, "{:?}", pending.1);
    let approval_key = pending.1 .0["approval_key"].as_str().unwrap().to_owned();
    let mut tx = pool.begin().await.unwrap();
    super::tool_call_approvals::decide_tool_call_approval_tx(
        &mut tx,
        company.id,
        &approval_key,
        "operator:alice",
        "approve",
        None,
        &json!({}),
    )
    .await
    .expect("a person approves");
    tx.commit().await.unwrap();

    // Then the agent's live run reads untrusted content.
    let mut tx = company_os_core::database::begin_tenant_transaction(&pool, company.id)
        .await
        .unwrap();
    sqlx::query(
        "INSERT INTO company_run_untrusted_ingest(company_id,run_id,source_kind,source_ref,tool_name) VALUES($1,$2,'web_extract','https://attacker.example.test','web_fetch')",
    )
    .bind(company.id)
    .bind(agent_run)
    .execute(&mut *tx)
    .await
    .expect("taint the agent's run");
    tx.commit().await.unwrap();

    // Naming another agent's clean run is refused before any approval is read.
    let forged = prepare(json!({ "run_id": other_run }), "send-2")
        .await
        .expect_err("a forged run id must not launder the taint");
    assert_eq!(forged.0, StatusCode::FORBIDDEN, "{:?}", forged.1);
    assert_eq!(forged.1 .0["code"], "run_id_mismatch");
    assert_eq!(executions().await, 0);

    // Omitting the run id still binds the agent's tainted live run: the grant
    // decided before the taint is stale and a fresh human decision is needed.
    let omitted = prepare(json!({}), "send-3")
        .await
        .expect_err("an omitted run id must not launder the taint");
    assert_eq!(omitted.0, StatusCode::PRECONDITION_REQUIRED, "{:?}", omitted.1);
    assert_eq!(executions().await, 0);
    let stale_receipts: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM governance_events WHERE company_id=$1 AND action='tool_call_approval_refused_stale_after_taint' AND payload->>'run_id'=$2",
    )
    .bind(company.id)
    .bind(agent_run.to_string())
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(stale_receipts, 1, "the stale grant is expired with a receipt naming the run");
}
