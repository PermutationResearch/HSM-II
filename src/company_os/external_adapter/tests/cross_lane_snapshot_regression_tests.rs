use super::*;

#[sqlx::test(migrations = "./migrations")]
async fn external_admission_clears_stale_native_snapshot_before_linked_success(pool: PgPool) {
    let (company_id, task_id) = seed_wake_task(&pool, "external-cross-lane-snapshot-reset").await;
    let bead_id = "hsm-external-cross-lane-snapshot-reset";
    link_wake_task(&pool, company_id, task_id, bead_id).await;
    settle_wake_claim(&pool, company_id, task_id, bead_id).await;

    let stale_run_id: Uuid = sqlx::query_scalar(
        r#"INSERT INTO agent_runs(company_id,task_id,external_system,status,finished_at)
           VALUES($1,$2,'hsm','success',now()) RETURNING id"#,
    )
    .bind(company_id)
    .bind(task_id)
    .fetch_one(&pool)
    .await
    .expect("seed stale native run");
    let stale_generation = Uuid::new_v4();
    sqlx::query(
        r#"INSERT INTO task_run_snapshots(
               task_id,company_id,run_id,dispatch_generation,run_status,
               tool_calls,log_tail,finished_at
           ) VALUES($1,$2,$3,$4,'success',7,'stale native result',now())"#,
    )
    .bind(task_id)
    .bind(company_id)
    .bind(stale_run_id)
    .bind(stale_generation)
    .execute(&pool)
    .await
    .expect("seed stale native snapshot");

    let dispatched = dispatch_external_wake(&pool, company_id, noop_wake(task_id))
        .await
        .expect("dispatch linked external wake across lanes");
    let run_id =
        Uuid::parse_str(dispatched["run"]["id"].as_str().expect("run id")).expect("valid run id");
    let snapshot_count: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM task_run_snapshots WHERE company_id=$1 AND task_id=$2",
    )
    .bind(company_id)
    .bind(task_id)
    .fetch_one(&pool)
    .await
    .expect("verify stale snapshot reset");
    assert_eq!(
        snapshot_count, 0,
        "external admission clears stale telemetry"
    );

    let state = ConsoleState::new(
        std::path::PathBuf::from("/tmp/hsm-external-cross-lane-snapshot-reset"),
        Some(pool.clone()),
    );
    let late_native = crate::company_os::post_task_run_telemetry(
        State(state.clone()),
        Path(task_id),
        Json(crate::company_os::PostRunTelemetryBody {
            run_status: Some("success".into()),
            expected_run_status: Some("success".into()),
            expected_run_id: Some(stale_run_id),
            expected_dispatch_generation: Some(stale_generation),
            tool_calls: Some(99),
            log_append: Some("late native result".into()),
            clear_log: Some(false),
        }),
    )
    .await
    .expect_err("late native telemetry cannot recreate an external-lane snapshot");
    assert_eq!(late_native.0, StatusCode::CONFLICT);
    assert_eq!(
        late_native.1 .0["code"],
        "task_run_telemetry_authority_required"
    );

    // Simulate a pre-upgrade or unsupported writer recreating stale telemetry
    // after admission. An idempotent replay does not own the lifecycle, but
    // terminal settlement must clear this row under the task lock.
    sqlx::query(
        "INSERT INTO task_run_snapshots(task_id,company_id,run_status,log_tail) VALUES($1,$2,'running','pre-upgrade stale telemetry')",
    )
    .bind(task_id)
    .bind(company_id)
    .execute(&pool)
    .await
    .expect("seed post-admission legacy snapshot");
    let replay = dispatch_external_wake(&pool, company_id, noop_wake(task_id))
        .await
        .expect("replay existing in-flight external wake");
    assert_eq!(replay["run"]["id"], run_id.to_string());

    apply_runner_event(
        &pool,
        company_id,
        run_id,
        "complete",
        runner_complete("success"),
    )
    .await
    .expect("linked external completion reaches close_pending");

    let snapshot_count: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM task_run_snapshots WHERE company_id=$1 AND task_id=$2",
    )
    .bind(company_id)
    .bind(task_id)
    .fetch_one(&pool)
    .await
    .expect("verify terminal cleanup of legacy snapshot");
    assert_eq!(snapshot_count, 0);

    let late_unbound = crate::company_os::post_task_run_telemetry(
        State(state),
        Path(task_id),
        Json(crate::company_os::PostRunTelemetryBody {
            run_status: Some("success".into()),
            expected_run_status: None,
            expected_run_id: None,
            expected_dispatch_generation: None,
            tool_calls: Some(100),
            log_append: Some("withheld terminal result".into()),
            clear_log: Some(false),
        }),
    )
    .await
    .expect_err("close_pending task cannot gain an unbound snapshot");
    assert_eq!(late_unbound.0, StatusCode::CONFLICT);
    assert_eq!(
        late_unbound.1 .0["code"],
        "task_run_telemetry_authority_required"
    );

    let task: (String, Option<Uuid>) =
        sqlx::query_as("SELECT state,terminal_run_id FROM tasks WHERE company_id=$1 AND id=$2")
            .bind(company_id)
            .bind(task_id)
            .fetch_one(&pool)
            .await
            .expect("load exact terminal task projection");
    assert_eq!(task, ("close_pending".into(), Some(run_id)));
    let run_status: String =
        sqlx::query_scalar("SELECT status FROM agent_runs WHERE company_id=$1 AND id=$2")
            .bind(company_id)
            .bind(run_id)
            .fetch_one(&pool)
            .await
            .expect("load external settlement status");
    assert_eq!(run_status, "settlement_pending");
}
