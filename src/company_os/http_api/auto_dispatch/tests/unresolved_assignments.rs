use super::*;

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

    super::super::super::canonical_auto_dispatch_eligible_tasks(&runtime_pool, &state).await;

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
