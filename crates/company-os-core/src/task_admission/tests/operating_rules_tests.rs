//! Admission enforcement of the operating rules in
//! `docs/company-os/OPERATING_RULES.md`: adversarial-client spiral and split
//! staffing. The memory-loss rule is gated at tool admission and tested in
//! `operating_rules::tests`.

use super::*;

async fn seed_customer(pool: &sqlx::PgPool, company_id: Uuid, name: &str) -> Uuid {
    sqlx::query_scalar("INSERT INTO company_customers(company_id,name) VALUES($1,$2) RETURNING id")
        .bind(company_id)
        .bind(name)
        .fetch_one(pool)
        .await
        .unwrap()
}

async fn link_customer(pool: &sqlx::PgPool, company_id: Uuid, customer_id: Uuid, task_id: Uuid) {
    sqlx::query(
        r#"INSERT INTO customer_requests(company_id,customer_id,task_id,title,status)
           VALUES($1,$2,$3,'request under test','linked')"#,
    )
    .bind(company_id)
    .bind(customer_id)
    .bind(task_id)
    .execute(pool)
    .await
    .unwrap();
}

/// Settle `task_id` to `state`, with a terminal run of `run_status` when given.
async fn settle(
    pool: &sqlx::PgPool,
    company_id: Uuid,
    task_id: Uuid,
    state: &str,
    run_status: Option<&str>,
) {
    sqlx::query("UPDATE tasks SET state=$3 WHERE id=$2 AND company_id=$1")
        .bind(company_id)
        .bind(task_id)
        .bind(state)
        .execute(pool)
        .await
        .unwrap();
    if let Some(status) = run_status {
        sqlx::query(
            "INSERT INTO agent_runs(company_id,task_id,status,finished_at) VALUES($1,$2,$3,now())",
        )
        .bind(company_id)
        .bind(task_id)
        .bind(status)
        .execute(pool)
        .await
        .unwrap();
    }
}

async fn insert_open_task(pool: &sqlx::PgPool, company_id: Uuid, title: &str, number: i32) -> Uuid {
    sqlx::query_scalar(
        "INSERT INTO tasks(company_id,title,state,display_number) VALUES($1,$2,'open',$3) RETURNING id",
    )
    .bind(company_id)
    .bind(title)
    .bind(number)
    .fetch_one(pool)
    .await
    .unwrap()
}

async fn hold_live_lease(pool: &sqlx::PgPool, company_id: Uuid, task_id: Uuid, agent: &str) {
    sqlx::query(
        r#"UPDATE tasks SET state='in_progress',checked_out_by=$3,
                  checked_out_until=now()+interval '10 minutes'
            WHERE id=$2 AND company_id=$1"#,
    )
    .bind(company_id)
    .bind(task_id)
    .bind(agent)
    .execute(pool)
    .await
    .unwrap();
}

async fn checkout_as(
    pool: &sqlx::PgPool,
    company_id: Uuid,
    task_id: Uuid,
    agent: &str,
) -> Result<TaskAdmissionKind, TaskAdmissionRefusal> {
    let mut tx = pool.begin().await.unwrap();
    let result = check_checkout_admission_tx(&mut tx, company_id, task_id, agent)
        .await
        .unwrap();
    tx.rollback().await.unwrap();
    result
}

async fn readiness_as(
    pool: &sqlx::PgPool,
    company_id: Uuid,
    task_id: Uuid,
    agent: &str,
) -> Result<TaskAdmissionKind, TaskAdmissionRefusal> {
    let mut tx = pool.begin().await.unwrap();
    let result = check_task_readiness_tx(&mut tx, company_id, task_id, agent)
        .await
        .unwrap();
    tx.rollback().await.unwrap();
    result
}

// ── Adversarial-client spiral ────────────────────────────────────────────────

#[sqlx::test(migrations = "../../migrations")]
async fn a_customer_with_a_failed_task_is_refused_on_every_new_task(pool: sqlx::PgPool) {
    let (company_id, earlier, next) = seed_company_and_tasks(&pool, "rule-spiral-refused").await;
    let customer = seed_customer(&pool, company_id, "Scope Creep Ltd").await;
    link_customer(&pool, company_id, customer, earlier).await;
    link_customer(&pool, company_id, customer, next).await;
    settle(&pool, company_id, earlier, "done", Some("error")).await;

    assert_eq!(
        checkout_as(&pool, company_id, next, "worker-a").await,
        Err(TaskAdmissionRefusal::CounterpartyFailureHistory),
        "execution must refuse work for a customer whose earlier task failed"
    );
    assert_eq!(
        readiness_as(&pool, company_id, next, "worker-a").await,
        Err(TaskAdmissionRefusal::CounterpartyFailureHistory),
        "selection must not offer it either"
    );
    assert_eq!(
        TaskAdmissionRefusal::CounterpartyFailureHistory.code(),
        "counterparty_failure_history"
    );
    assert!(
        !TaskAdmissionRefusal::CounterpartyFailureHistory.is_terminal_for_this_step(),
        "an operator release can still admit it"
    );
}

#[sqlx::test(migrations = "../../migrations")]
async fn a_waiting_handoff_counts_as_a_failure(pool: sqlx::PgPool) {
    // `waiting` is this system's terminal handoff, not a success
    // (step_policy::derive_outcome); the spiral rule uses the same reading.
    let (company_id, earlier, next) = seed_company_and_tasks(&pool, "rule-spiral-waiting").await;
    let customer = seed_customer(&pool, company_id, "Handoff Co").await;
    link_customer(&pool, company_id, customer, earlier).await;
    link_customer(&pool, company_id, customer, next).await;
    settle(&pool, company_id, earlier, "closed", Some("waiting")).await;

    assert_eq!(
        checkout_as(&pool, company_id, next, "worker-a").await,
        Err(TaskAdmissionRefusal::CounterpartyFailureHistory)
    );
}

#[sqlx::test(migrations = "../../migrations")]
async fn succeeded_cancelled_or_unrelated_history_does_not_block(pool: sqlx::PgPool) {
    let (company_id, succeeded, next) = seed_company_and_tasks(&pool, "rule-spiral-clean").await;
    let cancelled = insert_open_task(&pool, company_id, "cancelled sibling", 3).await;
    let other_customers_failure = insert_open_task(&pool, company_id, "someone else", 4).await;
    let customer = seed_customer(&pool, company_id, "Good Client").await;
    let other = seed_customer(&pool, company_id, "Other Client").await;
    link_customer(&pool, company_id, customer, succeeded).await;
    link_customer(&pool, company_id, customer, cancelled).await;
    link_customer(&pool, company_id, customer, next).await;
    link_customer(&pool, company_id, other, other_customers_failure).await;
    settle(&pool, company_id, succeeded, "done", Some("success")).await;
    settle(&pool, company_id, cancelled, "cancelled", Some("error")).await;
    settle(
        &pool,
        company_id,
        other_customers_failure,
        "done",
        Some("error"),
    )
    .await;

    assert_eq!(
        checkout_as(&pool, company_id, next, "worker-a").await,
        Ok(TaskAdmissionKind::Fresh),
        "only a failure for this task's own customer may block it"
    );
}

#[sqlx::test(migrations = "../../migrations")]
async fn an_operator_release_admits_a_task_past_the_customer_record(pool: sqlx::PgPool) {
    let (company_id, earlier, next) = seed_company_and_tasks(&pool, "rule-spiral-release").await;
    let customer = seed_customer(&pool, company_id, "Second Chance Inc").await;
    link_customer(&pool, company_id, customer, earlier).await;
    link_customer(&pool, company_id, customer, next).await;
    settle(&pool, company_id, earlier, "done", Some("error")).await;
    // A release is its own ledger row; the latest effective action wins.
    record_operator_override(&pool, company_id, next, "hold", None).await;
    record_operator_override(&pool, company_id, next, "release", None).await;

    assert_eq!(
        checkout_as(&pool, company_id, next, "worker-a").await,
        Ok(TaskAdmissionKind::Fresh),
        "a recorded operator release is the one way past the rule"
    );
}

// ── Split staffing ───────────────────────────────────────────────────────────

#[sqlx::test(migrations = "../../migrations")]
async fn an_agent_with_a_live_lease_is_refused_a_second_task(pool: sqlx::PgPool) {
    let (company_id, current, next) = seed_company_and_tasks(&pool, "rule-staffing-busy").await;
    hold_live_lease(&pool, company_id, current, "Worker-A ").await;

    assert_eq!(
        checkout_as(&pool, company_id, next, "worker-a").await,
        Err(TaskAdmissionRefusal::AgentAtTaskLimit),
        "the lease holder is matched trimmed and case-insensitively"
    );
    assert_eq!(
        TaskAdmissionRefusal::AgentAtTaskLimit.code(),
        "agent_at_task_limit"
    );
    assert_eq!(
        checkout_as(&pool, company_id, next, "worker-b").await,
        Ok(TaskAdmissionKind::Fresh),
        "another agent is free to take it"
    );
    assert_eq!(
        readiness_as(&pool, company_id, next, "worker-a").await,
        Ok(TaskAdmissionKind::Fresh),
        "readiness is advisory and does not count staffing"
    );
}

#[sqlx::test(migrations = "../../migrations")]
async fn renewing_the_held_lease_is_not_a_second_task(pool: sqlx::PgPool) {
    let (company_id, _, current) = seed_company_and_tasks(&pool, "rule-staffing-renew").await;
    hold_live_lease(&pool, company_id, current, "worker-a").await;

    assert_eq!(
        checkout_as(&pool, company_id, current, "worker-a").await,
        Ok(TaskAdmissionKind::Renewal)
    );
}

#[sqlx::test(migrations = "../../migrations")]
async fn an_expired_lease_does_not_count_as_staffing(pool: sqlx::PgPool) {
    let (company_id, abandoned, next) =
        seed_company_and_tasks(&pool, "rule-staffing-expired").await;
    sqlx::query(
        r#"UPDATE tasks SET state='in_progress',checked_out_by='worker-a',
                  checked_out_until=now()-interval '1 minute'
            WHERE id=$2 AND company_id=$1"#,
    )
    .bind(company_id)
    .bind(abandoned)
    .execute(&pool)
    .await
    .unwrap();

    assert_eq!(
        checkout_as(&pool, company_id, next, "worker-a").await,
        Ok(TaskAdmissionKind::Fresh)
    );
}

#[sqlx::test(migrations = "../../migrations")]
async fn the_company_policy_sets_the_per_agent_limit(pool: sqlx::PgPool) {
    let (company_id, first, second) = seed_company_and_tasks(&pool, "rule-staffing-policy").await;
    let third = insert_open_task(&pool, company_id, "third", 3).await;
    sqlx::query(
        "INSERT INTO company_autonomy_policies(company_id,max_active_tasks_per_agent) VALUES($1,2)",
    )
    .bind(company_id)
    .execute(&pool)
    .await
    .unwrap();
    hold_live_lease(&pool, company_id, first, "worker-a").await;

    assert_eq!(
        checkout_as(&pool, company_id, second, "worker-a").await,
        Ok(TaskAdmissionKind::Fresh),
        "a limit of two admits a second task"
    );
    hold_live_lease(&pool, company_id, second, "worker-a").await;
    assert_eq!(
        checkout_as(&pool, company_id, third, "worker-a").await,
        Err(TaskAdmissionRefusal::AgentAtTaskLimit),
        "and refuses the third"
    );
}

#[sqlx::test(migrations = "../../migrations")]
async fn concurrent_checkouts_by_one_agent_serialize_to_one_task(pool: sqlx::PgPool) {
    let (company_id, first, second) = seed_company_and_tasks(&pool, "rule-staffing-race").await;
    sqlx::query("INSERT INTO company_autonomy_policies(company_id) VALUES($1)")
        .bind(company_id)
        .execute(&pool)
        .await
        .unwrap();
    let mut first_tx = pool.begin().await.unwrap();
    assert_eq!(
        check_checkout_admission_tx(&mut first_tx, company_id, first, "worker-a")
            .await
            .unwrap(),
        Ok(TaskAdmissionKind::Fresh)
    );

    let second_pool = pool.clone();
    let racing = tokio::spawn(async move {
        let mut second_tx = second_pool.begin().await.unwrap();
        check_checkout_admission_tx(&mut second_tx, company_id, second, "worker-a")
            .await
            .unwrap()
    });
    tokio::time::sleep(std::time::Duration::from_millis(75)).await;
    assert!(
        !racing.is_finished(),
        "a second checkout by the same agent must wait for the first to settle"
    );
    sqlx::query(
        r#"UPDATE tasks SET state='in_progress',checked_out_by='worker-a',
                  checked_out_until=now()+interval '10 minutes'
            WHERE id=$1 AND company_id=$2"#,
    )
    .bind(first)
    .bind(company_id)
    .execute(&mut *first_tx)
    .await
    .unwrap();
    first_tx.commit().await.unwrap();
    assert_eq!(
        racing.await.unwrap(),
        Err(TaskAdmissionRefusal::AgentAtTaskLimit),
        "once the first lease commits, the second task is refused"
    );
}

#[sqlx::test(migrations = "../../migrations")]
async fn the_policy_column_defaults_to_one_and_rejects_zero(pool: sqlx::PgPool) {
    let (company_id, _, _) = seed_company_and_tasks(&pool, "rule-staffing-default").await;
    let limit: i32 = sqlx::query_scalar(
        "INSERT INTO company_autonomy_policies(company_id) VALUES($1) RETURNING max_active_tasks_per_agent",
    )
    .bind(company_id)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(limit, 1);
    let zero = sqlx::query(
        "UPDATE company_autonomy_policies SET max_active_tasks_per_agent=0 WHERE company_id=$1",
    )
    .bind(company_id)
    .execute(&pool)
    .await;
    assert!(zero.is_err(), "a zero limit would refuse every checkout");
}
