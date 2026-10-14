use super::*;
use chrono::DateTime;

#[test]
fn task_run_snapshot_waiting_status_is_canonical() {
    assert_eq!(normalize_task_run_status("waiting"), Ok("waiting"));
}

#[test]
fn task_run_telemetry_patch_supports_compare_and_set_status_updates() {
    let source = include_str!("../../http_worker.rs");
    let start = source
        .find("pub(crate) async fn post_task_run_telemetry")
        .expect("telemetry handler");
    let end = source
        .rfind("#[cfg(test)]\nmod tests")
        .expect("test module");
    let production = &source[start..end];
    assert!(production.contains("AND ($6::text IS NULL OR run_status = $6)"));
    assert!(production.contains("AND ($7::uuid IS NULL OR run_id = $7)"));
    assert!(production.contains("AND ($8::uuid IS NULL OR dispatch_generation = $8)"));
    assert!(production.contains("task run status changed"));
}

#[test]
fn native_trace_publication_uses_the_authoritative_post_settlement_status() {
    let source = include_str!("../../http_worker.rs");
    let start = source
        .find("// ── Flush trace to DB")
        .expect("native trace flush");
    let end = source[start..]
        .find("if projected_run_status != \"settlement_pending\"")
        .map(|offset| start + offset)
        .expect("terminal telemetry follows trace flush");
    let trace_flush = &source[start..end];
    assert!(trace_flush.contains("projected_run_status == \"settlement_pending\""));
    assert!(trace_flush.contains("projected_run_status == \"success\""));
    assert!(!trace_flush
        .lines()
        .any(|line| line.trim_start().starts_with("let outcome = if run_status")));
    let migration = include_str!(
        "../../../../migrations/20260726020000__linked_task_terminal_settlement_guard.sql"
    );
    assert!(migration.contains("UPDATE agent_run_traces"));
    assert!(migration.contains("AND outcome='settlement_pending'"));
}

#[test]
fn native_sft_capture_never_persists_a_pending_result() {
    let source = include_str!("../../http_worker.rs");
    let start = source
        .find("// ── SFT capture teardown (manual execute path)")
        .expect("native SFT teardown");
    let end = source[start..]
        .find("// The terminal run/task/note state")
        .map(|offset| start + offset)
        .expect("end of native SFT teardown");
    let sft = &source[start..end];
    assert!(sft.contains("projected_run_status != \"settlement_pending\""));
    assert!(sft.contains("crate::sft::write_trace"));
}

#[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
async fn settlement_pending_snapshot_rejects_generic_telemetry_mutation(pool: PgPool) {
    let (company_id, task_id) =
        seed_native_receipt_task(&pool, "native-pending-telemetry-firewall").await;
    let run_id: Uuid = sqlx::query_scalar(
        "INSERT INTO agent_runs(company_id,task_id,status,external_system) VALUES($1,$2,'settlement_pending','test') RETURNING id",
    )
    .bind(company_id)
    .bind(task_id)
    .fetch_one(&pool)
    .await
    .unwrap();
    let dispatch_generation = Uuid::new_v4();
    sqlx::query(
        r#"INSERT INTO task_run_snapshots(
               task_id,company_id,run_id,dispatch_generation,run_status,log_tail
           ) VALUES($1,$2,$3,$4,'settlement_pending','withheld')"#,
    )
    .bind(task_id)
    .bind(company_id)
    .bind(run_id)
    .bind(dispatch_generation)
    .execute(&pool)
    .await
    .unwrap();
    let state = ConsoleState::new(
        std::path::PathBuf::from("/tmp/hsm-native-pending-telemetry-firewall"),
        Some(pool.clone()),
    );

    let missing_identity = post_task_run_telemetry(
        State(state.clone()),
        Path(task_id),
        Json(PostRunTelemetryBody {
            run_status: Some("success".into()),
            expected_run_status: None,
            expected_run_id: None,
            expected_dispatch_generation: None,
            tool_calls: Some(99),
            log_append: Some("forged result".into()),
            clear_log: Some(true),
        }),
    )
    .await
    .unwrap_err();
    assert_eq!(missing_identity.0, StatusCode::CONFLICT);
    assert_eq!(
        missing_identity.1 .0["code"],
        "task_run_telemetry_identity_required"
    );

    let exact_identity = post_task_run_telemetry(
        State(state),
        Path(task_id),
        Json(PostRunTelemetryBody {
            run_status: Some("success".into()),
            expected_run_status: Some("settlement_pending".into()),
            expected_run_id: Some(run_id),
            expected_dispatch_generation: Some(dispatch_generation),
            tool_calls: Some(99),
            log_append: Some("forged result".into()),
            clear_log: Some(true),
        }),
    )
    .await
    .unwrap_err();
    assert_eq!(exact_identity.0, StatusCode::CONFLICT);
    assert_eq!(
        exact_identity.1 .0["code"],
        "task_run_telemetry_settlement_pending"
    );

    let snapshot: (String, i32, String, Option<DateTime<Utc>>) = sqlx::query_as(
        "SELECT run_status,tool_calls,log_tail,finished_at FROM task_run_snapshots WHERE task_id=$1",
    )
    .bind(task_id)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(
        snapshot,
        ("settlement_pending".into(), 0, "withheld".into(), None)
    );
}

#[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
async fn settlement_wins_over_concurrent_generic_telemetry(pool: PgPool) {
    let (company_id, task_id) =
        seed_native_receipt_task(&pool, "native-pending-telemetry-race").await;
    let run_id: Uuid = sqlx::query_scalar(
        "INSERT INTO agent_runs(company_id,task_id,status,external_system) VALUES($1,$2,'running','hsm') RETURNING id",
    )
    .bind(company_id)
    .bind(task_id)
    .fetch_one(&pool)
    .await
    .unwrap();
    let dispatch_generation = Uuid::new_v4();
    sqlx::query(
        r#"INSERT INTO task_run_snapshots(
               task_id,company_id,run_id,dispatch_generation,run_status,log_tail
           ) VALUES($1,$2,$3,$4,'running','before settlement')"#,
    )
    .bind(task_id)
    .bind(company_id)
    .bind(run_id)
    .bind(dispatch_generation)
    .execute(&pool)
    .await
    .unwrap();

    let mut settlement = pool.begin().await.unwrap();
    sqlx::query("SELECT id FROM tasks WHERE id=$1 AND company_id=$2 FOR UPDATE")
        .bind(task_id)
        .bind(company_id)
        .execute(&mut *settlement)
        .await
        .unwrap();
    sqlx::query("UPDATE agent_runs SET status='settlement_pending' WHERE id=$1")
        .bind(run_id)
        .execute(&mut *settlement)
        .await
        .unwrap();
    sqlx::query("UPDATE task_run_snapshots SET run_status='settlement_pending' WHERE task_id=$1")
        .bind(task_id)
        .execute(&mut *settlement)
        .await
        .unwrap();

    let state = ConsoleState::new(
        std::path::PathBuf::from("/tmp/hsm-native-pending-telemetry-race"),
        Some(pool.clone()),
    );
    let telemetry = tokio::spawn(async move {
        post_task_run_telemetry(
            State(state),
            Path(task_id),
            Json(PostRunTelemetryBody {
                run_status: Some("running".into()),
                expected_run_status: None,
                expected_run_id: Some(run_id),
                expected_dispatch_generation: Some(dispatch_generation),
                tool_calls: Some(99),
                log_append: Some("forged after settlement".into()),
                clear_log: Some(true),
            }),
        )
        .await
    });
    tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    assert!(
        !telemetry.is_finished(),
        "telemetry must wait behind the task-first settlement lock"
    );
    settlement.commit().await.unwrap();

    let refused = telemetry.await.unwrap().unwrap_err();
    assert_eq!(refused.0, StatusCode::CONFLICT);
    assert_eq!(
        refused.1 .0["code"],
        "task_run_telemetry_settlement_pending"
    );
    let snapshot: (String, i32, String) = sqlx::query_as(
        "SELECT run_status,tool_calls,log_tail FROM task_run_snapshots WHERE task_id=$1",
    )
    .bind(task_id)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(
        snapshot,
        ("settlement_pending".into(), 0, "before settlement".into())
    );
}
