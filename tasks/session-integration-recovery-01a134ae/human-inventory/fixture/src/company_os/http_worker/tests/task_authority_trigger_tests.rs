use super::*;

#[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
async fn auto_outcome_meta_stage_does_not_invert_native_task_run_lock_order(pool: PgPool) {
    let (company_id, task_id) =
        seed_native_receipt_task(&pool, "auto-stage-native-lock-order").await;
    let auto_run_id: Uuid = sqlx::query_scalar(
        r#"INSERT INTO agent_runs(company_id,task_id,external_system,status)
           VALUES($1,$2,'hsm_auto','running') RETURNING id"#,
    )
    .bind(company_id)
    .bind(task_id)
    .fetch_one(&pool)
    .await
    .expect("seed auto-dispatch authority");

    // Model the native admission critical section exactly where it already
    // owns the task row and is about to supersede the hsm_auto run.
    let mut native_tx = pool.begin().await.expect("begin native admission");
    let locked_task: Option<String> = sqlx::query_scalar(NATIVE_WORKER_TASK_LOCK_SQL)
        .bind(task_id)
        .bind(company_id)
        .fetch_optional(&mut *native_tx)
        .await
        .expect("lock native target task");
    assert_eq!(locked_task.as_deref(), Some("open"));

    // Stage the auto-dispatch terminal evidence concurrently. This UPDATE must
    // not seek the task lock: otherwise it owns run -> waits task while native
    // owns task -> waits run, forming the production deadlock cycle.
    let (stage_updated_tx, stage_updated_rx) = tokio::sync::oneshot::channel();
    let (stage_commit_tx, stage_commit_rx) = tokio::sync::oneshot::channel();
    let stage_pool = pool.clone();
    let stage = tokio::spawn(async move {
        let mut tx = stage_pool.begin().await?;
        sqlx::query(
            r#"UPDATE agent_runs
               SET meta=jsonb_set(meta,'{auto_dispatch_terminal}','{"succeeded":true}'::jsonb,true)
               WHERE id=$1 AND company_id=$2 AND task_id=$3
                 AND external_system='hsm_auto' AND status='running'"#,
        )
        .bind(auto_run_id)
        .bind(company_id)
        .bind(task_id)
        .execute(&mut *tx)
        .await?;
        let _ = stage_updated_tx.send(());
        let _ = stage_commit_rx.await;
        tx.commit().await
    });

    tokio::time::timeout(std::time::Duration::from_secs(2), stage_updated_rx)
        .await
        .expect("ordinary auto outcome metadata staging must not wait on the task row")
        .expect("auto outcome staging task stays alive");

    // The native writer may wait for the staged run-row update to commit, but
    // that is one-way waiting rather than a cycle. Release the stage and prove
    // the exact production supersession statement can finish.
    let (native_done_tx, mut native_done_rx) = tokio::sync::oneshot::channel();
    let native = tokio::spawn(async move {
        let result = sqlx::query(NATIVE_WORKER_SUPERSEDE_AUTO_DISPATCH_SQL)
            .bind(task_id)
            .bind(company_id)
            .bind(Uuid::new_v4())
            .bind(Uuid::new_v4())
            .fetch_all(&mut *native_tx)
            .await;
        let _ = native_done_tx.send(());
        match result {
            Ok(rows) => {
                native_tx.commit().await?;
                Ok::<usize, sqlx::Error>(rows.len())
            }
            Err(error) => Err(error),
        }
    });
    tokio::task::yield_now().await;
    assert!(
        native_done_rx.try_recv().is_err(),
        "native supersession should wait while the stage owns the run row"
    );
    let _ = stage_commit_tx.send(());
    stage
        .await
        .expect("auto outcome staging joins")
        .expect("auto outcome staging commits");
    let superseded = tokio::time::timeout(std::time::Duration::from_secs(2), native)
        .await
        .expect("native supersession must not deadlock")
        .expect("native supersession joins")
        .expect("native supersession commits");
    assert_eq!(superseded, 1);
}

#[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
async fn unregistered_running_lane_must_explicitly_disclaim_task_authority(pool: PgPool) {
    let (company_id, task_id) =
        seed_native_receipt_task(&pool, "unregistered-running-lane-authority").await;

    let unregistered = sqlx::query(
        r#"INSERT INTO agent_runs(company_id,task_id,external_system,status)
           VALUES($1,$2,'future_worker_lane','running')"#,
    )
    .bind(company_id)
    .bind(task_id)
    .execute(&pool)
    .await
    .expect_err("an unregistered running task lane cannot acquire implicit authority");
    assert_eq!(
        unregistered
            .as_database_error()
            .and_then(|error| error.code())
            .as_deref(),
        Some("23514")
    );

    sqlx::query(
        r#"INSERT INTO agent_runs(company_id,task_id,external_system,status,meta)
           VALUES(
               $1,$2,'future_worker_lane','running',
               '{"task_lifecycle_authority":"none"}'::jsonb
           )"#,
    )
    .bind(company_id)
    .bind(task_id)
    .execute(&pool)
    .await
    .expect("an unregistered observational lane may explicitly disclaim authority");
}

#[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
async fn concurrent_registered_inserts_have_one_database_authority_winner(pool: PgPool) {
    let (company_id, task_id) =
        seed_native_receipt_task(&pool, "concurrent-database-authority-winner").await;
    let barrier = std::sync::Arc::new(tokio::sync::Barrier::new(3));

    let native_pool = pool.clone();
    let native_barrier = barrier.clone();
    let native = tokio::spawn(async move {
        native_barrier.wait().await;
        sqlx::query(
            r#"INSERT INTO agent_runs(company_id,task_id,external_system,status)
               VALUES($1,$2,'hsm','running')"#,
        )
        .bind(company_id)
        .bind(task_id)
        .execute(&native_pool)
        .await
    });

    let external_pool = pool.clone();
    let external_barrier = barrier.clone();
    let external = tokio::spawn(async move {
        external_barrier.wait().await;
        sqlx::query(
            r#"INSERT INTO agent_runs(company_id,task_id,external_system,status)
               VALUES($1,$2,'external_adapter','running')"#,
        )
        .bind(company_id)
        .bind(task_id)
        .execute(&external_pool)
        .await
    });

    barrier.wait().await;
    let native = native.await.expect("native insert joins");
    let external = external.await.expect("external insert joins");
    assert_ne!(
        native.is_ok(),
        external.is_ok(),
        "exactly one insert must win"
    );
    let loser = native.err().or_else(|| external.err()).expect("one loser");
    assert_eq!(
        loser
            .as_database_error()
            .and_then(|error| error.code())
            .as_deref(),
        Some("23505")
    );

    let authorities: i64 = sqlx::query_scalar(
        r#"SELECT count(*) FROM agent_runs
           WHERE company_id=$1 AND task_id=$2 AND status='running'
             AND external_system IN ('hsm','hsm_auto','external_adapter')
             AND COALESCE(meta->>'task_lifecycle_authority','canonical') <> 'none'"#,
    )
    .bind(company_id)
    .bind(task_id)
    .fetch_one(&pool)
    .await
    .expect("count canonical authority winner");
    assert_eq!(authorities, 1);
}
