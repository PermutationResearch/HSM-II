use super::*;

use axum::extract::{Path, State};

#[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
async fn run_verification_replays_the_immutable_lifecycle_projection(pool: sqlx::PgPool) {
    let company_id: Uuid = sqlx::query_scalar(
        "INSERT INTO companies(slug,display_name) VALUES('run-verification-sync','Run verification sync') RETURNING id",
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    let task_id: Uuid = sqlx::query_scalar(
        "INSERT INTO tasks(company_id,title,display_number) VALUES($1,'run verification task',1) RETURNING id",
    )
    .bind(company_id)
    .fetch_one(&pool)
    .await
    .unwrap();
    let run_id: Uuid = sqlx::query_scalar(
        "INSERT INTO agent_runs(company_id,task_id,external_run_id,status) VALUES($1,$2,'verification-sync','running') RETURNING id",
    )
    .bind(company_id)
    .bind(task_id)
    .fetch_one(&pool)
    .await
    .unwrap();
    let (headers, _) = seed_admission(&pool, company_id, "run-verification-reader").await;
    let state = ConsoleState::new(
        std::path::PathBuf::from("/tmp/hsm-run-verification-sync"),
        Some(pool),
    );

    let body = super::super::verify_agent_run(State(state), Path((company_id, run_id)), headers)
        .await
        .expect("run verification response")
        .0;
    assert_eq!(body["schema"], "hsm.company_os.run_verification.v1");
    assert_eq!(body["company_id"], company_id.to_string());
    assert_eq!(body["run_id"], run_id.to_string());
    assert_eq!(body["verification_supported"], true);
    assert_eq!(body["verified"], true);
    assert_eq!(body["has_drift"], false);
    assert_eq!(body["drift_kind"], "in_sync");
    assert_eq!(body["evidence"]["lifecycle"]["history_present"], true);
    assert_eq!(body["evidence"]["lifecycle"]["has_drift"], false);
}

#[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
async fn run_verification_reports_lifecycle_projection_drift(pool: sqlx::PgPool) {
    let company_id: Uuid = sqlx::query_scalar(
        "INSERT INTO companies(slug,display_name) VALUES('run-verification-drift','Run verification drift') RETURNING id",
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    let run_id: Uuid = sqlx::query_scalar(
        "INSERT INTO agent_runs(company_id,external_run_id,status,summary) VALUES($1,'verification-drift','running','live summary') RETURNING id",
    )
    .bind(company_id)
    .fetch_one(&pool)
    .await
    .unwrap();
    let baseline: serde_json::Value = sqlx::query_scalar::<_, sqlx::types::Json<serde_json::Value>>(
        "SELECT snapshot FROM company_run_lifecycle_events WHERE company_id=$1 AND run_id=$2 AND aggregate_version=1",
    )
    .bind(company_id)
    .bind(run_id)
    .fetch_one(&pool)
    .await
    .unwrap()
    .0;
    let mut replayed = baseline.clone();
    replayed["summary"] = serde_json::json!("different immutable summary");
    sqlx::query(
        r#"INSERT INTO company_run_lifecycle_events(
               company_id,run_id,aggregate_version,event_type,schema_version,
               from_snapshot,snapshot,actor,reason
           ) VALUES($1,$2,2,'run_changed.v1',1,$3,$4,'verification-test','projection drift')"#,
    )
    .bind(company_id)
    .bind(run_id)
    .bind(sqlx::types::Json(baseline))
    .bind(sqlx::types::Json(replayed))
    .execute(&pool)
    .await
    .unwrap();

    let (headers, _) = seed_admission(&pool, company_id, "run-verification-drift-reader").await;
    let state = ConsoleState::new(
        std::path::PathBuf::from("/tmp/hsm-run-verification-drift"),
        Some(pool),
    );
    let body = super::super::verify_agent_run(State(state), Path((company_id, run_id)), headers)
        .await
        .expect("run verification response")
        .0;
    assert_eq!(body["verification_supported"], true);
    assert_eq!(body["verified"], false);
    assert_eq!(body["has_drift"], true);
    assert_eq!(body["drift_kind"], "snapshot_mismatch");
    assert_eq!(body["evidence"]["lifecycle"]["has_drift"], true);
    assert_eq!(
        body["evidence"]["lifecycle"]["drift_kind"],
        "snapshot_mismatch"
    );
}

#[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
async fn run_verification_refuses_missing_or_foreign_principals(pool: sqlx::PgPool) {
    let company_id: Uuid = sqlx::query_scalar(
        "INSERT INTO companies(slug,display_name) VALUES('run-verification-tenant-a','Run verification tenant a') RETURNING id",
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    let other_company_id: Uuid = sqlx::query_scalar(
        "INSERT INTO companies(slug,display_name) VALUES('run-verification-tenant-b','Run verification tenant b') RETURNING id",
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    let run_id: Uuid = sqlx::query_scalar(
        "INSERT INTO agent_runs(company_id,external_run_id,status) VALUES($1,'verification-tenant-run','running') RETURNING id",
    )
    .bind(company_id)
    .fetch_one(&pool)
    .await
    .unwrap();
    let (foreign_headers, _) = seed_admission(&pool, other_company_id, "foreign-run-reader").await;
    let state = ConsoleState::new(
        std::path::PathBuf::from("/tmp/hsm-run-verification-tenant"),
        Some(pool),
    );

    let foreign = super::super::verify_agent_run(
        State(state.clone()),
        Path((company_id, run_id)),
        foreign_headers,
    )
    .await
    .expect_err("a principal from another company must not verify this run");
    assert_eq!(foreign.0, StatusCode::UNAUTHORIZED);

    let missing =
        super::super::verify_agent_run(State(state), Path((company_id, run_id)), HeaderMap::new())
            .await
            .expect_err("verification requires a company-agent principal");
    assert_eq!(missing.0, StatusCode::UNAUTHORIZED);
}
