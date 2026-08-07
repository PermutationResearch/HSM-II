use super::*;
use crate::tools::{Tool, ToolCall, ToolOutput};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::Arc;

mod personal_recovery_tests;
mod settlement_projection_regression_tests;
mod snapshot_tenant_regression_tests;
mod task_authority_trigger_tests;

#[tokio::test]
async fn native_lease_loss_signal_preempts_and_drops_the_active_worker_future() {
    struct DropProbe(Arc<AtomicBool>);
    impl Drop for DropProbe {
        fn drop(&mut self) {
            self.0.store(true, Ordering::SeqCst);
        }
    }

    let lost = Arc::new(AtomicBool::new(false));
    let (lost_tx, lost_rx) = tokio::sync::watch::channel(false);
    let heartbeat = NativeWorkerLeaseHeartbeat {
        lost,
        lost_tx,
        lost_rx,
        handle: tokio::spawn(std::future::pending()),
    };
    let dropped = Arc::new(AtomicBool::new(false));
    let work_dropped = dropped.clone();
    let probe = DropProbe(work_dropped);
    let mut work = Box::pin(async move {
        let _probe = probe;
        std::future::pending::<()>().await;
    });
    heartbeat.signal_loss_for_test();
    tokio::select! {
        _ = heartbeat.cancelled() => {}
        _ = &mut work => panic!("pending worker unexpectedly completed"),
    }
    drop(work);
    assert!(dropped.load(Ordering::SeqCst));
}

#[test]
fn unattended_worker_prompt_requires_exact_context_evidence() {
    let company_id = Uuid::new_v4();
    let task_id = Uuid::new_v4();
    let run_id = Uuid::new_v4();
    let prompt = company_worker_exec_identity_markdown(
        "auto-worker",
        company_id,
        task_id,
        run_id,
        "sha256:exact-context",
    );
    assert!(prompt.contains("[evidence:context:sha256:exact-context]"));
    assert!(prompt.contains(&format!("[evidence:tool_trace:{run_id}]")));
    assert!(prompt.contains("Unknown, invented, or unrecorded references fail terminal success"));
}

#[test]
fn worker_prompt_enforces_the_company_os_operator_contract() {
    let prompt = company_worker_exec_identity_markdown(
        "operator",
        Uuid::new_v4(),
        Uuid::new_v4(),
        Uuid::new_v4(),
        "sha256:operator-contract",
    );

    for phase in [
        "**Identify**",
        "**Understand**",
        "**Govern**",
        "**Simulate**",
        "**Authorize**",
        "**Execute**",
        "**Verify**",
        "**Record**",
    ] {
        assert!(prompt.contains(phase), "missing operator phase: {phase}");
    }
    assert!(prompt.contains("Never manufacture `confirm=true`"));
    assert!(prompt.contains("successful tool response alone does not prove"));
    assert!(prompt.contains("For a read-only question"));
}

#[sqlx::test(migrations = "./migrations")]
async fn object_id_worker_admission_rejects_foreign_company_task(pool: PgPool) {
    let company_id: Uuid = sqlx::query_scalar(
        "INSERT INTO companies(slug,display_name) VALUES('worker-admission','worker-admission') RETURNING id",
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    let foreign_id: Uuid = sqlx::query_scalar(
        "INSERT INTO companies(slug,display_name) VALUES('worker-admission-foreign','worker-admission-foreign') RETURNING id",
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    let task_id: Uuid = sqlx::query_scalar(
        r#"INSERT INTO tasks(company_id,title,state,priority,display_number)
           VALUES($1,'foreign task','open',1,1) RETURNING id"#,
    )
    .bind(foreign_id)
    .fetch_one(&pool)
    .await
    .unwrap();
    let state = ConsoleState::new(
        std::path::PathBuf::from("/tmp/worker-admission"),
        Some(pool),
    );
    let admission = super::super::http_api::VerifiedMutationAdmission {
        company_id,
        actor: "verified-owner".to_string(),
        platform_authority: false,
    };
    let denied = admitted_task_company(&state, &admission, task_id)
        .await
        .unwrap_err();
    assert_eq!(denied.0, StatusCode::FORBIDDEN);
}

#[sqlx::test(migrations = "./migrations")]
async fn active_runtime_policy_actually_controls_worker_memory_injection(pool: PgPool) {
    let company_id: Uuid = sqlx::query_scalar(
        "INSERT INTO companies(slug,display_name) VALUES('runtime-memory-switch','Runtime Memory Switch') RETURNING id",
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    let task_id: Uuid = sqlx::query_scalar(
        "INSERT INTO tasks(company_id,title,state,display_number) VALUES($1,'Memory task','open',1) RETURNING id",
    )
    .bind(company_id)
    .fetch_one(&pool)
    .await
    .unwrap();
    sqlx::query(
        "INSERT INTO company_memory_entries(company_id,scope,title,body) VALUES($1,'shared','Policy memory','runtime-memory-secret')",
    )
    .bind(company_id)
    .execute(&pool)
    .await
    .unwrap();
    let policy_id: Uuid = sqlx::query_scalar(
        r#"INSERT INTO runtime_policy_versions
           (company_id,version,title,policy,evidence,activated_by,is_active)
           VALUES($1,'memory-off','Memory off','{"memory_injection_enabled":false}','{}','test',true)
           RETURNING id"#,
    )
    .bind(company_id)
    .fetch_one(&pool)
    .await
    .unwrap();
    let task = sqlx::query_as::<_, ExecuteTaskRow>(
        r#"SELECT title,specification,checked_out_by,owner_persona,
                  company_id,goal_ancestry,context_notes,capability_refs,
                  primary_goal_id,parent_task_id,requires_human
           FROM tasks WHERE id=$1"#,
    )
    .bind(task_id)
    .fetch_one(&pool)
    .await
    .unwrap();

    let suppressed = build_worker_context_prefix(&pool, &task, "worker").await;
    assert!(suppressed.contains("Omitted by the active RuntimePolicy"));
    assert!(!suppressed.contains("runtime-memory-secret"));

    sqlx::query(
        r#"UPDATE runtime_policy_versions
           SET policy='{"memory_injection_enabled":true}'::jsonb
           WHERE id=$1"#,
    )
    .bind(policy_id)
    .execute(&pool)
    .await
    .unwrap();
    let enabled = build_worker_context_prefix(&pool, &task, "worker").await;
    assert!(enabled.contains("runtime-memory-secret"));
}

struct RecoveredJournalTool {
    executions: Arc<AtomicUsize>,
}

#[async_trait::async_trait]
impl Tool for RecoveredJournalTool {
    fn name(&self) -> &str {
        "recovered_journal_tool"
    }

    fn description(&self) -> &str {
        "test tool that must not execute after private result replay"
    }

    fn parameters_schema(&self) -> Value {
        json!({"type":"object","additionalProperties":false})
    }

    fn annotations(&self) -> crate::tools::ToolAnnotations {
        crate::tools::ToolAnnotations {
            safety: Some("safe".to_string()),
            effect: Some("read_only".to_string()),
            permissions: vec!["filesystem:read".to_string()],
            approval: Some("none".to_string()),
        }
    }

    async fn execute(&self, _params: Value) -> ToolOutput {
        self.executions.fetch_add(1, Ordering::SeqCst);
        ToolOutput::success("unexpected execution")
    }
}

pub(super) async fn seed_native_receipt_task(pool: &PgPool, slug: &str) -> (Uuid, Uuid) {
    let company_id: Uuid =
        sqlx::query_scalar("INSERT INTO companies(slug,display_name) VALUES($1,$1) RETURNING id")
            .bind(slug)
            .fetch_one(pool)
            .await
            .expect("seed native receipt company");
    let task_id: Uuid = sqlx::query_scalar(
            "INSERT INTO tasks(company_id,title,display_number) VALUES($1,'Receipt task',1) RETURNING id",
        )
        .bind(company_id)
        .fetch_one(pool)
        .await
        .expect("seed native receipt task");
    (company_id, task_id)
}

async fn seed_linked_native_terminal_run(
    pool: &PgPool,
    slug: &str,
) -> (Uuid, Uuid, NativeWorkerDispatchIdentity) {
    let (company_id, task_id) = seed_native_receipt_task(pool, slug).await;
    super::super::bead_correlation::link_bead_to_task(
        pool,
        company_id,
        &format!("{slug}-bead"),
        task_id,
        "native_terminal_test",
        "worker-test",
    )
    .await
    .expect("link native terminal task");
    sqlx::query(
            "UPDATE tasks SET state='in_progress',checked_out_by='worker-test',checked_out_until=now()+interval '1 hour' WHERE id=$1 AND company_id=$2",
        )
        .bind(task_id)
        .bind(company_id)
        .execute(pool)
        .await
        .expect("activate linked native task");
    let identity = NativeWorkerDispatchIdentity::new();
    sqlx::query(
        r#"INSERT INTO agent_runs(
                   id,company_id,task_id,external_system,status,meta,
                   native_session_id,worker_lease_generation,
                   worker_lease_expires_at,worker_lease_heartbeat_at
               ) VALUES(
                   $1,$2,$3,'hsm','running',jsonb_build_object('dispatch_generation',$4::text),
                   'native-linked-test-session',$4,NOW()+interval '5 minutes',NOW()
               )"#,
    )
    .bind(identity.run_id)
    .bind(company_id)
    .bind(task_id)
    .bind(identity.dispatch_generation)
    .execute(pool)
    .await
    .expect("seed linked native run");
    sqlx::query(
        r#"INSERT INTO task_run_snapshots(
               task_id,company_id,run_id,dispatch_generation,run_status
           ) VALUES($1,$2,$3,$4,'running')"#,
    )
    .bind(task_id)
    .bind(company_id)
    .bind(identity.run_id)
    .bind(identity.dispatch_generation)
    .execute(pool)
    .await
    .expect("seed linked native snapshot");
    (company_id, task_id, identity)
}

#[sqlx::test(migrations = "./migrations")]
async fn channel_principal_comes_from_active_canonical_assignment(pool: PgPool) {
    let (company_id, task_id) =
        seed_native_receipt_task(&pool, "channel-principal-canonical-assignment").await;
    sqlx::query(
        r#"INSERT INTO company_agents(company_id,name,role,status)
               VALUES ($1,'canonical-worker','worker','active'),
                      ($1,'request-actor','worker','active')"#,
    )
    .bind(company_id)
    .execute(&pool)
    .await
    .expect("seed active agents");
    sqlx::query(
            "UPDATE tasks SET state='in_progress', checked_out_by='canonical-worker', owner_persona='request-actor' WHERE id=$1",
        )
        .bind(task_id)
        .execute(&pool)
        .await
        .expect("assign task");

    let resolved = resolve_admitted_channel_principal(&pool, company_id, task_id)
        .await
        .expect("resolve assignment");
    assert_eq!(
        resolved.as_ref().map(|principal| principal.as_str()),
        Some("canonical-worker")
    );

    sqlx::query("UPDATE company_agents SET status='inactive' WHERE company_id=$1")
        .bind(company_id)
        .execute(&pool)
        .await
        .expect("deactivate roster");
    let inactive = resolve_admitted_channel_principal(&pool, company_id, task_id)
        .await
        .expect("resolve inactive assignment");
    assert!(
        inactive.is_none(),
        "inactive assignments cannot mint channel identity"
    );
}

#[sqlx::test(migrations = "./migrations")]
async fn execute_worker_refuses_uuid_shaped_name_conflict_before_spend_persistence(pool: PgPool) {
    let (company_id, task_id) =
        seed_native_receipt_task(&pool, "execute-worker-uuid-name-conflict").await;
    let id_interpretation: Uuid = sqlx::query_scalar(
        "INSERT INTO company_agents(company_id,name,status) VALUES($1,'id-target','active') RETURNING id",
    )
    .bind(company_id)
    .fetch_one(&pool)
    .await
    .expect("seed UUID identity");
    sqlx::query("INSERT INTO company_agents(company_id,name,status) VALUES($1,$2,'active')")
        .bind(company_id)
        .bind(id_interpretation.to_string())
        .execute(&pool)
        .await
        .expect("seed UUID-shaped name identity");
    let state = ConsoleState::new(std::env::temp_dir(), Some(pool.clone()));

    let (status, body) = execute_worker_inner(
        &state,
        task_id,
        ExecuteTaskWorkerBody {
            actor: Some(id_interpretation.to_string()),
            ..ExecuteTaskWorkerBody::default()
        },
    )
    .await
    .unwrap_err();
    assert_eq!(status, StatusCode::CONFLICT);
    assert_eq!(body.0["code"], "active_agent_identity_required");
    let persisted: i64 =
        sqlx::query_scalar("SELECT count(*)::bigint FROM spend_events WHERE company_id=$1")
            .bind(company_id)
            .fetch_one(&pool)
            .await
            .expect("count persisted spend");
    assert_eq!(
        persisted, 0,
        "ambiguous actor cannot charge either identity"
    );
    let runs: i64 = sqlx::query_scalar(
        "SELECT count(*)::bigint FROM agent_runs WHERE company_id=$1 AND task_id=$2",
    )
    .bind(company_id)
    .bind(task_id)
    .fetch_one(&pool)
    .await
    .expect("count worker runs");
    assert_eq!(runs, 0, "ambiguous actor cannot create a worker run");
}

#[test]
fn llm_unavailable_reply_is_terminal_error_signal() {
    assert!(worker_reply_is_llm_unavailable(
        "LLM unavailable for agentic execution after 1 attempt(s) on turn 0"
    ));
    assert!(worker_reply_is_llm_unavailable(
        "Ollama returned status 404 while loading model"
    ));
    assert!(!worker_reply_is_llm_unavailable(
        "Worker completed with PASS and cited bash evidence"
    ));
}

#[test]
fn native_worker_required_receipt_start_sql_has_exact_task_and_generation_guard() {
    assert!(NATIVE_WORKER_TASK_START_SQL.contains("id=$1"));
    assert!(NATIVE_WORKER_TASK_START_SQL.contains("company_id=$2"));
    assert!(NATIVE_WORKER_TASK_START_SQL.contains("state IN ('open','in_progress')"));
    assert!(NATIVE_WORKER_TASK_START_SQL.contains("RETURNING id"));
    assert!(NATIVE_WORKER_START_INSERT_SQL.contains("WHERE id=$2 AND company_id=$3"));
    assert!(NATIVE_WORKER_START_INSERT_SQL.contains("dispatch_generation"));
    assert!(NATIVE_WORKER_TERMINAL_UPDATE_SQL.contains("id=$1"));
    assert!(NATIVE_WORKER_TERMINAL_UPDATE_SQL.contains("task_id=$2"));
    assert!(NATIVE_WORKER_TERMINAL_UPDATE_SQL.contains("company_id=$3"));
    assert!(NATIVE_WORKER_TERMINAL_UPDATE_SQL.contains("status='running'"));
    assert!(NATIVE_WORKER_TERMINAL_UPDATE_SQL.contains("dispatch_generation"));
    assert!(execution_log::REQUIRED_DISPATCH_RECEIPT_RUN_GUARD_SQL.contains("id=$1"));
    assert!(execution_log::REQUIRED_DISPATCH_RECEIPT_RUN_GUARD_SQL.contains("task_id=$2"));
    assert!(execution_log::REQUIRED_DISPATCH_RECEIPT_RUN_GUARD_SQL.contains("company_id=$3"));
    assert!(execution_log::REQUIRED_DISPATCH_RECEIPT_RUN_GUARD_SQL.contains("status='running'"));
    assert!(execution_log::REQUIRED_DISPATCH_RECEIPT_RUN_GUARD_SQL.contains("dispatch_generation"));
    assert!(execution_log::REQUIRED_DISPATCH_RECEIPT_RUN_GUARD_SQL.contains("FOR UPDATE"));
}

#[tokio::test]
async fn native_worker_required_receipt_monitor_returns_first_persistence_failure() {
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::Arc;

    let (events_tx, events_rx) = tokio::sync::broadcast::channel(4);
    let (_stop_tx, stop_rx) = tokio::sync::oneshot::channel();
    let attempts = Arc::new(AtomicUsize::new(0));
    let attempts_for_writer = Arc::clone(&attempts);
    let handle = spawn_native_receipt_monitor_with(
        events_rx,
        stop_rx,
        "receipt-test".to_string(),
        move |_event| {
            attempts_for_writer.fetch_add(1, Ordering::SeqCst);
            async { Err::<(), _>("forced live receipt failure".to_string()) }
        },
    );

    events_tx
        .send({
            let mut event = crate::runtime_control::CompletionEvent::tool_start(
                "bash",
                "receipt-failure",
                "starting".to_string(),
            );
            event.task_key = Some("receipt-test".to_string());
            event
        })
        .expect("monitor must be subscribed");

    let err = handle
        .await
        .expect("owned monitor must not panic")
        .expect_err("required persistence failure must reach the owner");
    assert!(err.contains("forced live receipt failure"));
    assert_eq!(attempts.load(Ordering::SeqCst), 1);
}

#[tokio::test]
async fn native_receipt_monitor_persists_tool_complete_before_owner_stops() {
    let (events_tx, events_rx) = tokio::sync::broadcast::channel(4);
    let (stop_tx, stop_rx) = tokio::sync::oneshot::channel();
    let observed = std::sync::Arc::new(tokio::sync::Mutex::new(Vec::new()));
    let observed_for_writer = observed.clone();
    let handle = spawn_native_receipt_monitor_with(
        events_rx,
        stop_rx,
        "receipt-complete".to_string(),
        move |event| {
            let observed = observed_for_writer.clone();
            async move {
                observed.lock().await.push(event.event_type);
                Ok::<(), String>(())
            }
        },
    );

    let mut event = crate::runtime_control::CompletionEvent::tool_completion(
        "bash",
        "complete-call",
        true,
        "completed".to_string(),
    );
    event.task_key = Some("receipt-complete".to_string());
    events_tx.send(event).expect("monitor must be subscribed");

    let persisted = stop_native_receipt_monitor_with_timeout(
        stop_tx,
        handle,
        std::time::Duration::from_millis(200),
    )
    .await
    .expect("owner synchronization must persist tool completion");
    assert_eq!(persisted, 1);
    assert_eq!(observed.lock().await.as_slice(), ["tool_complete"]);
}

#[tokio::test]
async fn native_receipt_monitor_propagates_tool_error_persistence_failure_to_owner() {
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::Arc;

    let (events_tx, events_rx) = tokio::sync::broadcast::channel(4);
    let (_stop_tx, stop_rx) = tokio::sync::oneshot::channel();
    let attempts = Arc::new(AtomicUsize::new(0));
    let attempts_for_writer = Arc::clone(&attempts);
    let handle = spawn_native_receipt_monitor_with(
        events_rx,
        stop_rx,
        "receipt-error".to_string(),
        move |_event| {
            attempts_for_writer.fetch_add(1, Ordering::SeqCst);
            async { Err::<(), _>("forced tool error receipt failure".to_string()) }
        },
    );

    let mut event = crate::runtime_control::CompletionEvent::tool_error(
        "bash",
        "error-call",
        "failed".to_string(),
    );
    event.task_key = Some("receipt-error".to_string());
    events_tx.send(event).expect("monitor must be subscribed");

    let err = tokio::time::timeout(std::time::Duration::from_millis(200), handle)
        .await
        .expect("live monitor must process tool error")
        .expect("owned monitor must not panic")
        .expect_err("tool error persistence failure must reach the owner");
    assert!(err.contains("forced tool error receipt failure"));
    assert_eq!(attempts.load(Ordering::SeqCst), 1);
}

#[test]
fn native_receipt_tool_call_counter_excludes_tool_outcomes() {
    assert!(native_receipt_counts_as_tool_call("tool_start"));
    assert!(native_receipt_counts_as_tool_call("tool_start_delta"));
    assert!(!native_receipt_counts_as_tool_call("tool_complete"));
    assert!(!native_receipt_counts_as_tool_call("tool_error"));
}

#[tokio::test]
async fn native_receipt_monitor_accepts_only_exact_dispatch_correlation() {
    let (events_tx, events_rx) = tokio::sync::broadcast::channel(16);
    let (stop_tx, stop_rx) = tokio::sync::oneshot::channel();
    let observed = std::sync::Arc::new(tokio::sync::Mutex::new(Vec::new()));
    let observed_for_writer = observed.clone();
    let handle = spawn_native_receipt_monitor_with(
        events_rx,
        stop_rx,
        "run-a:generation-a".to_string(),
        move |event| {
            let observed = observed_for_writer.clone();
            async move {
                observed
                    .lock()
                    .await
                    .push(event.call_id.unwrap_or_default());
                Ok::<(), String>(())
            }
        },
    );

    for (key, call_id) in [
        (Some("run-a:generation-a"), "owned"),
        (Some("run-b:generation-b"), "other"),
        (None, "unscoped"),
    ] {
        let mut event = crate::runtime_control::CompletionEvent::tool_start(
            "bash",
            call_id,
            "starting".to_string(),
        );
        event.task_key = key.map(ToOwned::to_owned);
        events_tx.send(event).expect("monitor is subscribed");
    }

    let persisted = stop_native_receipt_monitor_with_timeout(
        stop_tx,
        handle,
        std::time::Duration::from_millis(200),
    )
    .await
    .expect("exact monitor drain must finish");
    assert_eq!(persisted, 1);
    assert_eq!(observed.lock().await.as_slice(), ["owned"]);
}

#[tokio::test]
async fn native_receipt_monitor_stop_is_bounded_under_continuous_unrelated_traffic() {
    let (events_tx, events_rx) = tokio::sync::broadcast::channel(4096);
    let (stop_tx, stop_rx) = tokio::sync::oneshot::channel();
    let handle = spawn_native_receipt_monitor_with(
        events_rx,
        stop_rx,
        "owned-run:generation".to_string(),
        |_event| async { Ok::<(), String>(()) },
    );
    let traffic = tokio::spawn(async move {
        loop {
            let mut event = crate::runtime_control::CompletionEvent::tool_start(
                "bash",
                "other",
                "starting".to_string(),
            );
            event.task_key = Some("other-run:generation".to_string());
            if events_tx.send(event).is_err() {
                break;
            }
            tokio::task::yield_now().await;
        }
    });
    tokio::task::yield_now().await;

    let persisted = tokio::time::timeout(
        std::time::Duration::from_millis(250),
        stop_native_receipt_monitor_with_timeout(
            stop_tx,
            handle,
            std::time::Duration::from_millis(100),
        ),
    )
    .await
    .expect("owner stop must have a hard deadline")
    .expect("unrelated traffic is not an owner failure");
    traffic.abort();
    assert_eq!(persisted, 0);
}

#[test]
fn native_dispatch_admission_sql_locks_task_before_active_run_lookup() {
    assert!(NATIVE_WORKER_TASK_LOCK_SQL.contains("id=$1"));
    assert!(NATIVE_WORKER_TASK_LOCK_SQL.contains("company_id=$2"));
    assert!(NATIVE_WORKER_TASK_LOCK_SQL.contains("FOR UPDATE"));
    assert!(NATIVE_WORKER_ACTIVE_RUN_SQL.contains("task_id=$1"));
    assert!(NATIVE_WORKER_ACTIVE_RUN_SQL.contains("company_id=$2"));
    assert!(NATIVE_WORKER_ACTIVE_RUN_SQL.contains("external_system='hsm'"));
    assert!(NATIVE_WORKER_ACTIVE_RUN_SQL.contains("status='running'"));
    assert!(NATIVE_WORKER_ACTIVE_RUN_SQL.contains("dispatch_generation"));
    assert!(NATIVE_WORKER_ACTIVE_RUN_SQL.contains("native_session_id"));
    assert!(NATIVE_WORKER_ACTIVE_RUN_SQL.contains("worker_lease_generation"));
    assert!(NATIVE_WORKER_ACTIVE_RUN_SQL.contains("worker_lease_expires_at"));
    assert!(NATIVE_WORKER_ACTIVE_RUN_SQL.contains("ORDER BY started_at DESC, id DESC"));
    assert!(NATIVE_WORKER_RECLAIM_SQL.contains("worker_lease_expires_at <= NOW()"));
    assert!(NATIVE_WORKER_RECLAIM_SQL.contains("worker_lease_generation=$5"));
}

#[test]
fn native_success_task_mutation_requires_current_in_progress_state() {
    assert!(NATIVE_WORKER_SUCCESS_TASK_SQL.contains("state='in_progress'"));
    assert!(!NATIVE_WORKER_SUCCESS_TASK_SQL.contains("state IN ('in_progress','done')"));
}

#[test]
fn native_terminal_task_mutation_atomically_releases_only_its_actor_checkout() {
    for sql in [NATIVE_WORKER_SUCCESS_TASK_SQL, NATIVE_WORKER_ERROR_TASK_SQL] {
        assert!(sql.contains("checked_out_by=CASE"));
        assert!(sql.contains("COALESCE(checked_out_by=$"));
        assert!(sql.contains(", FALSE) AS release_checkout"));
        assert!(sql.contains("checked_out_until=CASE"));
    }
}

#[test]
fn native_worker_has_no_post_settlement_checkout_release() {
    let source = include_str!("../http_worker.rs");
    let production = source
        .split("#[cfg(test)]\nmod tests")
        .next()
        .expect("worker production source");
    assert!(!production.contains("release_task_for_dispatch("));
    assert!(!production.contains("http_tasks::release_task("));
}

#[sqlx::test(migrations = "./migrations")]
async fn runtime_role_starts_native_worker_after_applied_external_claim(pool: PgPool) {
    let (company_id, task_id) =
        seed_native_receipt_task(&pool, "native-runtime-applied-claim").await;
    sqlx::query(
        "INSERT INTO company_autonomy_policies(company_id,autonomy_enabled,kill_switch,max_concurrent_runs,daily_budget_usd) VALUES($1,true,false,2,100)",
    )
    .bind(company_id)
    .execute(&pool)
    .await
    .unwrap();
    let bead_id = "bead-native-runtime-applied-claim";
    super::super::bead_correlation::link_bead_to_task(
        &pool,
        company_id,
        bead_id,
        task_id,
        "native_runtime_test",
        "worker-test",
    )
    .await
    .unwrap();
    let (operation, _) = super::super::bead_outbox::prepare(
        &pool,
        super::super::bead_outbox::PrepareRequest {
            company_id,
            bead_id,
            task_id,
            run_id: None,
            operation: super::super::bead_outbox::Operation::Claim,
            idempotency_key: "native-runtime-applied-claim",
            actor: "worker-test",
        },
    )
    .await
    .unwrap();
    super::super::bead_outbox::begin_execution(
        &pool,
        company_id,
        operation.id,
        "native-runtime-applied-claim-execution",
        "test-executor",
        "v1",
    )
    .await
    .unwrap();
    super::super::bead_outbox::settle_execution(
        &pool,
        company_id,
        operation.id,
        super::super::bead_outbox::ExecutionObservation {
            classification: "applied".into(),
            external_status: Some("in_progress".into()),
            exit_code: Some(0),
            result_digest: Some("a".repeat(64)),
            gate_evidence_digest: None,
        },
    )
    .await
    .unwrap();
    let runtime_pool = sqlx::postgres::PgPoolOptions::new()
        .max_connections(1)
        .after_connect(|connection, _| {
            Box::pin(async move {
                sqlx::query("SET ROLE hsm_company_runtime")
                    .execute(connection)
                    .await?;
                Ok(())
            })
        })
        .connect_with(pool.connect_options().as_ref().clone())
        .await
        .unwrap();

    begin_native_worker_dispatch_for_test(&runtime_pool, task_id, company_id, "worker-test")
        .await
        .expect("runtime role starts native execution after the applied claim");

    let persisted: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM agent_runs WHERE company_id=$1 AND task_id=$2 \
         AND external_system='hsm' AND status='running'",
    )
    .bind(company_id)
    .bind(task_id)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(persisted, 1);
}

#[test]
fn native_terminal_settlement_locks_task_before_run_and_receipt() {
    assert!(NATIVE_WORKER_TERMINAL_TASK_LOCK_SQL.contains("FOR UPDATE OF task"));
    assert!(NATIVE_WORKER_TERMINAL_TASK_LOCK_SQL.contains("task.id=$1"));
    assert!(NATIVE_WORKER_TERMINAL_TASK_LOCK_SQL.contains("task.company_id=$2"));
    assert!(NATIVE_WORKER_TERMINAL_TASK_LOCK_SQL.contains("phase='linked'"));
    assert!(NATIVE_WORKER_TERMINAL_RUN_LOCK_SQL.contains("FOR UPDATE"));
    assert!(NATIVE_WORKER_TERMINAL_RUN_LOCK_SQL.contains("id=$1"));
    assert!(NATIVE_WORKER_TERMINAL_RUN_LOCK_SQL.contains("task_id=$2"));
    assert!(NATIVE_WORKER_TERMINAL_RUN_LOCK_SQL.contains("company_id=$3"));
    assert!(NATIVE_WORKER_TERMINAL_RUN_LOCK_SQL.contains("dispatch_generation"));
    assert!(NATIVE_WORKER_TERMINAL_RUN_LOCK_SQL.contains("worker_lease_generation=$4::uuid"));
    assert!(NATIVE_WORKER_TERMINAL_RUN_LOCK_SQL.contains("status <> 'running'"));
    assert!(NATIVE_WORKER_TERMINAL_RUN_LOCK_SQL.contains("worker_lease_expires_at > NOW()"));
    assert!(!NATIVE_WORKER_TERMINAL_RUN_LOCK_SQL.contains("status='running'"));

    let source = include_str!("../http_worker.rs");
    let settlement = source
        .split("async fn settle_native_worker_run")
        .nth(1)
        .and_then(|tail| tail.split("fn spawn_native_receipt_monitor_with").next())
        .expect("native settlement source");
    let task_lock = settlement
        .find("NATIVE_WORKER_TERMINAL_TASK_LOCK_SQL")
        .expect("task lock call");
    let run_lock = settlement
        .find("NATIVE_WORKER_TERMINAL_RUN_LOCK_SQL")
        .expect("run lock call");
    let receipt = settlement
        .find("execution_log::append_tx")
        .expect("receipt append call");
    assert!(
        task_lock < run_lock && run_lock < receipt,
        "task lock must precede run lock and terminal receipt"
    );
}

#[test]
fn native_terminal_fingerprint_covers_every_terminal_mutation_field() {
    let baseline = NativeWorkerTerminal::success(
        "native_hermes",
        Some("summary"),
        Some("completion note"),
        true,
    );
    let baseline_fingerprint = native_terminal_fingerprint(&baseline);
    let variants = [
        NativeWorkerTerminal::success(
            "different_backend",
            Some("summary"),
            Some("completion note"),
            true,
        ),
        NativeWorkerTerminal::success(
            "native_hermes",
            Some("different summary"),
            Some("completion note"),
            true,
        ),
        NativeWorkerTerminal::success("native_hermes", Some("summary"), None, true),
        NativeWorkerTerminal::success(
            "native_hermes",
            Some("summary"),
            Some("completion note"),
            false,
        ),
        NativeWorkerTerminal::error("native_hermes", Some("summary")),
    ];

    assert!(variants
        .iter()
        .all(|variant| native_terminal_fingerprint(variant) != baseline_fingerprint));
}

#[test]
fn native_admission_binds_snapshot_to_run_and_dispatch_generation() {
    assert!(NATIVE_WORKER_SNAPSHOT_START_SQL.contains("run_id"));
    assert!(NATIVE_WORKER_SNAPSHOT_START_SQL.contains("dispatch_generation"));
    assert!(NATIVE_WORKER_SNAPSHOT_START_SQL.contains("run_id=EXCLUDED.run_id"));
    assert!(NATIVE_WORKER_SNAPSHOT_START_SQL
        .contains("dispatch_generation=EXCLUDED.dispatch_generation"));
}

#[sqlx::test(migrations = "./migrations")]
async fn analytical_binding_failure_cannot_block_live_native_dispatch(pool: PgPool) {
    let (company_id, task_id) =
        seed_native_receipt_task(&pool, "native-lineage-binding-fault").await;
    let bead_id = "bead-native-lineage-binding-fault";
    super::super::bead_correlation::link_bead_to_task(
        &pool,
        company_id,
        bead_id,
        task_id,
        "native_lineage_test",
        "worker-test",
    )
    .await
    .unwrap();
    let (operation, _) = super::super::bead_outbox::prepare(
        &pool,
        super::super::bead_outbox::PrepareRequest {
            company_id,
            bead_id,
            task_id,
            run_id: None,
            operation: super::super::bead_outbox::Operation::Claim,
            idempotency_key: "native-lineage-binding-claim",
            actor: "worker-test",
        },
    )
    .await
    .unwrap();
    super::super::bead_outbox::begin_execution(
        &pool,
        company_id,
        operation.id,
        "native-lineage-binding-execution",
        "test-executor",
        "v1",
    )
    .await
    .unwrap();
    super::super::bead_outbox::settle_execution(
        &pool,
        company_id,
        operation.id,
        super::super::bead_outbox::ExecutionObservation {
            classification: "applied".into(),
            external_status: Some("in_progress".into()),
            exit_code: Some(0),
            result_digest: Some("a".repeat(64)),
            gate_evidence_digest: None,
        },
    )
    .await
    .unwrap();
    sqlx::query(
        r#"CREATE OR REPLACE FUNCTION company_flywheel_bind_authoritative_run(
               p_company_id UUID,p_task_id UUID,p_run_id UUID,p_claim_operation_id UUID
           ) RETURNS BOOLEAN LANGUAGE plpgsql SECURITY DEFINER
           SET search_path=pg_catalog,public AS $$
           BEGIN RAISE EXCEPTION 'injected analytical binding failure'; END $$"#,
    )
    .execute(&pool)
    .await
    .unwrap();

    begin_native_worker_dispatch_for_test(&pool, task_id, company_id, "worker-test")
        .await
        .expect("analytical failure is isolated from native dispatch");
    let persisted: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM agent_runs WHERE company_id=$1 AND task_id=$2 \
         AND external_system='hsm' AND status='running'",
    )
    .bind(company_id)
    .bind(task_id)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(persisted, 1);
}

#[sqlx::test(migrations = "./migrations")]
async fn native_worker_required_receipt_start_failure_rolls_back_run(pool: PgPool) {
    let (company_id, task_id) =
        seed_native_receipt_task(&pool, "native-receipt-start-rollback").await;
    sqlx::raw_sql(
        r#"CREATE FUNCTION reject_native_execution_start() RETURNS trigger AS $$
               BEGIN
                   IF NEW.event_type = 'execution_start' THEN
                       RAISE EXCEPTION 'forced execution_start receipt failure';
                   END IF;
                   RETURN NEW;
               END;
               $$ LANGUAGE plpgsql;
               CREATE TRIGGER reject_native_execution_start_trg
               BEFORE INSERT ON task_events
               FOR EACH ROW EXECUTE FUNCTION reject_native_execution_start()"#,
    )
    .execute(&pool)
    .await
    .expect("install failing start receipt trigger");
    let identity = NativeWorkerDispatchIdentity::new();

    let result = begin_native_worker_dispatch(
        &pool,
        task_id,
        company_id,
        identity,
        "worker-test",
        "native_hermes",
        super::super::worker_lane::WorkerLane::Full,
    )
    .await;

    assert!(result.is_err(), "start receipt failure must propagate");
    let run_count: i64 = sqlx::query_scalar("SELECT count(*) FROM agent_runs WHERE id=$1")
        .bind(identity.run_id)
        .fetch_one(&pool)
        .await
        .expect("count rolled back run");
    assert_eq!(
        run_count, 0,
        "run insert must roll back with its start receipt"
    );
    let task_state: String = sqlx::query_scalar("SELECT state FROM tasks WHERE id=$1")
        .bind(task_id)
        .fetch_one(&pool)
        .await
        .expect("load rolled back task state");
    assert_eq!(
        task_state, "open",
        "task claim must roll back with its receipt"
    );
}

#[sqlx::test(migrations = "./migrations")]
async fn native_worker_fresh_start_refuses_human_or_dependency_blocked_work(pool: PgPool) {
    let (company_id, human_task) = seed_native_receipt_task(&pool, "native-admission-human").await;
    sqlx::query("UPDATE tasks SET requires_human=true WHERE id=$1")
        .bind(human_task)
        .execute(&pool)
        .await
        .unwrap();
    let human_identity = NativeWorkerDispatchIdentity::new();
    let human = begin_native_worker_dispatch(
        &pool,
        human_task,
        company_id,
        human_identity,
        "worker-test",
        "native_hermes",
        super::super::worker_lane::WorkerLane::Full,
    )
    .await;
    assert!(human.is_err());

    let (dependency_company, blocked_task) =
        seed_native_receipt_task(&pool, "native-admission-dependency").await;
    let predecessor: Uuid = sqlx::query_scalar(
            "INSERT INTO tasks(company_id,title,state,display_number) VALUES($1,'unfinished','open',2) RETURNING id",
        )
        .bind(dependency_company)
        .fetch_one(&pool)
        .await
        .unwrap();
    sqlx::query(
            "INSERT INTO task_dependencies(company_id,task_id,depends_on_task_id,created_by) VALUES($1,$2,$3,'test')",
        )
        .bind(dependency_company)
        .bind(blocked_task)
        .bind(predecessor)
        .execute(&pool)
        .await
        .unwrap();
    let blocked_identity = NativeWorkerDispatchIdentity::new();
    let blocked = begin_native_worker_dispatch(
        &pool,
        blocked_task,
        dependency_company,
        blocked_identity,
        "worker-test",
        "native_hermes",
        super::super::worker_lane::WorkerLane::Full,
    )
    .await;
    assert!(blocked.is_err());

    for (task_id, run_id) in [
        (human_task, human_identity.run_id),
        (blocked_task, blocked_identity.run_id),
    ] {
        let state: String = sqlx::query_scalar("SELECT state FROM tasks WHERE id=$1")
            .bind(task_id)
            .fetch_one(&pool)
            .await
            .unwrap();
        let runs: i64 = sqlx::query_scalar("SELECT count(*) FROM agent_runs WHERE id=$1")
            .bind(run_id)
            .fetch_one(&pool)
            .await
            .unwrap();
        assert_eq!(state, "open");
        assert_eq!(runs, 0);
    }
}

#[sqlx::test(migrations = "./migrations")]
async fn native_worker_admission_categorically_excludes_recovery_proposals(pool: PgPool) {
    let (company_id, task_id) =
        seed_native_receipt_task(&pool, "native-admission-recovery-proposal").await;
    sqlx::query(
        r#"UPDATE tasks
              SET requires_human=false,
                  capability_refs='[{"kind":"replanner","ref":"replan_proposal"}]'::jsonb
            WHERE id=$1 AND company_id=$2"#,
    )
    .bind(task_id)
    .bind(company_id)
    .execute(&pool)
    .await
    .expect("release synthetic recovery proposal");
    let identity = NativeWorkerDispatchIdentity::new();

    let admission = begin_native_worker_dispatch(
        &pool,
        task_id,
        company_id,
        identity,
        "auto-worker",
        "native_hermes",
        super::super::worker_lane::WorkerLane::Full,
    )
    .await;

    assert!(
        matches!(admission, Err(sqlx::Error::RowNotFound)),
        "recovery proposal must be invisible to native worker admission: {admission:?}"
    );
    let projection: (String, i64) = sqlx::query_as(
        r#"SELECT task.state,
                  (SELECT count(*) FROM agent_runs run
                    WHERE run.company_id=task.company_id
                      AND run.task_id=task.id
                      AND run.external_system='hsm')
             FROM tasks task
            WHERE task.id=$1 AND task.company_id=$2"#,
    )
    .bind(task_id)
    .bind(company_id)
    .fetch_one(&pool)
    .await
    .expect("read refused recovery proposal projection");
    assert_eq!(projection, ("open".into(), 0));
}

#[sqlx::test(migrations = "./migrations")]
async fn native_dispatch_supersedes_auto_dispatch_under_the_task_fence(pool: PgPool) {
    let (company_id, task_id) =
        seed_native_receipt_task(&pool, "native-supersedes-auto-dispatch").await;
    let auto_run_id: Uuid = sqlx::query_scalar(
        r#"INSERT INTO agent_runs(company_id,task_id,external_system,status)
               VALUES($1,$2,'hsm_auto','running') RETURNING id"#,
    )
    .bind(company_id)
    .bind(task_id)
    .fetch_one(&pool)
    .await
    .expect("seed in-flight auto-dispatch run");
    sqlx::query("UPDATE tasks SET state='in_progress' WHERE id=$1")
        .bind(task_id)
        .execute(&pool)
        .await
        .expect("make auto-dispatch task active");

    let identity = NativeWorkerDispatchIdentity::new();
    begin_native_worker_dispatch(
        &pool,
        task_id,
        company_id,
        identity,
        "worker-test",
        "native_hermes",
        super::super::worker_lane::WorkerLane::Full,
    )
    .await
    .expect("direct worker must take authority from auto-dispatch");

    let (auto_status, auto_meta): (String, SqlxJson<Value>) =
        sqlx::query_as("SELECT status,meta FROM agent_runs WHERE id=$1")
            .bind(auto_run_id)
            .fetch_one(&pool)
            .await
            .expect("load superseded auto-dispatch");
    assert_eq!(auto_status, "cancelled");
    assert_eq!(
        auto_meta.0["superseded_by_native_worker"]["run_id"],
        json!(identity.run_id.to_string())
    );
    let receipt: SqlxJson<Value> = sqlx::query_scalar(
        r#"SELECT payload FROM task_events
               WHERE task_id=$1 AND event_type='execution_start'
               ORDER BY seq DESC LIMIT 1"#,
    )
    .bind(task_id)
    .fetch_one(&pool)
    .await
    .expect("load native start receipt");
    assert_eq!(
        receipt.0["superseded_auto_dispatch_runs"],
        json!([auto_run_id])
    );
}

#[sqlx::test(migrations = "./migrations")]
async fn native_worker_required_receipt_wrong_company_propagates(pool: PgPool) {
    let (company_id, task_id) =
        seed_native_receipt_task(&pool, "native-receipt-company-owner").await;
    let wrong_company_id: Uuid = sqlx::query_scalar(
            "INSERT INTO companies(slug,display_name) VALUES('native-receipt-company-other','Other') RETURNING id",
        )
        .fetch_one(&pool)
        .await
        .expect("seed wrong company");
    let event = crate::runtime_control::CompletionEvent::tool_start(
        "bash",
        "wrong-company",
        "starting".to_string(),
    );

    let result =
        persist_native_live_receipt(&pool, task_id, wrong_company_id, "worker-test", event).await;

    assert!(result.is_err(), "wrong-company receipt must not disappear");
    let event_count: i64 = sqlx::query_scalar("SELECT count(*) FROM task_events WHERE task_id=$1")
        .bind(task_id)
        .fetch_one(&pool)
        .await
        .expect("count task events");
    assert_eq!(event_count, 0);
    let owner_count: i64 = sqlx::query_scalar("SELECT count(*) FROM companies WHERE id=$1")
        .bind(company_id)
        .fetch_one(&pool)
        .await
        .expect("owner company remains");
    assert_eq!(owner_count, 1);
}

#[sqlx::test(migrations = "./migrations")]
async fn native_worker_required_receipt_terminal_failure_rolls_back_success(pool: PgPool) {
    let (company_id, task_id) =
        seed_native_receipt_task(&pool, "native-receipt-terminal-rollback").await;
    let identity = NativeWorkerDispatchIdentity::new();
    begin_native_worker_dispatch(
        &pool,
        task_id,
        company_id,
        identity,
        "worker-test",
        "native_hermes",
        super::super::worker_lane::WorkerLane::Full,
    )
    .await
    .expect("begin native dispatch");
    sqlx::raw_sql(
        r#"CREATE FUNCTION reject_native_execution_complete() RETURNS trigger AS $$
               BEGIN
                   IF NEW.event_type = 'execution_complete' THEN
                       RAISE EXCEPTION 'forced execution_complete receipt failure';
                   END IF;
                   RETURN NEW;
               END;
               $$ LANGUAGE plpgsql;
               CREATE TRIGGER reject_native_execution_complete_trg
               BEFORE INSERT ON task_events
               FOR EACH ROW EXECUTE FUNCTION reject_native_execution_complete()"#,
    )
    .execute(&pool)
    .await
    .expect("install failing terminal receipt trigger");

    let result = settle_native_worker_run(
        &pool,
        task_id,
        company_id,
        identity,
        "worker-test",
        NativeWorkerTerminal::success(
            "native_hermes",
            Some("complete summary"),
            Some("completion note"),
            true,
        ),
    )
    .await;

    assert!(result.is_err(), "terminal receipt failure must propagate");
    let run_status: String = sqlx::query_scalar("SELECT status FROM agent_runs WHERE id=$1")
        .bind(identity.run_id)
        .fetch_one(&pool)
        .await
        .expect("load run status");
    let task_state: String = sqlx::query_scalar("SELECT state FROM tasks WHERE id=$1")
        .bind(task_id)
        .fetch_one(&pool)
        .await
        .expect("load task state");
    assert_eq!(run_status, "running");
    assert_eq!(
        task_state, "in_progress",
        "failed terminal transaction must preserve its pre-settlement task state"
    );
}

#[sqlx::test(migrations = "./migrations")]
async fn native_terminal_settlement_releases_matching_checkout_with_audit(pool: PgPool) {
    let (company_id, task_id) =
        seed_native_receipt_task(&pool, "native-terminal-checkout-release").await;
    sqlx::query(
            "UPDATE tasks SET checked_out_by='worker-test', checked_out_until=now()+interval '1 hour' WHERE id=$1",
        )
        .bind(task_id)
        .execute(&pool)
        .await
        .expect("seed owned checkout");
    let identity = NativeWorkerDispatchIdentity::new();
    begin_native_worker_dispatch(
        &pool,
        task_id,
        company_id,
        identity,
        "worker-test",
        "native_hermes",
        super::super::worker_lane::WorkerLane::Full,
    )
    .await
    .expect("begin native dispatch");

    settle_native_worker_run(
        &pool,
        task_id,
        company_id,
        identity,
        "worker-test",
        NativeWorkerTerminal::error("native_hermes", Some("expected failure")),
    )
    .await
    .expect("settle and release checkout");

    let checkout: Option<String> =
        sqlx::query_scalar("SELECT checked_out_by FROM tasks WHERE id=$1")
            .bind(task_id)
            .fetch_one(&pool)
            .await
            .expect("load checkout");
    let receipts: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM governance_events WHERE company_id=$1 AND subject_id=$2 AND action='release_checkout' AND payload->>'via'='native_terminal_settlement'",
        )
        .bind(company_id)
        .bind(task_id.to_string())
        .fetch_one(&pool)
        .await
        .expect("count checkout release receipts");
    assert_eq!(checkout, None);
    assert_eq!(receipts, 1);
}

#[sqlx::test(migrations = "./migrations")]
async fn native_terminal_settlement_preserves_reassigned_checkout(pool: PgPool) {
    let (company_id, task_id) =
        seed_native_receipt_task(&pool, "native-terminal-checkout-reassigned").await;
    let identity = NativeWorkerDispatchIdentity::new();
    begin_native_worker_dispatch(
        &pool,
        task_id,
        company_id,
        identity,
        "worker-test",
        "native_hermes",
        super::super::worker_lane::WorkerLane::Full,
    )
    .await
    .expect("begin native dispatch");
    sqlx::query(
            "UPDATE tasks SET checked_out_by='successor', checked_out_until=now()+interval '1 hour' WHERE id=$1",
        )
        .bind(task_id)
        .execute(&pool)
        .await
        .expect("reassign checkout");

    settle_native_worker_run(
        &pool,
        task_id,
        company_id,
        identity,
        "worker-test",
        NativeWorkerTerminal::error("native_hermes", Some("expected failure")),
    )
    .await
    .expect("settle without clearing successor");

    let checkout: Option<String> =
        sqlx::query_scalar("SELECT checked_out_by FROM tasks WHERE id=$1")
            .bind(task_id)
            .fetch_one(&pool)
            .await
            .expect("load successor checkout");
    assert_eq!(checkout.as_deref(), Some("successor"));
}

#[sqlx::test(migrations = "./migrations")]
async fn native_checkout_release_audit_failure_rolls_back_terminal_settlement(pool: PgPool) {
    let (company_id, task_id) =
        seed_native_receipt_task(&pool, "native-terminal-checkout-audit-rollback").await;
    sqlx::query(
            "UPDATE tasks SET checked_out_by='worker-test', checked_out_until=now()+interval '1 hour' WHERE id=$1",
        )
        .bind(task_id)
        .execute(&pool)
        .await
        .expect("seed owned checkout");
    let identity = NativeWorkerDispatchIdentity::new();
    begin_native_worker_dispatch(
        &pool,
        task_id,
        company_id,
        identity,
        "worker-test",
        "native_hermes",
        super::super::worker_lane::WorkerLane::Full,
    )
    .await
    .expect("begin native dispatch");
    sqlx::raw_sql(
        r#"CREATE FUNCTION reject_dispatch_checkout_release() RETURNS trigger AS $$
               BEGIN
                   IF NEW.action = 'release_checkout' THEN
                       RAISE EXCEPTION 'forced checkout release audit failure';
                   END IF;
                   RETURN NEW;
               END;
               $$ LANGUAGE plpgsql;
               CREATE TRIGGER reject_dispatch_checkout_release_trg
               BEFORE INSERT ON governance_events_stored
               FOR EACH ROW EXECUTE FUNCTION reject_dispatch_checkout_release()"#,
    )
    .execute(&pool)
    .await
    .expect("install failing checkout receipt trigger");

    let result = settle_native_worker_run(
        &pool,
        task_id,
        company_id,
        identity,
        "worker-test",
        NativeWorkerTerminal::error("native_hermes", Some("expected failure")),
    )
    .await;

    assert!(result.is_err());
    let run_status: String = sqlx::query_scalar("SELECT status FROM agent_runs WHERE id=$1")
        .bind(identity.run_id)
        .fetch_one(&pool)
        .await
        .expect("load rolled back run");
    let task: (String, Option<String>) =
        sqlx::query_as("SELECT state, checked_out_by FROM tasks WHERE id=$1")
            .bind(task_id)
            .fetch_one(&pool)
            .await
            .expect("load rolled back task");
    assert_eq!(run_status, "running");
    assert_eq!(task.0, "in_progress");
    assert_eq!(task.1.as_deref(), Some("worker-test"));
}

#[sqlx::test(migrations = "./migrations")]
async fn native_exact_terminal_retry_is_idempotent(pool: PgPool) {
    let (company_id, task_id) =
        seed_native_receipt_task(&pool, "native-terminal-idempotent-retry").await;
    let identity = NativeWorkerDispatchIdentity::new();
    begin_native_worker_dispatch(
        &pool,
        task_id,
        company_id,
        identity,
        "worker-test",
        "native_hermes",
        super::super::worker_lane::WorkerLane::Full,
    )
    .await
    .expect("begin native dispatch");

    for _ in 0..2 {
        settle_native_worker_run(
            &pool,
            task_id,
            company_id,
            identity,
            "worker-test",
            NativeWorkerTerminal::success(
                "native_hermes",
                Some("complete summary"),
                Some("completion note"),
                true,
            ),
        )
        .await
        .expect("exact terminal replay is successful");
    }

    let receipts: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM task_events WHERE task_id=$1 AND event_type='execution_complete' AND payload->>'run_id'=$2",
        )
        .bind(task_id)
        .bind(identity.run_id.to_string())
        .fetch_one(&pool)
        .await
        .expect("count native terminal receipts");
    let notes: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM tasks, jsonb_array_elements(context_notes) note WHERE tasks.id=$1 AND note->>'text'='completion note' AND note->>'actor'='worker-test'",
        )
        .bind(task_id)
        .fetch_one(&pool)
        .await
        .expect("count native completion notes");
    let state: String = sqlx::query_scalar("SELECT state FROM tasks WHERE id=$1")
        .bind(task_id)
        .fetch_one(&pool)
        .await
        .expect("load unlinked native terminal state");
    assert_eq!(receipts, 1);
    assert_eq!(notes, 1);
    assert_eq!(state, "done");
}

#[sqlx::test(migrations = "./migrations")]
async fn linked_native_success_is_idempotently_staged_close_pending(pool: PgPool) {
    let (company_id, task_id, identity) =
        seed_linked_native_terminal_run(&pool, "native-linked-terminal-idempotent").await;
    for _ in 0..2 {
        settle_native_worker_run(
            &pool,
            task_id,
            company_id,
            identity,
            "worker-test",
            NativeWorkerTerminal::success(
                "native_hermes",
                Some("linked complete summary"),
                Some("linked completion note"),
                true,
            ),
        )
        .await
        .expect("linked native terminal replay");
    }

    let (run_status, snapshot_status, task_state, checkout): (
        String,
        String,
        String,
        Option<String>,
    ) = sqlx::query_as(
        r#"SELECT run.status,snapshot.run_status,task.state,task.checked_out_by
                   FROM agent_runs run
                   JOIN tasks task ON task.id=run.task_id AND task.company_id=run.company_id
                   JOIN task_run_snapshots snapshot ON snapshot.task_id=task.id AND snapshot.company_id=task.company_id
                   WHERE run.id=$1"#,
    )
    .bind(identity.run_id)
    .fetch_one(&pool)
    .await
    .expect("load linked native settlement");
    let receipts: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM task_events WHERE task_id=$1 AND event_type='execution_settlement_pending' AND payload->>'run_id'=$2 AND payload->>'status'='settlement_pending' AND payload->>'task_state'='close_pending' AND payload->>'external_close_required'='true'",
        )
        .bind(task_id)
        .bind(identity.run_id.to_string())
        .fetch_one(&pool)
        .await
        .expect("count linked native terminal receipts");
    let notes: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM tasks,jsonb_array_elements(context_notes) note WHERE tasks.id=$1 AND note->>'text'='linked completion note' AND note->>'actor'='worker-test'",
        )
        .bind(task_id)
        .fetch_one(&pool)
        .await
        .expect("count linked native completion notes");
    let completion_stamps: i64 = sqlx::query_scalar(
        r#"SELECT count(*)
               FROM bead_task_correlations correlation
               JOIN governance_events receipt
                 ON receipt.id=correlation.receipt_id
                AND receipt.company_id=correlation.company_id
               WHERE correlation.company_id=$1
                 AND correlation.task_id=$2
                 AND correlation.run_id=$3
                 AND correlation.phase='completed'
                 AND correlation.outcome='success'
                 AND receipt.action='authored_bead_completion'"#,
    )
    .bind(company_id)
    .bind(task_id)
    .bind(identity.run_id)
    .fetch_one(&pool)
    .await
    .expect("count linked native completion stamps");
    assert_eq!(run_status, "settlement_pending");
    assert_eq!(snapshot_status, "settlement_pending");
    assert_eq!(task_state, "close_pending");
    assert_eq!(checkout, None);
    assert_eq!(receipts, 1);
    assert_eq!(notes, 0);
    assert_eq!(completion_stamps, 1);
}

#[sqlx::test(migrations = "./migrations")]
async fn native_mismatched_terminal_retry_is_rejected(pool: PgPool) {
    let (company_id, task_id) =
        seed_native_receipt_task(&pool, "native-terminal-mismatch-retry").await;
    let identity = NativeWorkerDispatchIdentity::new();
    begin_native_worker_dispatch(
        &pool,
        task_id,
        company_id,
        identity,
        "worker-test",
        "native_hermes",
        super::super::worker_lane::WorkerLane::Full,
    )
    .await
    .expect("begin native dispatch");
    settle_native_worker_run(
        &pool,
        task_id,
        company_id,
        identity,
        "worker-test",
        NativeWorkerTerminal::error("native_hermes", Some("first error")),
    )
    .await
    .expect("settle first terminal");

    let replay = settle_native_worker_run(
        &pool,
        task_id,
        company_id,
        identity,
        "worker-test",
        NativeWorkerTerminal::error("native_hermes", Some("different error")),
    )
    .await;
    assert!(replay.is_err());
}

#[sqlx::test(migrations = "./migrations")]
async fn native_terminal_retry_cannot_omit_original_completion_note(pool: PgPool) {
    let (company_id, task_id) =
        seed_native_receipt_task(&pool, "native-terminal-note-omission-retry").await;
    let identity = NativeWorkerDispatchIdentity::new();
    begin_native_worker_dispatch(
        &pool,
        task_id,
        company_id,
        identity,
        "worker-test",
        "native_hermes",
        super::super::worker_lane::WorkerLane::Full,
    )
    .await
    .expect("begin native dispatch");
    settle_native_worker_run(
        &pool,
        task_id,
        company_id,
        identity,
        "worker-test",
        NativeWorkerTerminal::success(
            "native_hermes",
            Some("complete summary"),
            Some("completion note"),
            true,
        ),
    )
    .await
    .expect("settle first terminal");

    let replay = settle_native_worker_run(
        &pool,
        task_id,
        company_id,
        identity,
        "worker-test",
        NativeWorkerTerminal::success("native_hermes", Some("complete summary"), None, true),
    )
    .await;
    assert!(replay.is_err());
}

#[sqlx::test(migrations = "./migrations")]
async fn native_concurrent_dispatch_admission_starts_exactly_one_run(pool: PgPool) {
    let (company_id, task_id) =
        seed_native_receipt_task(&pool, "native-dispatch-concurrent-admission").await;
    let first_candidate = NativeWorkerDispatchIdentity::new();
    let second_candidate = NativeWorkerDispatchIdentity::new();
    let barrier = std::sync::Arc::new(tokio::sync::Barrier::new(3));
    let spawn_admission = |candidate, barrier: std::sync::Arc<tokio::sync::Barrier>| {
        let pool = pool.clone();
        tokio::spawn(async move {
            barrier.wait().await;
            begin_native_worker_dispatch(
                &pool,
                task_id,
                company_id,
                candidate,
                "worker-test",
                "native_hermes",
                super::super::worker_lane::WorkerLane::Full,
            )
            .await
        })
    };
    let first = spawn_admission(first_candidate, barrier.clone());
    let second = spawn_admission(second_candidate, barrier.clone());
    barrier.wait().await;
    let first = first
        .await
        .expect("first admission joins")
        .expect("first admission");
    let second = second
        .await
        .expect("second admission joins")
        .expect("second admission");

    let identities = [first.identity(), second.identity()];
    assert_eq!(identities[0], identities[1]);
    assert_eq!(
        [first.started(), second.started()]
            .into_iter()
            .filter(|started| *started)
            .count(),
        1
    );
    let running: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM agent_runs WHERE task_id=$1 AND company_id=$2 AND external_system='hsm' AND status='running'",
        )
        .bind(task_id)
        .bind(company_id)
        .fetch_one(&pool)
        .await
        .expect("count running admissions");
    assert_eq!(running, 1);
    let starts: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM task_events WHERE task_id=$1 AND event_type='execution_start'",
    )
    .bind(task_id)
    .fetch_one(&pool)
    .await
    .expect("count start receipts");
    assert_eq!(starts, 1);
}

#[sqlx::test(migrations = "./migrations")]
async fn native_active_dispatch_is_reused_without_second_receipt(pool: PgPool) {
    let (company_id, task_id) =
        seed_native_receipt_task(&pool, "native-dispatch-active-reuse").await;
    let first = begin_native_worker_dispatch(
        &pool,
        task_id,
        company_id,
        NativeWorkerDispatchIdentity::new(),
        "worker-test",
        "native_hermes",
        super::super::worker_lane::WorkerLane::Full,
    )
    .await
    .expect("start first dispatch");
    let reused = begin_native_worker_dispatch(
        &pool,
        task_id,
        company_id,
        NativeWorkerDispatchIdentity::new(),
        "worker-test",
        "native_hermes",
        super::super::worker_lane::WorkerLane::Full,
    )
    .await
    .expect("reuse active dispatch");

    assert!(first.started());
    assert!(!reused.started());
    assert_eq!(first.identity(), reused.identity());
    let lease: (String, Uuid, Option<chrono::DateTime<Utc>>, Option<chrono::DateTime<Utc>>) =
            sqlx::query_as(
                "SELECT native_session_id,worker_lease_generation,worker_lease_expires_at,worker_lease_heartbeat_at FROM agent_runs WHERE id=$1",
            )
            .bind(first.identity().run_id)
            .fetch_one(&pool)
            .await
            .expect("read initialized lease identity");
    assert_eq!(
        lease.0,
        format!("native-worker:{}", first.identity().run_id)
    );
    assert_eq!(lease.1, first.identity().dispatch_generation);
    assert!(lease.2.is_some() && lease.3.is_some());
    let starts: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM task_events WHERE task_id=$1 AND event_type='execution_start'",
    )
    .bind(task_id)
    .fetch_one(&pool)
    .await
    .expect("count start receipts");
    assert_eq!(starts, 1);
}

#[sqlx::test(migrations = "./migrations")]
async fn native_expired_lease_reclaim_preserves_run_and_session_rotates_generation(pool: PgPool) {
    let (company_id, task_id) =
        seed_native_receipt_task(&pool, "native-dispatch-expired-reclaim").await;
    let first = begin_native_worker_dispatch(
        &pool,
        task_id,
        company_id,
        NativeWorkerDispatchIdentity::new(),
        "worker-test",
        "native_hermes",
        super::super::worker_lane::WorkerLane::Full,
    )
    .await
    .expect("start original dispatch");

    let fresh_retry = begin_native_worker_dispatch_with_resume(
        &pool,
        task_id,
        company_id,
        NativeWorkerDispatchIdentity::new(),
        "worker-test",
        "native_hermes",
        super::super::worker_lane::WorkerLane::Full,
        true,
    )
    .await
    .expect("fresh lease remains a duplicate");
    assert!(!fresh_retry.started());
    assert_eq!(fresh_retry.identity(), first.identity());

    sqlx::query(
        "UPDATE agent_runs SET worker_lease_expires_at=NOW()-interval '1 second' WHERE id=$1",
    )
    .bind(first.identity().run_id)
    .execute(&pool)
    .await
    .expect("expire first owner lease");

    let candidate = NativeWorkerDispatchIdentity::new();
    let reclaimed = begin_native_worker_dispatch_with_resume(
        &pool,
        task_id,
        company_id,
        candidate,
        "worker-test",
        "native_hermes",
        super::super::worker_lane::WorkerLane::Full,
        true,
    )
    .await
    .expect("reclaim expired lease");
    assert!(reclaimed.started());
    assert!(reclaimed.reclaimed());
    assert_eq!(reclaimed.identity().run_id, first.identity().run_id);
    assert_eq!(
        reclaimed.identity().dispatch_generation,
        candidate.dispatch_generation
    );
    assert_ne!(
        reclaimed.identity().dispatch_generation,
        first.identity().dispatch_generation
    );
    assert_eq!(reclaimed.native_session_id(), first.native_session_id());

    let (run_id, session, generation): (Uuid, String, Uuid) = sqlx::query_as(
        "SELECT id,native_session_id,worker_lease_generation FROM agent_runs WHERE id=$1",
    )
    .bind(first.identity().run_id)
    .fetch_one(&pool)
    .await
    .expect("read recovered authoritative identity");
    assert_eq!(run_id, first.identity().run_id);
    assert_eq!(session, first.native_session_id());
    assert_eq!(generation, reclaimed.identity().dispatch_generation);
    let (snapshot_run, snapshot_generation): (Uuid, Uuid) = sqlx::query_as(
        "SELECT run_id,dispatch_generation FROM task_run_snapshots WHERE task_id=$1",
    )
    .bind(task_id)
    .fetch_one(&pool)
    .await
    .expect("read recovered snapshot identity");
    assert_eq!(snapshot_run, first.identity().run_id);
    assert_eq!(
        snapshot_generation,
        reclaimed.identity().dispatch_generation
    );
    let events: Vec<String> =
        sqlx::query_scalar("SELECT event_type FROM task_events WHERE task_id=$1 ORDER BY seq")
            .bind(task_id)
            .fetch_all(&pool)
            .await
            .expect("read dispatch receipts");
    assert_eq!(
        events
            .iter()
            .filter(|event| event.as_str() == "execution_start")
            .count(),
        1
    );
    assert_eq!(
        events
            .iter()
            .filter(|event| event.as_str() == "execution_recovered")
            .count(),
        1
    );
}

#[sqlx::test(migrations = "./migrations")]
async fn native_reclaim_preserves_persisted_execution_envelope_and_rejects_corruption(
    pool: PgPool,
) {
    let (company_id, task_id) =
        seed_native_receipt_task(&pool, "native-dispatch-envelope-reclaim").await;
    let context_prefix = "custom persisted context".to_string();
    let prompt_raw = "custom persisted recovery prompt".to_string();
    let envelope = NativeWorkerExecutionEnvelope {
        schema: NativeWorkerExecutionEnvelope::SCHEMA.into(),
        runtime_surface: RuntimeSurface::Console,
        actor: "envelope-worker".into(),
        base_task: "custom base task".into(),
        skill_slug: "custom-recovery-skill".into(),
        ralph_iterations: 7,
        risk_level: Some("critical".into()),
        worker_lane: super::super::worker_lane::WorkerLane::Full.as_str().into(),
        execution_backend: "coding_worker".into(),
        task_spec_for_ralph: "custom Ralph task".into(),
        high_risk: true,
        context_digest: format!("sha256:{:x}", Sha256::digest(context_prefix.as_bytes())),
        context_prefix,
        skill_instruction_block: "custom skill evidence".into(),
        prompt_digest: format!("sha256:{:x}", Sha256::digest(prompt_raw.as_bytes())),
        prompt_raw: prompt_raw.clone(),
        capability_resolution: json!({"admission":"eligible","tool":"custom-tool"}),
        approval_snapshot: json!({"requires_human":false,"risk":"critical"}),
        budget_agent_id: Uuid::new_v4(),
        budget_agent_name: "envelope-worker".into(),
        budget_agent_role: "recovery-specialist".into(),
        budget_monthly_cents: Some(12_345),
    };
    let expected_digest = envelope.digest().expect("digest custom envelope");
    let first_identity = NativeWorkerDispatchIdentity::new();
    let first = begin_native_worker_dispatch_with_resume_and_envelope(
        &pool,
        task_id,
        company_id,
        first_identity,
        "envelope-worker",
        "coding_worker",
        super::super::worker_lane::WorkerLane::Full,
        false,
        &envelope,
    )
    .await
    .expect("start custom-envelope dispatch");
    assert!(first.started());
    assert_eq!(first.execution_envelope(), &envelope);
    assert_eq!(first.execution_envelope_digest(), expected_digest);
    let original_session = first.native_session_id().to_string();

    sqlx::query(
        "UPDATE agent_runs SET worker_lease_expires_at=now()-interval '1 second' WHERE id=$1",
    )
    .bind(first_identity.run_id)
    .execute(&pool)
    .await
    .expect("expire custom-envelope dispatch");
    let reclaim_identity = NativeWorkerDispatchIdentity::new();
    let reclaimed = begin_native_worker_dispatch_with_resume_and_envelope(
        &pool,
        task_id,
        company_id,
        reclaim_identity,
        "envelope-worker",
        "coding_worker",
        super::super::worker_lane::WorkerLane::Full,
        true,
        &envelope,
    )
    .await
    .expect("reclaim custom-envelope dispatch");

    assert!(reclaimed.reclaimed());
    assert_eq!(reclaimed.identity().run_id, first_identity.run_id);
    assert_eq!(
        reclaimed.identity().dispatch_generation,
        reclaim_identity.dispatch_generation
    );
    assert_ne!(
        reclaimed.identity().dispatch_generation,
        first_identity.dispatch_generation
    );
    assert_eq!(reclaimed.native_session_id(), original_session);
    assert_eq!(reclaimed.execution_backend(), "coding_worker");
    assert_eq!(reclaimed.execution_envelope(), &envelope);
    assert_eq!(reclaimed.execution_envelope_digest(), expected_digest);
    assert_eq!(reclaimed.execution_envelope().prompt_raw, prompt_raw);
    assert_eq!(
        reclaimed.execution_envelope().skill_slug,
        "custom-recovery-skill"
    );
    assert_eq!(reclaimed.execution_envelope().ralph_iterations, 7);
    assert_eq!(
        reclaimed.execution_envelope().risk_level.as_deref(),
        Some("critical")
    );
    assert_eq!(
        reclaimed.execution_envelope().worker_lane,
        super::super::worker_lane::WorkerLane::Full.as_str()
    );

    let persisted: (SqlxJson<Value>, String) = sqlx::query_as(
        "SELECT meta->'execution_envelope',meta->>'execution_envelope_digest' FROM agent_runs WHERE id=$1",
    )
    .bind(first_identity.run_id)
    .fetch_one(&pool)
    .await
    .expect("read persisted execution envelope");
    assert_eq!(
        serde_json::from_value::<NativeWorkerExecutionEnvelope>(persisted.0 .0)
            .expect("decode persisted envelope"),
        envelope
    );
    assert_eq!(persisted.1, expected_digest);

    sqlx::query(
        r#"UPDATE agent_runs
              SET meta=jsonb_set(meta,'{execution_envelope,prompt_raw}',
                                 to_jsonb('tampered prompt'::text),false)
            WHERE id=$1"#,
    )
    .bind(first_identity.run_id)
    .execute(&pool)
    .await
    .expect("tamper persisted envelope");
    let tampered = begin_native_worker_dispatch_with_resume_and_envelope(
        &pool,
        task_id,
        company_id,
        NativeWorkerDispatchIdentity::new(),
        "envelope-worker",
        "coding_worker",
        super::super::worker_lane::WorkerLane::Full,
        true,
        &envelope,
    )
    .await;
    assert!(
        matches!(&tampered, Err(sqlx::Error::Protocol(message)) if message.contains("execution envelope failed integrity validation")),
        "tampered persisted envelope must fail closed: {tampered:?}"
    );

    sqlx::query("UPDATE agent_runs SET meta=meta-'execution_envelope' WHERE id=$1")
        .bind(first_identity.run_id)
        .execute(&pool)
        .await
        .expect("remove persisted envelope");
    let missing = begin_native_worker_dispatch_with_resume_and_envelope(
        &pool,
        task_id,
        company_id,
        NativeWorkerDispatchIdentity::new(),
        "envelope-worker",
        "coding_worker",
        super::super::worker_lane::WorkerLane::Full,
        true,
        &envelope,
    )
    .await;
    assert!(
        matches!(missing, Err(sqlx::Error::RowNotFound)),
        "missing persisted envelope must fail closed: {missing:?}"
    );
    let native_runs: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM agent_runs WHERE company_id=$1 AND task_id=$2 AND external_system='hsm'",
    )
    .bind(company_id)
    .bind(task_id)
    .fetch_one(&pool)
    .await
    .expect("count authoritative native runs");
    assert_eq!(native_runs, 1);
}

#[sqlx::test(migrations = "./migrations")]
async fn native_reclaim_rejects_prior_generation_heartbeat_receipts_and_terminal(pool: PgPool) {
    let (company_id, task_id) =
        seed_native_receipt_task(&pool, "native-dispatch-zombie-fence").await;
    let first = begin_native_worker_dispatch(
        &pool,
        task_id,
        company_id,
        NativeWorkerDispatchIdentity::new(),
        "worker-test",
        "native_hermes",
        super::super::worker_lane::WorkerLane::Full,
    )
    .await
    .expect("start original dispatch");
    let old_identity = first.identity();
    let old_scope = native_worker_private_tool_cycle_scope(
        pool.clone(),
        company_id,
        task_id,
        old_identity,
        first.native_session_id().to_string(),
    )
    .expect("construct original lease-bound journal scope");
    sqlx::query(
        "UPDATE agent_runs SET worker_lease_expires_at=NOW()-interval '1 second' WHERE id=$1",
    )
    .bind(old_identity.run_id)
    .execute(&pool)
    .await
    .expect("expire first owner lease");
    let reclaimed = begin_native_worker_dispatch_with_resume(
        &pool,
        task_id,
        company_id,
        NativeWorkerDispatchIdentity::new(),
        "worker-test",
        "native_hermes",
        super::super::worker_lane::WorkerLane::Full,
        true,
    )
    .await
    .expect("reclaim expired owner");

    assert!(
        renew_native_worker_lease(&pool, task_id, company_id, old_identity)
            .await
            .is_err()
    );
    let mut event = crate::runtime_control::CompletionEvent::tool_start(
        "bash",
        "zombie-call",
        "starting".to_string(),
    );
    event.task_key = Some(old_identity.correlation_key());
    assert!(persist_native_live_receipt_for_run(
        &pool,
        task_id,
        company_id,
        old_identity,
        "worker-test",
        event,
    )
    .await
    .is_err());
    assert!(settle_native_worker_run(
        &pool,
        task_id,
        company_id,
        old_identity,
        "worker-test",
        NativeWorkerTerminal::success("native_hermes", Some("zombie"), None, false),
    )
    .await
    .is_err());
    let stale_cycle = old_scope.call(99);
    let stale_checkpoint = stale_cycle
        .append(
            &crate::company_os::tool_cycle_resume::CheckpointRecord::AssistantToolCall {
                key: stale_cycle.key().clone(),
                call_id: "zombie-tool-boundary".to_string(),
                tool_name: "bash".to_string(),
                arguments: json!({"command":"must-not-run"}),
            },
        )
        .await
        .expect_err("prior generation cannot admit another tool boundary");
    assert!(stale_checkpoint
        .to_string()
        .contains("lease generation is stale"));

    renew_native_worker_lease(&pool, task_id, company_id, reclaimed.identity())
        .await
        .expect("current owner can heartbeat");
    let heartbeats: i64 = sqlx::query_scalar(
        r#"SELECT count(*) FROM task_events
           WHERE task_id=$1 AND company_id=$2
             AND event_type='execution_heartbeat'
             AND payload->>'run_id'=$3
             AND payload->>'dispatch_generation'=$4"#,
    )
    .bind(task_id)
    .bind(company_id)
    .bind(reclaimed.identity().run_id.to_string())
    .bind(reclaimed.identity().dispatch_generation.to_string())
    .fetch_one(&pool)
    .await
    .expect("count immutable heartbeat receipts");
    assert_eq!(heartbeats, 1);
    settle_native_worker_run(
        &pool,
        task_id,
        company_id,
        reclaimed.identity(),
        "worker-test",
        NativeWorkerTerminal::error("native_hermes", Some("recovered error")),
    )
    .await
    .expect("current owner can settle");
}

#[sqlx::test(migrations = "./migrations")]
async fn native_reclaim_reopens_same_private_session_and_reuses_completed_tool_result(
    pool: PgPool,
) {
    let _env = crate::company_os::tool_cycle_journal::credential_env_lock_for_tests();
    std::env::set_var(
        "HSM_COMPANY_CREDENTIALS_KEY",
        "base64:AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA=",
    );
    std::env::set_var(
        "HSM_COMPANY_CREDENTIALS_KEY_ID",
        "native-reclaim-tool-cycle-test",
    );

    let (company_id, task_id) =
        seed_native_receipt_task(&pool, "native-reclaim-private-journal").await;
    let first = begin_native_worker_dispatch(
        &pool,
        task_id,
        company_id,
        NativeWorkerDispatchIdentity::new(),
        "worker-test",
        "native_hermes",
        super::super::worker_lane::WorkerLane::Full,
    )
    .await
    .expect("start original dispatch");
    sqlx::query(
        "UPDATE agent_runs SET worker_lease_expires_at=NOW()-interval '1 second' WHERE id=$1",
    )
    .bind(first.identity().run_id)
    .execute(&pool)
    .await
    .expect("expire original lease");
    let reclaimed = begin_native_worker_dispatch_with_resume(
        &pool,
        task_id,
        company_id,
        NativeWorkerDispatchIdentity::new(),
        "worker-test",
        "native_hermes",
        super::super::worker_lane::WorkerLane::Full,
        true,
    )
    .await
    .expect("reclaim exact run/session");

    let scope = native_worker_private_tool_cycle_scope(
        pool.clone(),
        company_id,
        task_id,
        reclaimed.identity(),
        reclaimed.native_session_id().to_string(),
    )
    .expect("reclaimed session scope is valid");
    let call_scope = scope.call(7);
    let call_id = "recovered-stable-call".to_string();
    let key = call_scope.key().clone();
    call_scope
        .append(
            &crate::company_os::tool_cycle_resume::CheckpointRecord::AssistantToolCall {
                key: key.clone(),
                call_id: call_id.clone(),
                tool_name: "recovered_journal_tool".to_string(),
                arguments: json!({}),
            },
        )
        .await
        .expect("persist completed replay call");
    call_scope
        .append(
            &crate::company_os::tool_cycle_resume::CheckpointRecord::ToolClaim {
                key: key.clone(),
                call_id: call_id.clone(),
                destructive: true,
            },
        )
        .await
        .expect("persist completed replay claim");
    call_scope
        .append(
            &crate::company_os::tool_cycle_resume::CheckpointRecord::ToolResult {
                key,
                call_id: call_id.clone(),
                tool_name: "recovered_journal_tool".to_string(),
                status: "succeeded".to_string(),
                duration_ms: 1,
                output: serde_json::to_value(ToolOutput::success("recovered durable result"))
                    .expect("serialize durable output"),
            },
        )
        .await
        .expect("persist completed replay result");

    let executions = Arc::new(AtomicUsize::new(0));
    let mut registry = crate::tools::registry::ToolRegistry::new_with_permissions(
        crate::tools::tool_permissions::ToolPermissionContext::permissive(),
    );
    registry.register(Arc::new(RecoveredJournalTool {
        executions: executions.clone(),
    }));
    registry.set_private_tool_cycle_journal_scope(scope);
    registry
        .bind_private_tool_cycle_call(&call_id, 7)
        .expect("bind recovered private call");
    let replay = registry
        .execute(ToolCall {
            name: "recovered_journal_tool".to_string(),
            parameters: json!({}),
            call_id,
            harness_run: None,
            idempotency_key: Some("recovered-stable-call".to_string()),
        })
        .await;
    assert!(replay.output.success);
    assert_eq!(replay.output.result, "recovered durable result");
    assert_eq!(
        executions.load(Ordering::SeqCst),
        0,
        "same-session completed result must never execute after reclaim"
    );

    // Use the registry configured from the reclaimed admission, rather
    // than a newly minted run/session, to prove that provider recovery
    // uses the preserved native session identity as well. This route is
    // reconcile-only: the only permitted continuation is an encrypted
    // accepted response, never a retrieval/retry call.
    let provider_response = "reclaimed private provider response";
    assert!(registry
        .checkpoint_private_provider_dispatch_intent(8)
        .await
        .expect("persist reclaimed provider dispatch intent"));
    registry
        .checkpoint_private_provider_accepted_response(8, provider_response)
        .await
        .expect("persist reclaimed encrypted provider response");
    assert!(matches!(
        registry
            .recover_private_provider_turn(8)
            .await
            .expect("replay reclaimed encrypted provider response"),
        Some(
            crate::company_os::provider_recovery::RecoveredProviderTurn::ReplayAcceptedResponse { ref response }
        ) if response == provider_response
    ));
    let public_provider_records: serde_json::Value = sqlx::query_scalar(
            "SELECT jsonb_agg(public_metadata) FROM company_tool_cycle_checkpoints WHERE company_id=$1 AND run_id=$2 AND cycle_session_id=$3 AND cycle_turn=8",
        )
        .bind(company_id)
        .bind(reclaimed.identity().run_id)
        .bind(reclaimed.native_session_id())
        .fetch_one(&pool)
        .await
        .expect("load reclaimed provider public records");
    let public_provider_text = public_provider_records.to_string();
    assert!(public_provider_text.contains("provider_resume_receipt"));
    assert!(!public_provider_text.contains(provider_response));
    assert!(!public_provider_text.contains("native-provider-key"));

    std::env::remove_var("HSM_COMPANY_CREDENTIALS_KEY_ID");
    std::env::remove_var("HSM_COMPANY_CREDENTIALS_KEY");
}

#[sqlx::test(migrations = "./migrations")]
async fn native_terminal_predecessor_allows_new_generation_when_task_is_open(pool: PgPool) {
    let (company_id, task_id) =
        seed_native_receipt_task(&pool, "native-dispatch-terminal-generation").await;
    let first = begin_native_worker_dispatch(
        &pool,
        task_id,
        company_id,
        NativeWorkerDispatchIdentity::new(),
        "worker-test",
        "native_hermes",
        super::super::worker_lane::WorkerLane::Full,
    )
    .await
    .expect("start predecessor");
    settle_native_worker_run(
        &pool,
        task_id,
        company_id,
        first.identity(),
        "worker-test",
        NativeWorkerTerminal::error("native_hermes", Some("expected test failure")),
    )
    .await
    .expect("terminalize predecessor and reopen task");
    let next = begin_native_worker_dispatch(
        &pool,
        task_id,
        company_id,
        NativeWorkerDispatchIdentity::new(),
        "worker-test",
        "native_hermes",
        super::super::worker_lane::WorkerLane::Full,
    )
    .await
    .expect("start successor");

    assert!(next.started());
    assert_ne!(first.identity(), next.identity());
}

#[sqlx::test(migrations = "./migrations")]
async fn native_error_settlement_atomically_restores_task_open(pool: PgPool) {
    let (company_id, task_id) = seed_native_receipt_task(&pool, "native-error-restores-open").await;
    let admission = begin_native_worker_dispatch(
        &pool,
        task_id,
        company_id,
        NativeWorkerDispatchIdentity::new(),
        "worker-test",
        "native_hermes",
        super::super::worker_lane::WorkerLane::Full,
    )
    .await
    .expect("start dispatch");

    settle_native_worker_run(
        &pool,
        task_id,
        company_id,
        admission.identity(),
        "worker-test",
        NativeWorkerTerminal::error("native_hermes", Some("stable_error")),
    )
    .await
    .expect("settle error");

    let state: String = sqlx::query_scalar("SELECT state FROM tasks WHERE id=$1")
        .bind(task_id)
        .fetch_one(&pool)
        .await
        .expect("load restored task");
    assert_eq!(state, "open");
}

#[sqlx::test(migrations = "./migrations")]
async fn native_success_rejects_task_already_marked_done(pool: PgPool) {
    let (company_id, task_id) =
        seed_native_receipt_task(&pool, "native-success-rejects-done").await;
    let admission = begin_native_worker_dispatch(
        &pool,
        task_id,
        company_id,
        NativeWorkerDispatchIdentity::new(),
        "worker-test",
        "native_hermes",
        super::super::worker_lane::WorkerLane::Full,
    )
    .await
    .expect("start dispatch");
    sqlx::query("UPDATE tasks SET state='done' WHERE id=$1")
        .bind(task_id)
        .execute(&pool)
        .await
        .expect("simulate competing completion");

    let result = settle_native_worker_run(
        &pool,
        task_id,
        company_id,
        admission.identity(),
        "worker-test",
        NativeWorkerTerminal::success("native_hermes", Some("done"), Some("done"), true),
    )
    .await;

    assert!(result.is_err());
    let run_status: String = sqlx::query_scalar("SELECT status FROM agent_runs WHERE id=$1")
        .bind(admission.identity().run_id)
        .fetch_one(&pool)
        .await
        .expect("load rolled back run");
    assert_eq!(run_status, "running");
}

/// A parked run is live work. If `deferred` ever starts stamping `finished_at`
/// it would be recorded as finished and could reach terminal settlement — the
/// exact failure that made reusing `waiting` unsafe and forced a new status.
#[test]
fn deferred_is_live_work_and_never_stamps_finished_at() {
    use super::super::http_worker::run_status_is_finished;

    assert!(!run_status_is_finished("deferred"));
    assert!(!run_status_is_finished("running"));
    assert!(!run_status_is_finished("settlement_pending"));

    // The terminal set is unchanged: `waiting` remains a terminal handoff.
    assert!(run_status_is_finished("waiting"));
    assert!(run_status_is_finished("success"));
    assert!(run_status_is_finished("error"));
}

/// The snapshot normalizer must admit `deferred`, since the database check
/// constraint now does; otherwise a parked run could not be projected at all.
#[test]
fn the_snapshot_normalizer_admits_deferred() {
    use super::super::http_worker::normalize_task_run_status;

    assert_eq!(normalize_task_run_status("deferred"), Ok("deferred"));
    assert!(normalize_task_run_status("nonsense").is_err());
}
