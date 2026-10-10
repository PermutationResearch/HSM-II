use super::*;

#[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
async fn settlement_derives_the_original_pending_blocker_exactly_once(pool: PgPool) {
    let (company_id, task_id) = seed(&pool, "terminal-pending-feedback").await;
    let run_id = successful_run(&pool, company_id, task_id).await;
    sqlx::query(
        r#"UPDATE agent_runs
           SET summary='connection timed out: withheld original result',
               meta='{"private_result":"withheld"}'
           WHERE company_id=$1 AND id=$2"#,
    )
    .bind(company_id)
    .bind(run_id)
    .execute(&pool)
    .await
    .unwrap();
    sqlx::query(
        r#"INSERT INTO run_feedback_events(run_id,company_id,actor,kind,body)
           VALUES($1,$2,'reviewer','blocker','the original pending blocker')"#,
    )
    .bind(run_id)
    .bind(company_id)
    .execute(&pool)
    .await
    .unwrap();
    link_and_settle_close(
        &pool,
        company_id,
        task_id,
        "hsm-terminal-pending-feedback",
        run_id,
        "pending-feedback",
        false,
        "system",
    )
    .await;

    let before: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM run_failure_events WHERE company_id=$1 AND run_id=$2",
    )
    .bind(company_id)
    .bind(run_id)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(before, 0, "pending feedback must remain embargoed");

    let mut settlement = pool.begin().await.unwrap();
    settle_task_terminal_tx(
        &mut settlement,
        company_id,
        task_id,
        TerminalTaskState::Done,
        Some(run_id),
    )
    .await
    .unwrap()
    .unwrap();
    settlement.commit().await.unwrap();

    let evidence: Vec<sqlx::types::Json<Value>> = sqlx::query_scalar(
        "SELECT evidence FROM run_failure_events WHERE company_id=$1 AND run_id=$2 AND source='feedback_blocker'",
    )
    .bind(company_id)
    .bind(run_id)
    .fetch_all(&pool)
    .await
    .unwrap();
    assert_eq!(evidence.len(), 1);
    assert_eq!(
        evidence[0].0["summary_excerpt"],
        "connection timed out: withheld original result"
    );
    let feedback_count: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM run_feedback_events WHERE company_id=$1 AND run_id=$2",
    )
    .bind(company_id)
    .bind(run_id)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(feedback_count, 1, "no second feedback post may be required");
}
