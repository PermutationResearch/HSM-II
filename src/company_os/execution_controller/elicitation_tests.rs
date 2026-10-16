//! Executor elicitation responses through the real router and admission guard.
//!
//! Each test drives `POST .../interactions/:resume_token/respond` with a
//! principal token, a stub executor on a loopback port, and asserts both the
//! HTTP outcome and the governance receipts it left.

use super::*;
use axum::body::{to_bytes, Body};
use axum::http::Request;
use sqlx::PgPool;
use std::sync::{Arc, Mutex};
use tokio::task::JoinHandle;
use tower::ServiceExt;

use crate::company_os::work_package_governance::{
    hash_principal_token, PRINCIPAL_TOKEN_HEADER, SCOPE_TASKS,
};

const TRANSPORT_BEARER: &str = "elicitation-respond-transport-bearer";
const CONTROL_TOKEN: &str = "elicitation-respond-control-token";
const RESUME_TOKEN: &str = "exec-elicit-1";

type ExecutorCalls = Arc<Mutex<Vec<(String, Option<String>, Value)>>>;

/// A loopback executor that answers every `/elicit/respond/:token` with one
/// fixed status and records what it received. Tests explicitly stop and join it.
struct StubExecutor {
    url: String,
    calls: ExecutorCalls,
    server: Option<JoinHandle<()>>,
}

impl StubExecutor {
    async fn start(status: StatusCode) -> Self {
        let calls: ExecutorCalls = Arc::default();
        let recorded = calls.clone();
        let app = Router::new().route(
            "/elicit/respond/:token",
            axum::routing::post(
                move |Path(token): Path<String>, headers: HeaderMap, Json(body): Json<Value>| {
                    let recorded = recorded.clone();
                    async move {
                        let authorization = headers
                            .get("authorization")
                            .and_then(|value| value.to_str().ok())
                            .map(str::to_owned);
                        recorded.lock().expect("stub executor calls").push((
                            token,
                            authorization,
                            body,
                        ));
                        (status, Json(json!({ "ok": status.is_success() })))
                    }
                },
            ),
        );
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
            .await
            .expect("bind stub executor");
        let address = listener.local_addr().expect("stub executor address");
        let server = tokio::spawn(async move {
            axum::serve(listener, app)
                .await
                .expect("serve stub executor");
        });
        Self {
            url: format!("http://{address}"),
            calls,
            server: Some(server),
        }
    }

    async fn stop(mut self) {
        let server = self.server.take().expect("stub executor server");
        server.abort();
        let stopped = server.await.expect_err("server must be cancelled");
        assert!(stopped.is_cancelled(), "stub executor failed: {stopped}");
    }

    fn calls(&self) -> Vec<(String, Option<String>, Value)> {
        self.calls.lock().expect("stub executor calls").clone()
    }
}

impl Drop for StubExecutor {
    fn drop(&mut self) {
        if let Some(server) = &self.server {
            server.abort();
        }
    }
}

/// Holds the process-wide credential environment lock and restores every
/// variable it pinned when dropped.
struct PinnedEnvironment {
    previous: Vec<(&'static str, Option<String>)>,
    _lock: tokio::sync::MutexGuard<'static, ()>,
}

impl PinnedEnvironment {
    async fn pin(executor_url: &str) -> Self {
        let lock = crate::company_os::tool_cycle_journal::credential_env_lock_for_tests().await;
        let names = [
            "HSM_COMPANY_API_BEARER_TOKEN",
            "HSM_COMPANY_API_ALLOW_NO_AUTH",
            "HSM_EXECUTOR_URL",
            "HSM_EXECUTOR_CONTROL_TOKEN",
        ];
        let previous = names
            .iter()
            .map(|name| (*name, std::env::var(name).ok()))
            .collect();
        std::env::set_var("HSM_COMPANY_API_BEARER_TOKEN", TRANSPORT_BEARER);
        std::env::remove_var("HSM_COMPANY_API_ALLOW_NO_AUTH");
        std::env::set_var("HSM_EXECUTOR_URL", executor_url);
        std::env::set_var("HSM_EXECUTOR_CONTROL_TOKEN", CONTROL_TOKEN);
        Self {
            previous,
            _lock: lock,
        }
    }
}

impl Drop for PinnedEnvironment {
    fn drop(&mut self) {
        for (name, previous) in &self.previous {
            match previous {
                Some(value) => std::env::set_var(name, value),
                None => std::env::remove_var(name),
            }
        }
    }
}

async fn seed_company(pool: &PgPool, slug: &str) -> Uuid {
    sqlx::query_scalar("INSERT INTO companies(slug,display_name) VALUES($1,$1) RETURNING id")
        .bind(slug)
        .fetch_one(pool)
        .await
        .expect("seed company")
}

/// A run waiting on one executor elicitation, written the way the Console
/// records a pause.
async fn seed_waiting_run(pool: &PgPool, company_id: Uuid) -> Uuid {
    sqlx::query_scalar(
        "INSERT INTO agent_runs(company_id,external_system,status,meta) VALUES($1,'executor','running',$2) RETURNING id",
    )
    .bind(company_id)
    .bind(sqlx::types::Json(json!({
        "loop_state": "waiting_elicitation",
        "needs_human": true,
        "pending_interactions": [{
            "kind": "elicitation",
            "tool_name": "ask_operator",
            "message": "Which branch should ship?",
            "resume_token": RESUME_TOKEN,
        }],
        "pending_elicitation_checkpoint": { "resume_token": RESUME_TOKEN },
    })))
    .fetch_one(pool)
    .await
    .expect("seed waiting run")
}

/// A model-free agent principal holding a live SCOPE_TASKS delegation: the
/// authority a CLI session or task worker carries.
async fn seed_tasks_scoped_agent(pool: &PgPool, company_id: Uuid) -> String {
    let grantor_id: Uuid = sqlx::query_scalar(
        "INSERT INTO company_agents(company_id,name,role,status) VALUES($1,'delegation-root','owner','active') RETURNING id",
    )
    .bind(company_id)
    .fetch_one(pool)
    .await
    .expect("seed delegation root");
    let agent_id: Uuid = sqlx::query_scalar(
        "INSERT INTO company_agents(company_id,name,role,status) VALUES($1,'cli-worker','worker','active') RETURNING id",
    )
    .bind(company_id)
    .fetch_one(pool)
    .await
    .expect("seed tasks agent");
    let token = format!("hsmp_elicit_tasks_{}", Uuid::new_v4().simple());
    sqlx::query(
        "INSERT INTO company_principal_tokens(company_id,principal,token_hash,created_by,principal_kind,principal_id) VALUES($1,'cli-worker',$2,'test','company_agent',$3)",
    )
    .bind(company_id)
    .bind(hash_principal_token(&token))
    .bind(agent_id)
    .execute(pool)
    .await
    .expect("seed tasks agent token");
    sqlx::query(
        r#"INSERT INTO company_delegations
           (company_id,grantor,grantee,action_scope,expires_at,
            grantor_kind,grantor_id,grantee_kind,grantee_id)
           VALUES ($1,'delegation-root','cli-worker',$2,now()+interval '1 hour',
                   'company_agent',$3,'company_agent',$4)"#,
    )
    .bind(company_id)
    .bind(SCOPE_TASKS)
    .bind(grantor_id)
    .bind(agent_id)
    .execute(pool)
    .await
    .expect("seed tasks delegation");
    token
}

/// Production mints a human-membership token with the principal
/// `human-membership:<membership id>` (20260831030000), and mutation admission
/// names it that way when it resolves the token. The shared decision-authority
/// seed stores a display name instead, so give its token the production form
/// before the request goes through the router.
async fn canonical_human_principal(
    pool: &PgPool,
    company_id: Uuid,
    authority: &crate::company_os::tool_call_approvals::TestHumanDecisionAuthority,
) -> String {
    let principal = format!("human-membership:{}", authority.membership_id);
    sqlx::query(
        "UPDATE company_principal_tokens SET principal=$1 WHERE company_id=$2 AND principal_kind='human_membership' AND principal_id=$3",
    )
    .bind(&principal)
    .bind(company_id)
    .bind(authority.membership_id)
    .execute(pool)
    .await
    .expect("canonical human principal");
    principal
}

async fn respond(
    state: &ConsoleState,
    company_id: Uuid,
    run_id: Uuid,
    principal_token: &str,
) -> (StatusCode, Value) {
    let response = crate::console::console_router(state.clone())
        .oneshot(
            Request::builder()
                .method("POST")
                .uri(format!(
                    "/api/company/companies/{company_id}/agent-runs/{run_id}/interactions/{RESUME_TOKEN}/respond"
                ))
                .header("authorization", format!("Bearer {TRANSPORT_BEARER}"))
                .header(PRINCIPAL_TOKEN_HEADER, principal_token)
                .header("content-type", "application/json")
                .body(Body::from(
                    json!({ "action": "accept", "response_text": "main" }).to_string(),
                ))
                .expect("respond request"),
        )
        .await
        .expect("router response");
    let status = response.status();
    let bytes = to_bytes(response.into_body(), 1024 * 1024)
        .await
        .expect("response body");
    (
        status,
        serde_json::from_slice(&bytes).unwrap_or(Value::Null),
    )
}

async fn receipts(pool: &PgPool, company_id: Uuid, action: &str) -> Vec<(String, String, Value)> {
    sqlx::query_as::<_, (String, String, sqlx::types::Json<Value>)>(
        "SELECT actor,subject_id,payload FROM governance_events WHERE company_id=$1 AND action=$2 ORDER BY created_at,id",
    )
    .bind(company_id)
    .bind(action)
    .fetch_all(pool)
    .await
    .expect("read receipts")
    .into_iter()
    .map(|(actor, subject_id, payload)| (actor, subject_id, payload.0))
    .collect()
}

async fn run_meta(pool: &PgPool, run_id: Uuid) -> Value {
    sqlx::query_scalar::<_, sqlx::types::Json<Value>>("SELECT meta FROM agent_runs WHERE id=$1")
        .bind(run_id)
        .fetch_one(pool)
        .await
        .expect("read run meta")
        .0
}

/// Before the human-approval lane, this route admitted any SCOPE_TASKS
/// principal and forwarded its answer to the executor.
#[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
async fn tasks_scoped_agent_and_member_cannot_answer_an_executor_elicitation(pool: PgPool) {
    let executor = StubExecutor::start(StatusCode::OK).await;
    let _env = PinnedEnvironment::pin(&executor.url).await;
    let company_id = seed_company(&pool, "elicitation-refusals").await;
    let run_id = seed_waiting_run(&pool, company_id).await;
    let agent_token = seed_tasks_scoped_agent(&pool, company_id).await;
    let member = crate::company_os::tool_call_approvals::seed_test_human_decision_authority(
        &pool,
        company_id,
        "elicitation-member",
        "member",
    )
    .await;
    let member_principal = canonical_human_principal(&pool, company_id, &member).await;
    let state = ConsoleState::new(
        std::path::PathBuf::from("/tmp/hsm-elicitation-refusals"),
        Some(pool.clone()),
    );

    let (status, body) = respond(&state, company_id, run_id, &agent_token).await;
    assert_eq!(status, StatusCode::FORBIDDEN, "agent refusal body: {body}");
    assert_eq!(body["code"], "approval_human_membership_required");

    let (status, body) = respond(&state, company_id, run_id, &member.principal_token).await;
    assert_eq!(status, StatusCode::FORBIDDEN, "member refusal body: {body}");
    assert_eq!(body["code"], "approval_owner_or_admin_required");

    let refusals = receipts(&pool, company_id, "human_approval_admission_refused").await;
    let actors: Vec<&str> = refusals
        .iter()
        .map(|(actor, _, _)| actor.as_str())
        .collect();
    assert_eq!(
        actors,
        vec!["cli-worker", member_principal.as_str()],
        "each refusal must leave its own receipt: {refusals:?}"
    );
    for (_, subject_id, payload) in &refusals {
        assert!(subject_id.ends_with(&format!("/interactions/{RESUME_TOKEN}/respond")));
        assert_eq!(payload["http_status"], 403);
    }
    assert!(
        executor.calls().is_empty(),
        "a refused principal must never reach the executor"
    );
    assert!(
        receipts(&pool, company_id, "run_elicitation_dispatch_claimed")
            .await
            .is_empty()
    );
    let meta = run_meta(&pool, run_id).await;
    assert!(
        meta["pending_interactions"][0]
            .get("dispatch_state")
            .is_none(),
        "a refusal must not claim the pending item: {meta}"
    );
    executor.stop().await;
}

#[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
async fn human_owner_answers_an_executor_elicitation_exactly_once(pool: PgPool) {
    let executor = StubExecutor::start(StatusCode::OK).await;
    let _env = PinnedEnvironment::pin(&executor.url).await;
    let company_id = seed_company(&pool, "elicitation-owner-once").await;
    let run_id = seed_waiting_run(&pool, company_id).await;
    let owner = crate::company_os::tool_call_approvals::seed_test_human_decision_authority(
        &pool,
        company_id,
        "elicitation-owner",
        "owner",
    )
    .await;
    let owner_principal = canonical_human_principal(&pool, company_id, &owner).await;
    let state = ConsoleState::new(
        std::path::PathBuf::from("/tmp/hsm-elicitation-owner-once"),
        Some(pool.clone()),
    );

    let (status, body) = respond(&state, company_id, run_id, &owner.principal_token).await;
    assert_eq!(status, StatusCode::OK, "owner response body: {body}");
    assert_eq!(body["loop_state"], "resuming");
    assert_eq!(body["needs_human"], false);
    assert_eq!(body["pending_interactions"], json!([]));

    let calls = executor.calls();
    assert_eq!(calls.len(), 1, "exactly one executor delivery: {calls:?}");
    assert_eq!(calls[0].0, RESUME_TOKEN);
    assert_eq!(
        calls[0].1.as_deref(),
        Some(format!("Bearer {CONTROL_TOKEN}").as_str())
    );
    assert_eq!(
        calls[0].2,
        json!({ "action": "accept", "content": { "text": "main" } })
    );

    let meta = run_meta(&pool, run_id).await;
    assert_eq!(meta["loop_state"], "resuming", "{meta}");
    assert_eq!(meta["needs_human"], false, "{meta}");
    assert_eq!(meta["pending_interactions"], json!([]), "{meta}");
    assert!(meta["pending_elicitation_checkpoint"].is_null(), "{meta}");

    let claimed = receipts(&pool, company_id, "run_elicitation_dispatch_claimed").await;
    let delivered = receipts(&pool, company_id, "run_elicitation_response_delivered").await;
    assert_eq!(claimed.len(), 1, "{claimed:?}");
    assert_eq!(delivered.len(), 1, "{delivered:?}");
    for (actor, subject_id, payload) in claimed.iter().chain(&delivered) {
        assert_eq!(actor, &owner_principal);
        assert_eq!(subject_id, &run_id.to_string());
        assert_eq!(payload["elicitation_execution_id"], RESUME_TOKEN);
    }
    assert_eq!(claimed[0].2["decider_role"], "owner");
    assert_eq!(
        delivered[0].2["claim_receipt_id"], body["claim_receipt_id"],
        "settlement must name the claim it settles"
    );

    let (status, body) = respond(&state, company_id, run_id, &owner.principal_token).await;
    assert_eq!(status, StatusCode::CONFLICT, "replay body: {body}");
    assert_eq!(body["code"], "run_interaction_not_pending");
    assert_eq!(
        executor.calls().len(),
        1,
        "a replay must not reach the executor"
    );
    let refused = receipts(&pool, company_id, "run_elicitation_response_refused").await;
    assert_eq!(
        refused.len(),
        1,
        "the replay refusal leaves a receipt: {refused:?}"
    );
    assert_eq!(refused[0].2["reason"], "run_interaction_not_pending");
    assert_eq!(
        receipts(&pool, company_id, "run_elicitation_dispatch_claimed")
            .await
            .len(),
        1,
        "a replay must not claim again"
    );
    executor.stop().await;
}

/// An executor that refuses leaves the delivery unproven: the item is marked
/// for reconciliation and a retry is refused rather than sent again.
#[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
async fn unconfirmed_delivery_requires_reconciliation_and_is_never_replayed(pool: PgPool) {
    let executor = StubExecutor::start(StatusCode::INTERNAL_SERVER_ERROR).await;
    let _env = PinnedEnvironment::pin(&executor.url).await;
    let company_id = seed_company(&pool, "elicitation-reconciliation").await;
    let run_id = seed_waiting_run(&pool, company_id).await;
    let admin = crate::company_os::tool_call_approvals::seed_test_human_decision_authority(
        &pool,
        company_id,
        "elicitation-admin",
        "admin",
    )
    .await;
    let admin_principal = canonical_human_principal(&pool, company_id, &admin).await;
    let state = ConsoleState::new(
        std::path::PathBuf::from("/tmp/hsm-elicitation-reconciliation"),
        Some(pool.clone()),
    );

    let (status, body) = respond(&state, company_id, run_id, &admin.principal_token).await;
    assert_eq!(
        status,
        StatusCode::BAD_GATEWAY,
        "failed delivery body: {body}"
    );
    assert_eq!(body["code"], "run_interaction_reconciliation_required");
    assert_eq!(body["executor_status"], 500);

    let meta = run_meta(&pool, run_id).await;
    let item = &meta["pending_interactions"][0];
    assert_eq!(
        item["dispatch_state"], ELICITATION_REQUIRES_RECONCILIATION,
        "{meta}"
    );
    assert_eq!(item["reconciliation_reason"], "executor_rejected", "{meta}");
    assert_eq!(meta["needs_human"], true, "{meta}");
    let marked = receipts(&pool, company_id, "run_elicitation_requires_reconciliation").await;
    assert_eq!(marked.len(), 1, "{marked:?}");
    assert_eq!(marked[0].0, admin_principal);
    assert_eq!(marked[0].2["item_marked"], true);
    assert!(
        receipts(&pool, company_id, "run_elicitation_response_delivered")
            .await
            .is_empty()
    );

    let (status, body) = respond(&state, company_id, run_id, &admin.principal_token).await;
    assert_eq!(status, StatusCode::CONFLICT, "retry body: {body}");
    assert_eq!(body["code"], "run_interaction_already_dispatched");
    assert_eq!(
        executor.calls().len(),
        1,
        "a claimed elicitation is delivered at most once"
    );
    let refused = receipts(&pool, company_id, "run_elicitation_response_refused").await;
    assert_eq!(refused.len(), 1, "{refused:?}");
    assert_eq!(refused[0].2["reason"], "run_interaction_already_dispatched");
    executor.stop().await;
}
