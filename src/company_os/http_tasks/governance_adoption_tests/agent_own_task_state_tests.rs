//! The owner-approved exception to human-only task state authority
//! (2026-10-15): a model-backed worker holding `company_os:tasks` may move a
//! task it created itself between open, blocked, done and cancelled, and
//! nothing more.

use super::*;

#[test]
fn the_agent_transition_table_is_narrow() {
    assert!(agent_own_task_transition_allowed(
        "open", "blocked", false, None
    ));
    assert!(agent_own_task_transition_allowed(
        "blocked", "open", false, None
    ));
    assert!(agent_own_task_transition_allowed(
        "in_progress",
        "done",
        false,
        None
    ));
    assert!(agent_own_task_transition_allowed(
        "open",
        "cancelled",
        false,
        None
    ));
    for human_only in ["closed", "waiting_admin", "in_progress"] {
        assert!(
            !agent_own_task_transition_allowed("open", human_only, false, None),
            "{human_only}"
        );
    }
    for finished in ["done", "closed", "cancelled", "waiting_admin"] {
        assert!(
            !agent_own_task_transition_allowed(finished, "open", false, None),
            "reopen {finished}"
        );
    }
    assert!(!agent_own_task_transition_allowed(
        "open", "open", false, None
    ));
    assert!(
        !agent_own_task_transition_allowed("open", "done", true, None),
        "requires_human stays human"
    );
    assert!(
        !agent_own_task_transition_allowed(
            "open",
            "done",
            false,
            Some("channel_decision_request:a:b")
        ),
        "a pending channel decision stays human",
    );
}

async fn model_worker_headers(pool: &PgPool, company_id: Uuid, name: &str) -> HeaderMap {
    let headers = governed_task_headers(pool, company_id, name).await;
    sqlx::query("UPDATE company_agents SET adapter_type='grok' WHERE company_id=$1 AND name=$2")
        .bind(company_id)
        .bind(name)
        .execute(pool)
        .await
        .expect("wire the worker to a model adapter");
    headers
}

async fn create_as(
    state: &ConsoleState,
    company_id: Uuid,
    headers: &HeaderMap,
    actor: &str,
) -> Uuid {
    let created = create_task_inner(
        state.clone(),
        company_id,
        headers.clone(),
        CreateTaskBody {
            title: format!("{actor} own task"),
            actor: Some(actor.into()),
            ..CreateTaskBody::default()
        },
    )
    .await
    .expect("a tasks-delegated worker can create a task");
    Uuid::parse_str(created.1["task"]["id"].as_str().expect("task id")).unwrap()
}

async fn set_state(
    state: &ConsoleState,
    headers: &HeaderMap,
    task_id: Uuid,
    actor: &str,
    next: &str,
) -> Result<Json<Value>, ApiError> {
    patch_task_state(
        State(state.clone()),
        Path(task_id),
        headers.clone(),
        Json(PatchTaskStateBody {
            state: next.into(),
            actor: actor.into(),
            reason: Some("agent own-task transition".into()),
            ..PatchTaskStateBody::default()
        }),
    )
    .await
}

#[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
async fn a_model_worker_moves_only_its_own_tasks_within_the_table(pool: PgPool) {
    let (company_id, someone_elses) = test_company_and_task(&pool, "agent-own-task-state").await;
    let state = ConsoleState::new(
        std::path::PathBuf::from("/tmp/hsm-agent-own-task-state"),
        Some(pool.clone()),
    );
    let grok = model_worker_headers(&pool, company_id, "grok-remote").await;
    let own = create_as(&state, company_id, &grok, "grok-remote").await;

    set_state(&state, &grok, own, "grok-remote", "blocked")
        .await
        .expect("its own task: open -> blocked");
    let actor: String = sqlx::query_scalar(
        "SELECT actor FROM governance_events WHERE company_id=$1 AND subject_id=$2 AND action<>'task_created' ORDER BY created_at DESC LIMIT 1",
    )
    .bind(company_id)
    .bind(own.to_string())
    .fetch_one(&pool)
    .await
    .expect("the transition leaves a receipt");
    assert_eq!(actor, "grok-remote", "the receipt names the worker");

    let human_only = set_state(&state, &grok, own, "grok-remote", "waiting_admin")
        .await
        .expect_err("waiting_admin stays human");
    assert_eq!(human_only.0, StatusCode::FORBIDDEN);

    let foreign = set_state(&state, &grok, someone_elses, "grok-remote", "blocked")
        .await
        .expect_err("a task it did not create stays human");
    assert_eq!(foreign.0, StatusCode::FORBIDDEN);

    set_state(&state, &grok, own, "grok-remote", "done")
        .await
        .expect("its own task: blocked -> done");
    let reopen = set_state(&state, &grok, own, "grok-remote", "open")
        .await
        .expect_err("a finished task is not reopened by the agent");
    assert_eq!(reopen.0, StatusCode::FORBIDDEN);
}

#[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
async fn without_a_model_adapter_or_delegation_the_rule_does_not_apply(pool: PgPool) {
    let (company_id, _) = test_company_and_task(&pool, "agent-own-task-state-scope").await;
    let state = ConsoleState::new(
        std::path::PathBuf::from("/tmp/hsm-agent-own-task-state-scope"),
        Some(pool.clone()),
    );
    // A plain (non-model) worker keeps the human-only rule.
    let plain = governed_task_headers(&pool, company_id, "plain-worker").await;
    let task = create_as(&state, company_id, &plain, "plain-worker").await;
    let refused = set_state(&state, &plain, task, "plain-worker", "blocked")
        .await
        .expect_err("only model-backed workers get the own-task rule");
    assert_eq!(refused.0, StatusCode::FORBIDDEN);

    // A model worker whose tasks delegation is revoked loses it.
    let grok = model_worker_headers(&pool, company_id, "grok-remote").await;
    let own = create_as(&state, company_id, &grok, "grok-remote").await;
    sqlx::query(
        "UPDATE company_delegations SET status='revoked', revoked_at=clock_timestamp() WHERE company_id=$1 AND grantee='grok-remote'",
    )
    .bind(company_id)
    .execute(&pool)
    .await
    .expect("revoke the tasks delegation");
    let revoked = set_state(&state, &grok, own, "grok-remote", "blocked").await;
    assert!(revoked.is_err(), "no delegation, no state change");
}
