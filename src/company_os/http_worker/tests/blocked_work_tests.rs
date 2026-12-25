use super::*;

#[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
async fn a_company_without_an_admission_policy_is_told_so(pool: PgPool) {
    let (company_id, task_id) = seed_native_receipt_task(&pool, "native-no-policy").await;
    sqlx::query("DELETE FROM company_autonomy_policies WHERE company_id=$1")
        .bind(company_id)
        .execute(&pool)
        .await
        .expect("remove the policy");
    let error = begin_native_worker_dispatch(
        &pool,
        task_id,
        company_id,
        NativeWorkerDispatchIdentity::new(),
        "worker-test",
        "hsm_native_worker",
        crate::company_os::worker_lane::WorkerLane::Full,
    )
    .await
    .expect_err("no policy means no run");
    let (status, body) =
        capacity_admission_http_error(&error).expect("the refusal reaches the caller");
    assert_eq!(status, StatusCode::CONFLICT);
    assert_eq!(body.0["code"], "capacity_policy_missing");
}

#[test]
fn a_build_without_local_models_says_so_instead_of_looking_like_an_outage() {
    assert!(llm_unavailable_gate(Some("ollama"), false).contains("--features ollama-provider"));
    assert!(llm_unavailable_gate(Some("ollama"), true).contains("LLM unavailable"));
    assert!(llm_unavailable_gate(Some("openrouter"), false).contains("LLM unavailable"));
}

#[tokio::test]
async fn only_a_blocked_finalize_call_reports_blocked_work() {
    let started = |tool: &str, input: Value| {
        finalizer_reports_blocked(
            &crate::runtime_control::CompletionEvent::tool_start_with_input(
                tool,
                "call",
                input,
                String::new(),
            ),
        )
    };
    assert_eq!(
        started("finalize_response", json!({"outcome":"blocked"})),
        Some(true)
    );
    assert_eq!(
        started("finalize_response", json!({"outcome":"completed"})),
        Some(false)
    );
    assert_eq!(
        started("finalize_response", json!({"message":"x"})),
        Some(false)
    );
    assert_eq!(started("read", json!({"outcome":"blocked"})), None);
}

#[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
async fn blocked_work_goes_to_a_person_and_is_never_done(pool: PgPool) {
    let (company_id, task_id) = seed_native_receipt_task(&pool, "native-blocked-work").await;
    let identity = NativeWorkerDispatchIdentity::new();
    begin_native_worker_dispatch(
        &pool,
        task_id,
        company_id,
        identity,
        "worker-test",
        "hsm_native_worker",
        crate::company_os::worker_lane::WorkerLane::Full,
    )
    .await
    .expect("begin native dispatch");
    // A repeated settlement must be recognised as the same one.
    for _ in 0..2 {
        settle_native_worker_run(
            &pool,
            task_id,
            company_id,
            identity,
            "worker-test",
            NativeWorkerTerminal::blocked("hsm_native_worker", Some("the invoice file is missing")),
        )
        .await
        .expect("settle blocked work");
    }
    let (run, summary, state, requires_human, reason): (
        String,
        Option<String>,
        String,
        bool,
        Option<String>,
    ) = sqlx::query_as(
        "SELECT run.status, run.summary, task.state, task.requires_human, task.status_reason \
         FROM agent_runs run JOIN tasks task ON task.id=run.task_id WHERE run.id=$1",
    )
    .bind(identity.run_id)
    .fetch_one(&pool)
    .await
    .expect("read the settled run");
    assert_eq!(run, "waiting");
    assert_eq!(summary.as_deref(), Some("the invoice file is missing"));
    assert!(
        !matches!(state.as_str(), "done" | "close_pending"),
        "{state}"
    );
    assert!(requires_human, "a person must see it in their inbox");
    assert_eq!(
        reason.as_deref(),
        Some(" | human_queue:the invoice file is missing"),
        "the agent's reason is recorded once"
    );
}
