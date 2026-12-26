#[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
async fn nullable_run_task_binding_distinguishes_present_run_from_missing_run(pool: PgPool) {
    let company_id: Uuid = sqlx::query_scalar(
        "INSERT INTO companies(slug,display_name) VALUES('run-seq-unbound','Unbound') RETURNING id",
    )
    .fetch_one(&pool)
    .await
    .expect("seed company");
    let run_id: Uuid = sqlx::query_scalar(
        "INSERT INTO agent_runs(company_id,task_id,status) VALUES($1,NULL,'running') RETURNING id",
    )
    .bind(company_id)
    .fetch_one(&pool)
    .await
    .expect("seed unbound run");

    let present = lookup_run_task_binding(&pool, run_id, company_id)
        .await
        .expect("lookup present run")
        .expect("run row must be present");
    assert_eq!(present.task_id, None, "task binding itself is nullable");
    let missing = lookup_run_task_binding(&pool, Uuid::new_v4(), company_id)
        .await
        .expect("lookup absent run");
    assert!(
        missing.is_none(),
        "absent run remains a distinct outer None"
    );

    let event = append(&pool, run_id, company_id, present.task_id, &test_body(2))
        .await
        .expect("present unbound run accepts a run event");
    assert_eq!(event.run_id, run_id);
    let stored_task_id: Option<Uuid> =
        sqlx::query_scalar("SELECT task_id FROM run_execution_events WHERE id=$1")
            .bind(event.id)
            .fetch_one(&pool)
            .await
            .expect("stored event task binding remains null");
    assert_eq!(stored_task_id, None);
}

#[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
async fn run_event_sequence_rejects_wrong_tenant_without_consuming_sequence(pool: PgPool) {
    let (company_id, task_id, run_id) = seed_run(&pool, "run-seq-owner").await;
    let other_company_id: Uuid = sqlx::query_scalar(
        "INSERT INTO companies(slug,display_name) VALUES('run-seq-other','Other') RETURNING id",
    )
    .fetch_one(&pool)
    .await
    .expect("seed other company");

    let result = append(
        &pool,
        run_id,
        other_company_id,
        Some(task_id),
        &test_body(0),
    )
    .await;
    assert!(
        result.is_err(),
        "wrong-tenant append must propagate an error"
    );

    let event_count: i64 =
        sqlx::query_scalar("SELECT count(*) FROM run_execution_events WHERE run_id=$1")
            .bind(run_id)
            .fetch_one(&pool)
            .await
            .unwrap();
    let parent_counter: i64 = sqlx::query_scalar(
        "SELECT next_event_seq FROM agent_runs WHERE id=$1 AND company_id=$2 AND task_id=$3",
    )
    .bind(run_id)
    .bind(company_id)
    .bind(task_id)
    .fetch_one(&pool)
    .await
    .expect("run parent counter must exist");
    assert_eq!(event_count, 0);
    assert_eq!(parent_counter, 0);
}
