use super::*;

#[test]
fn snapshot_tenant_migration_repairs_before_installing_composite_fk() {
    let migration = include_str!(
        "../../../../migrations/20260726020000__linked_task_terminal_settlement_guard.sql"
    );
    let repair = migration
        .find("UPDATE task_run_snapshots snapshot\nSET company_id = task.company_id")
        .expect("authoritative historical tenant repair");
    let boundary = migration
        .find("ADD CONSTRAINT task_run_snapshots_task_tenant_fk")
        .expect("composite task tenant boundary");
    assert!(repair < boundary, "historical rows must be repaired first");
    assert!(migration[boundary..].contains("FOREIGN KEY (company_id, task_id)"));
    assert!(migration[boundary..].contains("REFERENCES tasks(company_id, id)"));
}

#[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
async fn snapshot_tenant_fk_rejects_cross_company_task_identity(pool: PgPool) {
    let (task_company_id, task_id) =
        seed_native_receipt_task(&pool, "snapshot-tenant-authority").await;
    let foreign_company_id: Uuid = sqlx::query_scalar(
        "INSERT INTO companies(slug,display_name) VALUES('snapshot-tenant-foreign','foreign') RETURNING id",
    )
    .fetch_one(&pool)
    .await
    .expect("seed foreign company");

    let error = sqlx::query(
        "INSERT INTO task_run_snapshots(task_id,company_id,log_tail) VALUES($1,$2,'foreign')",
    )
    .bind(task_id)
    .bind(foreign_company_id)
    .execute(&pool)
    .await
    .expect_err("cross-company task snapshot must be rejected");
    assert_eq!(
        error
            .as_database_error()
            .and_then(|db| db.code())
            .as_deref(),
        Some("23503")
    );
    assert_ne!(task_company_id, foreign_company_id);
}

#[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
async fn telemetry_neither_reads_nor_mutates_a_foreign_snapshot_if_boundary_is_absent(
    pool: PgPool,
) {
    let (task_company_id, task_id) =
        seed_native_receipt_task(&pool, "snapshot-telemetry-authority").await;
    let foreign_company_id: Uuid = sqlx::query_scalar(
        "INSERT INTO companies(slug,display_name) VALUES('snapshot-telemetry-foreign','foreign') RETURNING id",
    )
    .fetch_one(&pool)
    .await
    .expect("seed foreign company");

    sqlx::query("ALTER TABLE task_run_snapshots DROP CONSTRAINT task_run_snapshots_task_tenant_fk")
        .execute(&pool)
        .await
        .expect("simulate a pre-boundary database");
    sqlx::query(
        "INSERT INTO task_run_snapshots(task_id,company_id,run_status,tool_calls,log_tail) VALUES($1,$2,'running',41,'foreign secret')",
    )
    .bind(task_id)
    .bind(foreign_company_id)
    .execute(&pool)
    .await
    .expect("seed adversarial foreign snapshot");

    let state = ConsoleState::new(
        std::path::PathBuf::from("/tmp/hsm-snapshot-tenant-regression"),
        Some(pool.clone()),
    );
    let error = post_task_run_telemetry(
        State(state),
        Path(task_id),
        Json(PostRunTelemetryBody {
            run_status: Some("running".into()),
            expected_run_status: None,
            expected_run_id: None,
            expected_dispatch_generation: None,
            tool_calls: Some(99),
            log_append: Some("attacker update".into()),
            clear_log: Some(true),
        }),
    )
    .await
    .expect_err("company-scoped telemetry must not load a foreign snapshot");
    assert_eq!(error.0, StatusCode::CONFLICT);
    assert_eq!(error.1 .0["code"], "task_run_telemetry_authority_required");

    let snapshot: (Uuid, String, i32, String) = sqlx::query_as(
        "SELECT company_id,run_status,tool_calls,log_tail FROM task_run_snapshots WHERE task_id=$1",
    )
    .bind(task_id)
    .fetch_one(&pool)
    .await
    .expect("load untouched adversarial snapshot");
    assert_eq!(
        snapshot,
        (
            foreign_company_id,
            "running".into(),
            41,
            "foreign secret".into()
        )
    );
    assert_ne!(task_company_id, foreign_company_id);
}
