use super::*;
use axum::{
    body::Body,
    extract::State,
    http::{Request, StatusCode},
    routing::post,
    Json, Router,
};
use serde_json::json;
use std::ffi::OsString;
use tower::ServiceExt;

#[path = "tests/mixed_dependency_deadlock.rs"]
mod mixed_dependency_deadlock;

/// Principal token these tests present on `POST .../flywheel/selection-decisions`.
///
/// `record_selection` calls `authenticated_selection_author_tx`, which requires
/// `x-hsm-principal-token` to resolve to an active `company_principal_tokens`
/// row whose `principal_kind` is `company_agent` or `agent_binding` with a
/// non-null `principal_id`. Without it the handler returns 401 before any of
/// the clock/lock behaviour these tests exist to pin is reached.
///
/// Note this is a *principal* requirement, not the company API transport
/// bearer: `flywheel_selector::router()` attaches no `require_company_api_auth`
/// layer, so the transport check never runs on this sub-router and no
/// `Authorization` header is needed.
const TEST_SELECTION_PRINCIPAL_TOKEN: &str = "hsmp_auto_dispatch_selection_author";

struct RestoredEnvVar {
    key: &'static str,
    previous: Option<OsString>,
}

impl RestoredEnvVar {
    fn set(key: &'static str, value: &str) -> Self {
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

#[derive(Clone)]
struct HeldOpenRouterState {
    started: tokio::sync::watch::Sender<bool>,
    release: tokio::sync::watch::Receiver<bool>,
}

async fn held_openrouter_chat(
    State(mut state): State<HeldOpenRouterState>,
) -> (StatusCode, Json<serde_json::Value>) {
    let _ = state.started.send(true);
    while !*state.release.borrow_and_update() {
        if state.release.changed().await.is_err() {
            break;
        }
    }
    (
        StatusCode::INTERNAL_SERVER_ERROR,
        Json(json!({"error":"fixture model response released"})),
    )
}

struct HeldOpenRouterFixture {
    base_url: String,
    started: tokio::sync::watch::Receiver<bool>,
    release: tokio::sync::watch::Sender<bool>,
    shutdown: Option<tokio::sync::oneshot::Sender<()>>,
    server: Option<tokio::task::JoinHandle<()>>,
}

impl HeldOpenRouterFixture {
    async fn start() -> Self {
        let (started_tx, started) = tokio::sync::watch::channel(false);
        let (release, release_rx) = tokio::sync::watch::channel(false);
        let app = Router::new()
            .route("/chat/completions", post(held_openrouter_chat))
            .with_state(HeldOpenRouterState {
                started: started_tx,
                release: release_rx,
            });
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
            .await
            .expect("OpenRouter fixture listener");
        let address = listener.local_addr().expect("OpenRouter fixture address");
        let (shutdown, stopped) = tokio::sync::oneshot::channel();
        let server = tokio::spawn(async move {
            axum::serve(listener, app)
                .with_graceful_shutdown(async {
                    let _ = stopped.await;
                })
                .await
                .expect("OpenRouter fixture server");
        });
        Self {
            base_url: format!("http://{address}"),
            started,
            release,
            shutdown: Some(shutdown),
            server: Some(server),
        }
    }

    fn base_url(&self) -> &str {
        &self.base_url
    }

    async fn wait_until_requested(&self) {
        let mut started = self.started.clone();
        tokio::time::timeout(std::time::Duration::from_secs(5), async move {
            while !*started.borrow_and_update() {
                started
                    .changed()
                    .await
                    .expect("OpenRouter fixture request sender");
            }
        })
        .await
        .expect("native worker did not reach the OpenRouter fixture");
    }

    fn release_response(&self) {
        let _ = self.release.send(true);
    }

    async fn shutdown(mut self) {
        if let Some(shutdown) = self.shutdown.take() {
            let _ = shutdown.send(());
        }
        if let Some(server) = self.server.take() {
            server.await.expect("join OpenRouter fixture server");
        }
    }
}

impl Drop for HeldOpenRouterFixture {
    fn drop(&mut self) {
        if let Some(server) = self.server.take() {
            server.abort();
        }
    }
}

async fn seed_scheduler_task(pool: &PgPool, slug: &str) -> (Uuid, Uuid) {
    let company_id: Uuid =
        sqlx::query_scalar("INSERT INTO companies(slug,display_name) VALUES($1,$1) RETURNING id")
            .bind(slug)
            .fetch_one(pool)
            .await
            .expect("seed company");
    let task_id: Uuid = sqlx::query_scalar(
        r#"INSERT INTO tasks(company_id,title,state,owner_persona,display_number,updated_at)
           VALUES($1,'Scheduler task','open','operator',1,now()-interval '1 minute')
           RETURNING id"#,
    )
    .bind(company_id)
    .fetch_one(pool)
    .await
    .expect("seed task");
    // The human owner keeps the company overseen: without one, agent
    // auto-suspension refuses every dispatch (oversight_vacant).
    sqlx::query(
        "INSERT INTO company_agents(company_id,name,role,status) \
         VALUES($1,'operator','worker','active'),($1,'owner','owner','active')",
    )
    .bind(company_id)
    .execute(pool)
    .await
    .expect("seed active scheduler agent and human owner");
    sqlx::query(
        "INSERT INTO company_autonomy_policies(company_id,autonomy_enabled,kill_switch,max_concurrent_runs,daily_budget_usd) VALUES($1,true,false,8,100)",
    )
    .bind(company_id)
    .execute(pool)
    .await
    .expect("seed bounded enabled capacity for dispatch fixture");
    (company_id, task_id)
}

/// Fresh unattended native dispatch fails closed without an adopted company
/// model (host_model_authority_invalid); tests that expect a run to start must
/// adopt one. The AFTER INSERT trigger appends the baseline adoption event.
async fn adopt_company_model(pool: &PgPool, company_id: Uuid) {
    sqlx::query(
        "INSERT INTO company_active_model(company_id,model_id,adopted_by) \
         VALUES($1,'qwen2.5:1.5b','test')",
    )
    .bind(company_id)
    .execute(pool)
    .await
    .expect("adopt company model for unattended dispatch");
}

async fn adopt_hosted_company_model(pool: &PgPool, company_id: Uuid) {
    sqlx::query(
        "INSERT INTO company_active_model(company_id,model_id,adopted_by) \
         VALUES($1,'openai/gpt-5','test')",
    )
    .bind(company_id)
    .execute(pool)
    .await
    .expect("adopt hosted company model for unattended dispatch");
}

async fn runtime_role_pool(pool: &PgPool) -> PgPool {
    sqlx::postgres::PgPoolOptions::new()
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
        .expect("connect runtime-role pool")
}

async fn prepare_guided_claim(
    pool: &PgPool,
    company_id: Uuid,
    task_id: Uuid,
    key: &str,
) -> crate::company_os::bead_outbox::OutboxOperation {
    let bead_id = format!("bead-{key}");
    sqlx::query(
        r#"INSERT INTO bead_task_correlations(
               company_id,bead_id,task_id,phase,provenance,created_by)
           VALUES($1,$2,$3,'linked','test','test')"#,
    )
    .bind(company_id)
    .bind(&bead_id)
    .bind(task_id)
    .execute(pool)
    .await
    .unwrap();
    sqlx::query(
        "INSERT INTO company_agents(company_id,name,role,status) \
         VALUES($1,'operator','worker','active') ON CONFLICT DO NOTHING",
    )
    .bind(company_id)
    .execute(pool)
    .await
    .unwrap();
    // The selection-decisions route records an authenticated author, so mint a
    // principal token bound to the agent seeded above and present it below.
    let operator_id: Uuid =
        sqlx::query_scalar("SELECT id FROM company_agents WHERE company_id=$1 AND name='operator'")
            .bind(company_id)
            .fetch_one(pool)
            .await
            .unwrap();
    sqlx::query(
        r#"INSERT INTO company_principal_tokens
               (company_id,principal,token_hash,status,created_by,principal_kind,principal_id)
           VALUES($1,'operator',$2,'active','test','company_agent',$3)
           ON CONFLICT DO NOTHING"#,
    )
    .bind(company_id)
    .bind(
        crate::company_os::work_package_governance::hash_principal_token(
            TEST_SELECTION_PRINCIPAL_TOKEN,
        ),
    )
    .bind(operator_id)
    .execute(pool)
    .await
    .unwrap();
    // record_selection revalidates through require_governed_principal_tx
    // (SCOPE_VALIDATION); with delegation enforcement on by default a worker
    // principal needs an active delegation, not just a token.
    let grantor_id: Uuid = sqlx::query_scalar(
        r#"INSERT INTO company_agents(company_id,name,role,status)
           VALUES($1,'selection-validation-root','owner','active')
           ON CONFLICT(company_id,name) DO UPDATE SET role='owner',status='active'
           RETURNING id"#,
    )
    .bind(company_id)
    .fetch_one(pool)
    .await
    .unwrap();
    sqlx::query(
        r#"INSERT INTO company_delegations(
               company_id,grantor,grantee,action_scope,expires_at,
               grantor_kind,grantor_id,grantee_kind,grantee_id
           ) VALUES($1,'selection-validation-root','operator',$2,
                    now()+interval '1 hour','company_agent',$3,'company_agent',$4)
           ON CONFLICT DO NOTHING"#,
    )
    .bind(company_id)
    .bind(crate::company_os::work_package_governance::SCOPE_VALIDATION)
    .bind(grantor_id)
    .bind(operator_id)
    .execute(pool)
    .await
    .unwrap();
    let response = crate::company_os::flywheel_selector::router()
        .with_state(crate::console::ConsoleState::new(
            format!("/tmp/{key}").into(),
            Some(pool.clone()),
        ))
        .oneshot(
            Request::builder()
                .method("POST")
                .uri(format!(
                    "/api/company/companies/{company_id}/flywheel/selection-decisions"
                ))
                .header("content-type", "application/json")
                .header(
                    crate::company_os::work_package_governance::PRINCIPAL_TOKEN_HEADER,
                    TEST_SELECTION_PRINCIPAL_TOKEN,
                )
                .body(Body::from(
                    json!({"task_id":task_id,"idempotency_key":key}).to_string(),
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(response.status(), axum::http::StatusCode::OK);
    let decision_id: Uuid = sqlx::query_scalar(
        "SELECT id FROM company_flywheel_selection_decisions \
         WHERE company_id=$1 AND idempotency_key=$2",
    )
    .bind(company_id)
    .bind(key)
    .fetch_one(pool)
    .await
    .unwrap();
    let claim_key = format!("{key}-claim");
    let (operation, created) = crate::company_os::bead_outbox::prepare(
        pool,
        crate::company_os::bead_outbox::PrepareRequest {
            company_id,
            bead_id: &bead_id,
            task_id,
            run_id: None,
            operation: crate::company_os::bead_outbox::Operation::Claim,
            idempotency_key: &claim_key,
            actor: "test",
        },
    )
    .await
    .unwrap();
    assert!(created);
    sqlx::query(
        "INSERT INTO company_flywheel_claim_handoffs(decision_id,company_id,operation_id) \
         VALUES($1,$2,$3)",
    )
    .bind(decision_id)
    .bind(company_id)
    .bind(operation.id)
    .execute(pool)
    .await
    .unwrap();
    crate::company_os::bead_outbox::begin_execution(
        pool,
        company_id,
        operation.id,
        &format!("{key}-execution"),
        "test-executor",
        "v1",
    )
    .await
    .unwrap();
    operation
}

/// The SCOPE_VALIDATION guard on `record_selection` must keep firing for a
/// principal without a delegation — and per hsm-refusal-receipts-g3ki the
/// refusal must land a `delegation_refused` governance event, not just a 403.
#[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
async fn undelegated_selection_author_is_refused_and_receipted(pool: PgPool) {
    let (company_id, task_id) = seed_scheduler_task(&pool, "selection-undelegated-refusal").await;
    let operator_id: Uuid =
        sqlx::query_scalar("SELECT id FROM company_agents WHERE company_id=$1 AND name='operator'")
            .bind(company_id)
            .fetch_one(&pool)
            .await
            .unwrap();
    // Token bound to the worker agent, but no company_os:validation delegation.
    sqlx::query(
        r#"INSERT INTO company_principal_tokens
               (company_id,principal,token_hash,status,created_by,principal_kind,principal_id)
           VALUES($1,'operator',$2,'active','test','company_agent',$3)"#,
    )
    .bind(company_id)
    .bind(
        crate::company_os::work_package_governance::hash_principal_token(
            TEST_SELECTION_PRINCIPAL_TOKEN,
        ),
    )
    .bind(operator_id)
    .execute(&pool)
    .await
    .unwrap();
    let response = crate::company_os::flywheel_selector::router()
        .with_state(crate::console::ConsoleState::new(
            "/tmp/selection-undelegated-refusal".into(),
            Some(pool.clone()),
        ))
        .oneshot(
            Request::builder()
                .method("POST")
                .uri(format!(
                    "/api/company/companies/{company_id}/flywheel/selection-decisions"
                ))
                .header("content-type", "application/json")
                .header(
                    crate::company_os::work_package_governance::PRINCIPAL_TOKEN_HEADER,
                    TEST_SELECTION_PRINCIPAL_TOKEN,
                )
                .body(Body::from(
                    json!({"task_id":task_id,"idempotency_key":"undelegated-refusal"}).to_string(),
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(response.status(), axum::http::StatusCode::FORBIDDEN);
    let bytes = axum::body::to_bytes(response.into_body(), 1024 * 1024)
        .await
        .unwrap();
    let refusal: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
    assert_eq!(refusal["code"], "delegation_required");
    assert_eq!(refusal["scope"], "company_os:validation");
    assert_eq!(refusal["actor"], "operator");
    let (actor, payload): (String, sqlx::types::Json<serde_json::Value>) = sqlx::query_as(
        "SELECT actor,payload FROM governance_events \
         WHERE company_id=$1 AND action='delegation_refused' \
           AND subject_type='flywheel_selection' AND subject_id=$2",
    )
    .bind(company_id)
    .bind(task_id.to_string())
    .fetch_one(&pool)
    .await
    .expect("refusal must be ledgered, not just returned to the caller");
    assert_eq!(actor, "operator");
    assert_eq!(payload.0["reason"], "delegation_required");
    assert_eq!(payload.0["http_status"], 403);
}

/// Render every refusal receipt attached to the task so a 0-run assertion
/// failure names its reason instead of failing as a silent zero
/// (hsm-refusal-receipts-g3ki).
async fn dispatch_refusal_evidence(pool: &PgPool, company_id: Uuid, task_id: Uuid) -> String {
    let task_events: Vec<(String, sqlx::types::Json<serde_json::Value>)> = sqlx::query_as(
        "SELECT event_type,payload FROM task_events \
          WHERE company_id=$1 AND task_id=$2 ORDER BY created_at",
    )
    .bind(company_id)
    .bind(task_id)
    .fetch_all(pool)
    .await
    .unwrap_or_default();
    let governance: Vec<(String, String, sqlx::types::Json<serde_json::Value>)> = sqlx::query_as(
        "SELECT action,actor,payload FROM governance_events \
          WHERE company_id=$1 AND (subject_id=$2 OR action LIKE '%refused%') \
          ORDER BY created_at",
    )
    .bind(company_id)
    .bind(task_id.to_string())
    .fetch_all(pool)
    .await
    .unwrap_or_default();
    let mut lines = Vec::new();
    for (event_type, payload) in task_events {
        lines.push(format!("task_event {event_type}: {}", payload.0));
    }
    for (action, actor, payload) in governance {
        lines.push(format!("governance {action} by {actor}: {}", payload.0));
    }
    if lines.is_empty() {
        "no receipts on the task at all — the refusal site is un-receipted".to_string()
    } else {
        lines.join("\n")
    }
}

async fn settle_guided_claim(pool: &PgPool, company_id: Uuid, operation_id: Uuid) {
    crate::company_os::bead_outbox::settle_execution(
        pool,
        company_id,
        operation_id,
        crate::company_os::bead_outbox::ExecutionObservation {
            classification: "applied".into(),
            external_status: Some("in_progress".into()),
            exit_code: Some(0),
            result_digest: Some("a".repeat(64)),
            gate_evidence_digest: None,
        },
    )
    .await
    .unwrap();
}

#[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
async fn auto_dispatch_refuses_unresolved_required_capability_with_evidence(pool: PgPool) {
    let (company_id, task_id) = seed_scheduler_task(&pool, "dispatch-capability-refusal").await;
    sqlx::query(
        r#"UPDATE tasks
           SET capability_refs='[{"kind":"tool","ref":"missing-auto-tool"}]'::jsonb
           WHERE id=$1 AND company_id=$2"#,
    )
    .bind(task_id)
    .bind(company_id)
    .execute(&pool)
    .await
    .unwrap();

    let claim = claim_auto_dispatch(&pool, task_id, company_id)
        .await
        .unwrap();
    assert!(claim.is_none());
    let refusal: serde_json::Value = sqlx::query_scalar(
        r#"SELECT payload
           FROM governance_events
           WHERE company_id=$1 AND subject_id=$2::text
             AND action='task_auto_dispatch_refused'"#,
    )
    .bind(company_id)
    .bind(task_id)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(refusal["reason"], "required_capability_unresolved");
    assert_eq!(
        refusal["unresolved_required_capabilities"][0]["ref"],
        "missing-auto-tool"
    );
}

#[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
async fn auto_dispatch_categorically_excludes_recovery_proposals(pool: PgPool) {
    let (company_id, parent_id) =
        seed_scheduler_task(&pool, "dispatch-recovery-proposal-exclusion").await;
    let proposal_id: Uuid = sqlx::query_scalar(
        r#"INSERT INTO tasks(
               company_id,title,state,owner_persona,display_number,parent_task_id,
               requires_human,capability_refs)
           VALUES($1,'Recovery proposal','open','operator',2,$2,false,
                  '[{"kind":"replanner","ref":"replan_proposal"}]')
           RETURNING id"#,
    )
    .bind(company_id)
    .bind(parent_id)
    .fetch_one(&pool)
    .await
    .expect("seed released recovery proposal");

    let claim = claim_auto_dispatch(&pool, proposal_id, company_id)
        .await
        .expect("claim attempt");
    assert!(claim.is_none());
    let projection: (String, i64) = sqlx::query_as(
        r#"SELECT task.state,
                  (SELECT count(*) FROM agent_runs run
                    WHERE run.company_id=task.company_id AND run.task_id=task.id)
             FROM tasks task WHERE task.id=$1"#,
    )
    .bind(proposal_id)
    .fetch_one(&pool)
    .await
    .expect("proposal projection");
    assert_eq!(projection, ("open".into(), 0));
}

#[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
async fn unattended_scheduler_waits_for_model_adoption_without_repeated_refusals(pool: PgPool) {
    let (company_id, task_id) = seed_scheduler_task(&pool, "scheduler-awaits-model").await;
    let runtime_pool = runtime_role_pool(&pool).await;
    let home = tempfile::tempdir().expect("isolated worker home");
    let state =
        crate::console::ConsoleState::new(home.path().to_path_buf(), Some(runtime_pool.clone()));

    for _ in 0..2 {
        super::super::canonical_auto_dispatch_eligible_tasks(&runtime_pool, &state).await;
    }

    let projection: (String, i64, i64) = sqlx::query_as(
        r#"SELECT task.state,
                  (SELECT count(*) FROM agent_runs run
                    WHERE run.company_id=task.company_id AND run.task_id=task.id),
                  (SELECT count(*) FROM task_events event
                    WHERE event.company_id=task.company_id AND event.task_id=task.id
                      AND event.event_type='dispatch_refused')
             FROM tasks task WHERE task.company_id=$1 AND task.id=$2"#,
    )
    .bind(company_id)
    .bind(task_id)
    .fetch_one(&pool)
    .await
    .expect("unconfigured task remains pending without repeated dispatch attempts");
    assert_eq!(projection, ("open".into(), 0, 0));
}

#[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
async fn unattended_scheduler_does_not_execute_governed_session_anchors(pool: PgPool) {
    let (company_id, task_id) = seed_scheduler_task(&pool, "scheduler-session-anchor").await;
    adopt_company_model(&pool, company_id).await;
    sqlx::query(
        r#"INSERT INTO governance_events
             (company_id,actor,action,subject_type,subject_id,payload,severity,origin)
           VALUES($1,'operator','task_created','task',$2,$3,'info','system')"#,
    )
    .bind(company_id)
    .bind(task_id.to_string())
    .bind(sqlx::types::Json(json!({
        "schema": "company_os.governed_parent_task_created.v1",
        "reason": "selected_run_subagent_capability",
        "task_id": task_id,
    })))
    .execute(&pool)
    .await
    .expect("receipt the server-owned session anchor");
    let runtime_pool = runtime_role_pool(&pool).await;
    let home = tempfile::tempdir().expect("isolated worker home");
    let state =
        crate::console::ConsoleState::new(home.path().to_path_buf(), Some(runtime_pool.clone()));

    super::super::canonical_auto_dispatch_eligible_tasks(&runtime_pool, &state).await;

    let projection: (String, i64, i64) = sqlx::query_as(
        r#"SELECT task.state,
                  (SELECT count(*) FROM agent_runs run
                    WHERE run.company_id=task.company_id AND run.task_id=task.id),
                  (SELECT count(*) FROM task_events event
                    WHERE event.company_id=task.company_id AND event.task_id=task.id
                      AND event.event_type='dispatch_refused')
             FROM tasks task WHERE task.company_id=$1 AND task.id=$2"#,
    )
    .bind(company_id)
    .bind(task_id)
    .fetch_one(&pool)
    .await
    .expect("session anchor is not treated as autonomous work even with an adopted model");
    assert_eq!(projection, ("open".into(), 0, 0));
}

#[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
async fn unattended_scheduler_starts_canonical_leased_native_run_not_hsm_auto(pool: PgPool) {
    // Without the lock this test sees another test's browser settings, starts a
    // worker with them and opens sessions on that test's fixture.
    let _credential_env =
        crate::company_os::tool_cycle_journal::credential_env_lock_for_tests().await;
    let (company_id, task_id) =
        seed_scheduler_task(&pool, "canonical-unattended-native-dispatch").await;
    adopt_company_model(&pool, company_id).await;
    let runtime_pool = runtime_role_pool(&pool).await;
    let home = tempfile::tempdir().expect("isolated worker home");
    let state =
        crate::console::ConsoleState::new(home.path().to_path_buf(), Some(runtime_pool.clone()));
    let claim_gate: bool = sqlx::query_scalar("SELECT company_task_external_claims_settled($1,$2)")
        .bind(company_id)
        .bind(task_id)
        .fetch_one(&runtime_pool)
        .await
        .expect("runtime scheduler can evaluate the sealed claim predicate");
    assert!(claim_gate);

    super::super::canonical_auto_dispatch_eligible_tasks(&runtime_pool, &state).await;

    let native_runs: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM agent_runs WHERE company_id=$1 AND task_id=$2 AND external_system='hsm'",
    )
    .bind(company_id)
    .bind(task_id)
    .fetch_one(&pool)
    .await
    .expect("count canonical native runs");
    let legacy_runs: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM agent_runs WHERE company_id=$1 AND task_id=$2 AND external_system='hsm_auto'",
    )
    .bind(company_id)
    .bind(task_id)
    .fetch_one(&pool)
    .await
    .expect("count legacy auto runs");
    let lease: Option<(Uuid, String, Uuid)> = sqlx::query_as(
        r#"SELECT ar.id, ar.native_session_id, ar.worker_lease_generation
           FROM agent_runs ar
           WHERE ar.company_id=$1 AND ar.task_id=$2 AND ar.external_system='hsm'
           ORDER BY ar.started_at DESC LIMIT 1"#,
    )
    .bind(company_id)
    .bind(task_id)
    .fetch_optional(&pool)
    .await
    .expect("load canonical lease identity");
    assert_eq!(
        native_runs,
        1,
        "no canonical run started; receipts:\n{}",
        dispatch_refusal_evidence(&pool, company_id, task_id).await
    );
    assert_eq!(legacy_runs, 0);
    let (run_id, session_id, generation) = lease.expect("leased native run exists");
    assert_eq!(session_id, format!("native-worker:{run_id}"));
    assert_ne!(generation, Uuid::nil());
    let starts: i64 = sqlx::query_scalar(
        r#"SELECT count(*) FROM task_events
           WHERE company_id=$1 AND task_id=$2 AND event_type='execution_start'
             AND payload->>'run_id'=$3
             AND payload->>'dispatch_generation'=$4"#,
    )
    .bind(company_id)
    .bind(task_id)
    .bind(run_id.to_string())
    .bind(generation.to_string())
    .fetch_one(&pool)
    .await
    .expect("count canonical execution-start receipt");
    assert_eq!(starts, 1);
}

#[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
async fn unresolved_agent_assignments_do_not_starve_dispatchable_work(pool: PgPool) {
    // Without the lock this test sees another test's browser settings, starts a
    // worker with them and opens sessions on that test's fixture.
    let _credential_env =
        crate::company_os::tool_cycle_journal::credential_env_lock_for_tests().await;
    let (company_id, dispatchable_task_id) =
        seed_scheduler_task(&pool, "dispatch-skips-unresolved-agent-assignments").await;
    adopt_company_model(&pool, company_id).await;
    let mut unresolved_task_ids = Vec::new();
    for index in 0..3 {
        let task_id: Uuid = sqlx::query_scalar(
            r#"INSERT INTO tasks(
                   company_id,title,state,owner_persona,display_number,priority,updated_at)
               VALUES($1,$2,'open',$3,$4,100,now()-interval '2 hours')
               RETURNING id"#,
        )
        .bind(company_id)
        .bind(format!("Unresolved assignment {index}"))
        .bind(format!("missing-agent-{index}"))
        .bind(index + 2)
        .fetch_one(&pool)
        .await
        .expect("seed unresolved assignment");
        unresolved_task_ids.push(task_id);
    }

    let runtime_pool = runtime_role_pool(&pool).await;
    let home = tempfile::tempdir().expect("isolated worker home");
    let state =
        crate::console::ConsoleState::new(home.path().to_path_buf(), Some(runtime_pool.clone()));

    super::super::canonical_auto_dispatch_eligible_tasks(&runtime_pool, &state).await;

    let dispatchable_runs: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM agent_runs WHERE company_id=$1 AND task_id=$2 AND external_system='hsm'",
    )
    .bind(company_id)
    .bind(dispatchable_task_id)
    .fetch_one(&pool)
    .await
    .expect("count dispatchable runs");
    assert_eq!(
        dispatchable_runs,
        1,
        "invalid assignments consumed the dispatch cap; receipts:\n{}",
        dispatch_refusal_evidence(&pool, company_id, dispatchable_task_id).await
    );

    let unresolved_runs: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM agent_runs WHERE company_id=$1 AND task_id=ANY($2)",
    )
    .bind(company_id)
    .bind(&unresolved_task_ids)
    .fetch_one(&pool)
    .await
    .expect("count unresolved-assignment runs");
    assert_eq!(unresolved_runs, 0);
}

#[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
async fn unsettled_frontier_rows_cannot_starve_a_claimed_unattended_task(pool: PgPool) {
    let _credential_env =
        crate::company_os::tool_cycle_journal::credential_env_lock_for_tests().await;
    let _credential_key = RestoredEnvVar::set(
        "HSM_COMPANY_CREDENTIALS_KEY",
        "base64:AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA=",
    );
    let _credential_key_id = RestoredEnvVar::set(
        "HSM_COMPANY_CREDENTIALS_KEY_ID",
        "auto-dispatch-native-worker-test",
    );
    let browser = crate::tools::browser_tools::test_fixture::BrowserbaseFixture::start().await;
    let llm = HeldOpenRouterFixture::start().await;
    let _browser_provider = RestoredEnvVar::set("HSM_BROWSER_PROVIDER", "browserbase");
    let _browser_key = RestoredEnvVar::set("BROWSERBASE_API_KEY", "fixture-browserbase-key");
    let _browser_api = RestoredEnvVar::set("HSM_BROWSERBASE_API_BASE", browser.api_base());
    let _llm_provider_order = RestoredEnvVar::set("HSM_LLM_PROVIDER_ORDER", "openrouter");
    let _openrouter_key = RestoredEnvVar::set("OPENROUTER_API_KEY", "fixture-openrouter-key");
    let _openrouter_api_base = RestoredEnvVar::set("OPENROUTER_API_BASE", llm.base_url());
    let _openrouter_base_url = RestoredEnvVar::set("OPENROUTER_BASE_URL", llm.base_url());
    let _private_egress = RestoredEnvVar::set("HSM_ALLOW_PRIVATE_EGRESS", "1");
    let _llm_retries = RestoredEnvVar::set("HSM_LLM_MAX_RETRIES", "0");
    let _llm_output_price = RestoredEnvVar::set(crate::company_os::spend::OUTPUT_PRICE_ENV, "0");
    let mut unsettled = Vec::new();
    for index in 0..3 {
        let (company_id, task_id) =
            seed_scheduler_task(&pool, &format!("unsettled-frontier-{index}")).await;
        super::super::super::bead_correlation::link_bead_to_task(
            &pool,
            company_id,
            &format!("bead-unsettled-frontier-{index}"),
            task_id,
            "auto_dispatch_test",
            "operator",
        )
        .await
        .unwrap();
        sqlx::query("UPDATE tasks SET updated_at=NOW()-INTERVAL '2 hours' WHERE id=$1")
            .bind(task_id)
            .execute(&pool)
            .await
            .unwrap();
        unsettled.push((company_id, task_id));
    }
    let (company_id, task_id) = seed_scheduler_task(&pool, "claimed-frontier-after-three").await;
    adopt_hosted_company_model(&pool, company_id).await;
    let operation =
        prepare_guided_claim(&pool, company_id, task_id, "claimed-frontier-after-three").await;
    settle_guided_claim(&pool, company_id, operation.id).await;
    sqlx::query("UPDATE tasks SET updated_at=NOW()-INTERVAL '1 hour' WHERE id=$1")
        .bind(task_id)
        .execute(&pool)
        .await
        .unwrap();
    let runtime_pool = runtime_role_pool(&pool).await;
    let home = tempfile::tempdir().expect("isolated worker home");
    let state =
        crate::console::ConsoleState::new(home.path().to_path_buf(), Some(runtime_pool.clone()));
    let claim_gate: bool = sqlx::query_scalar("SELECT company_task_external_claims_settled($1,$2)")
        .bind(company_id)
        .bind(task_id)
        .fetch_one(&runtime_pool)
        .await
        .expect("runtime scheduler sees the applied external claim");
    assert!(claim_gate);
    let raw_operation_rows: i64 =
        sqlx::query_scalar("SELECT count(*) FROM company_bead_outbox_operations WHERE id=$1")
            .bind(operation.id)
            .fetch_one(&runtime_pool)
            .await
            .expect("runtime raw outbox read remains RLS-filtered");
    assert_eq!(raw_operation_rows, 0);

    let ((), worker_run_id, worker_task) =
        crate::company_os::http_worker::capture_native_worker_for_test(
            super::super::canonical_auto_dispatch_eligible_tasks(&runtime_pool, &state),
        )
        .await;
    llm.wait_until_requested().await;

    let claimed_runs: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM agent_runs WHERE company_id=$1 AND task_id=$2 AND external_system='hsm' AND status='running'",
    )
    .bind(company_id)
    .bind(task_id)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(
        claimed_runs,
        1,
        "no run for the settled claim; receipts:\n{}",
        dispatch_refusal_evidence(&pool, company_id, task_id).await
    );
    let claimed_run_id: Uuid = sqlx::query_scalar(
        "SELECT id FROM agent_runs WHERE company_id=$1 AND task_id=$2 AND external_system='hsm'",
    )
    .bind(company_id)
    .bind(task_id)
    .fetch_one(&pool)
    .await
    .expect("load claimed native run");
    assert_eq!(worker_run_id, claimed_run_id);
    for (unsettled_company, unsettled_task) in unsettled {
        let runs: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM agent_runs WHERE company_id=$1 AND task_id=$2",
        )
        .bind(unsettled_company)
        .bind(unsettled_task)
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(runs, 0);
    }
    llm.release_response();
    worker_task.await.expect("join claimed native worker");
    assert_worker_environment_released(&pool, company_id, claimed_run_id).await;
    assert_eq!(browser.created_count(), 1);
    assert_eq!(browser.closed_count(), 1);
    assert_eq!(browser.active_count(), 0);
    llm.shutdown().await;
    browser.shutdown().await;
}

#[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
async fn periodic_reclaimer_reenters_expired_native_run_with_same_session(pool: PgPool) {
    let _credential_env =
        crate::company_os::tool_cycle_journal::credential_env_lock_for_tests().await;
    let _credential_key = RestoredEnvVar::set(
        "HSM_COMPANY_CREDENTIALS_KEY",
        "base64:AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA=",
    );
    let _credential_key_id = RestoredEnvVar::set(
        "HSM_COMPANY_CREDENTIALS_KEY_ID",
        "auto-dispatch-native-worker-test",
    );
    let browser = crate::tools::browser_tools::test_fixture::BrowserbaseFixture::start().await;
    let llm = HeldOpenRouterFixture::start().await;
    let _browser_provider = RestoredEnvVar::set("HSM_BROWSER_PROVIDER", "browserbase");
    let _browser_key = RestoredEnvVar::set("BROWSERBASE_API_KEY", "fixture-browserbase-key");
    let _browser_api = RestoredEnvVar::set("HSM_BROWSERBASE_API_BASE", browser.api_base());
    let _llm_provider_order = RestoredEnvVar::set("HSM_LLM_PROVIDER_ORDER", "openrouter");
    let _openrouter_key = RestoredEnvVar::set("OPENROUTER_API_KEY", "fixture-openrouter-key");
    let _openrouter_api_base = RestoredEnvVar::set("OPENROUTER_API_BASE", llm.base_url());
    let _openrouter_base_url = RestoredEnvVar::set("OPENROUTER_BASE_URL", llm.base_url());
    let _private_egress = RestoredEnvVar::set("HSM_ALLOW_PRIVATE_EGRESS", "1");
    let _llm_retries = RestoredEnvVar::set("HSM_LLM_MAX_RETRIES", "0");
    let _llm_output_price = RestoredEnvVar::set(crate::company_os::spend::OUTPUT_PRICE_ENV, "0");
    let (company_id, task_id) = seed_scheduler_task(&pool, "periodic-native-reclaimer").await;
    adopt_hosted_company_model(&pool, company_id).await;
    crate::company_os::http_worker::begin_native_worker_dispatch_with_hosted_model_for_test(
        &pool,
        task_id,
        company_id,
        "operator",
        "openai/gpt-5",
    )
    .await
    .expect("start original leased worker");
    let original: (Uuid, String, Uuid) = sqlx::query_as(
        r#"SELECT id,native_session_id,worker_lease_generation
           FROM agent_runs
           WHERE company_id=$1 AND task_id=$2 AND external_system='hsm' AND status='running'"#,
    )
    .bind(company_id)
    .bind(task_id)
    .fetch_one(&pool)
    .await
    .expect("load original lease");
    sqlx::query(
        "UPDATE agent_runs SET worker_lease_expires_at=NOW()-INTERVAL '1 second' WHERE id=$1",
    )
    .bind(original.0)
    .execute(&pool)
    .await
    .expect("expire original lease");

    let home = tempfile::tempdir().expect("isolated recovery home");
    let state = crate::console::ConsoleState::new(home.path().to_path_buf(), Some(pool.clone()));
    let (recovered, worker_run_id, worker_task) =
        crate::company_os::http_worker::capture_native_worker_for_test(
            super::super::reclaim_expired_native_worker_runs(&pool, &state),
        )
        .await;
    llm.wait_until_requested().await;
    let recovered = recovered.expect("run periodic native reclaimer");
    assert_eq!(
        recovered,
        1,
        "periodic native reclaim was refused; receipts:\n{}",
        dispatch_refusal_evidence(&pool, company_id, task_id).await
    );

    let current: (Uuid, String, Uuid) = sqlx::query_as(
        "SELECT id,native_session_id,worker_lease_generation FROM agent_runs WHERE id=$1",
    )
    .bind(original.0)
    .fetch_one(&pool)
    .await
    .expect("load reclaimed lease");
    assert_eq!(current.0, original.0, "reclaim must preserve run id");
    assert_eq!(current.1, original.1, "reclaim must preserve session id");
    assert_ne!(current.2, original.2, "reclaim must rotate generation");
    let recoveries: i64 = sqlx::query_scalar(
        r#"SELECT count(*) FROM task_events
           WHERE company_id=$1 AND task_id=$2 AND event_type='execution_recovered'
             AND payload->>'run_id'=$3
             AND payload->>'dispatch_generation'=$4"#,
    )
    .bind(company_id)
    .bind(task_id)
    .bind(original.0.to_string())
    .bind(current.2.to_string())
    .fetch_one(&pool)
    .await
    .expect("count recovery receipt");
    assert_eq!(recoveries, 1);
    assert_eq!(worker_run_id, original.0);
    llm.release_response();
    worker_task.await.expect("join reclaimed native worker");
    assert_worker_environment_released(&pool, company_id, original.0).await;
    assert_eq!(browser.created_count(), 1);
    assert_eq!(browser.closed_count(), 1);
    assert_eq!(browser.active_count(), 0);
    llm.shutdown().await;
    browser.shutdown().await;
}

#[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
async fn analytical_binding_failure_cannot_block_live_auto_dispatch(pool: PgPool) {
    let (company_id, task_id) = seed_scheduler_task(&pool, "dispatch-lineage-fault").await;
    let operation =
        prepare_guided_claim(&pool, company_id, task_id, "dispatch-lineage-fault").await;
    settle_guided_claim(&pool, company_id, operation.id).await;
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

    let claim = claim_auto_dispatch(&pool, task_id, company_id)
        .await
        .expect("analytical failure is isolated")
        .expect("authoritative auto dispatch still commits");
    let persisted: bool = sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM agent_runs WHERE company_id=$1 AND id=$2 \
         AND status='running')",
    )
    .bind(company_id)
    .bind(claim.run_id)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert!(persisted);
}

#[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
async fn claim_settlement_then_waiting_dispatch_binds_by_task_lock_not_transaction_clock(
    pool: PgPool,
) {
    let (company_id, task_id) = seed_scheduler_task(&pool, "dispatch-lineage-clock-race").await;
    let operation =
        prepare_guided_claim(&pool, company_id, task_id, "dispatch-lineage-clock-race").await;

    let mut blocker = pool.begin().await.unwrap();
    sqlx::query("SELECT id FROM tasks WHERE company_id=$1 AND id=$2 FOR UPDATE")
        .bind(company_id)
        .bind(task_id)
        .execute(&mut *blocker)
        .await
        .unwrap();

    let settle_pool = pool.clone();
    let settle = tokio::spawn(async move {
        settle_guided_claim(&settle_pool, company_id, operation.id).await;
    });
    tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    assert!(
        !settle.is_finished(),
        "claim settlement must wait on task lock"
    );

    let dispatch_pool = pool.clone();
    let dispatch =
        tokio::spawn(async move { claim_auto_dispatch(&dispatch_pool, task_id, company_id).await });
    tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    assert!(
        !dispatch.is_finished(),
        "dispatch must queue behind settlement"
    );
    blocker.commit().await.unwrap();
    settle.await.unwrap();
    let admitted = dispatch
        .await
        .unwrap()
        .unwrap()
        .expect("causally later dispatch is admitted");

    let (run_started_at, claim_effect_at, bound): (
        chrono::DateTime<chrono::Utc>,
        chrono::DateTime<chrono::Utc>,
        bool,
    ) = sqlx::query_as(
        r#"SELECT run.started_at,lineage.claim_effect_at,
                  EXISTS(SELECT 1 FROM company_flywheel_run_claim_lineage bound
                          WHERE bound.company_id=$1 AND bound.run_id=run.id)
             FROM agent_runs run
             JOIN company_flywheel_exploration_claim_lineage lineage
               ON lineage.company_id=run.company_id
            WHERE run.company_id=$1 AND run.id=$2"#,
    )
    .bind(company_id)
    .bind(admitted.run_id)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert!(
        run_started_at < claim_effect_at,
        "fixture must reproduce transaction-start timestamp inversion"
    );
    assert!(bound, "task-lock causal order must bind the later run");
}

#[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
async fn settlement_crossing_claim_deadline_uses_insert_clock_not_transaction_start(pool: PgPool) {
    let (company_id, task_id) = seed_scheduler_task(&pool, "dispatch-lineage-deadline-race").await;
    let operation =
        prepare_guided_claim(&pool, company_id, task_id, "dispatch-lineage-deadline-race").await;
    sqlx::query(
        "ALTER TABLE company_flywheel_exploration_offers DISABLE TRIGGER \
         company_flywheel_exploration_offers_append_only",
    )
    .execute(&pool)
    .await
    .unwrap();
    let deadline: chrono::DateTime<chrono::Utc> = sqlx::query_scalar(
        r#"WITH boundary AS (
               SELECT clock_timestamp()+interval '200 milliseconds' AS deadline
           )
           UPDATE company_flywheel_exploration_offers offer
              SET claim_not_after=boundary.deadline,
                  outcome_horizon_at=boundary.deadline+interval '7 days'
             FROM boundary
            WHERE offer.company_id=$1 AND offer.task_id=$2
        RETURNING claim_not_after"#,
    )
    .bind(company_id)
    .bind(task_id)
    .fetch_one(&pool)
    .await
    .unwrap();
    sqlx::query(
        "ALTER TABLE company_flywheel_exploration_offers ENABLE TRIGGER \
         company_flywheel_exploration_offers_append_only",
    )
    .execute(&pool)
    .await
    .unwrap();

    let mut blocker = pool.begin().await.unwrap();
    sqlx::query("SELECT id FROM tasks WHERE company_id=$1 AND id=$2 FOR UPDATE")
        .bind(company_id)
        .bind(task_id)
        .execute(&mut *blocker)
        .await
        .unwrap();
    let settle_pool = pool.clone();
    let settle = tokio::spawn(async move {
        settle_guided_claim(&settle_pool, company_id, operation.id).await;
    });
    tokio::time::sleep(std::time::Duration::from_millis(80)).await;
    assert!(!settle.is_finished(), "settlement must wait on task lock");
    tokio::time::sleep(std::time::Duration::from_millis(180)).await;
    blocker.commit().await.unwrap();
    settle.await.unwrap();

    let (created_at, effect_at): (chrono::DateTime<chrono::Utc>, chrono::DateTime<chrono::Utc>) =
        sqlx::query_as(
            "SELECT created_at,effect_at FROM company_bead_outbox_events \
         WHERE operation_id=$1 AND kind='applied'",
        )
        .bind(operation.id)
        .fetch_one(&pool)
        .await
        .unwrap();
    assert!(
        created_at < deadline && effect_at >= deadline,
        "fixture must cross the deadline after transaction start"
    );
    let lineage: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM company_flywheel_exploration_claim_lineage \
         WHERE company_id=$1 AND claim_operation_id=$2",
    )
    .bind(company_id)
    .bind(operation.id)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(lineage, 0, "late definitive effect must be censored");
}

#[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
async fn external_claim_must_settle_before_auto_dispatch_mutates(pool: PgPool) {
    let (company_id, task_id) = seed_scheduler_task(&pool, "dispatch-external-claim-gate").await;
    let bead_id = "hsm-dispatch-external-claim-gate";
    sqlx::query(
        r#"INSERT INTO bead_task_correlations(
               company_id,bead_id,task_id,phase,provenance,created_by
           ) VALUES($1,$2,$3,'linked','test','test')"#,
    )
    .bind(company_id)
    .bind(bead_id)
    .bind(task_id)
    .execute(&pool)
    .await
    .expect("link task to bead");

    let unsettled = claim_auto_dispatch(&pool, task_id, company_id)
        .await
        .expect("unsettled claim query");
    assert!(unsettled.is_none());
    let (state, runs, receipts): (String, i64, i64) = sqlx::query_as(
        r#"SELECT t.state,
                  (SELECT count(*) FROM agent_runs r WHERE r.task_id=t.id),
                  (SELECT count(*) FROM governance_events e
                   WHERE e.company_id=t.company_id
                     AND e.subject_id=t.id::text
                     AND e.action='task_auto_dispatched')
           FROM tasks t WHERE t.id=$1 AND t.company_id=$2"#,
    )
    .bind(task_id)
    .bind(company_id)
    .fetch_one(&pool)
    .await
    .expect("load refused claim effects");
    assert_eq!(state, "open");
    assert_eq!(runs, 0, "refusal must not create an agent run");
    assert_eq!(receipts, 0, "refusal must not create a dispatch receipt");

    let (operation, created) = crate::company_os::bead_outbox::prepare(
        &pool,
        crate::company_os::bead_outbox::PrepareRequest {
            company_id,
            bead_id,
            task_id,
            run_id: None,
            operation: crate::company_os::bead_outbox::Operation::Claim,
            idempotency_key: "dispatch-settled-claim",
            actor: "test",
        },
    )
    .await
    .expect("prepare claim through the supported outbox lifecycle");
    assert!(created);
    crate::company_os::bead_outbox::begin_execution(
        &pool,
        company_id,
        operation.id,
        "dispatch-settled-claim-execution",
        "test-executor",
        "v1",
    )
    .await
    .expect("begin claim execution");
    crate::company_os::bead_outbox::settle_execution(
        &pool,
        company_id,
        operation.id,
        crate::company_os::bead_outbox::ExecutionObservation {
            classification: "applied".into(),
            external_status: Some("in_progress".into()),
            exit_code: Some(0),
            result_digest: Some("a".repeat(64)),
            gate_evidence_digest: None,
        },
    )
    .await
    .expect("settle claim through the supported outbox lifecycle");

    let admitted = claim_auto_dispatch(&pool, task_id, company_id)
        .await
        .expect("settled claim query");
    assert!(admitted.is_some(), "settled claim must admit dispatch");
}

#[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
async fn claim_returns_snapshot_written_before_it_acquired_the_task_lock(pool: PgPool) {
    let (company_id, task_id) = seed_scheduler_task(&pool, "dispatch-locked-snapshot").await;
    let mut writer = pool.begin().await.expect("begin concurrent writer");
    sqlx::query("SELECT id FROM tasks WHERE id=$1 AND company_id=$2 FOR UPDATE")
        .bind(task_id)
        .bind(company_id)
        .execute(&mut *writer)
        .await
        .expect("lock task before claim");
    sqlx::query(
        "UPDATE tasks SET title='Locked snapshot',owner_persona='locked-agent' WHERE id=$1 AND company_id=$2",
    )
    .bind(task_id)
    .bind(company_id)
    .execute(&mut *writer)
    .await
    .expect("stage authoritative assignment update");

    let claim_pool = pool.clone();
    let claim_handle =
        tokio::spawn(async move { claim_auto_dispatch(&claim_pool, task_id, company_id).await });
    tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    assert!(
        !claim_handle.is_finished(),
        "claim must wait for the authoritative task writer"
    );
    writer.commit().await.expect("commit authoritative update");

    let claim = claim_handle
        .await
        .expect("join claim")
        .expect("claim query")
        .expect("admitted claim");
    assert_eq!(claim.actor, "locked-agent");
    assert_eq!(claim.task.title, "Locked snapshot");
    assert_eq!(claim.task.owner_persona.as_deref(), Some("locked-agent"));
}

#[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
async fn dispatch_serializes_with_a_concurrent_company_capacity_writer(pool: PgPool) {
    let (company_id, task_id) = seed_scheduler_task(&pool, "dispatch-capacity-serialization").await;
    let occupied_task: Uuid = sqlx::query_scalar(
        r#"INSERT INTO tasks(company_id,title,state,owner_persona,display_number)
           VALUES($1,'Occupied','in_progress','operator',2) RETURNING id"#,
    )
    .bind(company_id)
    .fetch_one(&pool)
    .await
    .unwrap();
    sqlx::query(
        "UPDATE company_autonomy_policies SET max_concurrent_runs=1,daily_budget_usd=100 WHERE company_id=$1",
    )
    .bind(company_id)
    .execute(&pool)
    .await
    .unwrap();

    let mut capacity_writer = pool.begin().await.unwrap();
    sqlx::query("SELECT company_id FROM company_autonomy_policies WHERE company_id=$1 FOR UPDATE")
        .bind(company_id)
        .execute(&mut *capacity_writer)
        .await
        .unwrap();
    sqlx::query(
        "INSERT INTO agent_runs(company_id,task_id,status,external_system) VALUES($1,$2,'running','hsm')",
    )
    .bind(company_id)
    .bind(occupied_task)
    .execute(&mut *capacity_writer)
    .await
    .unwrap();

    let dispatch_pool = pool.clone();
    let dispatch =
        tokio::spawn(async move { claim_auto_dispatch(&dispatch_pool, task_id, company_id).await });
    tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    assert!(
        !dispatch.is_finished(),
        "dispatch must wait for the company capacity mutex"
    );
    capacity_writer.commit().await.unwrap();

    let admitted = dispatch.await.unwrap().unwrap();
    assert!(
        admitted.is_none(),
        "dispatch must observe the committed occupied slot"
    );
}

#[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
async fn refused_claim_ledgers_a_reason_coded_event(pool: PgPool) {
    let (company_id, task_id) = seed_scheduler_task(&pool, "dispatch-refusal-receipt").await;
    sqlx::query("UPDATE tasks SET state='in_progress' WHERE id=$1 AND company_id=$2")
        .bind(task_id)
        .bind(company_id)
        .execute(&pool)
        .await
        .unwrap();
    let claim = claim_auto_dispatch(&pool, task_id, company_id)
        .await
        .unwrap();
    assert!(claim.is_none());
    let payload: serde_json::Value = sqlx::query_scalar(
        r#"SELECT payload FROM governance_events
           WHERE company_id=$1 AND subject_id=$2::text
             AND action='task_auto_dispatch_refused'
           ORDER BY created_at DESC LIMIT 1"#,
    )
    .bind(company_id)
    .bind(task_id)
    .fetch_one(&pool)
    .await
    .expect("a refused claim must ledger its reason, never a silent None");
    assert_eq!(payload["reason"], "task_state_not_open");
    assert_eq!(payload["source"], "auto_dispatch");
}

#[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
async fn concurrent_run_refusal_is_reason_coded(pool: PgPool) {
    let (company_id, task_id) = seed_scheduler_task(&pool, "dispatch-refusal-running").await;
    sqlx::query(
        "INSERT INTO agent_runs(company_id,task_id,external_system,status) \
         VALUES($1,$2,'hsm_auto','running')",
    )
    .bind(company_id)
    .bind(task_id)
    .execute(&pool)
    .await
    .unwrap();
    let claim = claim_auto_dispatch(&pool, task_id, company_id)
        .await
        .unwrap();
    assert!(claim.is_none());
    let payload: serde_json::Value = sqlx::query_scalar(
        r#"SELECT payload FROM governance_events
           WHERE company_id=$1 AND subject_id=$2::text
             AND action='task_auto_dispatch_refused'
           ORDER BY created_at DESC LIMIT 1"#,
    )
    .bind(company_id)
    .bind(task_id)
    .fetch_one(&pool)
    .await
    .expect("a refused claim must ledger its reason, never a silent None");
    assert_eq!(payload["reason"], "running_execution");
}

/// Reclaim used to retry a refused run every tick forever with no record.
/// Refusals are now counted on the run (fenced on the observed lease
/// generation), zeroed by a successful reclaim, and dead-lettered at the
/// bound: run settled as `error`, dead-letter row written, task handed to a
/// human via the task-state authority.
#[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
async fn repeated_reclaim_refusals_dead_letter_the_run_and_hand_the_task_to_a_human(pool: PgPool) {
    use super::super::{
        note_native_worker_reclaim_refusal, ExpiredNativeWorkerCandidate, ReclaimRefusalOutcome,
    };

    let _credential_env =
        crate::company_os::tool_cycle_journal::credential_env_lock_for_tests().await;
    let _credential_key = RestoredEnvVar::set(
        "HSM_COMPANY_CREDENTIALS_KEY",
        "base64:AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA=",
    );
    let _credential_key_id = RestoredEnvVar::set(
        "HSM_COMPANY_CREDENTIALS_KEY_ID",
        "auto-dispatch-native-worker-test",
    );
    let browser = crate::tools::browser_tools::test_fixture::BrowserbaseFixture::start().await;
    let llm = HeldOpenRouterFixture::start().await;
    let _browser_provider = RestoredEnvVar::set("HSM_BROWSER_PROVIDER", "browserbase");
    let _browser_key = RestoredEnvVar::set("BROWSERBASE_API_KEY", "fixture-browserbase-key");
    let _browser_api = RestoredEnvVar::set("HSM_BROWSERBASE_API_BASE", browser.api_base());
    let _llm_provider_order = RestoredEnvVar::set("HSM_LLM_PROVIDER_ORDER", "openrouter");
    let _openrouter_key = RestoredEnvVar::set("OPENROUTER_API_KEY", "fixture-openrouter-key");
    let _openrouter_api_base = RestoredEnvVar::set("OPENROUTER_API_BASE", llm.base_url());
    let _openrouter_base_url = RestoredEnvVar::set("OPENROUTER_BASE_URL", llm.base_url());
    let _private_egress = RestoredEnvVar::set("HSM_ALLOW_PRIVATE_EGRESS", "1");
    let _llm_retries = RestoredEnvVar::set("HSM_LLM_MAX_RETRIES", "0");
    let _llm_output_price = RestoredEnvVar::set(crate::company_os::spend::OUTPUT_PRICE_ENV, "0");
    let (company_id, task_id) = seed_scheduler_task(&pool, "reclaim-dead-letter").await;
    adopt_hosted_company_model(&pool, company_id).await;
    crate::company_os::http_worker::begin_native_worker_dispatch_with_hosted_model_for_test(
        &pool,
        task_id,
        company_id,
        "operator",
        "openai/gpt-5",
    )
    .await
    .expect("start leased worker");
    let load_run = |pool: PgPool| async move {
        sqlx::query_as::<_, (Uuid, Uuid, i32, String)>(
            r#"SELECT id, worker_lease_generation, reclaim_refusals, status
               FROM agent_runs
               WHERE company_id=$1 AND task_id=$2 AND external_system='hsm'"#,
        )
        .bind(company_id)
        .bind(task_id)
        .fetch_one(&pool)
        .await
        .expect("load run")
    };
    let expire = |pool: PgPool, run_id: Uuid| async move {
        sqlx::query(
            "UPDATE agent_runs SET worker_lease_expires_at=NOW()-INTERVAL '1 second' WHERE id=$1",
        )
        .bind(run_id)
        .execute(&pool)
        .await
        .expect("expire lease");
    };
    let (run_id, generation, _, _) = load_run(pool.clone()).await;
    expire(pool.clone(), run_id).await;
    let candidate = |generation: Uuid, prior: i32| ExpiredNativeWorkerCandidate {
        task_id,
        company_id,
        actor: "operator".to_string(),
        run_id,
        lease_generation: generation,
        reclaim_refusals: prior,
    };

    // Two refusals are counted, then a real reclaim wins and zeroes them.
    for attempt in 1..=2 {
        let outcome = note_native_worker_reclaim_refusal(
            &pool,
            &candidate(generation, attempt - 1),
            "HTTP 409: busy",
        )
        .await
        .expect("count refusal");
        assert_eq!(outcome, ReclaimRefusalOutcome::Counted(attempt));
    }
    let home = tempfile::tempdir().expect("isolated recovery home");
    let state = crate::console::ConsoleState::new(home.path().to_path_buf(), Some(pool.clone()));
    let (recovered, worker_run_id, worker_task) =
        crate::company_os::http_worker::capture_native_worker_for_test(
            super::super::reclaim_expired_native_worker_runs(&pool, &state),
        )
        .await;
    llm.wait_until_requested().await;
    let recovered = recovered.expect("reclaim");
    assert_eq!(
        recovered,
        1,
        "native reclaim was refused; receipts:\n{}",
        dispatch_refusal_evidence(&pool, company_id, task_id).await
    );
    let (_, rotated, refusals, status) = load_run(pool.clone()).await;
    assert_eq!(worker_run_id, run_id);
    assert_ne!(rotated, generation, "reclaim rotates the generation");
    assert_eq!(refusals, 0, "a successful reclaim zeroes the refusal count");
    assert_eq!(status, "running");

    // A refusal recorded against the OLD generation is fenced out.
    assert_eq!(
        note_native_worker_reclaim_refusal(&pool, &candidate(generation, 0), "stale")
            .await
            .expect("stale refusal"),
        ReclaimRefusalOutcome::Fenced
    );
    // A refusal against a live lease is fenced out too: only expired runs count.
    assert_eq!(
        note_native_worker_reclaim_refusal(&pool, &candidate(rotated, 0), "live")
            .await
            .expect("live refusal"),
        ReclaimRefusalOutcome::Fenced
    );

    // Expire again and refuse to the bound.
    expire(pool.clone(), run_id).await;
    for attempt in 1..=4 {
        assert_eq!(
            note_native_worker_reclaim_refusal(
                &pool,
                &candidate(rotated, attempt - 1),
                "HTTP 409: busy"
            )
            .await
            .expect("count refusal"),
            ReclaimRefusalOutcome::Counted(attempt)
        );
    }
    assert_eq!(
        note_native_worker_reclaim_refusal(
            &pool,
            &candidate(rotated, 4),
            "HTTP 503: sandbox unavailable"
        )
        .await
        .expect("final refusal"),
        ReclaimRefusalOutcome::DeadLettered
    );

    let (run_status, finished, summary, meta): (
        String,
        bool,
        Option<String>,
        sqlx::types::Json<serde_json::Value>,
    ) = sqlx::query_as(
        "SELECT status, finished_at IS NOT NULL, summary, meta FROM agent_runs WHERE id=$1",
    )
    .bind(run_id)
    .fetch_one(&pool)
    .await
    .expect("load dead-lettered run");
    assert_eq!(run_status, "error");
    assert!(finished, "a dead-lettered run is finished");
    assert!(summary.unwrap_or_default().starts_with("dead_letter:"));
    assert_eq!(meta.0["dead_letter"]["refusals"], 5);
    assert_eq!(meta.0["dead_letter"]["kind"], "native_worker_reclaim");

    let task_state: String = sqlx::query_scalar("SELECT state FROM tasks WHERE id=$1")
        .bind(task_id)
        .fetch_one(&pool)
        .await
        .expect("load task");
    assert_eq!(task_state, "waiting_admin", "the task is handed to a human");

    let dead_letters: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM automation_dead_letters WHERE company_id=$1 AND job_id=$2 AND kind='native_worker_reclaim'",
    )
    .bind(company_id)
    .bind(run_id)
    .fetch_one(&pool)
    .await
    .expect("count dead letters");
    assert_eq!(dead_letters, 1);
    let receipts: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM task_events WHERE company_id=$1 AND task_id=$2 AND event_type='execution_dead_letter'",
    )
    .bind(company_id)
    .bind(task_id)
    .fetch_one(&pool)
    .await
    .expect("count receipts");
    assert_eq!(receipts, 1);
    let snapshot: Option<(String, bool)> = sqlx::query_as(
        "SELECT run_status, finished_at IS NOT NULL FROM task_run_snapshots WHERE task_id=$1 AND run_id=$2",
    )
    .bind(task_id)
    .bind(run_id)
    .fetch_optional(&pool)
    .await
    .expect("load snapshot");
    if let Some((snapshot_status, snapshot_finished)) = snapshot {
        assert_eq!(snapshot_status, "error");
        assert!(snapshot_finished);
    }

    crate::company_os::worker_environment_lease::reconcile_after_terminal(
        &pool,
        company_id,
        task_id,
        run_id,
        rotated,
        "dead_letter_test_cleanup",
    )
    .await
    .expect("release dead-lettered worker environment");
    llm.release_response();
    worker_task.await.expect("join dead-lettered native worker");
    assert_worker_environment_released(&pool, company_id, run_id).await;

    // Terminal now: the reclaimer no longer sees it, and a repeat refusal is fenced.
    let recovered = super::super::reclaim_expired_native_worker_runs(&pool, &state)
        .await
        .expect("reclaim after dead-letter");
    assert_eq!(recovered, 0);
    assert_eq!(
        note_native_worker_reclaim_refusal(&pool, &candidate(rotated, 5), "again")
            .await
            .expect("post-terminal refusal"),
        ReclaimRefusalOutcome::Fenced
    );
    assert_eq!(browser.created_count(), 1);
    assert_eq!(browser.closed_count(), 1);
    assert_eq!(browser.active_count(), 0);
    llm.shutdown().await;
    browser.shutdown().await;
}

async fn assert_worker_environment_released(pool: &PgPool, company_id: Uuid, run_id: Uuid) {
    let (run_status, lease_state): (String, String) = sqlx::query_as(
        "SELECT run.status, lease.state
           FROM agent_runs run
           JOIN company_worker_environment_leases lease
             ON lease.company_id=run.company_id AND lease.run_id=run.id
          WHERE run.company_id=$1 AND run.id=$2",
    )
    .bind(company_id)
    .bind(run_id)
    .fetch_one(pool)
    .await
    .expect("load terminal run and released worker environment");
    assert_ne!(
        run_status, "running",
        "worker task remained live after join"
    );
    assert_eq!(lease_state, "released");
}
