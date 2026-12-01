use std::ffi::OsString;
use std::process::Stdio;

use super::*;
#[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
async fn native_reclaim_replays_private_provider_response_through_fresh_agent_loop(pool: PgPool) {
    let _env = crate::company_os::tool_cycle_journal::credential_env_lock_for_tests().await;
    let _credentials = RestoredEnvVar::set(
        "HSM_COMPANY_CREDENTIALS_KEY",
        "base64:AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA=",
    );
    let _credentials_id = RestoredEnvVar::set(
        "HSM_COMPANY_CREDENTIALS_KEY_ID",
        "native-reclaim-agent-loop-test",
    );

    let (company_id, task_id) =
        seed_native_receipt_task(&pool, "native-reclaim-agent-loop-response").await;
    let first = begin_native_worker_dispatch(
        &pool,
        task_id,
        company_id,
        NativeWorkerDispatchIdentity::new(),
        "worker-test",
        "hsm_native_worker",
        crate::company_os::worker_lane::WorkerLane::Full,
    )
    .await
    .expect("start original native worker");

    // This is the state that survived the first process after the
    // provider gave an explicit terminal response but before it could
    // settle the worker. It deliberately contains no provider capability
    // that could authorize a second network request.
    let first_scope = native_worker_private_tool_cycle_scope(
        pool.clone(),
        company_id,
        task_id,
        first.identity(),
        first.native_session_id().to_string(),
    )
    .expect("construct original private scope");
    let mut original_registry = crate::tools::registry::ToolRegistry::new_with_permissions(
        crate::tools::tool_permissions::ToolPermissionContext::permissive(),
    );
    original_registry.set_private_tool_cycle_journal_scope(first_scope);
    assert!(original_registry
        .checkpoint_private_provider_dispatch_intent(0)
        .await
        .expect("persist first-process provider intent"));
    let final_message = "Recovered final response without a second provider request.";
    original_registry
        .checkpoint_private_provider_accepted_response(
            0,
            &format!(
                r#"{{"tool":"finalize_response","parameters":{{"message":"{final_message}"}}}}"#
            ),
        )
        .await
        .expect("persist first-process accepted provider response");
    drop(original_registry);

    sqlx::query(
        "UPDATE agent_runs SET worker_lease_expires_at=NOW()-interval '1 second' WHERE id=$1",
    )
    .bind(first.identity().run_id)
    .execute(&pool)
    .await
    .expect("expire crashed worker lease");
    let reclaimed = begin_native_worker_dispatch_with_resume(
        &pool,
        task_id,
        company_id,
        NativeWorkerDispatchIdentity::new(),
        "worker-test",
        "hsm_native_worker",
        crate::company_os::worker_lane::WorkerLane::Full,
        true,
    )
    .await
    .expect("reclaim exact native run");
    assert!(reclaimed.reclaimed());
    assert_eq!(reclaimed.identity().run_id, first.identity().run_id);
    assert_eq!(reclaimed.native_session_id(), first.native_session_id());

    // Fresh construction models the replacement worker process: it has no
    // in-memory conversation or provider state, only the authenticated
    // reclaimed run/session journal.
    let home = tempfile::tempdir().expect("fresh agent home");
    let mut recovered_agent = PrivateRecoveryTestAgent::initialize_fresh(home.path())
        .await
        .expect("construct replacement agent");
    recovered_agent
        .tool_registry
        .set_private_tool_cycle_journal_scope(
            native_worker_private_tool_cycle_scope(
                pool.clone(),
                company_id,
                task_id,
                reclaimed.identity(),
                reclaimed.native_session_id().to_string(),
            )
            .expect("construct reclaimed private scope"),
        );
    let usage_before = recovered_agent.llm.usage_snapshot();
    let reply = tokio::time::timeout(
        std::time::Duration::from_secs(15),
        recovered_agent.handle_message(Message {
            id: format!("reclaimed-worker-{task_id}"),
            platform: Platform::Web,
            channel_id: "company-os".to_string(),
            channel_name: Some("company-os".to_string()),
            user_id: "worker-test".to_string(),
            user_name: "worker-test".to_string(),
            content: "/agent ## Your execution identity\ncontinue recovered task".to_string(),
            timestamp: Utc::now(),
            attachments: Vec::new(),
            reply_to: None,
            thread_workspace_root: None,
        }),
    )
    .await
    .expect("replayed provider response must not wait on a provider")
    .expect("fresh agent loop completes from private replay");
    assert!(reply.starts_with(final_message));
    assert_eq!(
        recovered_agent.llm.usage_snapshot(),
        usage_before,
        "the fresh process must consume the encrypted response without llm.chat"
    );

    let public_records: serde_json::Value = sqlx::query_scalar(
        "SELECT jsonb_agg(public_metadata) FROM company_tool_cycle_checkpoints WHERE company_id=$1 AND run_id=$2 AND cycle_session_id=$3",
    )
    .bind(company_id)
    .bind(reclaimed.identity().run_id)
    .bind(reclaimed.native_session_id())
    .fetch_one(&pool)
    .await
    .expect("load public replay records");
    let public_text = public_records.to_string();
    assert!(public_text.contains("provider_resume_receipt"));
    assert!(!public_text.contains(final_message));
    assert!(!public_text.contains("native-provider-key"));
}

pub(super) struct RestoredEnvVar {
    key: &'static str,
    previous: Option<OsString>,
}

impl RestoredEnvVar {
    pub(super) fn set(key: &'static str, value: &str) -> Self {
        let previous = std::env::var_os(key);
        std::env::set_var(key, value);
        Self { key, previous }
    }
}

impl Drop for RestoredEnvVar {
    fn drop(&mut self) {
        match self.previous.take() {
            Some(value) => std::env::set_var(self.key, value),
            None => std::env::remove_var(self.key),
        }
    }
}

#[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
async fn recovered_last_turn_tool_skips_unjournaled_finalize_fallback(pool: PgPool) {
    let _env = crate::company_os::tool_cycle_journal::credential_env_lock_for_tests().await;
    let _max_turns = RestoredEnvVar::set("HSM_HERMES_MAX_TURNS", "1");
    let _credentials = RestoredEnvVar::set(
        "HSM_COMPANY_CREDENTIALS_KEY",
        "base64:AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA=",
    );
    let _credentials_id = RestoredEnvVar::set(
        "HSM_COMPANY_CREDENTIALS_KEY_ID",
        "native-reclaim-last-turn-tool-test",
    );

    let (company_id, task_id) =
        seed_native_receipt_task(&pool, "native-reclaim-last-turn-tool").await;
    let first = begin_native_worker_dispatch(
        &pool,
        task_id,
        company_id,
        NativeWorkerDispatchIdentity::new(),
        "worker-test",
        "hsm_native_worker",
        crate::company_os::worker_lane::WorkerLane::Full,
    )
    .await
    .expect("start original native worker");
    let first_scope = native_worker_private_tool_cycle_scope(
        pool.clone(),
        company_id,
        task_id,
        first.identity(),
        first.native_session_id().to_string(),
    )
    .expect("construct original private scope");
    let mut original_registry = crate::tools::registry::ToolRegistry::new_with_permissions(
        crate::tools::tool_permissions::ToolPermissionContext::permissive(),
    );
    original_registry.set_private_tool_cycle_journal_scope(first_scope);
    assert!(original_registry
        .checkpoint_private_provider_dispatch_intent(0)
        .await
        .expect("persist first-process provider intent"));
    original_registry
        .checkpoint_private_provider_accepted_response(
            0,
            r#"{"tool":"system_info","parameters":{}}"#,
        )
        .await
        .expect("persist accepted non-finalizing tool response");
    drop(original_registry);

    sqlx::query(
        "UPDATE agent_runs SET worker_lease_expires_at=NOW()-interval '1 second' WHERE id=$1",
    )
    .bind(first.identity().run_id)
    .execute(&pool)
    .await
    .expect("expire crashed worker lease");
    let reclaimed = begin_native_worker_dispatch_with_resume(
        &pool,
        task_id,
        company_id,
        NativeWorkerDispatchIdentity::new(),
        "worker-test",
        "hsm_native_worker",
        crate::company_os::worker_lane::WorkerLane::Full,
        true,
    )
    .await
    .expect("reclaim exact native run");
    assert!(reclaimed.reclaimed());

    let home = tempfile::tempdir().expect("fresh agent home");
    let mut recovered_agent = PrivateRecoveryTestAgent::initialize_fresh(home.path())
        .await
        .expect("construct replacement agent");
    recovered_agent
        .tool_registry
        .set_private_tool_cycle_journal_scope(
            native_worker_private_tool_cycle_scope(
                pool.clone(),
                company_id,
                task_id,
                reclaimed.identity(),
                reclaimed.native_session_id().to_string(),
            )
            .expect("construct reclaimed private scope"),
        );
    let usage_before = recovered_agent.llm.usage_snapshot();
    let reply = tokio::time::timeout(
        std::time::Duration::from_secs(15),
        recovered_agent.handle_message(Message {
            id: format!("reclaimed-last-turn-worker-{task_id}"),
            platform: Platform::Web,
            channel_id: "company-os".to_string(),
            channel_name: Some("company-os".to_string()),
            user_id: "worker-test".to_string(),
            user_name: "worker-test".to_string(),
            content: "/agent ## Your execution identity\ncontinue recovered task".to_string(),
            timestamp: Utc::now(),
            attachments: Vec::new(),
            reply_to: None,
            thread_workspace_root: None,
        }),
    )
    .await
    .expect("last-turn replay must not wait on a provider")
    .expect("fresh agent loop completes after replayed tool");
    // The max-turn path synthesizes its answer locally from the durable tool
    // trace instead of asking a provider for one. Pin the two markers of that
    // artifact rather than a prose sentence: the earlier literal this assertion
    // used existed nowhere in the codebase, so it could only ever fail, and a
    // bare `contains` reported that as "no artifact" instead of showing what
    // was actually returned.
    assert!(
        reply.contains("## Work result") && reply.contains("final synthesis pending"),
        "expected the locally synthesized max-turn artifact, got: {reply}"
    );
    assert_eq!(
        recovered_agent.llm.usage_snapshot(),
        usage_before,
        "private recovery must not call the unjournaled post-loop llm.chat fallback"
    );
}

/// A scout (Lite) run gets the lane's 4 turns, not the 10 the ambient
/// `HSM_HERMES_MAX_TURNS` asks for. Four journaled tool turns replay without a
/// provider. The loop's stop event must report the lane cap: a recovery scope
/// with no fifth journaled response also ends the run without a provider, so
/// the reply alone cannot tell a capped loop from an uncapped one.
#[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
async fn lite_lane_caps_the_native_loop_below_the_ambient_turn_setting(pool: PgPool) {
    let _env = crate::company_os::tool_cycle_journal::credential_env_lock_for_tests().await;
    let _max_turns = RestoredEnvVar::set("HSM_HERMES_MAX_TURNS", "10");
    // Four identical replayed calls would otherwise trip the repeat guard first.
    let _loop_guard = RestoredEnvVar::set("HSM_WORKER_LOOP_GUARD", "off");
    let _credentials = RestoredEnvVar::set(
        "HSM_COMPANY_CREDENTIALS_KEY",
        "base64:AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA=",
    );
    let _credentials_id =
        RestoredEnvVar::set("HSM_COMPANY_CREDENTIALS_KEY_ID", "lite-lane-turn-cap-test");
    let lane = crate::company_os::worker_lane::WorkerLane::Lite;

    let (company_id, task_id) = seed_native_receipt_task(&pool, "lite-lane-turn-cap").await;
    let first = begin_native_worker_dispatch(
        &pool,
        task_id,
        company_id,
        NativeWorkerDispatchIdentity::new(),
        "worker-test",
        "hsm_native_worker",
        lane,
    )
    .await
    .expect("start original native worker");
    let first_scope = native_worker_private_tool_cycle_scope(
        pool.clone(),
        company_id,
        task_id,
        first.identity(),
        first.native_session_id().to_string(),
    )
    .expect("construct original private scope");
    let mut original_registry = crate::tools::registry::ToolRegistry::new_with_permissions(
        crate::tools::tool_permissions::ToolPermissionContext::permissive(),
    );
    original_registry.set_private_tool_cycle_journal_scope(first_scope);
    for turn in 0..4 {
        assert!(original_registry
            .checkpoint_private_provider_dispatch_intent(turn)
            .await
            .expect("persist provider intent"));
        original_registry
            .checkpoint_private_provider_accepted_response(
                turn,
                r#"{"tool":"system_info","parameters":{}}"#,
            )
            .await
            .expect("persist accepted non-finalizing tool response");
    }
    drop(original_registry);

    sqlx::query(
        "UPDATE agent_runs SET worker_lease_expires_at=NOW()-interval '1 second' WHERE id=$1",
    )
    .bind(first.identity().run_id)
    .execute(&pool)
    .await
    .expect("expire crashed worker lease");
    let reclaimed = begin_native_worker_dispatch_with_resume(
        &pool,
        task_id,
        company_id,
        NativeWorkerDispatchIdentity::new(),
        "worker-test",
        "hsm_native_worker",
        lane,
        true,
    )
    .await
    .expect("reclaim exact native run");

    let home = tempfile::tempdir().expect("fresh agent home");
    let mut agent = PrivateRecoveryTestAgent::initialize_fresh(home.path())
        .await
        .expect("construct replacement agent");
    agent.tool_registry.set_private_tool_cycle_journal_scope(
        native_worker_private_tool_cycle_scope(
            pool.clone(),
            company_id,
            task_id,
            reclaimed.identity(),
            reclaimed.native_session_id().to_string(),
        )
        .expect("construct reclaimed private scope"),
    );
    apply_worker_lane_turn_cap(&mut agent, lane);
    let mut events = crate::runtime_control::subscribe_completions();
    let usage_before = agent.llm.usage_snapshot();
    let reply = tokio::time::timeout(
        std::time::Duration::from_secs(15),
        agent.handle_message(Message {
            id: format!("lite-lane-turn-cap-{task_id}"),
            platform: Platform::Web,
            channel_id: "company-os".to_string(),
            channel_name: Some("company-os".to_string()),
            user_id: "worker-test".to_string(),
            user_name: "worker-test".to_string(),
            content: "/agent ## Your execution identity\ncontinue recovered task".to_string(),
            timestamp: Utc::now(),
            attachments: Vec::new(),
            reply_to: None,
            thread_workspace_root: None,
        }),
    )
    .await
    .expect("a capped Lite run must not wait on a fifth provider turn")
    .expect("Lite agent loop completes at its lane cap");
    assert!(
        reply.contains("## Work result") && reply.contains("final synthesis pending"),
        "expected the locally synthesized turn-cap artifact, got: {reply}"
    );
    assert_eq!(
        agent.llm.usage_snapshot(),
        usage_before,
        "a Lite run must stop at 4 replayed turns instead of asking a provider for a fifth"
    );
    let mut stops = Vec::new();
    loop {
        match events.try_recv() {
            Ok(event)
                if event.event_type == crate::personal::enhanced_agent::AGENT_LOOP_STOP_EVENT =>
            {
                stops.push(event.input.unwrap_or_default());
            }
            Ok(_) | Err(tokio::sync::broadcast::error::TryRecvError::Lagged(_)) => {}
            Err(_) => break,
        }
    }
    assert!(
        stops.iter().any(|stop| stop["reason"] == "turn_cap"
            && stop["max_turns"] == 4
            && stop["turns_used"] == 4),
        "the Lite run must stop on its lane cap of 4 turns; stop events: {stops:?}"
    );
}

const PROCESS_RESTART_CHILD_MODE: &str = "HSM_QD7_PROCESS_RESTART_CHILD_MODE";
const PROCESS_RESTART_DATABASE_URL: &str = "HSM_QD7_PROCESS_RESTART_DATABASE_URL";
const PROCESS_RESTART_COMPANY_ID: &str = "HSM_QD7_PROCESS_RESTART_COMPANY_ID";
const PROCESS_RESTART_TASK_ID: &str = "HSM_QD7_PROCESS_RESTART_TASK_ID";
const PROCESS_RESTART_ORIGINAL_RUN_ID: &str = "HSM_QD7_PROCESS_RESTART_ORIGINAL_RUN_ID";
const PROCESS_RESTART_ORIGINAL_SESSION_ID: &str = "HSM_QD7_PROCESS_RESTART_ORIGINAL_SESSION_ID";
const PROCESS_RESTART_CALL_ID: &str = "qd7-process-restart-stable-effect";
const PROCESS_RESTART_EVENT: &str = "qd7_process_restart_side_effect";
const PROCESS_RESTART_KEY: &str = "base64:AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA=";

struct ProcessRestartSideEffectTool {
    pool: PgPool,
    company_id: Uuid,
    task_id: Uuid,
}

#[async_trait::async_trait]
impl Tool for ProcessRestartSideEffectTool {
    fn name(&self) -> &str {
        "process_restart_side_effect"
    }

    fn description(&self) -> &str {
        "Records the durable database effect used by the native process-restart acceptance harness"
    }

    fn parameters_schema(&self) -> Value {
        json!({"type":"object","additionalProperties":false})
    }

    fn annotations(&self) -> crate::tools::ToolAnnotations {
        crate::tools::ToolAnnotations {
            safety: Some("mutating".to_string()),
            effect: Some("database_mutation".to_string()),
            permissions: vec!["database:write".to_string()],
            approval: Some("none".to_string()),
            compaction: None,
        }
    }

    async fn execute(&self, _params: Value) -> ToolOutput {
        crate::company_os::execution_log::append(
            &self.pool,
            self.task_id,
            self.company_id,
            PROCESS_RESTART_EVENT,
            "qd7-process-restart-child",
            json!({"call_id": PROCESS_RESTART_CALL_ID}),
        )
        .await
        .expect("record process-restart side effect");
        ToolOutput::success("durable process-restart effect")
    }
}

fn required_process_restart_uuid(name: &'static str) -> Uuid {
    Uuid::parse_str(&std::env::var(name).unwrap_or_else(|_| panic!("missing {name}")))
        .unwrap_or_else(|error| panic!("invalid {name}: {error}"))
}

async fn connect_process_restart_child_pool() -> PgPool {
    let database_url =
        std::env::var(PROCESS_RESTART_DATABASE_URL).expect("missing process-restart database URL");
    sqlx::postgres::PgPoolOptions::new()
        .max_connections(4)
        .connect(&database_url)
        .await
        .expect("connect process-restart child to isolated database")
}

fn process_restart_child_command(
    mode: &str,
    database_url: &str,
    company_id: Uuid,
    task_id: Uuid,
    checkpoint_dir: &std::path::Path,
    receipt_dir: &std::path::Path,
) -> tokio::process::Command {
    let mut command = tokio::process::Command::new(
        std::env::current_exe().expect("resolve current Rust test executable"),
    );
    command
        .arg("native_process_restart_child")
        .arg("--ignored")
        .arg("--nocapture")
        .arg("--test-threads=1")
        .env(PROCESS_RESTART_CHILD_MODE, mode)
        .env(PROCESS_RESTART_DATABASE_URL, database_url)
        .env(PROCESS_RESTART_COMPANY_ID, company_id.to_string())
        .env(PROCESS_RESTART_TASK_ID, task_id.to_string())
        .env("HSM_COMPANY_CREDENTIALS_KEY", PROCESS_RESTART_KEY)
        .env(
            "HSM_COMPANY_CREDENTIALS_KEY_ID",
            "native-process-restart-acceptance",
        )
        .env("HSM_HARNESS_CHECKPOINT_DIR", checkpoint_dir)
        .env("HSM_HARNESS_TOOL_CHECKPOINT_DIR", receipt_dir)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    command
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "subprocess entry point for native_process_kill_restart_acceptance"]
async fn native_process_restart_child() {
    let Ok(mode) = std::env::var(PROCESS_RESTART_CHILD_MODE) else {
        eprintln!("process-restart child skipped: no harness mode");
        return;
    };
    let pool = connect_process_restart_child_pool().await;
    let company_id = required_process_restart_uuid(PROCESS_RESTART_COMPANY_ID);
    let task_id = required_process_restart_uuid(PROCESS_RESTART_TASK_ID);
    let resume_if_stale = mode == "restart";
    assert!(
        mode == "first" || resume_if_stale,
        "unknown child mode {mode}"
    );

    let admission = begin_native_worker_dispatch_with_resume(
        &pool,
        task_id,
        company_id,
        NativeWorkerDispatchIdentity::new(),
        "qd7-process-restart-child",
        "hsm_native_worker",
        crate::company_os::worker_lane::WorkerLane::Full,
        resume_if_stale,
    )
    .await
    .expect("admit process-restart child");
    assert!(admission.started(), "child must own execution authority");
    assert_eq!(admission.reclaimed(), resume_if_stale);

    if resume_if_stale {
        assert_eq!(
            admission.identity().run_id,
            required_process_restart_uuid(PROCESS_RESTART_ORIGINAL_RUN_ID),
            "replacement process must preserve the original run"
        );
        assert_eq!(
            admission.native_session_id(),
            std::env::var(PROCESS_RESTART_ORIGINAL_SESSION_ID)
                .expect("missing original native session"),
            "replacement process must preserve the original session"
        );
    }

    let scope = native_worker_private_tool_cycle_scope(
        pool.clone(),
        company_id,
        task_id,
        admission.identity(),
        admission.native_session_id().to_string(),
    )
    .expect("construct lease-bound process-restart journal");
    let mut registry = crate::tools::registry::ToolRegistry::new_with_permissions(
        crate::tools::tool_permissions::ToolPermissionContext::permissive(),
    );
    registry.register(Arc::new(ProcessRestartSideEffectTool {
        pool: pool.clone(),
        company_id,
        task_id,
    }));
    registry.set_private_tool_cycle_journal_scope(scope);
    registry
        .bind_private_tool_cycle_call(PROCESS_RESTART_CALL_ID, 0)
        .expect("bind stable process-restart call");
    let effect = registry
        .execute(ToolCall {
            name: "process_restart_side_effect".to_string(),
            parameters: json!({}),
            call_id: PROCESS_RESTART_CALL_ID.to_string(),
            harness_run: None,
            idempotency_key: Some(PROCESS_RESTART_CALL_ID.to_string()),
        })
        .await;
    assert!(effect.output.success, "{:?}", effect.output.error);
    assert_eq!(effect.output.result, "durable process-restart effect");

    let side_effects: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM task_events WHERE company_id=$1 AND task_id=$2 AND event_type=$3",
    )
    .bind(company_id)
    .bind(task_id)
    .bind(PROCESS_RESTART_EVENT)
    .fetch_one(&pool)
    .await
    .expect("count child side effects");
    assert_eq!(side_effects, 1, "restart must replay instead of execute");

    if resume_if_stale {
        settle_native_worker_run(
            &pool,
            task_id,
            company_id,
            admission.identity(),
            "qd7-process-restart-child",
            NativeWorkerTerminal::success(
                "hsm_native_worker",
                Some("recovered after real process kill"),
                Some("process-restart acceptance complete"),
                true,
            ),
        )
        .await
        .expect("replacement process settles successfully");
    } else {
        std::future::pending::<()>().await;
    }
}

#[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
async fn native_process_kill_restart_acceptance(pool: PgPool) {
    let _env = crate::company_os::tool_cycle_journal::credential_env_lock_for_tests().await;
    let _credentials = RestoredEnvVar::set("HSM_COMPANY_CREDENTIALS_KEY", PROCESS_RESTART_KEY);
    let _credentials_id = RestoredEnvVar::set(
        "HSM_COMPANY_CREDENTIALS_KEY_ID",
        "native-process-restart-acceptance",
    );
    let (company_id, task_id) =
        seed_native_receipt_task(&pool, "native-process-kill-restart").await;
    let database_name: String = sqlx::query_scalar("SELECT current_database()")
        .fetch_one(&pool)
        .await
        .expect("read isolated sqlx database name");
    let mut database_url = url::Url::parse(
        &std::env::var("DATABASE_URL").expect("DATABASE_URL is required for sqlx tests"),
    )
    .expect("parse test DATABASE_URL");
    database_url.set_path(&format!("/{database_name}"));
    let database_url = database_url.to_string();
    let evidence_home = tempfile::tempdir().expect("create process-restart evidence home");
    let checkpoint_dir = evidence_home.path().join("checkpoints");
    let receipt_dir = evidence_home.path().join("receipts");
    std::fs::create_dir_all(&checkpoint_dir).expect("create checkpoint directory");
    std::fs::create_dir_all(&receipt_dir).expect("create receipt directory");

    let mut first = process_restart_child_command(
        "first",
        &database_url,
        company_id,
        task_id,
        &checkpoint_dir,
        &receipt_dir,
    )
    .spawn()
    .expect("spawn first native worker process");

    let (original_identity, original_session) =
        tokio::time::timeout(std::time::Duration::from_secs(30), async {
            loop {
                if let Some(status) = first.try_wait().expect("poll first child") {
                    panic!("first child exited before kill boundary: {status}");
                }
                let ready: Option<(Uuid, Uuid, String)> = sqlx::query_as(
                    r#"SELECT run.id,run.worker_lease_generation,run.native_session_id
                       FROM agent_runs run
                       WHERE run.company_id=$1 AND run.task_id=$2
                         AND run.external_system='hsm' AND run.status='running'
                         AND EXISTS (
                             SELECT 1 FROM company_tool_cycle_checkpoints checkpoint
                             WHERE checkpoint.company_id=$1 AND checkpoint.task_id=$2
                               AND checkpoint.run_id=run.id AND checkpoint.record_kind='tool_result'
                         )"#,
                )
                .bind(company_id)
                .bind(task_id)
                .fetch_optional(&pool)
                .await
                .expect("poll durable first-process result");
                if let Some((run_id, generation, session)) = ready {
                    break (
                        NativeWorkerDispatchIdentity {
                            run_id,
                            dispatch_generation: generation,
                        },
                        session,
                    );
                }
                tokio::time::sleep(std::time::Duration::from_millis(50)).await;
            }
        })
        .await
        .expect("first process did not reach its durable effect boundary");

    let fresh_duplicate = begin_native_worker_dispatch_with_resume(
        &pool,
        task_id,
        company_id,
        NativeWorkerDispatchIdentity::new(),
        "qd7-process-restart-child",
        "hsm_native_worker",
        crate::company_os::worker_lane::WorkerLane::Full,
        true,
    )
    .await
    .expect("fresh duplicate reuses active admission");
    assert!(!fresh_duplicate.started());
    assert_eq!(fresh_duplicate.identity(), original_identity);

    first
        .start_kill()
        .expect("kill first native worker process");
    let killed = tokio::time::timeout(std::time::Duration::from_secs(10), first.wait())
        .await
        .expect("first native worker did not die after kill")
        .expect("wait for killed native worker");
    assert!(
        !killed.success(),
        "the crash boundary must kill process one"
    );

    sqlx::query(
        "UPDATE agent_runs SET worker_lease_expires_at=NOW()-interval '1 second' WHERE id=$1 AND company_id=$2",
    )
    .bind(original_identity.run_id)
    .bind(company_id)
    .execute(&pool)
    .await
    .expect("advance the killed process lease to expiration");

    let mut replacement = process_restart_child_command(
        "restart",
        &database_url,
        company_id,
        task_id,
        &checkpoint_dir,
        &receipt_dir,
    );
    replacement
        .env(
            PROCESS_RESTART_ORIGINAL_RUN_ID,
            original_identity.run_id.to_string(),
        )
        .env(PROCESS_RESTART_ORIGINAL_SESSION_ID, &original_session);
    let replacement_output = tokio::time::timeout(
        std::time::Duration::from_secs(30),
        replacement
            .spawn()
            .expect("spawn replacement native worker process")
            .wait_with_output(),
    )
    .await
    .expect("replacement native worker timed out")
    .expect("wait for replacement native worker");
    assert!(
        replacement_output.status.success(),
        "replacement failed\nstdout:\n{}\nstderr:\n{}",
        String::from_utf8_lossy(&replacement_output.stdout),
        String::from_utf8_lossy(&replacement_output.stderr),
    );

    let final_run: (String, Uuid, String) = sqlx::query_as(
        "SELECT status,worker_lease_generation,native_session_id FROM agent_runs WHERE id=$1 AND company_id=$2",
    )
    .bind(original_identity.run_id)
    .bind(company_id)
    .fetch_one(&pool)
    .await
    .expect("read recovered run");
    assert_eq!(final_run.0, "success");
    assert_ne!(final_run.1, original_identity.dispatch_generation);
    assert_eq!(final_run.2, original_session);
    let task_state: String =
        sqlx::query_scalar("SELECT state FROM tasks WHERE id=$1 AND company_id=$2")
            .bind(task_id)
            .bind(company_id)
            .fetch_one(&pool)
            .await
            .expect("read recovered task state");
    assert_eq!(task_state, "done");
    let (starts, recoveries, effects, completions): (i64, i64, i64, i64) = sqlx::query_as(
        r#"SELECT
               count(*) FILTER (WHERE event_type='execution_start'),
               count(*) FILTER (WHERE event_type='execution_recovered'),
               count(*) FILTER (WHERE event_type=$3),
               count(*) FILTER (WHERE event_type='execution_complete')
           FROM task_events WHERE company_id=$1 AND task_id=$2"#,
    )
    .bind(company_id)
    .bind(task_id)
    .bind(PROCESS_RESTART_EVENT)
    .fetch_one(&pool)
    .await
    .expect("read process-restart receipts");
    assert_eq!((starts, recoveries, effects, completions), (1, 1, 1, 1));

    let stale_scope = native_worker_private_tool_cycle_scope(
        pool.clone(),
        company_id,
        task_id,
        original_identity,
        original_session,
    )
    .expect("construct prior-generation zombie scope");
    let stale_call = stale_scope.call(99);
    let stale_write = stale_call
        .append(
            &crate::company_os::tool_cycle_resume::CheckpointRecord::AssistantToolCall {
                key: stale_call.key().clone(),
                call_id: "prior-generation-zombie".to_string(),
                tool_name: "process_restart_side_effect".to_string(),
                arguments: json!({}),
            },
        )
        .await
        .expect_err("prior-generation zombie cannot execute");
    assert!(stale_write
        .to_string()
        .contains("lease generation is stale"));
    assert!(
        settle_native_worker_run(
            &pool,
            task_id,
            company_id,
            original_identity,
            "qd7-prior-generation-zombie",
            NativeWorkerTerminal::success("hsm_native_worker", Some("zombie"), None, true),
        )
        .await
        .is_err(),
        "prior-generation zombie cannot settle"
    );
    assert!(
        begin_native_worker_dispatch_with_resume(
            &pool,
            task_id,
            company_id,
            NativeWorkerDispatchIdentity::new(),
            "qd7-fresh-duplicate",
            "hsm_native_worker",
            crate::company_os::worker_lane::WorkerLane::Full,
            true,
        )
        .await
        .is_err(),
        "completed task cannot admit a fresh duplicate"
    );
}
