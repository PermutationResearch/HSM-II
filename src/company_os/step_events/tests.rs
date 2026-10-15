use super::*;
use company_os_core::step_policy::{
    AttemptDecision, AttemptRef, FailureClass, GiveUpReason, PredecessorOutcome, SkipRecord,
    TriggerRule,
};

async fn seed(pool: &sqlx::PgPool, slug: &str) -> (Uuid, Uuid, Uuid) {
    let company_id: Uuid =
        sqlx::query_scalar("INSERT INTO companies(slug,display_name) VALUES($1,$2) RETURNING id")
            .bind(slug)
            .bind(slug)
            .fetch_one(pool)
            .await
            .unwrap();
    let task_id: Uuid = sqlx::query_scalar(
        "INSERT INTO tasks(company_id,title,state,display_number) VALUES($1,'step','open',1) RETURNING id",
    )
    .bind(company_id)
    .fetch_one(pool)
    .await
    .unwrap();
    let run_id: Uuid = sqlx::query_scalar(
        "INSERT INTO agent_runs(company_id,task_id,status) VALUES($1,$2,'running') RETURNING id",
    )
    .bind(company_id)
    .bind(task_id)
    .fetch_one(pool)
    .await
    .unwrap();
    (company_id, task_id, run_id)
}

#[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
async fn every_retry_attempt_is_individually_addressable_in_the_event_stream(pool: sqlx::PgPool) {
    // The acceptance criterion: an operator surface must be able to show
    // "attempt N of M" per attempt, from the stream alone.
    let (company_id, task_id, run_id) = seed(&pool, "step-events-attempts").await;
    let mut tx = pool.begin().await.unwrap();
    for attempt in 1..=3u32 {
        append_step_event_tx(
            &mut tx,
            company_id,
            run_id,
            Some(task_id),
            &StepEvent::AttemptStarted {
                attempt: AttemptRef::new("plan.research", attempt, 3),
            },
        )
        .await
        .unwrap();
    }
    append_step_event_tx(
        &mut tx,
        company_id,
        run_id,
        Some(task_id),
        &StepEvent::AttemptFailed {
            attempt: AttemptRef::new("plan.research", 3, 3),
            class: FailureClass::Transient,
            decision: AttemptDecision::GiveUp {
                reason: GiveUpReason::AttemptsExhausted,
            },
        },
    )
    .await
    .unwrap();
    tx.commit().await.unwrap();

    let addresses: Vec<String> = sqlx::query_scalar(
        "SELECT payload->>'attempt_address' FROM run_execution_events \
         WHERE run_id=$1 AND phase='step_attempt_started' ORDER BY event_seq",
    )
    .bind(run_id)
    .fetch_all(&pool)
    .await
    .unwrap();
    assert_eq!(
        addresses,
        vec![
            "step:plan.research#attempt:1",
            "step:plan.research#attempt:2",
            "step:plan.research#attempt:3"
        ]
    );

    // N of M is readable from the row, not reconstructed from a policy that
    // may have been widened since the attempt ran.
    let label: String = sqlx::query_scalar(
        "SELECT payload->>'attempt_label' FROM run_execution_events \
         WHERE run_id=$1 AND phase='step_attempt_failed'",
    )
    .bind(run_id)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(label, "attempt 3 of 3");
}

#[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
async fn a_skipped_step_is_distinguishable_from_a_failed_one(pool: sqlx::PgPool) {
    let (company_id, task_id, run_id) = seed(&pool, "step-events-skip").await;
    let skip = SkipRecord::for_decision(
        "deploy",
        TriggerRule::AllSuccess,
        &[PredecessorOutcome::Failed],
    )
    .expect("unsatisfiable rule skips");

    let mut tx = pool.begin().await.unwrap();
    append_step_event_tx(
        &mut tx,
        company_id,
        run_id,
        Some(task_id),
        &StepEvent::Skipped(skip),
    )
    .await
    .unwrap();
    tx.commit().await.unwrap();

    let (phase, payload): (String, sqlx::types::Json<serde_json::Value>) =
        sqlx::query_as("SELECT phase, payload FROM run_execution_events WHERE run_id=$1")
            .bind(run_id)
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(phase, "step_skipped");
    // The decisive property: a skip carries no failure class, so it cannot be
    // read back — or queried — as a failed attempt.
    assert!(payload.0.get("class").is_none(), "{:?}", payload.0);
    assert_eq!(payload.0["event"], "skipped");
    // And it explains itself: the rule and the outcomes that made it
    // unsatisfiable are on the row, with no join back to the DAG.
    assert_eq!(payload.0["trigger_rule"], "all_success");
    assert_eq!(payload.0["predecessors"][0], "failed");
}

#[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
async fn settlement_pending_rejects_step_event_without_event_or_sequence_side_effect(
    pool: sqlx::PgPool,
) {
    let (company_id, task_id, run_id) = seed(&pool, "step-events-settlement-pending").await;
    sqlx::query("UPDATE agent_runs SET status='settlement_pending' WHERE id=$1")
        .bind(run_id)
        .execute(&pool)
        .await
        .unwrap();

    let mut tx = pool.begin().await.unwrap();
    let result = append_step_event_tx(
        &mut tx,
        company_id,
        run_id,
        Some(task_id),
        &StepEvent::AttemptStarted {
            attempt: AttemptRef::new("settlement", 1, 1),
        },
    )
    .await;
    assert!(matches!(
        result,
        Err(sqlx::Error::Protocol(ref code))
            if code == "run_events_settlement_pending"
    ));
    tx.commit().await.unwrap();

    let state: (i64, i64) = sqlx::query_as(
        r#"SELECT (SELECT count(*) FROM run_execution_events WHERE run_id=$1),
                  (SELECT next_event_seq FROM agent_runs WHERE id=$1)"#,
    )
    .bind(run_id)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(state, (0, 0));
}
