use super::*;

use axum::extract::{Path, State};

#[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
async fn task_verification_replays_all_present_projections_in_sync(pool: PgPool) {
    let (company_id, task_id) = test_company_and_task(&pool, "task-verification-sync").await;
    let headers = principal_headers(&pool, company_id, "verification-reader", "worker").await;
    let state = ConsoleState::new(
        std::path::PathBuf::from("/tmp/hsm-task-verification-sync"),
        Some(pool),
    );

    let response = super::super::verify_task(State(state), Path((company_id, task_id)), headers)
        .await
        .expect("task verification response");
    let body = response.0;

    assert_eq!(body["schema"], "hsm.company_os.task_verification.v1");
    assert_eq!(body["company_id"], company_id.to_string());
    assert_eq!(body["task_id"], task_id.to_string());
    assert_eq!(body["verification_supported"], true);
    assert_eq!(body["verified"], true);
    assert_eq!(body["has_drift"], false);
    assert_eq!(body["drift_kind"], "in_sync");
    for projection in ["state", "metadata", "context", "operational"] {
        assert_eq!(
            body["evidence"][projection]["history_present"], true,
            "{projection}"
        );
        assert_eq!(
            body["evidence"][projection]["has_drift"], false,
            "{projection}"
        );
        assert_eq!(
            body["evidence"][projection]["drift_kind"], "in_sync",
            "{projection}"
        );
    }
    assert_eq!(body["evidence"]["run_snapshot"]["supported"], false);
    assert_eq!(body["evidence"]["run_snapshot"]["has_drift"], false);
}

#[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
async fn task_verification_reports_projection_drift_without_claiming_success(pool: PgPool) {
    let (company_id, task_id) = test_company_and_task(&pool, "task-verification-drift").await;
    let baseline_state: String = sqlx::query_scalar(
        "SELECT to_state FROM company_task_state_events WHERE company_id=$1 AND task_id=$2 AND aggregate_version=1",
    )
    .bind(company_id)
    .bind(task_id)
    .fetch_one(&pool)
    .await
    .unwrap();
    sqlx::query(
        r#"INSERT INTO company_task_state_events(
               company_id,task_id,aggregate_version,event_type,schema_version,
               from_state,to_state,actor,reason
           ) VALUES($1,$2,2,'task_state_changed.v1',1,$3,'blocked','verification-test','projection drift')"#,
    )
    .bind(company_id)
    .bind(task_id)
    .bind(baseline_state)
    .execute(&pool)
    .await
    .unwrap();

    let headers = principal_headers(&pool, company_id, "verification-drift-reader", "worker").await;
    let state = ConsoleState::new(
        std::path::PathBuf::from("/tmp/hsm-task-verification-drift"),
        Some(pool),
    );
    let body = super::super::verify_task(State(state), Path((company_id, task_id)), headers)
        .await
        .expect("task verification response")
        .0;

    assert_eq!(body["verification_supported"], true);
    assert_eq!(body["verified"], false);
    assert_eq!(body["has_drift"], true);
    assert_eq!(body["drift_kind"], "state_mismatch");
    assert_eq!(body["evidence"]["state"]["has_drift"], true);
    assert_eq!(body["evidence"]["state"]["drift_kind"], "state_mismatch");
    assert_eq!(body["evidence"]["state"]["projected_state"], "open");
    assert_eq!(body["evidence"]["state"]["replayed_state"], "blocked");
}

#[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
async fn task_verification_scopes_replay_failures_to_the_requested_task(pool: PgPool) {
    let (company_id, healthy_task_id) =
        test_company_and_task(&pool, "task-verification-isolation").await;
    let corrupt_task_id: Uuid = sqlx::query_scalar(
        "INSERT INTO tasks(company_id,title,display_number) VALUES($1,'corrupt task',2) RETURNING id",
    )
    .bind(company_id)
    .fetch_one(&pool)
    .await
    .unwrap();
    sqlx::query(
        r#"INSERT INTO company_task_state_events(
               company_id,task_id,aggregate_version,event_type,schema_version,
               from_state,to_state,actor
           ) VALUES($1,$2,3,'task_state_changed.v1',1,'open','blocked','verification-test')"#,
    )
    .bind(company_id)
    .bind(corrupt_task_id)
    .execute(&pool)
    .await
    .unwrap();

    let headers =
        principal_headers(&pool, company_id, "verification-isolation-reader", "worker").await;
    let state = ConsoleState::new(
        std::path::PathBuf::from("/tmp/hsm-task-verification-isolation"),
        Some(pool),
    );
    let body =
        super::super::verify_task(State(state), Path((company_id, healthy_task_id)), headers)
            .await
            .expect("corrupt history for another task must not poison this check")
            .0;

    assert_eq!(body["verified"], true);
    assert_eq!(body["has_drift"], false);
    assert_eq!(body["drift_kind"], "in_sync");
}

#[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
async fn task_verification_refuses_missing_or_foreign_principals(pool: PgPool) {
    let (company_id, task_id) = test_company_and_task(&pool, "task-verification-tenant-a").await;
    let (other_company_id, _) = test_company_and_task(&pool, "task-verification-tenant-b").await;
    let foreign_headers =
        principal_headers(&pool, other_company_id, "foreign-reader", "worker").await;
    let state = ConsoleState::new(
        std::path::PathBuf::from("/tmp/hsm-task-verification-tenant"),
        Some(pool),
    );

    let foreign = super::super::verify_task(
        State(state.clone()),
        Path((company_id, task_id)),
        foreign_headers,
    )
    .await
    .expect_err("a principal from another company must not verify this task");
    assert_eq!(foreign.0, StatusCode::UNAUTHORIZED);

    let missing =
        super::super::verify_task(State(state), Path((company_id, task_id)), HeaderMap::new())
            .await
            .expect_err("verification requires a company-agent principal");
    assert_eq!(missing.0, StatusCode::UNAUTHORIZED);
}
