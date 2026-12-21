use axum::{
    body::{to_bytes, Body},
    extract::Extension,
    http::{Request, StatusCode},
};
use serde_json::{json, Value};
use sqlx::{types::Json as SqlxJson, PgPool};
use tower::ServiceExt;
use uuid::Uuid;

use crate::{company_os::http_ops::VerifiedMutationAdmission, console::ConsoleState};

async fn seed(pool: &PgPool) -> (Uuid, Uuid) {
    let company_id: Uuid = sqlx::query_scalar("INSERT INTO companies(slug,display_name) VALUES('workspace-baseline','Baseline') RETURNING id")
        .fetch_one(pool).await.unwrap();
    let task_id = sqlx::query_scalar(
        "INSERT INTO tasks(company_id,title,display_number) VALUES($1,'Baseline',1) RETURNING id",
    )
    .bind(company_id)
    .fetch_one(pool)
    .await
    .unwrap();
    (company_id, task_id)
}

async fn request(
    pool: &PgPool,
    company_id: Uuid,
    task_id: Uuid,
    admitted_company: Uuid,
    body: Value,
    enabled: bool,
) -> (StatusCode, Value) {
    let state = ConsoleState::new(std::env::temp_dir(), Some(pool.clone()));
    let app = super::http::test_router(enabled)
        .layer(Extension(VerifiedMutationAdmission {
            company_id: admitted_company,
            actor: "test-owner".into(),
            platform_authority: false,
        }))
        .with_state(state);
    let response = app
        .oneshot(
            Request::post(format!(
                "/api/company/companies/{company_id}/tasks/{task_id}/workspace-baseline-selftest"
            ))
            .header("content-type", "application/json")
            .body(Body::from(body.to_string()))
            .unwrap(),
        )
        .await
        .unwrap();
    let status = response.status();
    let body = to_bytes(response.into_body(), 1024 * 1024).await.unwrap();
    (status, serde_json::from_slice(&body).unwrap())
}

async fn assert_refusal(pool: &PgPool, company: Uuid, task: Uuid, reason: &str) {
    let rows: Vec<SqlxJson<Value>> = sqlx::query_scalar("SELECT payload FROM task_events WHERE company_id=$1 AND task_id=$2 AND event_type='dispatch_refused'")
        .bind(company).bind(task).fetch_all(pool).await.unwrap();
    assert!(
        rows.iter().any(|row| row.0["reason"] == reason),
        "missing refusal receipt {reason}"
    );
    let runs: i64 =
        sqlx::query_scalar("SELECT count(*) FROM agent_runs WHERE company_id=$1 AND task_id=$2")
            .bind(company)
            .bind(task)
            .fetch_one(pool)
            .await
            .unwrap();
    assert_eq!(runs, 0, "a refused diagnostic must not create a run");
}

#[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
async fn disabled_public_route_refuses_and_receipts(pool: PgPool) {
    let (company, task) = seed(&pool).await;
    let (status, body) = request(
        &pool,
        company,
        task,
        company,
        json!({"request_id":Uuid::new_v4()}),
        false,
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    assert_eq!(body["reason_code"], "workspace_baseline_selftest_disabled");
    assert_refusal(&pool, company, task, "workspace_baseline_selftest_disabled").await;
}

#[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
async fn caller_cannot_select_baseline_code_and_refusal_is_receipted(pool: PgPool) {
    let (company, task) = seed(&pool).await;
    let (status, body) = request(
        &pool,
        company,
        task,
        company,
        json!({"request_id":Uuid::new_v4(),"command":"echo forged"}),
        true,
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(body["reason_code"], "workspace_baseline_request_invalid");
    assert_refusal(&pool, company, task, "workspace_baseline_request_invalid").await;
}

#[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
async fn foreign_admission_refuses_and_receipts(pool: PgPool) {
    let (company, task) = seed(&pool).await;
    let (status, body) = request(
        &pool,
        company,
        task,
        Uuid::new_v4(),
        json!({"request_id":Uuid::new_v4()}),
        true,
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    assert_eq!(body["reason_code"], "workspace_baseline_company_mismatch");
    assert_refusal(&pool, company, task, "workspace_baseline_company_mismatch").await;
}

#[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
async fn generic_append_cannot_forge_baseline_receipts(pool: PgPool) {
    let (company, task) = seed(&pool).await;
    let state = ConsoleState::new(std::env::temp_dir(), Some(pool.clone()));
    let app = crate::company_os::execution_log::router()
        .layer(Extension(VerifiedMutationAdmission {
            company_id: company,
            actor: "test-owner".into(),
            platform_authority: false,
        }))
        .with_state(state);
    for kind in [
        "workspace_baseline_admitted",
        "workspace_baseline_tool_start",
        "workspace_baseline_tool_complete",
        "workspace_baseline_terminal",
    ] {
        let response = app
            .clone()
            .oneshot(
                Request::post(format!("/api/company/tasks/{task}/execution-events"))
                    .header("content-type", "application/json")
                    .body(Body::from(
                        json!({"event_type":kind,"payload":{"success":true}}).to_string(),
                    ))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(
            response.status(),
            StatusCode::FORBIDDEN,
            "caller forged {kind}"
        );
    }
    assert_refusal(&pool, company, task, "host_only_execution_event").await;
    let forged: i64=sqlx::query_scalar("SELECT count(*) FROM task_events WHERE company_id=$1 AND task_id=$2 AND event_type LIKE 'workspace_baseline_%'")
        .bind(company).bind(task).fetch_one(&pool).await.unwrap();
    assert_eq!(forged, 0);
}

#[test]
fn baseline_request_rejects_paths_environment_and_pin_overrides() {
    for field in [
        "argv",
        "cwd",
        "env",
        "backend",
        "python_path",
        "python_sha256",
        "profile",
    ] {
        let mut value = json!({"request_id":Uuid::new_v4()});
        value[field] = json!("untrusted");
        assert!(
            serde_json::from_value::<super::http::Request>(value).is_err(),
            "accepted {field}"
        );
    }
}
