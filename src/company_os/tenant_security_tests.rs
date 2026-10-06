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

async fn seed_workbench_helper(pool: &PgPool, company_id: Uuid) {
    let event_id: Uuid = sqlx::query_scalar(
        "INSERT INTO governance_events(company_id,actor,action,subject_type,subject_id,payload,severity) VALUES($1,'owner','executable_plan_registered','executable_plan','plan','{}'::jsonb,'info') RETURNING id",
    )
    .bind(company_id)
    .fetch_one(pool)
    .await
    .expect("registration event");
    let digest = format!("sha256:{}", "a".repeat(64));
    let input = format!("sha256:{}", "b".repeat(64));
    let content = format!("sha256:{}", "c".repeat(64));
    let plan = json!({
        "schema": "hsm.company_os.executable_plan.v1",
        "planDigest": digest,
        "inputDigest": input,
        "companyId": company_id,
    });
    sqlx::query(
        r#"INSERT INTO company_executable_plans
               (company_id,plan_digest,input_digest,plan_content_digest,plan,registration_event_id,registered_by)
           VALUES($1,$2,$3,$4,$5,$6,'owner')"#,
    )
    .bind(company_id)
    .bind(&digest)
    .bind(&input)
    .bind(&content)
    .bind(sqlx::types::Json(plan))
    .bind(event_id)
    .execute(pool)
    .await
    .expect("executable plan");
    sqlx::query(
        r#"INSERT INTO company_workbench_helper_versions
               (company_id,helper_name,version,description,plan_digest,registered_by,registration_event_id)
           VALUES($1,'triage',1,'triage helper',$2,'owner',$3)"#,
    )
    .bind(company_id)
    .bind(&digest)
    .bind(event_id)
    .execute(pool)
    .await
    .expect("workbench helper");
}

async fn seed_blob(pool: &PgPool, company_id: Uuid, key: &str) {
    sqlx::query(
        "INSERT INTO company_blob_artifacts(company_id,artifact_type,fil_one_bucket,fil_one_key) VALUES($1,'trace','erasure-bucket',$2)",
    )
    .bind(company_id)
    .bind(key)
    .execute(pool)
    .await
    .expect("blob artifact");
}

/// Review R2 and audit F#11: deleting a company left its object-store keys
/// orphaned (the cascade removed their only pointers), and a company with an
/// executable plan or workbench helper could not be deleted at all.
#[sqlx::test(migrations = "./migrations")]
async fn company_deletion_queues_erasure_and_is_reserved_to_human_owners(pool: PgPool) {
    let _env = TransportEnv::pin().await;
    let company = company_with_owner(&pool, "r2-delete").await;
    let bystander = company_with_owner(&pool, "r2-bystander").await;
    let own_key = format!("dev/company/{}/tasks/t/blob.json", company.id);
    seed_blob(&pool, company.id, &own_key).await;
    seed_blob(
        &pool,
        bystander.id,
        &format!("dev/company/{}/tasks/t/blob.json", bystander.id),
    )
    .await;
    seed_workbench_helper(&pool, company.id).await;
    let (_, agent_token) = tool_agent(&pool, company.id, "delete-agent").await;
    let uri = format!(
        "/api/company/companies/{}?confirm_slug={}",
        company.id, company.slug
    );

    // A company agent that is not a human owner/admin cannot delete the company.
    let (status, body) = send(
        &pool,
        request(Method::DELETE, &uri, Some(&agent_token), Some(company.id), None),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{body}");
    let still_there: bool = sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM companies WHERE id=$1)")
        .bind(company.id)
        .fetch_one(&pool)
        .await
        .unwrap();
    assert!(still_there);

    // The human owner can, even with a workbench helper and executable plan.
    let (status, body) = send(
        &pool,
        request(Method::DELETE, &uri, Some(&company.owner_token), Some(company.id), None),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["erasure"]["queued_objects"], 1, "{body}");
    // Object storage is not configured in tests: the object stays queued.
    assert_eq!(body["erasure"]["pending"], 1, "{body}");
    let gone: bool = sqlx::query_scalar(
        "SELECT NOT EXISTS(SELECT 1 FROM companies WHERE id=$1)
            AND NOT EXISTS(SELECT 1 FROM company_workbench_helper_versions WHERE company_id=$1)
            AND NOT EXISTS(SELECT 1 FROM company_executable_plans WHERE company_id=$1)",
    )
    .bind(company.id)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert!(gone, "the company and its append-only plan ledgers are erased");
    let queued: Vec<(String, String, Uuid)> = sqlx::query_as(
        "SELECT state, object_key, deletion_receipt_id FROM company_erasure_outbox WHERE company_id=$1",
    )
    .bind(company.id)
    .fetch_all(&pool)
    .await
    .unwrap();
    assert_eq!(queued.len(), 1);
    assert_eq!((queued[0].0.as_str(), queued[0].1.as_str()), ("pending", own_key.as_str()));
    assert_eq!(body["receipt_id"], json!(queued[0].2));
    let bystander_queued: i64 =
        sqlx::query_scalar("SELECT count(*) FROM company_erasure_outbox WHERE company_id=$1")
            .bind(bystander.id)
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(bystander_queued, 0);

    // A later drain with the object store available erases it, once.
    let deleted = std::sync::Arc::new(std::sync::Mutex::new(Vec::<String>::new()));
    let recorder = deleted.clone();
    let report = super::company_erasure::drain_erasure_outbox(&pool, None, &[], true, move |_, key| {
        let recorder = recorder.clone();
        async move {
            recorder.lock().unwrap().push(key);
            Ok(())
        }
    })
    .await
    .unwrap();
    assert_eq!(report.erased, 1);
    assert_eq!(deleted.lock().unwrap().as_slice(), [own_key.clone()]);
    let state: String =
        sqlx::query_scalar("SELECT state FROM company_erasure_outbox WHERE company_id=$1")
            .bind(company.id)
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(state, "erased");
}

/// Managed directories are erased only inside their configured root, only
/// when the entry names the deleted company, and never through a symlink.
#[sqlx::test(migrations = "./migrations")]
async fn company_erasure_is_confined_to_the_companys_managed_directories(pool: PgPool) {
    use super::company_erasure::{ManagedRoot, ROOT_APPLIANCE_WORKSPACES, ROOT_TRACE_EXPORTS};
    let company = company_with_owner(&pool, "r2-dirs").await;
    let other = Uuid::new_v4();
    let scratch = std::env::temp_dir().join(format!("hsm-erasure-{}", Uuid::new_v4().simple()));
    let workspaces = scratch.join("workspaces");
    let exports = scratch.join("exports");
    let outside = scratch.join("outside");
    for dir in [
        workspaces.join(format!("agent-chat-{}-thread-0123456789", company.id)).join("uploads"),
        workspaces.join(format!("worker-{}-agent-0123456789", company.id.simple())),
        workspaces.join(format!("agent-chat-{other}-thread-0123456789")),
        exports.join(company.id.to_string()),
        outside.clone(),
    ] {
        std::fs::create_dir_all(&dir).unwrap();
    }
    std::fs::write(outside.join("keep.txt"), "not the company's").unwrap();
    #[cfg(unix)]
    std::os::unix::fs::symlink(
        &outside,
        workspaces.join(format!("agent-chat-{}-escape-0123456789", company.id)),
    )
    .unwrap();
    let roots = vec![
        ManagedRoot { kind: ROOT_APPLIANCE_WORKSPACES, path: workspaces.clone() },
        ManagedRoot { kind: ROOT_TRACE_EXPORTS, path: exports.clone() },
    ];

    let receipt_id = Uuid::new_v4();
    let mut tx = company_os_core::database::begin_tenant_transaction(&pool, company.id)
        .await
        .unwrap();
    sqlx::query(
        "INSERT INTO company_deletion_receipts(id,company_id,actor,action,subject_id,payload) VALUES($1,$2,'owner','company_deleted',$2,'{}'::jsonb)",
    )
    .bind(receipt_id)
    .bind(company.id)
    .execute(&mut *tx)
    .await
    .unwrap();
    let plan = super::company_erasure::enqueue_company_erasure_tx(&mut tx, company.id, receipt_id, &roots)
        .await
        .unwrap();
    assert_eq!(plan.queued_directories, 3, "chat, worker and trace dirs; never the symlink");
    // A forged row naming another company's directory under this company.
    sqlx::query(
        "INSERT INTO company_erasure_outbox(company_id,deletion_receipt_id,target_kind,root_kind,entry) VALUES($1,$2,'managed_directory','appliance_workspaces',$3)",
    )
    .bind(company.id)
    .bind(receipt_id)
    .bind(format!("agent-chat-{other}-thread-0123456789"))
    .execute(&mut *tx)
    .await
    .unwrap();
    tx.commit().await.unwrap();

    let report = super::company_erasure::drain_erasure_outbox(
        &pool,
        Some(company.id),
        &roots,
        false,
        |_, _| async { Err("object store unused".to_owned()) },
    )
    .await
    .unwrap();
    assert_eq!(report.erased, 3, "{report:?}");
    assert_eq!(report.still_pending, 1, "the forged row is refused: {report:?}");
    assert!(!workspaces.join(format!("agent-chat-{}-thread-0123456789", company.id)).exists());
    assert!(!workspaces.join(format!("worker-{}-agent-0123456789", company.id.simple())).exists());
    assert!(!exports.join(company.id.to_string()).exists());
    assert!(workspaces.join(format!("agent-chat-{other}-thread-0123456789")).exists());
    assert!(outside.join("keep.txt").exists(), "a symlink never leads erasure outside the root");
    let _ = std::fs::remove_dir_all(&scratch);
}

/// Audit F (9b946c71): any company principal could make the host run
/// `cargo metadata`, `ps` and four filesystem walks and read host storage.
/// The inventory is reserved to human owners/admins and the platform operator.
#[sqlx::test(migrations = "./migrations")]
async fn rust_space_inventory_is_reserved_to_human_owners_and_admins(pool: PgPool) {
    let env = TransportEnv::pin().await;
    let company = company_with_owner(&pool, "rust-space").await;
    let (_, agent_token) = tool_agent(&pool, company.id, "build-agent").await;
    let member = human_membership_token(&pool, company.id, "member").await;
    let admin = human_membership_token(&pool, company.id, "admin").await;
    let uri = format!("/api/company/companies/{}/runtime/rust-space", company.id);

    let (status, body) = send(&pool, request(Method::GET, &uri, None, None, None)).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED, "{body}");
    for token in [&agent_token, &member] {
        let (status, body) =
            send(&pool, request(Method::GET, &uri, Some(token), Some(company.id), None)).await;
        assert_eq!(status, StatusCode::FORBIDDEN, "{body}");
        assert_eq!(body["code"], "human_owner_or_admin_required", "{body}");
    }

    // Owners, admins and the platform operator pass the gate (checked at the
    // gate itself so the test does not walk the host's Cargo directories).
    let gate = |token: &str| {
        let mut headers = axum::http::HeaderMap::new();
        headers.insert(
            super::work_package_governance::PRINCIPAL_TOKEN_HEADER,
            token.parse().unwrap(),
        );
        headers
    };
    for token in [company.owner_token.as_str(), admin.as_str()] {
        super::http_ops::require_human_owner_or_admin_read(&pool, company.id, &gate(token), "test")
            .await
            .expect("human owner/admin passes");
    }
    env.enable_platform_principal();
    super::http_ops::require_human_owner_or_admin_read(
        &pool,
        company.id,
        &gate(PLATFORM_TOKEN),
        "test",
    )
    .await
    .expect("the platform operator passes");
}

/// Review R9 (fixed in 565e6687 without a test): llm-context is addressed by
/// task id only, so it must bind the read to the task's company. The fix used
/// the agent-only read boundary, which also refused the company's own members
/// whose Console task rail and AgentChat read it under a human session.
#[sqlx::test(migrations = "./migrations")]
async fn task_llm_context_is_bound_to_the_tasks_company_and_open_to_its_members(pool: PgPool) {
    let _env = TransportEnv::pin().await;
    let alpha = company_with_owner(&pool, "llm-alpha").await;
    let beta = company_with_owner(&pool, "llm-beta").await;
    let task_id: Uuid = sqlx::query_scalar(
        "INSERT INTO tasks(company_id,title,display_number) VALUES($1,'alpha private task',1) RETURNING id",
    )
    .bind(alpha.id)
    .fetch_one(&pool)
    .await
    .unwrap();
    let uri = format!("/api/company/tasks/{task_id}/llm-context");

    let (status, body) = send(&pool, request(Method::GET, &uri, None, None, None)).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED, "bare bearer: {body}");
    for bound in [None, Some(beta.id)] {
        let (status, body) = send(
            &pool,
            request(Method::GET, &uri, Some(&beta.owner_token), bound, None),
        )
        .await;
        assert!(
            matches!(status, StatusCode::UNAUTHORIZED | StatusCode::FORBIDDEN),
            "another company's principal (bound {bound:?}): {status} {body}"
        );
        assert!(!body.to_string().contains("alpha private task"));
    }

    let (status, body) = send(
        &pool,
        request(Method::GET, &uri, Some(&alpha.owner_token), Some(alpha.id), None),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "the company's agent principal: {body}");
    let member = human_membership_token(&pool, alpha.id, "member").await;
    let (status, body) =
        send(&pool, request(Method::GET, &uri, Some(&member), Some(alpha.id), None)).await;
    assert_eq!(status, StatusCode::OK, "a device-authorized member: {body}");
}

/// Zeron Bots groups for desktop humans: the mutation guard resolved only
/// agent and binding tokens, so a device-authorized human owner got 401 on
/// group create and group turns. Owner/admin human memberships now pass an
/// exact allowlist (group create, rename/archive, member edits, group turn),
/// attributed to the human; everything else stays agent-only.
#[sqlx::test(migrations = "./migrations")]
async fn human_owner_admin_manage_bots_groups_and_nothing_else(pool: PgPool) {
    let _env = TransportEnv::pin().await;
    let company = company_with_owner(&pool, "bots-groups").await;
    sqlx::query(
        "UPDATE companies SET metadata=jsonb_set(COALESCE(metadata,'{}'::jsonb),'{work_package_policy,enforce_delegation}','true'::jsonb,true) WHERE id=$1",
    )
    .bind(company.id)
    .execute(&pool)
    .await
    .unwrap();
    let bot_id: Uuid = sqlx::query_scalar(
        "INSERT INTO company_agents(company_id,name,role,status,adapter_type) VALUES($1,'group-bot','worker','active','claude_code') RETURNING id",
    )
    .bind(company.id)
    .fetch_one(&pool)
    .await
    .unwrap();
    let owner_human = human_membership_token(&pool, company.id, "owner").await;
    let admin_human = human_membership_token(&pool, company.id, "admin").await;
    let member_human = human_membership_token(&pool, company.id, "member").await;
    let channels = format!("/api/company/companies/{}/agent-channels", company.id);
    let group_name = format!("zeron-group:{}:Planning", Uuid::new_v4());
    let create = |name: &str| {
        json!({"kind":"named","name":name,"initial_agent_ids":[bot_id]})
    };

    // A non-admin human member cannot create a group.
    let (status, body) = send(
        &pool,
        request(Method::POST, &channels, Some(&member_human), Some(company.id), Some(create(&group_name))),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{body}");
    assert_eq!(body["code"], "human_principal_mutation_not_allowed", "{body}");

    // The human owner creates a group and starts a turn, attributed to them.
    let (status, body) = send(
        &pool,
        request(Method::POST, &channels, Some(&owner_human), Some(company.id), Some(create(&group_name))),
    )
    .await;
    assert!(status.is_success(), "owner creates a group: {status} {body}");
    let channel_id = body["channel"]["id"].as_str().expect("channel id").to_owned();
    let human_actor = body["channel"]["created_by"].as_str().expect("creator").to_owned();
    assert!(human_actor.starts_with("human-membership:"), "{body}");
    let (status, body) = send(
        &pool,
        request(
            Method::POST,
            &format!("{channels}/{channel_id}/group-turns"),
            Some(&owner_human),
            Some(company.id),
            Some(json!({"idempotency_key":"turn-1","body":"What should we plan first?"})),
        ),
    )
    .await;
    assert!(status.is_success(), "owner posts a group turn: {status} {body}");
    assert_eq!(body["message"]["sender"], json!(human_actor), "{body}");

    // An admin renames it; the member still cannot.
    let renamed = group_name.replace(":Planning", ":Roadmap");
    let (status, body) = send(
        &pool,
        request(
            Method::PATCH,
            &format!("{channels}/{channel_id}"),
            Some(&admin_human),
            Some(company.id),
            Some(json!({"name": renamed})),
        ),
    )
    .await;
    assert!(status.is_success(), "admin renames the group: {status} {body}");
    let (status, _) = send(
        &pool,
        request(
            Method::PATCH,
            &format!("{channels}/{channel_id}"),
            Some(&member_human),
            Some(company.id),
            Some(json!({"archived": true})),
        ),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN);

    // Outside the allowlist a human owner is refused; a direct channel too.
    let (status, body) = send(
        &pool,
        request(
            Method::POST,
            &format!("/api/company/companies/{}/tasks", company.id),
            Some(&owner_human),
            Some(company.id),
            Some(json!({"title":"not through a human session"})),
        ),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{body}");
    assert_eq!(body["code"], "human_principal_mutation_not_allowed", "{body}");
    let (status, _) = send(
        &pool,
        request(
            Method::POST,
            &channels,
            Some(&owner_human),
            Some(company.id),
            Some(json!({"kind":"direct","peer":"group-bot"})),
        ),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN);

    // Agents are unchanged: the owner agent still creates tasks and channels.
    let (status, body) = send(
        &pool,
        request(
            Method::POST,
            &format!("/api/company/companies/{}/tasks", company.id),
            Some(&company.owner_token),
            Some(company.id),
            Some(json!({"title":"agent-created task"})),
        ),
    )
    .await;
    assert!(status.is_success(), "owner agent creates a task: {status} {body}");
    let (status, body) = send(
        &pool,
        request(
            Method::POST,
            &channels,
            Some(&company.owner_token),
            Some(company.id),
            Some(json!({"kind":"named","name":"agent-room"})),
        ),
    )
    .await;
    assert!(status.is_success(), "owner agent creates a channel: {status} {body}");
}

/// Review R2b: append-only ledgers whose BEFORE DELETE guard had no company
/// erasure exception made `DELETE FROM companies` fail for any company that
/// had used them. Migration 20261006020200 adds the shared cascade exception
/// to every such guard found in the catalog. A company that touched many
/// ledgers is deleted cleanly with no orphans, while a direct DELETE of a
/// live company's ledger row is still refused.
#[sqlx::test(migrations = "./migrations")]
async fn a_used_company_is_erased_from_its_append_only_ledgers(pool: PgPool) {
    let _env = TransportEnv::pin().await;
    let company = company_with_owner(&pool, "r2b-erase").await;
    let bystander = company_with_owner(&pool, "r2b-bystander").await;
    for target in [&company, &bystander] {
        seed_workbench_helper(&pool, target.id).await;
        let (agent_id, _) = tool_agent(&pool, target.id, "ledger-agent").await;
        let run = live_run(&pool, target.id, agent_id).await;
        let mut tx = company_os_core::database::begin_tenant_transaction(&pool, target.id)
            .await
            .unwrap();
        sqlx::query(
            "INSERT INTO company_run_untrusted_ingest(company_id,run_id,source_kind,source_ref,tool_name) VALUES($1,$2,'web_extract','https://example.test','web_fetch')",
        )
        .bind(target.id)
        .bind(run)
        .execute(&mut *tx)
        .await
        .expect("untrusted ingest");
        tx.commit().await.unwrap();
        super::tool_call_approvals::admit_tool_call(
            &pool,
            target.id,
            run,
            None,
            "approval:v1:r2b",
            "bash",
            "tool=bash",
        )
        .await
        .expect("approval request");
        // Ordinary company activity through the public routes.
        let owner = Some(target.owner_token.as_str());
        for (uri, body) in [
            (
                format!("/api/company/companies/{}/tasks", target.id),
                json!({"title":"ledger task"}),
            ),
            (
                format!("/api/company/companies/{}/memory", target.id),
                json!({"title":"ledger memory","body":"remember","scope":"shared"}),
            ),
            (
                format!("/api/company/companies/{}/agent-channels", target.id),
                json!({"kind":"named","name":"ledger-room"}),
            ),
        ] {
            let (status, body) =
                send(&pool, request(Method::POST, &uri, owner, Some(target.id), Some(body))).await;
            assert!(status.is_success(), "{uri}: {status} {body}");
        }
    }

    let (status, body) = send(
        &pool,
        request(
            Method::DELETE,
            &format!("/api/company/companies/{}?confirm_slug={}", company.id, company.slug),
            Some(&company.owner_token),
            Some(company.id),
            None,
        ),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "a used company can be deleted: {body}");

    // No table that company deletion cascades into keeps a row of it.
    let tables: Vec<String> = sqlx::query_scalar(
        r#"WITH RECURSIVE cascaded(relid) AS (
               SELECT conrelid FROM pg_constraint
                WHERE contype='f' AND confrelid='public.companies'::regclass AND confdeltype='c'
               UNION
               SELECT con.conrelid FROM pg_constraint con
                 JOIN cascaded parent ON con.confrelid=parent.relid
                WHERE con.contype='f' AND con.confdeltype='c')
           SELECT DISTINCT format('%I.%I', ns.nspname, cls.relname)
             FROM cascaded
             JOIN pg_class cls ON cls.oid=cascaded.relid
             JOIN pg_namespace ns ON ns.oid=cls.relnamespace
             JOIN pg_attribute col ON col.attrelid=cls.oid AND col.attname='company_id' AND NOT col.attisdropped
            WHERE cls.relkind IN ('r','p')"#,
    )
    .fetch_all(&pool)
    .await
    .unwrap();
    assert!(tables.len() > 20, "the catalog walk found the cascaded tables: {}", tables.len());
    for table in &tables {
        let left: i64 =
            sqlx::query_scalar(&format!("SELECT count(*) FROM {table} WHERE company_id=$1"))
                .bind(company.id)
                .fetch_one(&pool)
                .await
                .unwrap();
        assert_eq!(left, 0, "{table} kept rows of the deleted company");
    }

    // The bystander's ledgers are untouched and still append-only.
    let plans: i64 =
        sqlx::query_scalar("SELECT count(*) FROM company_executable_plans WHERE company_id=$1")
            .bind(bystander.id)
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(plans, 1);
    for ledger in [
        "company_executable_plans",
        "company_workbench_helper_versions",
        "company_run_untrusted_ingest",
    ] {
        let mut tx = company_os_core::database::begin_tenant_transaction(&pool, bystander.id)
            .await
            .unwrap();
        let refused = sqlx::query(&format!("DELETE FROM {ledger} WHERE company_id=$1"))
            .bind(bystander.id)
            .execute(&mut *tx)
            .await;
        assert!(
            refused.is_err(),
            "a direct DELETE on a live company's {ledger} row must still raise"
        );
    }
}
