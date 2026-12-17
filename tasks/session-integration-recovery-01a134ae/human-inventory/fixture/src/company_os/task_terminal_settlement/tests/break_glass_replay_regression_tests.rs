use super::*;

#[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
async fn exact_worker_replay_is_acknowledged_only_for_current_break_glass_generation(pool: PgPool) {
    let (company_id, task_id) = seed(&pool, "terminal-break-glass-worker-replay").await;
    let bead_id = "hsm-terminal-break-glass-worker-replay";
    link_bead_to_task(&pool, company_id, bead_id, task_id, "test", "owner")
        .await
        .unwrap();
    let run_id = successful_run(&pool, company_id, task_id).await;
    stamp_completion(&pool, company_id, bead_id, run_id, "owner")
        .await
        .unwrap();
    sqlx::query("UPDATE tasks SET state='close_pending',terminal_run_id=$2 WHERE id=$1")
        .bind(task_id)
        .bind(run_id)
        .execute(&pool)
        .await
        .unwrap();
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
    let mut break_glass_tx = pool.begin().await.unwrap();
    break_glass_task_terminal_tx(
        &mut break_glass_tx,
        TerminalBreakGlassRequest {
            company_id,
            task_id,
            target_state: TerminalTaskState::Done,
            expected_run_id: Some(run_id),
            actor: "owner",
            reason: "Operator accepts external settlement inconsistency for replay test.",
            idempotency_key: "break-glass-worker-replay",
            principal_token_hash: TEST_OWNER_TOKEN_HASH,
            governance: &governance,
        },
    )
    .await
    .unwrap()
    .unwrap();
    break_glass_tx.commit().await.unwrap();

    let mut replay_tx = pool.begin().await.unwrap();
    assert!(
        terminal_replay_is_acknowledged_tx(&mut replay_tx, company_id, task_id, run_id)
            .await
            .unwrap()
    );
    replay_tx.rollback().await.unwrap();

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
    let mut second_break_glass_tx = pool.begin().await.unwrap();
    break_glass_task_terminal_tx(
        &mut second_break_glass_tx,
        TerminalBreakGlassRequest {
            company_id,
            task_id,
            target_state: TerminalTaskState::Done,
            expected_run_id: Some(run_b),
            actor: "owner",
            reason: "Operator accepts the successor generation inconsistency.",
            idempotency_key: "break-glass-worker-replay-generation-b",
            principal_token_hash: TEST_OWNER_TOKEN_HASH,
            governance: &governance,
        },
    )
    .await
    .unwrap()
    .unwrap();
    second_break_glass_tx.commit().await.unwrap();

    let mut stale_replay_tx = pool.begin().await.unwrap();
    assert!(
        !terminal_replay_is_acknowledged_tx(&mut stale_replay_tx, company_id, task_id, run_id)
            .await
            .unwrap()
    );
    assert!(
        terminal_replay_is_acknowledged_tx(&mut stale_replay_tx, company_id, task_id, run_b)
            .await
            .unwrap()
    );
    stale_replay_tx.rollback().await.unwrap();
}
