//! Agent auto-suspension dispatch gate (member-reserved tier / auto-suspend).
//!
//! Refusal-site contract: assert the dispatch was refused AND the
//! reason-coded `dispatch_refused` task event exists.

use super::tests::seed_native_receipt_task;
use super::*;

async fn seed_human_owner(pool: &PgPool, company_id: Uuid) {
    sqlx::query(
        "INSERT INTO company_agents(company_id,name,role,status) VALUES($1,'owner','owner','active')",
    )
    .bind(company_id)
    .execute(pool)
    .await
    .expect("seed human owner");
}

async fn refusal_receipts(pool: &PgPool, company_id: Uuid, task_id: Uuid) -> Vec<Value> {
    sqlx::query_scalar::<_, SqlxJson<Value>>(
        "SELECT payload FROM task_events
          WHERE task_id=$1 AND company_id=$2 AND event_type='dispatch_refused'",
    )
    .bind(task_id)
    .bind(company_id)
    .fetch_all(pool)
    .await
    .expect("load refusal receipts")
    .into_iter()
    .map(|payload| payload.0)
    .collect()
}

#[sqlx::test(migrations = "./migrations")]
async fn a_company_without_a_human_owner_refuses_dispatch_and_receipts_it(pool: PgPool) {
    let (company_id, task_id) = seed_native_receipt_task(&pool, "oversight-vacant-gate").await;
    // Remove any owner a shared seed helper provides: this test is the vacancy.
    sqlx::query("DELETE FROM company_agents WHERE company_id=$1")
        .bind(company_id)
        .execute(&pool)
        .await
        .expect("clear seeded roster");
    let state = ConsoleState::new(std::env::temp_dir(), Some(pool.clone()));

    let authority = run_authority::RunAuthority::scheduler(
        company_id,
        task_id,
        ExecuteTaskWorkerBody {
            actor: Some("oversight-requester".to_string()),
            ..ExecuteTaskWorkerBody::default()
        },
    );
    let (status, body) = execute_worker_with_authority(&state, authority)
        .await
        .unwrap_err();
    assert_eq!(status, StatusCode::LOCKED);
    assert_eq!(body.0["code"], "agent_suspended");
    assert_eq!(body.0["reason_code"], "oversight_vacant");

    let receipts = refusal_receipts(&pool, company_id, task_id).await;
    assert_eq!(receipts.len(), 1, "one refused dispatch, one receipt");
    assert_eq!(receipts[0]["reason"], "agent_suspended");
    assert_eq!(receipts[0]["detail"]["reason_code"], "oversight_vacant");
}

#[sqlx::test(migrations = "./migrations")]
async fn a_flagged_assignee_refuses_dispatch_and_receipts_it(pool: PgPool) {
    let (company_id, task_id) = seed_native_receipt_task(&pool, "oversight-flag-gate").await;
    sqlx::query("DELETE FROM company_agents WHERE company_id=$1")
        .bind(company_id)
        .execute(&pool)
        .await
        .expect("clear seeded roster");
    seed_human_owner(&pool, company_id).await;
    let agent_id: Uuid = sqlx::query_scalar(
        "INSERT INTO company_agents(company_id,name,role,status,adapter_type) \
         VALUES($1,'flagged-worker','worker','active','claude_code') RETURNING id",
    )
    .bind(company_id)
    .fetch_one(&pool)
    .await
    .expect("seed model-backed worker");
    sqlx::query("UPDATE tasks SET owner_persona='flagged-worker' WHERE id=$1 AND company_id=$2")
        .bind(task_id)
        .bind(company_id)
        .execute(&pool)
        .await
        .expect("assign flagged worker");
    let flag_id: Uuid = sqlx::query_scalar(
        "INSERT INTO company_agent_malfunction_flags(company_id,agent_id,reason,flagged_by) \
         VALUES($1,$2,'repeats refunds','owner') RETURNING id",
    )
    .bind(company_id)
    .bind(agent_id)
    .fetch_one(&pool)
    .await
    .expect("flag worker");
    let state = ConsoleState::new(std::env::temp_dir(), Some(pool.clone()));

    let authority = run_authority::RunAuthority::scheduler(
        company_id,
        task_id,
        ExecuteTaskWorkerBody {
            actor: Some("some-other-actor".to_string()),
            ..ExecuteTaskWorkerBody::default()
        },
    );
    let (status, body) = execute_worker_with_authority(&state, authority)
        .await
        .unwrap_err();
    assert_eq!(status, StatusCode::LOCKED);
    assert_eq!(body.0["reason_code"], "agent_malfunction_flagged");
    assert_eq!(body.0["malfunction_flag_id"], json!(flag_id));

    let receipts = refusal_receipts(&pool, company_id, task_id).await;
    assert_eq!(receipts.len(), 1);
    assert_eq!(receipts[0]["detail"]["reason_code"], "agent_malfunction_flagged");
}

#[sqlx::test(migrations = "./migrations")]
async fn an_overseen_company_admits_past_the_gate(pool: PgPool) {
    let (company_id, task_id) = seed_native_receipt_task(&pool, "oversight-present-gate").await;
    sqlx::query("DELETE FROM company_agents WHERE company_id=$1")
        .bind(company_id)
        .execute(&pool)
        .await
        .expect("clear seeded roster");
    seed_human_owner(&pool, company_id).await;
    let state = ConsoleState::new(std::env::temp_dir(), Some(pool.clone()));

    let authority = run_authority::RunAuthority::scheduler(
        company_id,
        task_id,
        ExecuteTaskWorkerBody::default(),
    );
    // The barely-seeded task refuses later for its own reasons; what this
    // asserts is that the oversight gate is not the refuser.
    if let Err((_, body)) = execute_worker_with_authority(&state, authority).await {
        assert_ne!(body.0["code"], "agent_suspended", "{}", body.0);
    }
}
