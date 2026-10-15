use super::*;

async fn stage_close_pending(pool: &PgPool, company_id: Uuid, task_id: Uuid) -> Uuid {
    let run_id: Uuid = sqlx::query_scalar(
        r#"INSERT INTO agent_runs(company_id,task_id,status,external_system)
           VALUES($1,$2,'settlement_pending','close-pending-state-test')
           RETURNING id"#,
    )
    .bind(company_id)
    .bind(task_id)
    .fetch_one(pool)
    .await
    .unwrap();
    sqlx::query(
        "UPDATE tasks SET state='close_pending',terminal_run_id=$2 WHERE company_id=$1 AND id=$3",
    )
    .bind(company_id)
    .bind(run_id)
    .bind(task_id)
    .execute(pool)
    .await
    .unwrap();
    run_id
}

#[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
async fn generic_state_writers_cannot_orphan_close_pending_projections(pool: PgPool) {
    let (company_id, task_id) = test_company_and_task(&pool, "close-pending-api-fence").await;
    let run_id = stage_close_pending(&pool, company_id, task_id).await;
    let state = ConsoleState::new(
        std::path::PathBuf::from("/tmp/hsm-close-pending-api-fence"),
        Some(pool.clone()),
    );
    let headers = owner_headers(&pool, company_id, "owner").await;

    for target in [
        "open",
        "blocked",
        "waiting_admin",
        "cancelled",
        "in_progress",
    ] {
        let refused = patch_task_state(
            State(state.clone()),
            Path(task_id),
            headers.clone(),
            Json(PatchTaskStateBody {
                state: target.into(),
                actor: "owner".into(),
                expected_state: None,
                expected_version: None,
                reason: None,
                source_revision: None,
                source_channel_id: None,
                source_message_id: None,
                webauthn_ceremony_id: None,
                webauthn_response: None,
            }),
        )
        .await
        .unwrap_err();
        assert_eq!(refused.0, StatusCode::CONFLICT, "API accepted {target}");

        let direct = sqlx::query("UPDATE tasks SET state=$2 WHERE id=$1")
            .bind(task_id)
            .bind(target)
            .execute(&pool)
            .await;
        assert!(direct.is_err(), "database accepted {target}");

        let context: (String, Option<Uuid>) =
            sqlx::query_as("SELECT state,terminal_run_id FROM tasks WHERE id=$1")
                .bind(task_id)
                .fetch_one(&pool)
                .await
                .unwrap();
        assert_eq!(context, ("close_pending".into(), Some(run_id)));
        let run_status: String = sqlx::query_scalar("SELECT status FROM agent_runs WHERE id=$1")
            .bind(run_id)
            .fetch_one(&pool)
            .await
            .unwrap();
        assert_eq!(run_status, "settlement_pending");
    }
}

#[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
async fn close_pending_entry_refuses_a_mismatched_existing_snapshot(pool: PgPool) {
    let (company_id, task_id) = test_company_and_task(&pool, "close-pending-snapshot-fence").await;
    let pending_run: Uuid = sqlx::query_scalar(
        "INSERT INTO agent_runs(company_id,task_id,status) VALUES($1,$2,'settlement_pending') RETURNING id",
    )
    .bind(company_id)
    .bind(task_id)
    .fetch_one(&pool)
    .await
    .unwrap();
    let stale_run: Uuid = sqlx::query_scalar(
        "INSERT INTO agent_runs(company_id,task_id,status,finished_at) VALUES($1,$2,'success',now()) RETURNING id",
    )
    .bind(company_id)
    .bind(task_id)
    .fetch_one(&pool)
    .await
    .unwrap();
    sqlx::query(
        r#"INSERT INTO task_run_snapshots(
               task_id,company_id,run_id,run_status,finished_at,log_tail
           ) VALUES($1,$2,$3,'success',now(),'stale result')"#,
    )
    .bind(task_id)
    .bind(company_id)
    .bind(stale_run)
    .execute(&pool)
    .await
    .unwrap();

    let refused =
        sqlx::query("UPDATE tasks SET state='close_pending',terminal_run_id=$2 WHERE id=$1")
            .bind(task_id)
            .bind(pending_run)
            .execute(&pool)
            .await;
    assert!(refused.is_err());
    let unchanged: (String, Option<Uuid>, String) = sqlx::query_as(
        r#"SELECT task.state,task.terminal_run_id,snapshot.run_status
           FROM tasks task
           JOIN task_run_snapshots snapshot ON snapshot.task_id=task.id
           WHERE task.id=$1"#,
    )
    .bind(task_id)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(unchanged, ("open".into(), None, "success".into()));
}
