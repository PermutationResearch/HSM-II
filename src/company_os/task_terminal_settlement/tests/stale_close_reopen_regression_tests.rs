use super::*;

#[sqlx::test(migrations = "./migrations")]
async fn prepared_close_cannot_settle_or_start_after_a_new_terminal_run(pool: PgPool) {
    let (company_id, task_id) = seed(&pool, "terminal-stale-prepared-close").await;
    let bead_id = "hsm-terminal-stale-prepared-close";
    link_bead_to_task(&pool, company_id, bead_id, task_id, "test", "owner")
        .await
        .unwrap();
    let run_a = successful_run(&pool, company_id, task_id).await;
    stamp_completion(&pool, company_id, bead_id, run_a, "owner")
        .await
        .unwrap();
    sqlx::query("UPDATE tasks SET state='close_pending',terminal_run_id=$2 WHERE id=$1")
        .bind(task_id)
        .bind(run_a)
        .execute(&pool)
        .await
        .unwrap();
    let (executing_a, _) = prepare(
        &pool,
        PrepareRequest {
            company_id,
            bead_id,
            task_id,
            run_id: Some(run_a),
            operation: Operation::Close,
            idempotency_key: "stale-close-a-executing",
            actor: "owner",
        },
    )
    .await
    .unwrap();
    begin_execution(
        &pool,
        company_id,
        executing_a.id,
        "stale-close-a-execution",
        "console",
        "v1",
    )
    .await
    .unwrap();
    let (prepared_a, _) = prepare(
        &pool,
        PrepareRequest {
            company_id,
            bead_id,
            task_id,
            run_id: Some(run_a),
            operation: Operation::Close,
            idempotency_key: "stale-close-a-prepared",
            actor: "owner",
        },
    )
    .await
    .unwrap();

    assert!(
        sqlx::query("UPDATE tasks SET state='open' WHERE id=$1")
            .bind(task_id)
            .execute(&pool)
            .await
            .is_err()
    );
    let owner_id: Uuid = sqlx::query_scalar(
        "INSERT INTO company_agents(company_id,name,role,title,status) VALUES($1,'owner','owner','Owner','active') RETURNING id",
    )
    .bind(company_id)
    .fetch_one(&pool)
    .await
    .unwrap();
    let token_id: Uuid = sqlx::query_scalar(
        "INSERT INTO company_principal_tokens(company_id,principal,token_hash,created_by,principal_kind,principal_id) VALUES($1,'owner',$2,'test','company_agent',$3) RETURNING id",
    )
    .bind(company_id)
    .bind(TEST_OWNER_TOKEN_HASH)
    .bind(owner_id)
    .fetch_one(&pool)
    .await
    .unwrap();
    let governance = owner_governance("owner", token_id);
    let mut break_glass = pool.begin().await.unwrap();
    break_glass_task_terminal_tx(
        &mut break_glass,
        TerminalBreakGlassRequest {
            company_id,
            task_id,
            target_state: TerminalTaskState::Done,
            expected_run_id: Some(run_a),
            actor: "owner",
            reason: "Retire the exact pending run before explicitly reopening this task.",
            idempotency_key: "stale-close-break-glass-run-a",
            principal_token_hash: TEST_OWNER_TOKEN_HASH,
            governance: &governance,
        },
    )
    .await
    .unwrap()
    .unwrap();
    break_glass.commit().await.unwrap();

    sqlx::query("UPDATE tasks SET state='open' WHERE id=$1")
        .bind(task_id)
        .execute(&pool)
        .await
        .unwrap();
    sqlx::query("UPDATE tasks SET state='in_progress' WHERE id=$1")
        .bind(task_id)
        .execute(&pool)
        .await
        .unwrap();
    let run_b = successful_run(&pool, company_id, task_id).await;
    stamp_completion(&pool, company_id, bead_id, run_b, "owner")
        .await
        .unwrap();
    sqlx::query("UPDATE tasks SET state='close_pending',terminal_run_id=$2 WHERE id=$1")
        .bind(task_id)
        .bind(run_b)
        .execute(&pool)
        .await
        .unwrap();

    let stale_begin = begin_execution(
        &pool,
        company_id,
        prepared_a.id,
        "stale-close-a-prepared-execution",
        "console",
        "v1",
    )
    .await
    .unwrap_err();
    assert!(stale_begin.contains("stale"));
    let stale_settle = settle_execution(
        &pool,
        company_id,
        executing_a.id,
        ExecutionObservation {
            classification: "applied".into(),
            external_status: Some("closed".into()),
            exit_code: Some(0),
            result_digest: Some("a".repeat(64)),
            gate_evidence_digest: Some("b".repeat(64)),
        },
    )
    .await
    .unwrap_err();
    assert!(stale_settle.contains("stale"), "{stale_settle}");
    let stale_replay = begin_execution(
        &pool,
        company_id,
        executing_a.id,
        "stale-close-a-execution",
        "console",
        "v1",
    )
    .await
    .unwrap_err();
    assert!(stale_replay.contains("stale"));
    let context: (String, Option<Uuid>) =
        sqlx::query_as("SELECT state,terminal_run_id FROM tasks WHERE id=$1")
            .bind(task_id)
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(context, ("close_pending".into(), Some(run_b)));
}
