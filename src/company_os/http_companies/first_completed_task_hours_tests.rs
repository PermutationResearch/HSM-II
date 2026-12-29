use super::*;

#[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
async fn uses_the_earliest_completed_tasks_own_duration_not_two_different_tasks(pool: PgPool) {
    let company_id: Uuid = sqlx::query_scalar(
            "INSERT INTO companies(slug,display_name) VALUES('ttfv-two-tasks','TTFV Test') RETURNING id",
        )
        .fetch_one(&pool)
        .await
        .unwrap();

    let now = chrono::Utc::now();
    // Task A: created long before Task B, but closed LATE -- its own cycle time is ~10 days.
    sqlx::query(
        r#"INSERT INTO tasks(company_id,title,display_number,state,created_at,updated_at)
               VALUES($1,'Old task closed late',1,'done',$2,$3)"#,
    )
    .bind(company_id)
    .bind(now - chrono::Duration::days(20))
    .bind(now - chrono::Duration::days(10))
    .execute(&pool)
    .await
    .unwrap();
    // Task B: created after Task A, but is the first to actually CLOSE -- its own cycle
    // time is only 2 hours.
    sqlx::query(
        r#"INSERT INTO tasks(company_id,title,display_number,state,created_at,updated_at)
               VALUES($1,'New task closed fast',2,'done',$2,$3)"#,
    )
    .bind(company_id)
    .bind(now - chrono::Duration::days(15))
    .bind(now - chrono::Duration::days(15) + chrono::Duration::hours(2))
    .execute(&pool)
    .await
    .unwrap();

    let hours = first_completed_task_hours(&pool, company_id)
        .await
        .unwrap()
        .expect("a closed task exists");
    // The first task to complete is Task B, and its OWN cycle time is 2 hours. The buggy
    // MIN(updated_at) - MIN(created_at) query would instead pair Task B's completion with
    // Task A's creation, a ~5-day gap that belongs to neither task.
    assert!(
        (hours - 2.0).abs() < 0.01,
        "expected the first-completed task's own ~2h cycle time, got {hours}h"
    );
}

#[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
async fn returns_none_when_no_task_has_completed(pool: PgPool) {
    let company_id: Uuid = sqlx::query_scalar(
            "INSERT INTO companies(slug,display_name) VALUES('ttfv-none-closed','TTFV None') RETURNING id",
        )
        .fetch_one(&pool)
        .await
        .unwrap();
    sqlx::query(
        "INSERT INTO tasks(company_id,title,display_number,state) VALUES($1,'Still open',1,'open')",
    )
    .bind(company_id)
    .execute(&pool)
    .await
    .unwrap();

    assert_eq!(
        first_completed_task_hours(&pool, company_id).await.unwrap(),
        None
    );
}
