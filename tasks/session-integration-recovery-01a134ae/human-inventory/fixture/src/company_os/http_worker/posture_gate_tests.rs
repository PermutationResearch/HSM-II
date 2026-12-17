//! Risk-posture dispatch gate (bead hsm-doctrine-risk-posture-dial-qava).
//!
//! Refusal-site contract (hsm-refusal-receipts-g3ki): assert the dispatch was
//! refused AND the reason-coded `dispatch_refused` task event exists.

use super::tests::{seed_human_owner, seed_native_receipt_task};
use super::*;

async fn set_posture(pool: &PgPool, company_id: Uuid, level: &str) {
    sqlx::query(
        r#"UPDATE companies
           SET metadata = jsonb_set(COALESCE(metadata,'{}'::jsonb), '{risk_posture}',
               jsonb_build_object('level',$2::text), true)
           WHERE id=$1"#,
    )
    .bind(company_id)
    .bind(level)
    .execute(pool)
    .await
    .expect("set company risk posture");
}

#[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
async fn lockdown_refuses_dispatch_and_receipts_it(pool: PgPool) {
    let (company_id, task_id) = seed_native_receipt_task(&pool, "posture-lockdown-gate").await;
    set_posture(&pool, company_id, "lockdown").await;
    let state = ConsoleState::new(std::env::temp_dir(), Some(pool.clone()));

    let authority = run_authority::RunAuthority::scheduler(
        company_id,
        task_id,
        ExecuteTaskWorkerBody {
            actor: Some("posture-requester".to_string()),
            ..ExecuteTaskWorkerBody::default()
        },
    );
    let (status, body) = execute_worker_with_authority(&state, authority)
        .await
        .unwrap_err();
    assert_eq!(status, StatusCode::LOCKED);
    assert_eq!(body.0["code"], "posture_lockdown");

    let receipts: Vec<SqlxJson<Value>> = sqlx::query_scalar(
        "SELECT payload FROM task_events
          WHERE task_id=$1 AND company_id=$2 AND event_type='dispatch_refused'",
    )
    .bind(task_id)
    .bind(company_id)
    .fetch_all(&pool)
    .await
    .expect("load refusal receipts");
    assert_eq!(receipts.len(), 1, "one refused dispatch, one receipt");
    assert_eq!(receipts[0].0["reason"], "posture_lockdown");
    assert_eq!(receipts[0].0["requested_actor"], "posture-requester");
}

#[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
async fn normal_posture_admits_past_the_gate(pool: PgPool) {
    let (company_id, task_id) = seed_native_receipt_task(&pool, "posture-normal-gate").await;
    // Without an owner the oversight gate refuses 423 too, which this
    // assertion cannot tell apart from a posture refusal.
    seed_human_owner(&pool, company_id).await;
    set_posture(&pool, company_id, "normal").await;
    let state = ConsoleState::new(std::env::temp_dir(), Some(pool.clone()));

    let authority = run_authority::RunAuthority::scheduler(
        company_id,
        task_id,
        ExecuteTaskWorkerBody::default(),
    );
    // The barely-seeded task refuses later in admission for its own reasons;
    // what this asserts is that the posture gate is not the refuser.
    match execute_worker_with_authority(&state, authority).await {
        Ok(_) => {}
        Err((status, body)) => {
            assert_ne!(status, StatusCode::LOCKED);
            assert_ne!(body.0["code"], "posture_lockdown");
        }
    }
}

#[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
async fn unknown_posture_level_fails_closed(pool: PgPool) {
    let (company_id, task_id) = seed_native_receipt_task(&pool, "posture-unknown-gate").await;
    set_posture(&pool, company_id, "definitely-not-a-level").await;
    let state = ConsoleState::new(std::env::temp_dir(), Some(pool.clone()));

    let authority = run_authority::RunAuthority::scheduler(
        company_id,
        task_id,
        ExecuteTaskWorkerBody::default(),
    );
    let (status, body) = execute_worker_with_authority(&state, authority)
        .await
        .unwrap_err();
    assert_eq!(status, StatusCode::LOCKED, "unreadable posture must refuse");
    assert_eq!(body.0["code"], "posture_lockdown");
}
