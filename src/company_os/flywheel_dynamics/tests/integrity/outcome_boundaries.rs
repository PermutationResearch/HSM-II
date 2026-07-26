use super::*;
use chrono::{DateTime, Duration, Utc};

async fn company_task(pool: &PgPool, slug: &str) -> (Uuid, Uuid, ConsoleState) {
    let company_id: Uuid =
        sqlx::query_scalar("INSERT INTO companies(slug,display_name) VALUES($1,$1) RETURNING id")
            .bind(slug)
            .fetch_one(pool)
            .await
            .unwrap();
    let task_id: Uuid = sqlx::query_scalar(
        "INSERT INTO tasks(company_id,title,state,display_number) VALUES($1,'Outcome boundary','open',1) RETURNING id",
    )
    .bind(company_id)
    .fetch_one(pool)
    .await
    .unwrap();
    let state = ConsoleState::new(format!("/tmp/{slug}").into(), Some(pool.clone()));
    (company_id, task_id, state)
}

async fn applied_claim(
    pool: &PgPool,
    company_id: Uuid,
    task_id: Uuid,
    bead_id: &str,
    key: &str,
    applied_at: DateTime<Utc>,
    decision_key: Option<&str>,
) {
    let receipt_id: Uuid = sqlx::query_scalar(
        "INSERT INTO governance_events(company_id,actor,action,subject_type,subject_id,payload) VALUES($1,'test','claim_fixture','task',$2,'{}') RETURNING id",
    )
    .bind(company_id)
    .bind(task_id.to_string())
    .fetch_one(pool)
    .await
    .unwrap();
    let operation_id: Uuid = sqlx::query_scalar(
        r#"INSERT INTO company_bead_outbox_operations(
               company_id,bead_id,task_id,operation,idempotency_key,request_hash,
               status,receipt_id,created_by)
           VALUES($1,$2,$3,'claim',$4,$5,'applied',$6,'test') RETURNING id"#,
    )
    .bind(company_id)
    .bind(bead_id)
    .bind(task_id)
    .bind(key)
    .bind(format!("hash-{key}"))
    .bind(receipt_id)
    .fetch_one(pool)
    .await
    .unwrap();
    sqlx::query(
        "INSERT INTO company_bead_outbox_events(operation_id,sequence,kind,created_at) VALUES($1,0,'applied',$2)",
    )
    .bind(operation_id)
    .bind(applied_at)
    .execute(pool)
    .await
    .unwrap();
    if let Some(decision_key) = decision_key {
        let decision_id: Uuid = sqlx::query_scalar(
            "SELECT id FROM company_flywheel_selection_decisions WHERE company_id=$1 AND idempotency_key=$2",
        )
        .bind(company_id)
        .bind(decision_key)
        .fetch_one(pool)
        .await
        .unwrap();
        sqlx::query("INSERT INTO company_flywheel_claim_handoffs(decision_id,company_id,operation_id) VALUES($1,$2,$3)")
            .bind(decision_id).bind(company_id).bind(operation_id).execute(pool).await.unwrap();
    }
}

#[allow(clippy::too_many_arguments)]
async fn completion(
    pool: &PgPool,
    company_id: Uuid,
    correlation_task_id: Uuid,
    run_task_id: Uuid,
    bead_id: &str,
    correlation_outcome: &str,
    run_status: &str,
    started_at: DateTime<Utc>,
    completed_at: DateTime<Utc>,
) {
    sqlx::query("INSERT INTO bead_task_correlations(company_id,bead_id,task_id,phase,provenance,created_by) VALUES($1,$2,$3,'linked','test','test') ON CONFLICT DO NOTHING")
        .bind(company_id).bind(bead_id).bind(correlation_task_id).execute(pool).await.unwrap();
    let run_id: Uuid = sqlx::query_scalar(
        "INSERT INTO agent_runs(company_id,task_id,status,started_at,finished_at) VALUES($1,$2,$3,$4,$5) RETURNING id",
    ).bind(company_id).bind(run_task_id).bind(run_status).bind(started_at).bind(completed_at)
     .fetch_one(pool).await.unwrap();
    let receipt_id: Uuid = sqlx::query_scalar(
        "INSERT INTO governance_events(company_id,actor,action,subject_type,subject_id,payload,created_at) VALUES($1,'test','completion_fixture','task',$2,'{}',$3) RETURNING id",
    ).bind(company_id).bind(correlation_task_id.to_string()).bind(completed_at)
     .fetch_one(pool).await.unwrap();
    sqlx::query("INSERT INTO bead_task_correlations(company_id,bead_id,task_id,run_id,receipt_id,phase,outcome,provenance,created_by,created_at) VALUES($1,$2,$3,$4,$5,'completed',$6,'test','test',$7)")
        .bind(company_id).bind(bead_id).bind(correlation_task_id).bind(run_id).bind(receipt_id)
        .bind(correlation_outcome).bind(completed_at).execute(pool).await.unwrap();
}

#[sqlx::test(migrations = "./migrations")]
async fn later_direct_claim_closes_flywheel_decision_window(pool: PgPool) {
    let (company_id, task_id, state) = company_task(&pool, "dynamics-direct-boundary").await;
    assert_eq!(
        post_selection(state, company_id, task_id, "selected")
            .await
            .0,
        StatusCode::OK
    );
    let base = Utc::now();
    applied_claim(
        &pool,
        company_id,
        task_id,
        "bead-selected",
        "selected-op",
        base,
        Some("selected"),
    )
    .await;
    applied_claim(
        &pool,
        company_id,
        task_id,
        "bead-direct",
        "direct-op",
        base + Duration::seconds(10),
        None,
    )
    .await;
    completion(
        &pool,
        company_id,
        task_id,
        task_id,
        "bead-selected",
        "success",
        "success",
        base + Duration::seconds(20),
        base + Duration::seconds(30),
    )
    .await;

    let outcomes = super::super::super::load_outcomes(&pool, company_id, 7)
        .await
        .unwrap();
    assert_eq!(outcomes.positive_observed, 0);
    assert_eq!(
        outcomes.missing_censored, 1,
        "direct claim must close prior Flywheel window"
    );
}

#[sqlx::test(migrations = "./migrations")]
async fn settlement_time_then_ledger_sequence_orders_out_of_order_claims(pool: PgPool) {
    let (company_id, task_id, state) = company_task(&pool, "dynamics-settlement-order").await;
    assert_eq!(
        post_selection(state.clone(), company_id, task_id, "ledger-first")
            .await
            .0,
        StatusCode::OK
    );
    assert_eq!(
        post_selection(state, company_id, task_id, "ledger-second")
            .await
            .0,
        StatusCode::OK
    );
    let base = Utc::now();
    applied_claim(
        &pool,
        company_id,
        task_id,
        "bead-late",
        "ledger-first-op",
        base + Duration::seconds(30),
        Some("ledger-first"),
    )
    .await;
    applied_claim(
        &pool,
        company_id,
        task_id,
        "bead-early",
        "ledger-second-op",
        base + Duration::seconds(10),
        Some("ledger-second"),
    )
    .await;
    completion(
        &pool,
        company_id,
        task_id,
        task_id,
        "bead-early",
        "success",
        "success",
        base + Duration::seconds(15),
        base + Duration::seconds(20),
    )
    .await;
    completion(
        &pool,
        company_id,
        task_id,
        task_id,
        "bead-late",
        "error",
        "error",
        base + Duration::seconds(35),
        base + Duration::seconds(40),
    )
    .await;

    let outcomes = super::super::super::load_outcomes(&pool, company_id, 7)
        .await
        .unwrap();
    assert_eq!(
        (outcomes.positive_observed, outcomes.negative_observed),
        (1, 1)
    );
    assert_eq!(outcomes.missing_censored, 0);
}

#[sqlx::test(migrations = "./migrations")]
async fn completion_requires_matching_run_task_and_outcome(pool: PgPool) {
    let (company_id, first_task, state) = company_task(&pool, "dynamics-run-consistency").await;
    let second_task: Uuid = sqlx::query_scalar(
        "INSERT INTO tasks(company_id,title,state,display_number) VALUES($1,'Second','open',2) RETURNING id",
    ).bind(company_id).fetch_one(&pool).await.unwrap();
    assert_eq!(
        post_selection(state.clone(), company_id, first_task, "task-mismatch")
            .await
            .0,
        StatusCode::OK
    );
    assert_eq!(
        post_selection(state, company_id, second_task, "outcome-mismatch")
            .await
            .0,
        StatusCode::OK
    );
    let base = Utc::now();
    applied_claim(
        &pool,
        company_id,
        first_task,
        "bead-task",
        "task-op",
        base,
        Some("task-mismatch"),
    )
    .await;
    applied_claim(
        &pool,
        company_id,
        second_task,
        "bead-outcome",
        "outcome-op",
        base,
        Some("outcome-mismatch"),
    )
    .await;
    completion(
        &pool,
        company_id,
        first_task,
        second_task,
        "bead-task",
        "success",
        "success",
        base + Duration::seconds(1),
        base + Duration::seconds(2),
    )
    .await;
    completion(
        &pool,
        company_id,
        second_task,
        second_task,
        "bead-outcome",
        "success",
        "error",
        base + Duration::seconds(1),
        base + Duration::seconds(2),
    )
    .await;

    let outcomes = super::super::super::load_outcomes(&pool, company_id, 7)
        .await
        .unwrap();
    assert_eq!(
        (outcomes.positive_observed, outcomes.negative_observed),
        (0, 0)
    );
    assert_eq!(outcomes.missing_censored, 2);
}
