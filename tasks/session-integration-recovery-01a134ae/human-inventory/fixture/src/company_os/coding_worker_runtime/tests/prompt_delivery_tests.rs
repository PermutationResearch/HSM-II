//! Joined process + database failure tests. Requires macOS containment and the
//! root Postgres test harness; contract-only tests do not exercise these paths.
use super::*;

async fn run_delivery_fixture(
    pool: &PgPool,
    mode: &str,
    current_lease: bool,
) -> (RlmWorkerRun, Vec<String>) {
    let _env_lock = crate::company_os::tool_cycle_journal::credential_env_lock_for_tests().await;
    const KEYS: &[&str] = &[
        "HSM_CODING_WORKER_CMD",
        "HSM_CODING_WORKER_EXEC_ALLOWLIST",
        "HSM_CODING_WORKER_ARGS",
        "HSM_CODING_WORKER_ENV",
        "HSM_CODING_WORKER_TTL_MS",
        "HSM_CODING_WORKER_VERSION",
        "HSM_WORKER_KILL_GLOBAL",
        "HSM_WORKER_KILL_COMPANIES",
        "HSM_WORKER_KILL_ADAPTERS",
        "HSM_WORKER_KILL_VERSIONS",
        "HSM_WORKER_KILL_RUNS",
        "EXPECTED_WORKSPACE",
        "WORKER_FIXTURE_MODE",
    ];
    let _restore = EnvRestore::capture(KEYS);
    let workspace = tempfile::tempdir().unwrap();
    let root = workspace.path().canonicalize().unwrap();
    std::fs::write(
        root.join("payload.txt"),
        "must not be read before delivery evidence\n",
    )
    .unwrap();
    let worker = write_protocol_fixture_worker(&root);
    std::env::set_var("HSM_CODING_WORKER_CMD", "/bin/bash");
    std::env::set_var("HSM_CODING_WORKER_EXEC_ALLOWLIST", "/bin/bash");
    std::env::set_var("HSM_CODING_WORKER_ARGS", worker);
    std::env::set_var(
        "HSM_CODING_WORKER_ENV",
        "EXPECTED_WORKSPACE,WORKER_FIXTURE_MODE",
    );
    std::env::set_var("HSM_CODING_WORKER_TTL_MS", "10000");
    for key in &KEYS[5..11] {
        std::env::remove_var(key);
    }
    std::env::set_var("EXPECTED_WORKSPACE", &root);
    std::env::set_var("WORKER_FIXTURE_MODE", mode);

    let company_id: Uuid = sqlx::query_scalar(
        "INSERT INTO companies(slug,display_name) VALUES($1,'Delivery fixture') RETURNING id",
    )
    .bind(format!("delivery-{}", Uuid::new_v4()))
    .fetch_one(pool)
    .await
    .unwrap();
    let task_id: Uuid = sqlx::query_scalar(
        "INSERT INTO tasks(company_id,title,display_number,state) VALUES($1,'Delivery fixture',1,'in_progress') RETURNING id",
    ).bind(company_id).fetch_one(pool).await.unwrap();
    let run_id = Uuid::new_v4();
    let generation = Uuid::new_v4();
    sqlx::query(
        r#"INSERT INTO agent_runs(id,company_id,task_id,external_system,status,meta,
               native_session_id,worker_lease_generation,worker_lease_expires_at,worker_lease_heartbeat_at)
           VALUES($1,$2,$3,'hsm','running',jsonb_build_object('dispatch_generation',$4::text),
               'delivery-fixture',$4,
               CASE WHEN $5 THEN now()+interval '5 minutes' ELSE now()-interval '1 second' END,now())"#,
    ).bind(run_id).bind(company_id).bind(task_id).bind(generation).bind(current_lease)
        .execute(pool).await.unwrap();
    let outcome = run_execute_worker_coding_in_workspace_with_runtime(
        pool,
        task_id,
        company_id,
        run_id,
        generation,
        "delivery-fixture",
        None,
        "Read the scoped payload only after host admission.",
        root.to_string_lossy().into_owned(),
        WorkerLane::Lite,
        LaneConfig::hardened().with_host_model_binding(Some(test_host_model_binding())),
        |_| Ok(()),
        std::future::pending(),
        false,
        true,
    )
    .await;
    let kinds = sqlx::query_scalar(
        "SELECT event_type FROM task_events WHERE company_id=$1 AND task_id=$2 AND event_type IN ('coding_worker_prompt_supplied','coding_worker_tool') ORDER BY seq",
    ).bind(company_id).bind(task_id).fetch_all(pool).await.unwrap();
    (outcome, kinds)
}

#[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
async fn invalid_handshake_never_creates_a_delivery_receipt(pool: PgPool) {
    let (outcome, kinds) = run_delivery_fixture(&pool, "bad_handshake", true).await;
    assert!(
        outcome.log_append.contains("handshake rejected"),
        "{}",
        outcome.log_append
    );
    assert_eq!(outcome.run_status, "error");
    assert_eq!(outcome.tool_calls, 0);
    assert!(kinds.is_empty());
}

#[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
async fn stale_dispatch_cannot_process_queued_tools_without_delivery_evidence(pool: PgPool) {
    let (outcome, kinds) = run_delivery_fixture(&pool, "success_read", false).await;
    assert!(
        outcome
            .log_append
            .contains("prompt delivery receipt persistence failed"),
        "{}",
        outcome.log_append
    );
    assert_eq!(outcome.run_status, "error");
    assert_eq!(outcome.tool_calls, 0);
    assert!(
        kinds.is_empty(),
        "stale generation cannot record input or tool execution"
    );
}
