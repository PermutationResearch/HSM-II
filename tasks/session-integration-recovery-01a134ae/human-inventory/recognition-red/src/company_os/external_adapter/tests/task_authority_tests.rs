use super::*;

#[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
async fn native_dispatch_refuses_existing_external_task_authority(pool: PgPool) {
    let (company_id, task_id) = seed_wake_task(&pool, "native-refuses-external-authority").await;
    let external_run_id: Uuid = sqlx::query_scalar(
        r#"INSERT INTO agent_runs(company_id,task_id,external_system,status)
           VALUES($1,$2,'external_adapter','running') RETURNING id"#,
    )
    .bind(company_id)
    .bind(task_id)
    .fetch_one(&pool)
    .await
    .expect("seed authoritative external run");
    sqlx::query(
        "UPDATE tasks SET state='in_progress',checked_out_by='external-worker',checked_out_until=now()+interval '5 minutes' WHERE id=$1",
    )
    .bind(task_id)
    .execute(&pool)
    .await
    .expect("activate externally owned task");

    let result = crate::company_os::http_worker::begin_native_worker_dispatch_for_test(
        &pool,
        task_id,
        company_id,
        "external-worker",
    )
    .await;
    assert!(
        result.is_err(),
        "native lane must not duplicate external authority"
    );
    let (external_status, native_runs): (String, i64) = sqlx::query_as(
        r#"SELECT status,
                  (SELECT count(*) FROM agent_runs native
                   WHERE native.company_id=$1 AND native.task_id=$2
                     AND native.external_system='hsm' AND native.status='running')
           FROM agent_runs WHERE id=$3"#,
    )
    .bind(company_id)
    .bind(task_id)
    .bind(external_run_id)
    .fetch_one(&pool)
    .await
    .expect("load unchanged external authority");
    assert_eq!(external_status, "running");
    assert_eq!(native_runs, 0);
}

#[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
async fn external_wake_refuses_existing_native_task_authority(pool: PgPool) {
    let (company_id, task_id) = seed_wake_task(&pool, "external-refuses-native-authority").await;
    sqlx::query(
        r#"INSERT INTO agent_runs(company_id,task_id,external_system,status)
           VALUES($1,$2,'hsm','running')"#,
    )
    .bind(company_id)
    .bind(task_id)
    .execute(&pool)
    .await
    .expect("seed authoritative native run");
    sqlx::query(
        "UPDATE tasks SET state='in_progress',checked_out_by='external-worker',checked_out_until=now()+interval '5 minutes' WHERE id=$1",
    )
    .bind(task_id)
    .execute(&pool)
    .await
    .expect("activate native-owned task");

    let refusal = dispatch_external_wake(&pool, company_id, noop_wake(task_id))
        .await
        .expect_err("external lane must not duplicate native authority");
    assert_eq!(refusal.status_code(), StatusCode::CONFLICT);
    assert_eq!(
        refusal.to_string(),
        "external task admission refused: authoritative_execution_running"
    );
    let external_runs: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM agent_runs WHERE company_id=$1 AND task_id=$2 AND external_system='external_adapter'",
    )
    .bind(company_id)
    .bind(task_id)
    .fetch_one(&pool)
    .await
    .expect("count refused external runs");
    assert_eq!(external_runs, 0);
}

#[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
async fn concurrent_native_and_external_admission_create_one_authoritative_run(pool: PgPool) {
    let (company_id, task_id) = seed_wake_task(&pool, "native-external-one-authority").await;
    let barrier = std::sync::Arc::new(tokio::sync::Barrier::new(3));
    let native_pool = pool.clone();
    let native_barrier = barrier.clone();
    let native = tokio::spawn(async move {
        native_barrier.wait().await;
        crate::company_os::http_worker::begin_native_worker_dispatch_for_test(
            &native_pool,
            task_id,
            company_id,
            "external-worker",
        )
        .await
    });
    let external_pool = pool.clone();
    let external_barrier = barrier.clone();
    let external = tokio::spawn(async move {
        external_barrier.wait().await;
        dispatch_external_wake(&external_pool, company_id, noop_wake(task_id)).await
    });
    barrier.wait().await;
    let native_succeeded = native.await.expect("native admission joins").is_ok();
    let external_succeeded = external.await.expect("external admission joins").is_ok();
    assert_ne!(
        native_succeeded, external_succeeded,
        "exactly one authoritative lane must win"
    );

    let authoritative_runs: i64 = sqlx::query_scalar(
        r#"SELECT count(*) FROM agent_runs
           WHERE company_id=$1 AND task_id=$2 AND status='running'
             AND external_system IN ('hsm','hsm_auto','external_adapter')
             AND COALESCE(meta->>'task_lifecycle_authority','canonical') <> 'none'"#,
    )
    .bind(company_id)
    .bind(task_id)
    .fetch_one(&pool)
    .await
    .expect("count authoritative task runs");
    assert_eq!(authoritative_runs, 1);
}

#[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
async fn database_trigger_enforces_one_canonical_running_authority_per_task(pool: PgPool) {
    let (company_id, task_id) = seed_wake_task(&pool, "database-one-task-authority").await;
    let canonical_run_id: Uuid = sqlx::query_scalar(
        r#"INSERT INTO agent_runs(company_id,task_id,external_system,status)
           VALUES($1,$2,'hsm','running') RETURNING id"#,
    )
    .bind(company_id)
    .bind(task_id)
    .fetch_one(&pool)
    .await
    .expect("seed canonical running authority");

    let duplicate_error = sqlx::query(
        r#"INSERT INTO agent_runs(company_id,task_id,external_system,status)
           VALUES($1,$2,'external_adapter','running')"#,
    )
    .bind(company_id)
    .bind(task_id)
    .execute(&pool)
    .await
    .expect_err("database must reject a second canonical running authority");
    assert_eq!(
        duplicate_error
            .as_database_error()
            .and_then(|error| error.code())
            .as_deref(),
        Some("23505")
    );

    sqlx::query(
        r#"INSERT INTO agent_runs(company_id,task_id,external_system,status,meta)
           VALUES($1,$2,'hsm_auto','running','{"task_lifecycle_authority":"none"}'::jsonb)"#,
    )
    .bind(company_id)
    .bind(task_id)
    .execute(&pool)
    .await
    .expect("observational running row is not canonical task authority");

    let transition =
        sqlx::query("UPDATE agent_runs SET status='success',finished_at=now() WHERE id=$1")
            .bind(canonical_run_id)
            .execute(&pool)
            .await
            .expect("canonical authority can transition away from running");
    assert_eq!(transition.rows_affected(), 1);
}
