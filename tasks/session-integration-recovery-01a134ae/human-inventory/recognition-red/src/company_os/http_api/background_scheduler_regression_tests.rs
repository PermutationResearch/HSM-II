use super::super::http_companies::company_ops_overview;
use super::*;

async fn seed_scheduler_task(pool: &PgPool, slug: &str, state: &str) -> (Uuid, Uuid) {
    let company_id: Uuid =
        sqlx::query_scalar("INSERT INTO companies(slug,display_name) VALUES($1,$1) RETURNING id")
            .bind(slug)
            .fetch_one(pool)
            .await
            .expect("seed company");
    let task_id: Uuid = sqlx::query_scalar(
        r#"INSERT INTO tasks(company_id,title,state,owner_persona,display_number,updated_at)
               VALUES($1,'Scheduler task',$2,'operator',1,now()-interval '1 minute')
               RETURNING id"#,
    )
    .bind(company_id)
    .bind(state)
    .fetch_one(pool)
    .await
    .expect("seed task");
    sqlx::query(
        "INSERT INTO company_autonomy_policies(company_id,autonomy_enabled,kill_switch,max_concurrent_runs,daily_budget_usd) VALUES($1,true,false,8,100)",
    )
    .bind(company_id)
    .execute(pool)
    .await
    .expect("seed bounded scheduler capacity");
    (company_id, task_id)
}

#[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
async fn auto_dispatch_claim_rolls_back_when_its_receipt_fails(pool: PgPool) {
    let (company_id, task_id) =
        seed_scheduler_task(&pool, "dispatch-claim-receipt-failure", "open").await;
    sqlx::query(
        r#"CREATE FUNCTION fail_dispatch_claim_receipt() RETURNS trigger LANGUAGE plpgsql AS $$
               BEGIN
                 IF NEW.action = 'task_auto_dispatched' THEN
                   RAISE EXCEPTION 'dispatch receipt unavailable';
                 END IF;
                 RETURN NEW;
               END $$"#,
    )
    .execute(&pool)
    .await
    .expect("install failure function");
    sqlx::query(
        r#"CREATE TRIGGER fail_dispatch_claim_receipt
               BEFORE INSERT ON governance_events_stored
               FOR EACH ROW EXECUTE FUNCTION fail_dispatch_claim_receipt()"#,
    )
    .execute(&pool)
    .await
    .expect("install failure trigger");

    let result = claim_auto_dispatch(&pool, task_id, company_id).await;
    assert!(
        result.is_err(),
        "receipt failure must fail the dispatch claim"
    );
    let state: String = sqlx::query_scalar("SELECT state FROM tasks WHERE id=$1")
        .bind(task_id)
        .fetch_one(&pool)
        .await
        .expect("task state");
    let runs: i64 = sqlx::query_scalar("SELECT count(*) FROM agent_runs WHERE task_id=$1")
        .bind(task_id)
        .fetch_one(&pool)
        .await
        .expect("run count");
    assert_eq!(state, "open");
    assert_eq!(runs, 0, "run creation must roll back with the receipt");
}

#[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
async fn auto_dispatch_claim_rechecks_dependency_and_human_gates(pool: PgPool) {
    let (company_id, task_id) =
        seed_scheduler_task(&pool, "dispatch-admission-gates", "open").await;
    let predecessor: Uuid = sqlx::query_scalar(
            "INSERT INTO tasks(company_id,title,state,display_number) VALUES($1,'predecessor','open',2) RETURNING id",
        )
        .bind(company_id)
        .fetch_one(&pool)
        .await
        .expect("seed predecessor");
    sqlx::query(
            "INSERT INTO task_dependencies(company_id,task_id,depends_on_task_id,created_by) VALUES($1,$2,$3,'test')",
        )
        .bind(company_id)
        .bind(task_id)
        .bind(predecessor)
        .execute(&pool)
        .await
        .expect("seed dependency");

    let blocked = claim_auto_dispatch(&pool, task_id, company_id)
        .await
        .expect("blocked claim query");
    assert!(blocked.is_none());
    sqlx::query("UPDATE tasks SET state='done' WHERE id=$1")
        .bind(predecessor)
        .execute(&pool)
        .await
        .expect("finish predecessor");
    sqlx::query("UPDATE tasks SET requires_human=true WHERE id=$1")
        .bind(task_id)
        .execute(&pool)
        .await
        .expect("raise human gate");
    let human = claim_auto_dispatch(&pool, task_id, company_id)
        .await
        .expect("human-gated claim query");
    assert!(human.is_none());

    sqlx::query("UPDATE tasks SET requires_human=false WHERE id=$1")
        .bind(task_id)
        .execute(&pool)
        .await
        .expect("clear human gate for test");
    let admitted = claim_auto_dispatch(&pool, task_id, company_id)
        .await
        .expect("ready claim query");
    assert!(admitted.is_some());
}

#[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
async fn auto_dispatch_terminal_transition_rolls_back_when_receipt_fails(pool: PgPool) {
    let (company_id, task_id) =
        seed_scheduler_task(&pool, "dispatch-terminal-receipt-failure", "in_progress").await;
    let run_id: Uuid = sqlx::query_scalar(
        r#"INSERT INTO agent_runs(company_id,task_id,external_system,status)
               VALUES($1,$2,'hsm_auto','running') RETURNING id"#,
    )
    .bind(company_id)
    .bind(task_id)
    .fetch_one(&pool)
    .await
    .expect("seed run");
    sqlx::query(
        r#"CREATE FUNCTION fail_dispatch_terminal_receipt() RETURNS trigger LANGUAGE plpgsql AS $$
               BEGIN
                 IF NEW.action = 'task_completed' THEN
                   RAISE EXCEPTION 'terminal receipt unavailable';
                 END IF;
                 RETURN NEW;
               END $$"#,
    )
    .execute(&pool)
    .await
    .expect("install failure function");
    sqlx::query(
        r#"CREATE TRIGGER fail_dispatch_terminal_receipt
               BEFORE INSERT ON governance_events_stored
               FOR EACH ROW EXECUTE FUNCTION fail_dispatch_terminal_receipt()"#,
    )
    .execute(&pool)
    .await
    .expect("install failure trigger");

    let result =
        finalize_auto_dispatch(&pool, run_id, task_id, company_id, "operator", true, None).await;
    assert!(result.is_err(), "receipt failure must fail finalization");
    let run_status: String = sqlx::query_scalar("SELECT status FROM agent_runs WHERE id=$1")
        .bind(run_id)
        .fetch_one(&pool)
        .await
        .expect("run status");
    let task_state: String = sqlx::query_scalar("SELECT state FROM tasks WHERE id=$1")
        .bind(task_id)
        .fetch_one(&pool)
        .await
        .expect("task state");
    assert_eq!(run_status, "running");
    assert_eq!(task_state, "in_progress");
}

#[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
async fn linked_auto_dispatch_success_stops_at_close_pending(pool: PgPool) {
    let (company_id, task_id) =
        seed_scheduler_task(&pool, "dispatch-linked-close-pending", "open").await;
    crate::company_os::bead_correlation::link_bead_to_task(
        &pool,
        company_id,
        "hsm-dispatch-linked-close-pending",
        task_id,
        "scheduler_regression",
        "operator",
    )
    .await
    .expect("link bead");
    sqlx::query("UPDATE tasks SET state='in_progress' WHERE id=$1")
        .bind(task_id)
        .execute(&pool)
        .await
        .expect("start task");
    let run_id: Uuid = sqlx::query_scalar(
        r#"INSERT INTO agent_runs(company_id,task_id,external_system,status)
               VALUES($1,$2,'hsm_auto','running') RETURNING id"#,
    )
    .bind(company_id)
    .bind(task_id)
    .fetch_one(&pool)
    .await
    .expect("seed run");

    finalize_auto_dispatch(&pool, run_id, task_id, company_id, "operator", true, None)
        .await
        .expect("stage linked success");

    let (run_status, finished_at, task_state): (
        String,
        Option<chrono::DateTime<chrono::Utc>>,
        String,
    ) = sqlx::query_as(
        r#"SELECT ar.status,ar.finished_at,t.state
               FROM agent_runs ar JOIN tasks t ON t.id=ar.task_id
               WHERE ar.id=$1"#,
    )
    .bind(run_id)
    .fetch_one(&pool)
    .await
    .expect("load staged state");
    assert_eq!(run_status, "settlement_pending");
    assert!(finished_at.is_none());
    assert_eq!(task_state, "close_pending");
    let receipts: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM governance_events WHERE company_id=$1 AND subject_id=$2 AND action='task_close_pending'",
        )
        .bind(company_id)
        .bind(task_id.to_string())
        .fetch_one(&pool)
        .await
        .expect("count close-pending receipts");
    assert_eq!(receipts, 1);
    let completions: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM bead_task_correlations WHERE company_id=$1 AND task_id=$2 AND run_id=$3 AND phase='completed' AND outcome='success' AND receipt_id IS NOT NULL",
        )
        .bind(company_id)
        .bind(task_id)
        .bind(run_id)
        .fetch_one(&pool)
        .await
        .expect("count exact completion stamps");
    assert_eq!(completions, 1);
}

#[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
async fn cancelled_auto_dispatch_cannot_settle_a_task_after_native_takeover(pool: PgPool) {
    let (company_id, task_id) =
        seed_scheduler_task(&pool, "dispatch-cancelled-by-native", "in_progress").await;
    let run_id: Uuid = sqlx::query_scalar(
        r#"INSERT INTO agent_runs(company_id,task_id,external_system,status)
               VALUES($1,$2,'hsm_auto','cancelled') RETURNING id"#,
    )
    .bind(company_id)
    .bind(task_id)
    .fetch_one(&pool)
    .await
    .expect("seed cancelled auto-dispatch");

    let result =
        finalize_auto_dispatch(&pool, run_id, task_id, company_id, "operator", true, None).await;
    assert!(result.is_err(), "cancelled auto-dispatch must not settle");
    let task_state: String = sqlx::query_scalar("SELECT state FROM tasks WHERE id=$1")
        .bind(task_id)
        .fetch_one(&pool)
        .await
        .expect("load task state");
    assert_eq!(task_state, "in_progress");
}

#[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
async fn stale_auto_dispatch_replays_its_staged_terminal_outcome(pool: PgPool) {
    let (company_id, task_id) =
        seed_scheduler_task(&pool, "dispatch-stale-staged-outcome", "in_progress").await;
    let run_id: Uuid = sqlx::query_scalar(
        r#"INSERT INTO agent_runs(company_id,task_id,external_system,status,started_at)
               VALUES($1,$2,'hsm_auto','running',now()-interval '31 minutes') RETURNING id"#,
    )
    .bind(company_id)
    .bind(task_id)
    .fetch_one(&pool)
    .await
    .expect("seed stale run");
    let note = json!([{"text":"completed before receipt retry"}]);
    stage_auto_dispatch_outcome(&pool, run_id, task_id, company_id, true, Some(&note))
        .await
        .expect("stage terminal outcome");

    let reconciled = reconcile_stale_auto_dispatch_runs(&pool)
        .await
        .expect("reconcile staged run");
    assert_eq!(reconciled, 1);
    let (run_status, task_state, context_notes): (String, String, SqlxJson<Value>) =
        sqlx::query_as(
            r#"SELECT ar.status,t.state,t.context_notes
                   FROM agent_runs ar JOIN tasks t ON t.id=ar.task_id
                   WHERE ar.id=$1"#,
        )
        .bind(run_id)
        .fetch_one(&pool)
        .await
        .expect("load reconciled state");
    assert_eq!(run_status, "success");
    assert_eq!(task_state, "done");
    assert_eq!(context_notes.0, note);
}

#[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
async fn stale_auto_dispatch_without_an_outcome_is_failed_and_reopened(pool: PgPool) {
    let (company_id, task_id) =
        seed_scheduler_task(&pool, "dispatch-stale-missing-outcome", "in_progress").await;
    let run_id: Uuid = sqlx::query_scalar(
        r#"INSERT INTO agent_runs(company_id,task_id,external_system,status,started_at)
               VALUES($1,$2,'hsm_auto','running',now()-interval '31 minutes') RETURNING id"#,
    )
    .bind(company_id)
    .bind(task_id)
    .fetch_one(&pool)
    .await
    .expect("seed stale run");

    let reconciled = reconcile_stale_auto_dispatch_runs(&pool)
        .await
        .expect("reconcile unstaged run");
    assert_eq!(reconciled, 1);
    let (run_status, task_state): (String, String) = sqlx::query_as(
        r#"SELECT ar.status,t.state
               FROM agent_runs ar JOIN tasks t ON t.id=ar.task_id
               WHERE ar.id=$1"#,
    )
    .bind(run_id)
    .fetch_one(&pool)
    .await
    .expect("load recovered state");
    assert_eq!(run_status, "error");
    assert_eq!(task_state, "open");
}

#[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
async fn sla_enqueue_database_failure_is_not_reported_as_success(pool: PgPool) {
    let (_company_id, task_id) =
        seed_scheduler_task(&pool, "sla-enqueue-storage-failure", "open").await;
    sqlx::query("UPDATE tasks SET escalate_after=now()-interval '1 minute' WHERE id=$1")
        .bind(task_id)
        .execute(&pool)
        .await
        .expect("make task due");
    sqlx::query("DROP TABLE automation_jobs CASCADE")
        .execute(&pool)
        .await
        .expect("break queue storage");

    let result = enqueue_sla_escalation_jobs(&pool).await;
    assert!(result.is_err(), "enqueue failure must propagate");
}

#[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
async fn automation_done_bookkeeping_database_failure_is_explicit(pool: PgPool) {
    sqlx::query("DROP TABLE automation_jobs CASCADE")
        .execute(&pool)
        .await
        .expect("break job storage");

    let result = mark_automation_job_done(&pool, Uuid::new_v4()).await;
    assert!(result.is_err(), "done bookkeeping failure must propagate");
}

#[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
async fn dead_letter_insert_failure_does_not_partially_update_job(pool: PgPool) {
    let (company_id, _task_id) = seed_scheduler_task(&pool, "dead-letter-atomicity", "open").await;
    let job_id: Uuid = sqlx::query_scalar(
            r#"INSERT INTO automation_jobs(company_id,kind,status,payload,idempotency_key,max_attempts,attempts,next_run_at)
               VALUES($1,'sla_escalation','running','{}','dead-letter-atomicity',1,0,now())
               RETURNING id"#,
        )
        .bind(company_id)
        .fetch_one(&pool)
        .await
        .expect("seed job");
    sqlx::query("DROP TABLE automation_dead_letters")
        .execute(&pool)
        .await
        .expect("break dead-letter storage");

    let result = record_automation_job_failure(
        &pool,
        job_id,
        company_id,
        "sla_escalation",
        &json!({}),
        1,
        1,
        "job failed",
    )
    .await;
    assert!(result.is_err(), "dead-letter failure must propagate");
    let status: String = sqlx::query_scalar("SELECT status FROM automation_jobs WHERE id=$1")
        .bind(job_id)
        .fetch_one(&pool)
        .await
        .expect("job status");
    assert_eq!(
        status, "running",
        "failed transaction must not partially update the job"
    );
}

#[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
async fn hard_stop_budget_database_failure_is_not_treated_as_zero_usage(pool: PgPool) {
    let company_id: Uuid = sqlx::query_scalar(
            "INSERT INTO companies(slug,display_name) VALUES('budget-db-failure','Budget DB Failure') RETURNING id",
        )
        .fetch_one(&pool)
        .await
        .expect("seed company");
    sqlx::query(
            "INSERT INTO company_agents(company_id,name,role,budget_monthly_cents) VALUES($1,'budget-agent','worker',100)",
        )
        .bind(company_id)
        .execute(&pool)
        .await
        .expect("seed agent hard stop");
    sqlx::query("DROP TABLE spend_events CASCADE")
        .execute(&pool)
        .await
        .expect("break budget usage storage");

    let result = runtime_budget_usage(&pool, company_id).await;
    assert!(
        result.is_err(),
        "hard-stop budget usage must fail closed when storage is unavailable"
    );
    let agent_budget =
        paperclip_parity::enforce_agent_monthly_budget(&pool, company_id, "budget-agent").await;
    assert!(
        agent_budget.is_err(),
        "agent hard-stop budget must also fail closed when storage is unavailable"
    );
}

#[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
async fn runtime_monthly_budget_excludes_prior_month_spend(pool: PgPool) {
    let company_id: Uuid = sqlx::query_scalar(
            "INSERT INTO companies(slug,display_name) VALUES('budget-month-window','Budget Month Window') RETURNING id",
        )
        .fetch_one(&pool)
        .await
        .expect("seed company");
    let agent_id: Uuid = sqlx::query_scalar(
        "INSERT INTO company_agents(company_id,name,role,status) VALUES($1,'budget-agent','budget-role','active') RETURNING id",
    )
    .bind(company_id)
    .fetch_one(&pool)
    .await
    .expect("seed budget agent");
    sqlx::query(
        r#"INSERT INTO spend_events(company_id,company_agent_id,agent_ref,kind,amount,created_at)
               VALUES($1,$2,'budget-agent','llm',100, date_trunc('month',now())-interval '1 day'),
                     ($1,$2,'budget-agent','llm',3, now())"#,
    )
    .bind(company_id)
    .bind(agent_id)
    .execute(&pool)
    .await
    .expect("seed cross-month spend");
    sqlx::query(
        r#"INSERT INTO spend_events(company_id,agent_ref,kind,amount,created_at)
               VALUES($1,'historical-agent','llm',100,date_trunc('month',now())-interval '1 day'),
                     ($1,'historical-agent','llm',1,now())"#,
    )
    .bind(company_id)
    .execute(&pool)
    .await
    .expect("seed unresolved cross-month spend");

    let (company_total, by_agent, unresolved_events) = runtime_budget_usage(&pool, company_id)
        .await
        .expect("load monthly usage");
    assert_eq!(company_total, 4.0);
    assert_eq!(by_agent, vec![("budget-role".to_string(), 3.0)]);
    assert_eq!(unresolved_events, 1);
}

#[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
async fn runtime_role_hard_stop_refuses_unresolved_agent_spend(pool: PgPool) {
    let home = tempfile::tempdir().expect("operations config home");
    let config_dir = home.path().join("config");
    std::fs::create_dir(&config_dir).expect("create config directory");
    std::fs::write(
        config_dir.join("operations.yaml"),
        r#"schema_version: 1
company_id: runtime-role-budget-unresolved
budgets:
  - scope: role
    id: agent-hard-stop
    role_id: budget-role
    kind: llm_usd
    cap_monthly: 10
    hard_stop: true
"#,
    )
    .expect("write operations config");
    let company_id: Uuid = sqlx::query_scalar(
        "INSERT INTO companies(slug,display_name,hsmii_home) VALUES('runtime-role-budget-unresolved','Runtime role budget unresolved',$1) RETURNING id",
    )
    .bind(home.path().to_string_lossy().as_ref())
    .fetch_one(&pool)
    .await
    .expect("seed company");
    sqlx::query(
        "INSERT INTO company_agents(company_id,name,role,status) VALUES($1,'budget-agent','budget-role','active')",
    )
    .bind(company_id)
    .execute(&pool)
    .await
    .expect("seed budget agent");
    sqlx::query(
        "INSERT INTO spend_events(company_id,agent_ref,kind,amount) VALUES($1,'historical-agent','llm',0.01)",
    )
    .bind(company_id)
    .execute(&pool)
    .await
    .expect("seed unresolved agent spend");

    let (status, body) = enforce_runtime_budget_stop(&pool, company_id, "budget-agent")
        .await
        .unwrap_err();
    assert_eq!(status, StatusCode::CONFLICT);
    assert_eq!(body.0["code"], "agent_spend_identity_unresolved");
}

#[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
async fn runtime_role_hard_stop_survives_agent_rename(pool: PgPool) {
    let home = tempfile::tempdir().expect("operations config home");
    let config_dir = home.path().join("config");
    std::fs::create_dir(&config_dir).expect("create config directory");
    std::fs::write(
        config_dir.join("operations.yaml"),
        r#"schema_version: 1
company_id: runtime-role-budget-rename
budgets:
  - scope: role
    id: role-hard-stop
    role_id: budget-role
    kind: llm_usd
    cap_monthly: 10
    hard_stop: true
"#,
    )
    .expect("write operations config");
    let company_id: Uuid = sqlx::query_scalar(
        "INSERT INTO companies(slug,display_name,hsmii_home) VALUES('runtime-role-budget-rename','Runtime role budget rename',$1) RETURNING id",
    )
    .bind(home.path().to_string_lossy().as_ref())
    .fetch_one(&pool)
    .await
    .expect("seed company");
    let agent_id: Uuid = sqlx::query_scalar(
        "INSERT INTO company_agents(company_id,name,role,status) VALUES($1,'old-name','budget-role','active') RETURNING id",
    )
    .bind(company_id)
    .fetch_one(&pool)
    .await
    .expect("seed budget agent");
    sqlx::query(
        "INSERT INTO spend_events(company_id,company_agent_id,agent_ref,kind,amount) VALUES($1,$2,'old-name','llm',11)",
    )
    .bind(company_id)
    .bind(agent_id)
    .execute(&pool)
    .await
    .expect("seed role spend");
    sqlx::query("UPDATE company_agents SET name='new-name' WHERE id=$1")
        .bind(agent_id)
        .execute(&pool)
        .await
        .expect("rename agent");
    assert!(
        sqlx::query("DELETE FROM company_agents WHERE id=$1")
            .bind(agent_id)
            .execute(&pool)
            .await
            .is_err(),
        "bound spend must preserve its immutable company-agent referent"
    );

    let (status, body) = enforce_runtime_budget_stop(&pool, company_id, "new-name")
        .await
        .unwrap_err();
    assert_eq!(status, StatusCode::FORBIDDEN);
    assert_eq!(body.0["budget_id"], "role-hard-stop");
    assert_eq!(body.0["role_id"], "budget-role");
}

#[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
async fn runtime_agent_budget_cannot_be_skipped_by_uuid_named_peer(pool: PgPool) {
    let company_id: Uuid = sqlx::query_scalar(
        "INSERT INTO companies(slug,display_name) VALUES('runtime-agent-budget-uuid-peer','Runtime Agent Budget UUID Peer') RETURNING id",
    )
    .fetch_one(&pool)
    .await
    .expect("seed company");
    let budget_agent_id: Uuid = sqlx::query_scalar(
        "INSERT INTO company_agents(company_id,name,status,budget_monthly_cents) VALUES($1,'budget-agent','active',50) RETURNING id",
    )
    .bind(company_id)
    .fetch_one(&pool)
    .await
    .expect("seed budget agent");
    sqlx::query("INSERT INTO company_agents(company_id,name,status) VALUES($1,$2,'active')")
        .bind(company_id)
        .bind(budget_agent_id.to_string())
        .execute(&pool)
        .await
        .expect("seed UUID-named peer");
    sqlx::query(
        "INSERT INTO spend_events(company_id,company_agent_id,agent_ref,kind,amount) VALUES($1,$2,'budget-agent','llm',1)",
    )
    .bind(company_id)
    .bind(budget_agent_id)
    .execute(&pool)
    .await
    .expect("seed over-budget spend");

    let (status, body) = enforce_runtime_budget_stop(&pool, company_id, "budget-agent")
        .await
        .unwrap_err();
    assert_eq!(status, StatusCode::PAYMENT_REQUIRED);
    assert_eq!(body.0["error"], "agent monthly budget exhausted");
}

#[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
async fn ops_overview_uses_current_month_spend(pool: PgPool) {
    let company_id: Uuid = sqlx::query_scalar(
            "INSERT INTO companies(slug,display_name) VALUES('ops-month-window','Ops Month Window') RETURNING id",
        )
        .fetch_one(&pool)
        .await
        .expect("seed company");
    sqlx::query(
        r#"INSERT INTO spend_events(company_id,agent_ref,kind,amount,created_at)
               VALUES($1,'ops-agent','llm',100,date_trunc('month',now())-interval '1 day'),
                     ($1,'ops-agent','llm',3,now())"#,
    )
    .bind(company_id)
    .execute(&pool)
    .await
    .expect("seed cross-month spend");

    let Json(body) = company_ops_overview(
        State(ConsoleState::new(std::env::temp_dir(), Some(pool.clone()))),
        Path(company_id),
    )
    .await
    .expect("load ops overview");
    assert_eq!(body["overview"]["spend_total_usd"], json!(3.0));
    assert_eq!(body["spend"]["total_usd"], json!(3.0));
}

#[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
async fn ops_overview_reports_unattributed_spend_without_null_decode_failure(pool: PgPool) {
    let company_id: Uuid = sqlx::query_scalar(
        "INSERT INTO companies(slug,display_name) VALUES('ops-unattributed-spend','Ops Unattributed Spend') RETURNING id",
    )
    .fetch_one(&pool)
    .await
    .expect("seed company");
    sqlx::query(
        "INSERT INTO spend_events(company_id,agent_ref,kind,amount) VALUES($1,NULL,'llm',2)",
    )
    .bind(company_id)
    .execute(&pool)
    .await
    .expect("seed unattributed spend");

    let Json(body) = company_ops_overview(
        State(ConsoleState::new(std::env::temp_dir(), Some(pool.clone()))),
        Path(company_id),
    )
    .await
    .expect("load overview with unattributed spend");
    assert_eq!(body["spend"]["total_usd"], json!(2.0));
    assert_eq!(body["spend"]["by_agent_ref"][0]["agent_ref"], "unknown");
}

#[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
async fn company_dashboard_identifies_its_authoritative_service(pool: PgPool) {
    let company_id: Uuid = sqlx::query_scalar(
        "INSERT INTO companies(slug,display_name) VALUES('dashboard-service-contract','Dashboard Service Contract') RETURNING id",
    )
    .fetch_one(&pool)
    .await
    .expect("seed company");

    let Json(body) = get_company_dashboard(
        Path(company_id),
        State(ConsoleState::new(std::env::temp_dir(), Some(pool))),
    )
    .await
    .expect("load company dashboard");

    assert_eq!(body["service"], "company-os");
}

#[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
async fn dashboard_recent_completions_exclude_cancelled_tasks(pool: PgPool) {
    let company_id: Uuid = sqlx::query_scalar(
        "INSERT INTO companies(slug,display_name) VALUES('dashboard-completion-semantics','Dashboard Completion Semantics') RETURNING id",
    )
    .fetch_one(&pool)
    .await
    .expect("seed company");
    sqlx::query(
        r#"INSERT INTO tasks(company_id,title,state,display_number)
           VALUES($1,'shipped','done',1),
                 ($1,'abandoned','cancelled',2)"#,
    )
    .bind(company_id)
    .execute(&pool)
    .await
    .expect("seed settled tasks");

    let Json(body) = get_company_dashboard(
        Path(company_id),
        State(ConsoleState::new(std::env::temp_dir(), Some(pool))),
    )
    .await
    .expect("load company dashboard");

    let recent = body["recent_completions"]
        .as_array()
        .expect("recent_completions array");
    assert_eq!(
        recent.len(),
        1,
        "cancelled tasks must not be presented as completions"
    );
    assert_eq!(recent[0]["title"], "shipped");
    assert_eq!(body["completed_last_24h"], json!(1));
}

#[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
async fn ops_overview_database_failure_is_not_reported_as_zero(pool: PgPool) {
    let company_id: Uuid = sqlx::query_scalar(
            "INSERT INTO companies(slug,display_name) VALUES('ops-db-failure','Ops DB Failure') RETURNING id",
        )
        .fetch_one(&pool)
        .await
        .expect("seed company");
    sqlx::query("DROP TABLE goals CASCADE")
        .execute(&pool)
        .await
        .expect("break overview storage");

    let result = company_ops_overview(
        State(ConsoleState::new(std::env::temp_dir(), Some(pool))),
        Path(company_id),
    )
    .await;
    assert!(
        matches!(result, Err((StatusCode::INTERNAL_SERVER_ERROR, _))),
        "dashboard storage failure must return 500 instead of false zero metrics"
    );
}

#[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
async fn stale_task_recovery_database_failure_is_not_reported_as_zero(pool: PgPool) {
    sqlx::query("DROP TABLE tasks CASCADE")
        .execute(&pool)
        .await
        .expect("break stale-task recovery query");

    let result = recover_stale_in_progress_tasks(&pool).await;
    assert!(result.is_err(), "recovery query failure must propagate");
}

#[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
async fn goal_coverage_query_failure_does_not_write_a_false_zero_snapshot(pool: PgPool) {
    let company_id: Uuid = sqlx::query_scalar(
            "INSERT INTO companies(slug,display_name) VALUES('coverage-db-failure','Coverage Failure') RETURNING id",
        )
        .fetch_one(&pool)
        .await
        .expect("seed company");
    sqlx::query("ALTER TABLE tasks DROP COLUMN primary_goal_id CASCADE")
        .execute(&pool)
        .await
        .expect("break coverage query");

    compute_goal_coverage(&pool)
        .await
        .expect("one broken company must not abort the coverage sweep");
    let snapshots: i64 =
        sqlx::query_scalar("SELECT count(*) FROM goal_coverage_stats WHERE company_id=$1")
            .bind(company_id)
            .fetch_one(&pool)
            .await
            .expect("count snapshots");
    assert_eq!(
        snapshots, 0,
        "query errors must not manufacture zero coverage"
    );
}

#[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
async fn goal_completion_rolls_back_when_its_governance_receipt_fails(pool: PgPool) {
    let company_id: Uuid = sqlx::query_scalar(
            "INSERT INTO companies(slug,display_name) VALUES('goal-receipt-failure','Goal Receipt Failure') RETURNING id",
        )
        .fetch_one(&pool)
        .await
        .expect("seed company");
    let goal_id: Uuid = sqlx::query_scalar(
        "INSERT INTO goals(company_id,title) VALUES($1,'Atomic completion') RETURNING id",
    )
    .bind(company_id)
    .fetch_one(&pool)
    .await
    .expect("seed goal");
    sqlx::query(
            "INSERT INTO tasks(company_id,primary_goal_id,title,state,display_number) VALUES($1,$2,'Done task','done',1)",
        )
        .bind(company_id)
        .bind(goal_id)
        .execute(&pool)
        .await
        .expect("seed task");
    sqlx::query(
        r#"CREATE FUNCTION fail_goal_completion_receipt() RETURNS trigger LANGUAGE plpgsql AS $$
               BEGIN
                 IF NEW.action = 'goal_auto_completed' THEN
                   RAISE EXCEPTION 'receipt unavailable';
                 END IF;
                 RETURN NEW;
               END $$"#,
    )
    .execute(&pool)
    .await
    .expect("install failure function");
    sqlx::query(
        r#"CREATE TRIGGER fail_goal_completion_receipt
               BEFORE INSERT ON governance_events_stored
               FOR EACH ROW EXECUTE FUNCTION fail_goal_completion_receipt()"#,
    )
    .execute(&pool)
    .await
    .expect("install failure trigger");

    let result = auto_complete_finished_goals(&pool).await;
    assert!(
        result.is_err(),
        "receipt failure must fail the atomic completion"
    );
    let status: String = sqlx::query_scalar("SELECT status FROM goals WHERE id=$1")
        .bind(goal_id)
        .fetch_one(&pool)
        .await
        .expect("load goal");
    assert_eq!(
        status, "active",
        "goal update must roll back with its receipt"
    );
}

async fn seed_running_automation_job(
    pool: &PgPool,
    company_id: Uuid,
    key: &str,
    attempts: i32,
    age_seconds: i64,
) -> Uuid {
    sqlx::query_scalar(
        r#"INSERT INTO automation_jobs
               (company_id,kind,status,idempotency_key,attempts,max_attempts,updated_at)
           VALUES ($1,'sla_escalation','running',$2,$3,5,
                   now()-make_interval(secs => $4::double precision))
           RETURNING id"#,
    )
    .bind(company_id)
    .bind(key)
    .bind(attempts)
    .bind(age_seconds)
    .fetch_one(pool)
    .await
    .expect("seed running automation job")
}

#[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
async fn automation_jobs_stuck_running_are_retried_then_dead_lettered(pool: PgPool) {
    let company_id: Uuid = sqlx::query_scalar(
        "INSERT INTO companies (slug, display_name) VALUES ('automation-reclaim', 'Automation reclaim') RETURNING id",
    )
    .fetch_one(&pool)
    .await
    .expect("seed company");
    let crashed =
        seed_running_automation_job(&pool, company_id, "sla-escalation:crashed", 0, 3 * 3_600)
            .await;
    let exhausted =
        seed_running_automation_job(&pool, company_id, "sla-escalation:exhausted", 4, 3 * 3_600)
            .await;
    let live = seed_running_automation_job(&pool, company_id, "sla-escalation:live", 0, 300).await;

    let reclaimed = reclaim_stale_automation_jobs(&pool)
        .await
        .expect("reclaim stale automation jobs");
    assert_eq!(
        reclaimed, 2,
        "only the two jobs past the window are reclaimed"
    );

    let job = |id: Uuid| {
        let pool = pool.clone();
        async move {
            sqlx::query_as::<_, (String, i32)>(
                "SELECT status, attempts FROM automation_jobs WHERE id=$1",
            )
            .bind(id)
            .fetch_one(&pool)
            .await
            .expect("load automation job")
        }
    };
    assert_eq!(
        job(crashed).await,
        ("pending".to_string(), 1),
        "a crashed job is retried, and the crash counts as an attempt"
    );
    assert_eq!(
        job(exhausted).await,
        ("dead_letter".to_string(), 5),
        "a crash on the last attempt dead-letters the job"
    );
    assert_eq!(
        job(live).await,
        ("running".to_string(), 0),
        "a job inside the window is left alone"
    );
    let dead_letters: i64 =
        sqlx::query_scalar("SELECT count(*) FROM automation_dead_letters WHERE job_id=$1")
            .bind(exhausted)
            .fetch_one(&pool)
            .await
            .expect("count dead letters");
    assert_eq!(dead_letters, 1);
}
