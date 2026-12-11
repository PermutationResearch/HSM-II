use uuid::Uuid;

/// Regression for the accumulation of "Governed agent session · <model>"
/// parent tasks: a governed subagent-capable run auto-creates a server-owned
/// parent task, and that anchor must close when the run reaches terminal.
#[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
async fn terminal_run_closes_its_auto_parent_task(pool: sqlx::PgPool) {
    let company: Uuid = sqlx::query_scalar(
        "INSERT INTO companies(slug,display_name) VALUES('auto-parent-close','Auto parent close') RETURNING id",
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    let parent: Uuid = sqlx::query_scalar(
        "INSERT INTO tasks(company_id,title,state,display_number) VALUES($1,'Governed agent session · test','open',1) RETURNING id",
    )
    .bind(company)
    .fetch_one(&pool)
    .await
    .unwrap();
    let run: Uuid = sqlx::query_scalar(
        r#"INSERT INTO agent_runs_stored(company_id,task_id,external_system,status,started_at,meta)
           VALUES($1,$2,'hsm','running',now(),
                  jsonb_build_object(
                    'auto_parent_task_id',$2::text,
                    'task_lifecycle_authority','none',
                    'result_classification','observational_nonterminal'))
           RETURNING id"#,
    )
    .bind(company)
    .bind(parent)
    .fetch_one(&pool)
    .await
    .unwrap();

    sqlx::query("UPDATE agent_runs_stored SET status='success', finished_at=now() WHERE id=$1")
        .bind(run)
        .execute(&pool)
        .await
        .unwrap();

    let state: String = sqlx::query_scalar("SELECT state FROM tasks WHERE id=$1")
        .bind(parent)
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(state, "cancelled");

    // The close must be event-sourced, not a bare projection flip.
    let last_event: String = sqlx::query_scalar(
        "SELECT event_type FROM company_task_state_events WHERE task_id=$1 ORDER BY aggregate_version DESC LIMIT 1",
    )
    .bind(parent)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(last_event, "task_state_changed.v1");
}

/// Already-terminal parents are left untouched, so replay and double
/// finalization stay idempotent.
#[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
async fn terminal_run_leaves_an_already_closed_parent_untouched(pool: sqlx::PgPool) {
    let company: Uuid = sqlx::query_scalar(
        "INSERT INTO companies(slug,display_name) VALUES('auto-parent-idempotent','Auto parent idempotent') RETURNING id",
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    let parent: Uuid = sqlx::query_scalar(
        "INSERT INTO tasks(company_id,title,state,display_number) VALUES($1,'Governed agent session · done','done',1) RETURNING id",
    )
    .bind(company)
    .fetch_one(&pool)
    .await
    .unwrap();
    let run: Uuid = sqlx::query_scalar(
        r#"INSERT INTO agent_runs_stored(company_id,task_id,external_system,status,started_at,meta)
           VALUES($1,$2,'hsm','running',now(),jsonb_build_object('auto_parent_task_id',$2::text))
           RETURNING id"#,
    )
    .bind(company)
    .bind(parent)
    .fetch_one(&pool)
    .await
    .unwrap();

    sqlx::query("UPDATE agent_runs_stored SET status='error', finished_at=now() WHERE id=$1")
        .bind(run)
        .execute(&pool)
        .await
        .unwrap();

    let state: String = sqlx::query_scalar("SELECT state FROM tasks WHERE id=$1")
        .bind(parent)
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(state, "done");
}
