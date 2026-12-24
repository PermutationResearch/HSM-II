//! Regressions for company erasure (review R2 / R2b, audit F#11).
//!
//! Ported from `fix/audit-tenant-security`'s `tenant_security_tests.rs`. The
//! route-level tests drive the full console router (transport bearer layer,
//! presented-principal gate, mutation admission) the way a real caller does.

use axum::body::Body;
use axum::http::{Method, Request, StatusCode};
use serde_json::{json, Value};
use sqlx::PgPool;
use tower::ServiceExt;
use uuid::Uuid;

use super::company_erasure::{
    drain_erasure_outbox, enqueue_company_erasure_tx, ManagedRoot, ROOT_APPLIANCE_WORKSPACES,
    ROOT_TRACE_EXPORTS,
};
use crate::console::ConsoleState;

const TRANSPORT_BEARER: &str = "company-erasure-transport-bearer";

/// Pins the process-wide Company API credentials for one test. Holding the
/// shared credential lock keeps parallel tests from rewriting them.
struct TransportEnv {
    _guard: tokio::sync::MutexGuard<'static, ()>,
}

impl TransportEnv {
    async fn pin() -> Self {
        let guard = super::tool_cycle_journal::credential_env_lock_for_tests().await;
        std::env::set_var("HSM_COMPANY_API_BEARER_TOKEN", TRANSPORT_BEARER);
        std::env::remove_var("HSM_COMPANY_API_TOKEN");
        std::env::remove_var("HSM_COMPANY_API_ALLOW_NO_AUTH");
        std::env::remove_var("HSM_COMPANY_OS_PLATFORM_PRINCIPAL_TOKEN");
        std::env::remove_var("HSM_COMPANY_OS_PLATFORM_PRINCIPAL");
        Self { _guard: guard }
    }
}

impl Drop for TransportEnv {
    fn drop(&mut self) {
        std::env::remove_var("HSM_COMPANY_API_BEARER_TOKEN");
    }
}

struct TestCompany {
    id: Uuid,
    slug: String,
    owner_token: String,
}

async fn company_with_owner(pool: &PgPool, slug: &str) -> TestCompany {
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

fn request(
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
        builder = builder.header(
            super::work_package_governance::PRINCIPAL_TOKEN_HEADER,
            token,
        );
    }
    if let Some(company) = bound_company {
        builder = builder.header(
            super::http_ops::PRINCIPAL_COMPANY_HEADER,
            company.to_string(),
        );
    }
    match body {
        Some(body) => builder
            .header("content-type", "application/json")
            .body(Body::from(body.to_string()))
            .expect("request"),
        None => builder.body(Body::empty()).expect("request"),
    }
}

async fn send(pool: &PgPool, request: Request<Body>) -> (StatusCode, Value) {
    let state = ConsoleState::new(
        std::path::PathBuf::from("/tmp/hsm-company-erasure-tests"),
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

/// A worker company agent with a principal token and a tools delegation: an
/// admitted mutation principal that holds no owner/admin authority.
async fn worker_agent_token(pool: &PgPool, company_id: Uuid, name: &str) -> String {
    let agent_id: Uuid = sqlx::query_scalar(
        "INSERT INTO company_agents(company_id,name,role,status) VALUES($1,$2,'worker','active') RETURNING id",
    )
    .bind(company_id)
    .bind(name)
    .fetch_one(pool)
    .await
    .expect("worker agent");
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
    .expect("worker token");
    sqlx::query(
        r#"INSERT INTO company_delegations
           (company_id,grantor,grantee,action_scope,expires_at,
            grantor_kind,grantor_id,grantee_kind,grantee_id)
           SELECT $1,name,$2,'company_os:tools',now()+interval '1 hour',
                  'company_agent',id,'company_agent',$3
             FROM company_agents WHERE company_id=$1 AND role='owner' LIMIT 1"#,
    )
    .bind(company_id)
    .bind(name)
    .bind(agent_id)
    .execute(pool)
    .await
    .expect("tools delegation");
    token
}

async fn delete_company(pool: &PgPool, company: &TestCompany) -> (StatusCode, Value) {
    send(
        pool,
        request(
            Method::DELETE,
            &format!(
                "/api/company/companies/{}?confirm_slug={}",
                company.id, company.slug
            ),
            Some(&company.owner_token),
            Some(company.id),
            None,
        ),
    )
    .await
}

async fn worker_agent(pool: &PgPool, company_id: Uuid, name: &str) -> Uuid {
    sqlx::query_scalar(
        "INSERT INTO company_agents(company_id,name,role,status) VALUES($1,$2,'worker','active') RETURNING id",
    )
    .bind(company_id)
    .bind(name)
    .fetch_one(pool)
    .await
    .expect("worker agent")
}

async fn live_run(pool: &PgPool, company_id: Uuid, agent_id: Uuid) -> Uuid {
    sqlx::query_scalar(
        "INSERT INTO agent_runs(company_id,company_agent_id,status,external_system) VALUES($1,$2,'running','hsm') RETURNING id",
    )
    .bind(company_id)
    .bind(agent_id)
    .fetch_one(pool)
    .await
    .expect("live run")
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

/// One extension effect policy challenge through the production path. Its
/// guard (`company_extension_effect_challenge_guard`, re-created plainly by
/// 20261009010000) refused every DELETE, including the company cascade.
async fn seed_extension_policy_challenge(pool: &PgPool, company_id: Uuid) {
    use hsm_api_contract::extension::{
        CapabilityGrant, EffectClass, ExtensionEffect, ExtensionEffectState,
        ExtensionResourceScope, EXTENSION_EFFECT_SCHEMA,
    };
    use hsm_api_contract::extension_policy::AuthoritativePolicyDecision;

    let manifest = json!({
        "apiVersion": "hsm.extension.manifest.v1",
        "kind": "Extension",
        "metadata": {
            "id": "acme.salesforce",
            "version": "2.1.0",
            "publisher": "acme",
            "digest": format!("sha256:{}", "a".repeat(64))
        },
        "spec": {
            "type": "connector",
            "protocol": "https",
            "entrypoint": "https://connector.example.test/hsm",
            "capabilities": [{
                "id": "crm.customer.update",
                "effect": "external_mutation",
                "idempotencyRequired": true,
                "verificationRequired": true
            }],
            "permissions": {},
            "governance": {
                "humanApproval": "policy_controlled",
                "idempotency": "required",
                "verification": "required",
                "receipts": true
            }
        }
    });
    let hash = super::extension_trust::canonical_manifest_hash(&manifest);
    let staged =
        super::extension_trust::register_extension(pool, company_id, &manifest, &hash, false, &[])
            .await
            .expect("register extension");
    super::extension_trust::grant_capabilities(
        pool,
        company_id,
        staged.id,
        &["crm.customer.update"],
    )
    .await
    .expect("grant capability");
    super::extension_trust::transition_extension(pool, company_id, staged.id, "reviewed", None)
        .await
        .expect("review extension");
    super::extension_trust::transition_extension(
        pool,
        company_id,
        staged.id,
        "trusted",
        Some("operator"),
    )
    .await
    .expect("trust extension");
    let context = super::extension_trust::CapabilityTokenContext {
        company_id,
        principal_id: Uuid::new_v4(),
        task_id: None,
        run_id: None,
    };
    let resource = ExtensionResourceScope::Exact {
        resource_type: "crm.customer".into(),
        resource_id: "customer-1".into(),
    };
    let token = super::extension_trust::mint_capability_token(
        pool,
        staged.id,
        context,
        &[CapabilityGrant {
            capability: "crm.customer.update".into(),
            effect: EffectClass::ExternalMutation,
            resources: vec![resource.clone()],
        }],
        chrono::Duration::minutes(5),
    )
    .await
    .expect("capability token");
    super::extension_policy::record_tenant_effect_policy(
        pool,
        company_id,
        "crm.customer.update",
        EffectClass::ExternalMutation,
        AuthoritativePolicyDecision::Allow,
        None,
        "operator",
        "erasure test tenant policy",
    )
    .await
    .expect("tenant effect policy");
    let effect = ExtensionEffect {
        schema: EXTENSION_EFFECT_SCHEMA.into(),
        extension_id: "acme.salesforce".into(),
        extension_version: "2.1.0".into(),
        company_id,
        task_id: None,
        run_id: None,
        invocation_id: Uuid::new_v4(),
        operation_id: Uuid::new_v4(),
        capability: "crm.customer.update".into(),
        effect: EffectClass::ExternalMutation,
        resource,
        state: ExtensionEffectState::Prepared,
        idempotency_key: "customer-update-1".into(),
        input_digest: format!("sha256:{}", "a".repeat(64)),
        external_reference: None,
        prepared_effect: json!({"customer_id": "digest-only-in-receipt"}),
        verification: json!({}),
        failure: json!({}),
        occurred_at: chrono::Utc::now(),
    };
    super::extension_policy::create_effect_policy_challenge(
        pool, context, staged.id, &token, &effect,
    )
    .await
    .expect("extension policy challenge");
}

async fn seed_capture(
    pool: &PgPool,
    company_id: Uuid,
    memory_id: Uuid,
    parent_artifact_id: Option<Uuid>,
) -> Uuid {
    sqlx::query_scalar(
        "INSERT INTO memory_artifacts(company_id,memory_id,parent_artifact_id,media_type,source_type,source_uri,extracted_text) VALUES($1,$2,$3,'text','text',$4,'erasure capture') RETURNING id",
    )
    .bind(company_id)
    .bind(memory_id)
    .bind(parent_artifact_id)
    .bind(format!("https://capture.invalid/{}", Uuid::new_v4()))
    .fetch_one(pool)
    .await
    .expect("memory capture")
}

/// Two memory entries whose capture lineages each back the other entry.
/// `memory_remove_linked_capture` raises 23503 when the entry it removes has a
/// capture that still backs another entry; seeding the lineage both ways makes
/// that true for whichever entry the cascade deletes first.
async fn seed_shared_memory_captures(pool: &PgPool, company_id: Uuid) {
    let mut entries = Vec::new();
    for title in ["erasure claim one", "erasure claim two"] {
        let id: Uuid = sqlx::query_scalar(
            "INSERT INTO company_memory_entries(company_id,scope,title,body) VALUES($1,'shared',$2,'erasure body') RETURNING id",
        )
        .bind(company_id)
        .bind(title)
        .fetch_one(pool)
        .await
        .expect("memory entry");
        entries.push(id);
    }
    for (owner, other) in [(entries[0], entries[1]), (entries[1], entries[0])] {
        let root = seed_capture(pool, company_id, owner, None).await;
        seed_capture(pool, company_id, other, Some(root)).await;
    }
}

/// Review R2 and audit F#11: deleting a company left its object-store keys
/// orphaned (the cascade removed their only pointers), and a company with an
/// executable plan or workbench helper could not be deleted at all.
#[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
async fn company_deletion_queues_erasure_and_drains_it_after_commit(pool: PgPool) {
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

    // An admitted agent without owner/admin authority cannot delete the company.
    let worker = worker_agent_token(&pool, company.id, "delete-worker").await;
    let (status, body) = send(
        &pool,
        request(
            Method::DELETE,
            &format!(
                "/api/company/companies/{}?confirm_slug={}",
                company.id, company.slug
            ),
            Some(&worker),
            Some(company.id),
            None,
        ),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{body}");
    assert_eq!(body["code"], "owner_or_admin_required", "{body}");
    let still_there: bool =
        sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM companies WHERE id=$1)")
            .bind(company.id)
            .fetch_one(&pool)
            .await
            .unwrap();
    assert!(
        still_there,
        "a refused deletion leaves the company in place"
    );

    let (status, body) = delete_company(&pool, &company).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["erasure"]["queued_objects"], 1, "{body}");
    // Object storage is not configured in tests: the object stays queued.
    assert_eq!(body["erasure"]["pending"], 1, "{body}");
    let gone: bool = sqlx::query_scalar(
        "SELECT NOT EXISTS(SELECT 1 FROM companies WHERE id=$1)
            AND NOT EXISTS(SELECT 1 FROM company_workbench_helper_versions WHERE company_id=$1)
            AND NOT EXISTS(SELECT 1 FROM company_executable_plans WHERE company_id=$1)
            AND NOT EXISTS(SELECT 1 FROM company_blob_artifacts WHERE company_id=$1)",
    )
    .bind(company.id)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert!(
        gone,
        "the company, its blob pointers and its plan ledgers are erased"
    );
    let queued: Vec<(String, String, Uuid)> = sqlx::query_as(
        "SELECT state, object_key, deletion_receipt_id FROM company_erasure_outbox WHERE company_id=$1",
    )
    .bind(company.id)
    .fetch_all(&pool)
    .await
    .unwrap();
    assert_eq!(queued.len(), 1, "{queued:?}");
    assert_eq!(
        (queued[0].0.as_str(), queued[0].1.as_str()),
        ("pending", own_key.as_str())
    );
    assert_eq!(body["receipt_id"], json!(queued[0].2));
    let bystander_queued: i64 =
        sqlx::query_scalar("SELECT count(*) FROM company_erasure_outbox WHERE company_id=$1")
            .bind(bystander.id)
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(
        bystander_queued, 0,
        "another company's objects are never queued"
    );

    // A later drain with the object store available erases it, once.
    let deleted = std::sync::Arc::new(std::sync::Mutex::new(Vec::<String>::new()));
    let recorder = deleted.clone();
    let report = drain_erasure_outbox(&pool, None, &[], true, move |_, key| {
        let recorder = recorder.clone();
        async move {
            recorder.lock().unwrap().push(key);
            Ok(())
        }
    })
    .await
    .unwrap();
    assert_eq!(report.erased, 1, "{report:?}");
    assert_eq!(deleted.lock().unwrap().as_slice(), [own_key.clone()]);
    let state: String =
        sqlx::query_scalar("SELECT state FROM company_erasure_outbox WHERE company_id=$1")
            .bind(company.id)
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(state, "erased");
    let again = drain_erasure_outbox(&pool, None, &[], true, |_, _| async {
        Err("an erased row must not be retried".to_owned())
    })
    .await
    .unwrap();
    assert_eq!((again.erased, again.still_pending), (0, 0), "{again:?}");
}

/// Managed directories are erased only inside their configured root, only
/// when the entry names the deleted company, and never through a symlink.
#[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
async fn company_erasure_is_confined_to_the_companys_managed_directories(pool: PgPool) {
    let company = company_with_owner(&pool, "r2-dirs").await;
    let other = Uuid::new_v4();
    let scratch = std::env::temp_dir().join(format!("hsm-erasure-{}", Uuid::new_v4().simple()));
    let workspaces = scratch.join("workspaces");
    let exports = scratch.join("exports");
    let outside = scratch.join("outside");
    for dir in [
        workspaces
            .join(format!("agent-chat-{}-thread-0123456789", company.id))
            .join("uploads"),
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
        ManagedRoot {
            kind: ROOT_APPLIANCE_WORKSPACES,
            path: workspaces.clone(),
        },
        ManagedRoot {
            kind: ROOT_TRACE_EXPORTS,
            path: exports.clone(),
        },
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
    let plan = enqueue_company_erasure_tx(&mut tx, company.id, receipt_id, &roots)
        .await
        .unwrap();
    assert_eq!(
        plan.queued_directories, 3,
        "chat, worker and trace dirs; never the symlink"
    );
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

    let report = drain_erasure_outbox(&pool, Some(company.id), &roots, false, |_, _| async {
        Err("object store unused".to_owned())
    })
    .await
    .unwrap();
    assert_eq!(report.erased, 3, "{report:?}");
    assert_eq!(
        report.still_pending, 1,
        "the forged row is refused: {report:?}"
    );
    assert!(!workspaces
        .join(format!("agent-chat-{}-thread-0123456789", company.id))
        .exists());
    assert!(!workspaces
        .join(format!("worker-{}-agent-0123456789", company.id.simple()))
        .exists());
    assert!(!exports.join(company.id.to_string()).exists());
    assert!(workspaces
        .join(format!("agent-chat-{other}-thread-0123456789"))
        .exists());
    assert!(
        outside.join("keep.txt").exists(),
        "a symlink never leads erasure outside the root"
    );
    let _ = std::fs::remove_dir_all(&scratch);
}

/// Review R2b: append-only ledgers whose BEFORE DELETE guard had no company
/// erasure exception made `DELETE FROM companies` fail for any company that
/// had used them. Migration 20261013010200 adds the shared cascade exception
/// to every such guard found in the catalog, including two that main
/// re-created later (the extension policy challenge guard and the memory
/// capture removal trigger, seeded here). A company that touched many ledgers
/// is deleted cleanly with no orphans, while a direct DELETE of a live
/// company's ledger row is still refused.
#[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
async fn a_used_company_is_erased_from_its_append_only_ledgers(pool: PgPool) {
    let _env = TransportEnv::pin().await;
    let company = company_with_owner(&pool, "r2b-erase").await;
    let bystander = company_with_owner(&pool, "r2b-bystander").await;
    for target in [&company, &bystander] {
        seed_workbench_helper(&pool, target.id).await;
        seed_extension_policy_challenge(&pool, target.id).await;
        seed_shared_memory_captures(&pool, target.id).await;
        sqlx::query("INSERT INTO company_world_events(company_id,kind,name,actor,actor_kind) VALUES ($1,'requested','example','owner','human'),($1,'call_failed','example','owner','human')")
            .bind(target.id).execute(&pool).await.unwrap();
        let agent_id = worker_agent(&pool, target.id, "ledger-agent").await;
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
        // What onboarding leaves behind.
        sqlx::query(
            "WITH session AS (INSERT INTO company_passport_sessions(company_id) VALUES($1) RETURNING id)
             INSERT INTO company_passport_receipts(session_id,sequence,kind,outcome,previous_hash,receipt_hash)
             SELECT id,1,'session_created','ok',repeat('0',64),repeat('1',64) FROM session",
        )
        .bind(target.id)
        .execute(&mut *tx)
        .await
        .expect("onboarding receipt");
        // What admission writes for every agent run.
        let policy = json!({});
        let contract = super::effective_guardrails::resolve_admission_contract(
            super::effective_guardrails::AdmissionGuardrailEvidence {
                runtime_composition_digest: "sha256:company-erasure-test",
                configured_providers: vec!["openrouter".into()],
                active_runtime_policy: Some(("company-erasure-test", &policy)),
                task_id: None,
                task_policy: None,
                requested_provider: None,
            },
        )
        .expect("admission contract");
        company_os_core::guardrail_contract::seal_effective_guardrails_tx(
            &mut tx, target.id, run, &contract,
        )
        .await
        .expect("seal the run's guardrails");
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
                format!("/api/company/companies/{}/agent-channels", target.id),
                json!({"kind":"named","name":"ledger-room"}),
            ),
        ] {
            let (status, body) = send(
                &pool,
                request(Method::POST, &uri, owner, Some(target.id), Some(body)),
            )
            .await;
            assert!(status.is_success(), "{uri}: {status} {body}");
        }
    }

    let (status, body) = delete_company(&pool, &company).await;
    assert_eq!(
        status,
        StatusCode::OK,
        "a used company can be deleted: {body}"
    );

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
    for seeded in [
        "public.agent_run_guardrail_contracts",
        "public.company_extension_effect_policy_challenges",
        "public.company_extension_effect_policy_events",
        "public.company_world_projection",
        "public.company_world_repair_intake",
        "public.company_memory_entries_stored",
        "public.memory_artifacts",
    ] {
        assert!(
            tables.iter().any(|table| table == seeded),
            "the catalog walk must reach the seeded ledger {seeded}"
        );
    }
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
    let kept: (i64, i64, i64) = sqlx::query_as(
        r#"SELECT
               (SELECT count(*) FROM company_executable_plans WHERE company_id=$1),
               (SELECT count(*) FROM company_extension_effect_policy_challenges WHERE company_id=$1),
               (SELECT count(*) FROM memory_artifacts WHERE company_id=$1)"#,
    )
    .bind(bystander.id)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(kept, (1, 1, 4), "the bystander keeps every seeded row");
    for ledger in [
        "company_passport_sessions",
        "agent_run_guardrail_contracts",
        "company_extension_effect_policy_events",
        "company_executable_plans",
        "company_workbench_helper_versions",
        "company_run_untrusted_ingest",
        "company_extension_effect_policy_challenges",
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

/// A table that points at a company, or at a row erased with it, without being
/// erased itself makes that company impossible to delete once it has a row
/// there. New tables must cascade from companies.
#[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
async fn no_tenant_table_can_block_the_deletion_of_a_company(pool: PgPool) {
    let blocking: Vec<String> = sqlx::query_scalar(
        r#"WITH RECURSIVE cascaded(relid) AS (
               SELECT 'public.companies'::regclass::oid
               UNION
               SELECT con.conrelid FROM pg_constraint con
                 JOIN cascaded parent ON con.confrelid=parent.relid
                WHERE con.contype='f' AND con.confdeltype='c')
           SELECT DISTINCT cls.relname::text
             FROM pg_constraint con JOIN pg_class cls ON cls.oid=con.conrelid
            WHERE con.contype='f' AND con.confdeltype IN ('a','r')
              AND con.confrelid IN (SELECT relid FROM cascaded)
              AND con.conrelid NOT IN (SELECT relid FROM cascaded)
            ORDER BY 1"#,
    )
    .fetch_all(&pool)
    .await
    .unwrap();
    // The platform's own operations may concern many companies.
    assert_eq!(blocking, ["company_verified_platform_operations"]);
}
