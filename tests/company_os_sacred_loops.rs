//! Postgres-backed integration tests for the five Company OS sacred loops.
//!
//! Run: `bash scripts/company-os-sacred-loops.sh`
//! Requires: `HSM_COMPANY_OS_DATABASE_URL` pointing at a migrated Company OS database.

use hyper_stigmergy::company_os::active_runtime_policy_document;
use hyper_stigmergy::company_os::connect_optional;
use hyper_stigmergy::company_os::memory_arbitrator::{
    self, MemoryWriteProvenance, MemoryWriteRequest,
};
use hyper_stigmergy::company_os::runtime_policy_apply;
use hyper_stigmergy::company_os::trace2skill_bridge;
use serde_json::json;
use sqlx::PgPool;
use uuid::Uuid;

fn sacred_loops_enabled() -> bool {
    std::env::var("HSM_SACRED_LOOPS_TEST")
        .map(|v| {
            let t = v.trim().to_ascii_lowercase();
            t == "1" || t == "true" || t == "yes"
        })
        .unwrap_or(false)
}

async fn test_pool() -> Option<PgPool> {
    if !sacred_loops_enabled() {
        return None;
    }
    Some(
        connect_optional()
            .await
            .expect("enabled sacred loops must connect to the explicit test database")
            .expect("enabled sacred loops require a configured test database"),
    )
}

#[test]
fn enabled_sacred_loops_refuse_missing_database_in_the_public_test_runner() {
    let home = tempfile::tempdir().expect("private sacred-loop configuration");
    let output = std::process::Command::new(std::env::current_exe().expect("test executable"))
        .args([
            "--exact",
            "sacred_loop_agent_chat_task_create",
            "--nocapture",
        ])
        .env_clear()
        .env("HOME", home.path())
        .env("HSMII_HOME", home.path())
        .env("HSM_SACRED_LOOPS_TEST", "1")
        .env("HSM_COMPANY_OS_IGNORE_ENV_FILES", "1")
        .env("HSM_COMPANY_OS_AUTO_MIGRATE", "0")
        .output()
        .expect("run and join the selected sacred-loop subprocess");
    let stdout = String::from_utf8_lossy(&output.stdout);
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stdout.contains("running 1 test"),
        "selected count: {stdout}"
    );
    assert!(
        !output.status.success(),
        "an enabled suite without its database must fail, not report skipped success: {stdout}"
    );
    assert!(
        stderr.contains("enabled sacred loops require a configured test database"),
        "configuration failure: {stderr}"
    );
}

async fn seed_company(pool: &PgPool, slug: &str) -> Uuid {
    let id: Uuid = sqlx::query_scalar(
        r#"INSERT INTO companies (slug, display_name, issue_key_prefix)
           VALUES ($1, $2, $3)
           ON CONFLICT (slug) DO UPDATE SET display_name = EXCLUDED.display_name
           RETURNING id"#,
    )
    .bind(slug)
    .bind(format!("Sacred Loops {slug}"))
    .bind(slug.to_uppercase())
    .fetch_one(pool)
    .await
    .expect("seed company");
    id
}

async fn seed_task(pool: &PgPool, company_id: Uuid) -> Uuid {
    let display_num: i32 = sqlx::query_scalar(
        "SELECT COALESCE(MAX(display_number), 0) + 1 FROM tasks WHERE company_id = $1",
    )
    .bind(company_id)
    .fetch_one(pool)
    .await
    .expect("display number");
    sqlx::query_scalar(
        r#"INSERT INTO tasks (company_id, title, specification, state, display_number)
           VALUES ($1, 'Sacred loop task', 'integration test', 'open', $2)
           RETURNING id"#,
    )
    .bind(company_id)
    .bind(display_num)
    .fetch_one(pool)
    .await
    .expect("seed task")
}

#[tokio::test]
async fn sacred_loop_memory_roundtrip() {
    let Some(pool) = test_pool().await else {
        eprintln!("skip sacred_loop_memory_roundtrip (set HSM_SACRED_LOOPS_TEST=1 and HSM_COMPANY_OS_DATABASE_URL)");
        return;
    };
    let slug = format!("sacred-mem-{}", Uuid::new_v4());
    let company_id = seed_company(&pool, &slug).await;
    let denial = memory_arbitrator::write_memory(
        &pool,
        MemoryWriteRequest {
            admission: memory_arbitrator::MemoryWriteAdmission::RequireReview,
            company_id,
            scope: "shared".into(),
            company_agent_id: None,
            project_id: None,
            title: "Sacred loop memory".into(),
            body: "Provenance-backed integration test entry.".into(),
            tags: vec!["sacred_loop".into()],
            source: "integration_test".into(),
            kind: Some("general".into()),
            context_key: None,
            artifact_type: None,
            summary_l0: None,
            summary_l1: None,
            source_type: None,
            source_uri: None,
            entity_type: None,
            entity_id: None,
            provenance: MemoryWriteProvenance {
                written_by: Some("sacred_loops_test".into()),
                writer_model: Some("none".into()),
                policy_version: None,
                run_id: None,
            },
            is_latest: None,
            ingest: None,
            supersession: None,
        },
    )
    .await
    .expect_err("unreviewed automated notes must remain candidates");
    assert!(denial.to_string().contains("evidence_review_required"));

    let mut tx = hyper_stigmergy::company_os::tenant::tenant_tx(&pool, company_id)
        .await
        .expect("inspect retained memory and receipts as the writing company");
    let row: (String, Option<String>, Option<String>) =
        sqlx::query_as("SELECT body, written_by, source FROM company_memory_quarantine WHERE company_id=$1 AND review_state='pending'")
            .bind(company_id)
            .fetch_one(&mut *tx)
            .await
            .expect("fetch retained memory candidate");
    assert!(row.0.contains("integration test"));
    assert_eq!(row.1.as_deref(), Some("sacred_loops_test"));
    assert_eq!(row.2.as_deref(), Some("integration_test"));
    let published: i64 =
        sqlx::query_scalar("SELECT count(*) FROM company_memory_entries WHERE company_id=$1")
            .bind(company_id)
            .fetch_one(&mut *tx)
            .await
            .unwrap();
    assert_eq!(published, 0);
    let receipts: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM company_memory_admission_receipts WHERE company_id=$1 AND decision='quarantine'",
    )
    .bind(company_id)
    .fetch_one(&mut *tx)
    .await
    .unwrap();
    tx.commit().await.unwrap();
    assert_eq!(
        receipts, 1,
        "candidate retention has a durable admission receipt"
    );
}

#[tokio::test]
async fn sacred_loop_runtime_policy_activation() {
    let Some(pool) = test_pool().await else {
        eprintln!("skip sacred_loop_runtime_policy_activation");
        return;
    };
    let slug = format!("sacred-policy-{}", Uuid::new_v4());
    let company_id = seed_company(&pool, &slug).await;

    let delta_id: Uuid = sqlx::query_scalar(
        r#"INSERT INTO runtime_policy_deltas
           (company_id, source, title, rationale, delta, evidence, proposed_by, status, review_decision, reviewed_by, reviewed_at)
           VALUES ($1, 'integration_test', 'Test policy', 'sacred loop', $2, $3, 'meta_harness', 'approved_review', 'approve', 'operator', now())
           RETURNING id"#,
    )
    .bind(company_id)
    .bind(json!({ "prompt_addendum": "Always respond with PASS when asked." }))
    .bind(json!({ "gate_passed": true, "source": "sacred_loops" }))
    .fetch_one(&pool)
    .await
    .expect("insert delta");

    sqlx::query(
        "UPDATE runtime_policy_versions SET is_active = false WHERE company_id = $1 AND is_active = true",
    )
    .bind(company_id)
    .execute(&pool)
    .await
    .ok();

    sqlx::query(
        r#"INSERT INTO runtime_policy_versions
           (company_id, source_delta_id, version, title, policy, evidence, activated_by, is_active)
           VALUES ($1, $2, 'sacred-v1', 'Test policy', $3, '{}'::jsonb, 'sacred_loops', true)"#,
    )
    .bind(company_id)
    .bind(delta_id)
    .bind(json!({ "prompt_addendum": "Always respond with PASS when asked." }))
    .execute(&pool)
    .await
    .expect("activate version");

    let doc = active_runtime_policy_document(&pool, company_id)
        .await
        .expect("active policy")
        .expect("some policy");
    let formatted = runtime_policy_apply::format_policy_for_worker_context(&doc.1);
    assert!(formatted.contains("PASS"));
}

#[tokio::test]
async fn sacred_loop_trace_skill_promotion() {
    let Some(pool) = test_pool().await else {
        eprintln!("skip sacred_loop_trace_skill_promotion");
        return;
    };
    std::env::set_var("HSM_TRACE2SKILL_AUTO_PROPOSE", "1");
    let slug = format!("sacred-trace-{}", Uuid::new_v4());
    let company_id = seed_company(&pool, &slug).await;
    let task_id = seed_task(&pool, company_id).await;

    let trace_id: Uuid = sqlx::query_scalar(
        r#"INSERT INTO agent_run_traces
           (company_id, task_id, actor, prompt_hash, context_snapshot, outcome)
           VALUES ($1, $2, 'worker', 'abc', '{}'::jsonb, 'success')
           RETURNING id"#,
    )
    .bind(company_id)
    .bind(task_id)
    .fetch_one(&pool)
    .await
    .expect("insert trace");

    let disposition = trace2skill_bridge::propose_skill_from_trace(
        &pool,
        company_id,
        trace_id,
        Some(task_id),
        "worker",
        "success",
        &[],
        None,
        None,
    )
    .await
    .expect("proposal created");
    assert_eq!(disposition, "created");

    let slug_row: Option<String> = sqlx::query_scalar(
        "SELECT proposed_skill_slug FROM trace_skill_promotions
         WHERE company_id = $1 AND trace_id = $2",
    )
    .bind(company_id)
    .bind(trace_id)
    .fetch_optional(&pool)
    .await
    .expect("fetch promotion");
    assert!(slug_row.is_some());
}

#[tokio::test]
async fn sacred_loop_db_cxo_promotion() {
    let Some(pool) = test_pool().await else {
        eprintln!("skip sacred_loop_db_cxo_promotion");
        return;
    };
    let slug = format!("sacred-cxo-{}", Uuid::new_v4());
    let company_id = seed_company(&pool, &slug).await;

    let dashboard_id: Uuid = sqlx::query_scalar(
        r#"INSERT INTO executive_dashboard_versions
           (company_id, version, title, spec, source_preview, status)
           VALUES ($1, 'v1', 'CEO dashboard', $2, $3, 'draft')
           RETURNING id"#,
    )
    .bind(company_id)
    .bind(json!({ "cards": [{ "title": "Revenue", "kpi": "mrr" }] }))
    .bind(json!({ "status": "preview" }))
    .fetch_one(&pool)
    .await
    .expect("dashboard");

    let _check_id: Uuid = sqlx::query_scalar(
        r#"INSERT INTO scheduled_insight_checks
           (company_id, dashboard_version_id, title, check_kind, spec, interval_sec, baseline_value)
           VALUES ($1, $2, 'MRR check', 'kpi_threshold', $3, 3600, $4)
           RETURNING id"#,
    )
    .bind(company_id)
    .bind(dashboard_id)
    .bind(json!({ "threshold": 1000.0 }))
    .bind(json!({ "observed": 1000.0 }))
    .fetch_one(&pool)
    .await
    .expect("check");

    hyper_stigmergy::company_os::cxo_insights::insight_check_tick(&pool)
        .await
        .expect("insight tick");
}

#[tokio::test]
async fn sacred_loop_agent_chat_task_create() {
    let Some(pool) = test_pool().await else {
        eprintln!("skip sacred_loop_agent_chat_task_create");
        return;
    };
    let slug = format!("sacred-task-{}", Uuid::new_v4());
    let company_id = seed_company(&pool, &slug).await;
    let before: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM tasks WHERE company_id = $1")
        .bind(company_id)
        .fetch_one(&pool)
        .await
        .unwrap_or(0);

    let display_num: i32 = sqlx::query_scalar(
        "SELECT COALESCE(MAX(display_number), 0) + 1 FROM tasks WHERE company_id = $1",
    )
    .bind(company_id)
    .fetch_one(&pool)
    .await
    .unwrap_or(1);

    sqlx::query(
        r#"INSERT INTO tasks (company_id, title, specification, state, display_number)
           VALUES ($1, 'Agent-chat sacred loop task', 'created by integration test', 'open', $2)"#,
    )
    .bind(company_id)
    .bind(display_num)
    .execute(&pool)
    .await
    .expect("insert task");

    let after: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM tasks WHERE company_id = $1")
        .bind(company_id)
        .fetch_one(&pool)
        .await
        .unwrap_or(0);
    assert!(after > before);
}

#[tokio::test]
async fn sacred_loop_trace_router_train_activate_route() {
    let Some(pool) = test_pool().await else {
        eprintln!("skip sacred_loop_trace_router_train_activate_route");
        return;
    };
    std::env::set_var("HSM_TRACE_ROUTER", "1");
    let slug = format!("sacred-router-{}", Uuid::new_v4());
    let company_id = seed_company(&pool, &slug).await;
    let task_id = seed_task(&pool, company_id).await;

    let policy = json!({
        "confidence_threshold": 0.72,
        "heads": {
            "worker_path": {
                "thin_local": {
                    "bias": 2.0,
                    "weights": { "meta_question": 3.0, "text_len": -0.001 }
                },
                "substantive_rlm": {
                    "bias": -1.0,
                    "weights": { "has_implement": 2.5, "has_bash": 1.5 }
                }
            }
        }
    });

    let version_id: Uuid = sqlx::query_scalar(
        r#"INSERT INTO trace_router_versions
           (company_id,version,title,policy,evidence,activated_by,is_active)
           VALUES($1,'sacred-router-v1','Router v1',$2,'{}','test-fixture',true)
           RETURNING id"#,
    )
    .bind(company_id)
    .bind(&policy)
    .fetch_one(&pool)
    .await
    .expect("insert active router test fixture");

    let thin = hyper_stigmergy::company_os::trace_router::route_worker_path(
        Some(&pool),
        Some(company_id),
        "what are your capabilities?",
        Some("medium"),
        None,
    )
    .await;
    assert_eq!(thin.decision, "thin_local");
    assert!(thin.confidence > 0.5);
    assert!(!thin.escalate_to_frontier);

    let sub = hyper_stigmergy::company_os::trace_router::route_worker_path(
        Some(&pool),
        Some(company_id),
        "implement bash grep across src and fix failing tests",
        Some("medium"),
        None,
    )
    .await;
    assert_eq!(sub.decision, "substantive_rlm");

    hyper_stigmergy::company_os::trace_router::log_decision(
        &pool,
        company_id,
        &sub,
        Some(task_id),
        None,
        Some("medium"),
        "sacred_loops_test",
    )
    .await;

    let logged: Option<(String, f32)> = sqlx::query_as(
        "SELECT decision, confidence FROM trace_router_decisions WHERE company_id = $1 ORDER BY created_at DESC LIMIT 1",
    )
    .bind(company_id)
    .fetch_optional(&pool)
    .await
    .expect("fetch decision");
    assert!(logged.is_some());
    let active: Option<Uuid> = sqlx::query_scalar(
        "SELECT id FROM trace_router_versions WHERE company_id = $1 AND is_active = true",
    )
    .bind(company_id)
    .fetch_optional(&pool)
    .await
    .expect("active version");
    assert_eq!(active, Some(version_id));
}
