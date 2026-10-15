use super::*;

#[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
async fn break_glass_requires_resolved_active_owner_and_company_cascade_survives(pool: PgPool) {
    let (company_id, task_id) = seed(&pool, "terminal-break-glass-authority").await;
    link_bead_to_task(
        &pool,
        company_id,
        "hsm-terminal-break-glass-authority",
        task_id,
        "test",
        "owner",
    )
    .await
    .unwrap();
    let governance = owner_governance("owner", Uuid::new_v4());
    let mut tx = pool.begin().await.unwrap();
    let refusal = break_glass_task_terminal_tx(
        &mut tx,
        TerminalBreakGlassRequest {
            company_id,
            task_id,
            target_state: TerminalTaskState::Closed,
            expected_run_id: None,
            actor: "owner",
            reason: "Authority check under test.",
            idempotency_key: "terminal-break-glass-authority",
            principal_token_hash: TEST_OWNER_TOKEN_HASH,
            governance: &governance,
        },
    )
    .await
    .unwrap()
    .unwrap_err();
    assert_eq!(refusal, TerminalBreakGlassRefusal::AuthorityRequired);
    tx.rollback().await.unwrap();

    let owner_id: Uuid = sqlx::query_scalar(
        "INSERT INTO company_agents(company_id,name,role,title,status) VALUES($1,'owner','owner','Owner','active') RETURNING id",
    )
    .bind(company_id)
    .fetch_one(&pool)
    .await
    .unwrap();
    let binding_id: Uuid = sqlx::query_scalar(
        "INSERT INTO agent_bindings(company_id,label,runtime_kind) VALUES($1,'owner','test') RETURNING id",
    )
    .bind(company_id)
    .fetch_one(&pool)
    .await
    .unwrap();
    let binding_token_id: Uuid = sqlx::query_scalar(
        "INSERT INTO company_principal_tokens(company_id,principal,token_hash,created_by,principal_kind,principal_id) VALUES($1,'owner',$2,'test','agent_binding',$3) RETURNING id",
    )
    .bind(company_id)
    .bind(TEST_BINDING_TOKEN_HASH)
    .bind(binding_id)
    .fetch_one(&pool)
    .await
    .unwrap();
    let binding_governance = owner_governance("owner", binding_token_id);
    let mut collision_tx = pool.begin().await.unwrap();
    let collision = break_glass_task_terminal_tx(
        &mut collision_tx,
        TerminalBreakGlassRequest {
            company_id,
            task_id,
            target_state: TerminalTaskState::Closed,
            expected_run_id: None,
            actor: "owner",
            reason: "Authority check under test.",
            idempotency_key: "terminal-break-glass-authority",
            principal_token_hash: TEST_BINDING_TOKEN_HASH,
            governance: &binding_governance,
        },
    )
    .await
    .unwrap()
    .unwrap_err();
    assert_eq!(collision, TerminalBreakGlassRefusal::AuthorityRequired);
    collision_tx.rollback().await.unwrap();

    let owner_token_id: Uuid = sqlx::query_scalar(
        "INSERT INTO company_principal_tokens(company_id,principal,token_hash,created_by,principal_kind,principal_id) VALUES($1,'owner',$2,'test','company_agent',$3) RETURNING id",
    )
    .bind(company_id)
    .bind(TEST_OWNER_TOKEN_HASH)
    .bind(owner_id)
    .fetch_one(&pool)
    .await
    .unwrap();
    let owner_governance = owner_governance("owner", owner_token_id);
    let run_id = successful_run(&pool, company_id, task_id).await;
    stamp_completion(
        &pool,
        company_id,
        "hsm-terminal-break-glass-authority",
        run_id,
        "owner",
    )
    .await
    .unwrap();
    sqlx::query("UPDATE tasks SET state='close_pending',terminal_run_id=$2 WHERE id=$1")
        .bind(task_id)
        .bind(run_id)
        .execute(&pool)
        .await
        .unwrap();
    let mut authorized_tx = pool.begin().await.unwrap();
    break_glass_task_terminal_tx(
        &mut authorized_tx,
        TerminalBreakGlassRequest {
            company_id,
            task_id,
            target_state: TerminalTaskState::Closed,
            expected_run_id: Some(run_id),
            actor: "owner",
            reason: "Authority check under test.",
            idempotency_key: "terminal-break-glass-authority",
            principal_token_hash: TEST_OWNER_TOKEN_HASH,
            governance: &owner_governance,
        },
    )
    .await
    .unwrap()
    .unwrap();
    authorized_tx.commit().await.unwrap();

    let mut colliding_replay_tx = pool.begin().await.unwrap();
    let colliding_replay = break_glass_task_terminal_tx(
        &mut colliding_replay_tx,
        TerminalBreakGlassRequest {
            company_id,
            task_id,
            target_state: TerminalTaskState::Closed,
            expected_run_id: Some(run_id),
            actor: "owner",
            reason: "Authority check under test.",
            idempotency_key: "terminal-break-glass-authority",
            principal_token_hash: TEST_BINDING_TOKEN_HASH,
            governance: &binding_governance,
        },
    )
    .await
    .unwrap()
    .unwrap_err();
    assert_eq!(
        colliding_replay,
        TerminalBreakGlassRefusal::AuthorityRequired
    );
    colliding_replay_tx.rollback().await.unwrap();

    sqlx::query("DELETE FROM companies WHERE id=$1")
        .bind(company_id)
        .execute(&pool)
        .await
        .expect("company cascade must retain its existing behavior");
}

#[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
async fn break_glass_canonicalizes_credential_shaped_evidence(pool: PgPool) {
    let (company_id, task_id) = seed(&pool, "terminal-break-glass-redaction").await;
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
    let credential = "sk_live_aB3dE9fG2hJ8kL4mN7pQ1rS5tU0vW6xY";
    link_bead_to_task(&pool, company_id, credential, task_id, "test", "owner")
        .await
        .unwrap();
    let reason = format!("Operator pasted {credential} during the incident.");
    let run_id = successful_run(&pool, company_id, task_id).await;
    stamp_completion(&pool, company_id, credential, run_id, "owner")
        .await
        .unwrap();
    sqlx::query("UPDATE tasks SET state='close_pending',terminal_run_id=$2 WHERE id=$1")
        .bind(task_id)
        .bind(run_id)
        .execute(&pool)
        .await
        .unwrap();
    let governance = owner_governance("owner", token_id);
    let mut tx = pool.begin().await.unwrap();
    let outcome = break_glass_task_terminal_tx(
        &mut tx,
        TerminalBreakGlassRequest {
            company_id,
            task_id,
            target_state: TerminalTaskState::Done,
            expected_run_id: Some(run_id),
            actor: "owner",
            reason: &reason,
            idempotency_key: "terminal-break-glass-redaction",
            principal_token_hash: TEST_OWNER_TOKEN_HASH,
            governance: &governance,
        },
    )
    .await
    .unwrap()
    .unwrap();
    tx.commit().await.unwrap();

    assert!(!outcome.evidence.reason.contains(credential));
    assert_eq!(
        outcome.evidence.residual_inconsistency[0]["bead_id"],
        "[redacted]"
    );
    let payload: Value = sqlx::query_scalar("SELECT payload FROM governance_events WHERE id=$1")
        .bind(outcome.evidence.receipt_id)
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(payload["reason"], outcome.evidence.reason);
    assert_eq!(
        payload["residual_inconsistency"],
        outcome.evidence.residual_inconsistency
    );
    assert!(!payload.to_string().contains(credential));
}
