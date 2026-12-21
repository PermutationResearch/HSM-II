use super::*;
use std::time::Duration;

async fn waiting_backend_count(pool: &PgPool) -> i64 {
    sqlx::query_scalar(
        r#"SELECT count(*)
             FROM pg_stat_activity
            WHERE datname=current_database()
              AND pid<>pg_backend_pid()
              AND wait_event_type='Lock'"#,
    )
    .fetch_one(pool)
    .await
    .unwrap()
}

async fn wait_for_waiting_backends(pool: &PgPool, expected: i64, label: &str) {
    tokio::time::timeout(Duration::from_secs(3), async {
        loop {
            if waiting_backend_count(pool).await >= expected {
                break;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .unwrap_or_else(|_| panic!("{label} never reached {expected} PostgreSQL lock wait(s)"));
}

async fn wait_until_finished_or_two_waiters<T>(
    pool: &PgPool,
    task: &tokio::task::JoinHandle<T>,
    label: &str,
) {
    tokio::time::timeout(Duration::from_secs(3), async {
        loop {
            if task.is_finished() || waiting_backend_count(pool).await >= 2 {
                break;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .unwrap_or_else(|_| panic!("{label} neither completed nor formed the staged lock wait"));
}

fn assert_blocked_without_database_error(
    label: &str,
    outcome: Result<Option<AutoDispatchClaim>, sqlx::Error>,
) {
    match outcome {
        Ok(None) => {}
        Ok(Some(_)) => panic!("{label} unexpectedly dispatched dependency-blocked work"),
        Err(error) => panic!(
            "{label} failed at the database boundary: code={:?} error={error}",
            error
                .as_database_error()
                .and_then(|database| database.code())
        ),
    }
}

#[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
async fn production_auto_dispatch_mixed_edges_do_not_deadlock(pool: PgPool) {
    let company_id: Uuid = sqlx::query_scalar(
        "INSERT INTO companies(slug,display_name) VALUES('auto-mixed-edge-deadlock','Auto mixed edge deadlock') RETURNING id",
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    let staged_predecessor = Uuid::parse_str("00000000-0000-0000-0000-000000000011").unwrap();
    let task_a = Uuid::parse_str("00000000-0000-0000-0000-000000000012").unwrap();
    let task_b = Uuid::parse_str("00000000-0000-0000-0000-000000000013").unwrap();
    sqlx::query(
        r#"INSERT INTO tasks(
               id,company_id,title,state,owner_persona,display_number,blocked_by_task_id
           ) VALUES($1,$4,'stage','open','stage',1,NULL),
                   ($2,$4,'task a','open','worker-a',2,$1),
                   ($3,$4,'task b','open','worker-b',3,$2)"#,
    )
    .bind(staged_predecessor)
    .bind(task_a)
    .bind(task_b)
    .bind(company_id)
    .execute(&pool)
    .await
    .unwrap();
    sqlx::query(
        r#"INSERT INTO task_dependencies(company_id,task_id,depends_on_task_id,created_by)
           VALUES($1,$2,$3,'test')"#,
    )
    .bind(company_id)
    .bind(task_a)
    .bind(task_b)
    .execute(&pool)
    .await
    .unwrap();

    let mut stage = pool.begin().await.unwrap();
    sqlx::query("SELECT id FROM tasks WHERE id=$1 AND company_id=$2 FOR UPDATE")
        .bind(staged_predecessor)
        .bind(company_id)
        .fetch_one(&mut *stage)
        .await
        .unwrap();

    let a_pool = pool.clone();
    let admission_a =
        tokio::spawn(async move { claim_auto_dispatch(&a_pool, task_a, company_id).await });
    wait_for_waiting_backends(&pool, 1, "auto-dispatch task A").await;

    let b_pool = pool.clone();
    let admission_b =
        tokio::spawn(async move { claim_auto_dispatch(&b_pool, task_b, company_id).await });
    wait_until_finished_or_two_waiters(&pool, &admission_b, "auto-dispatch task B").await;

    stage.rollback().await.unwrap();

    let outcome_a = tokio::time::timeout(Duration::from_secs(5), admission_a)
        .await
        .expect("auto-dispatch task A remained blocked")
        .unwrap();
    let outcome_b = tokio::time::timeout(Duration::from_secs(5), admission_b)
        .await
        .expect("auto-dispatch task B remained blocked")
        .unwrap();
    assert_blocked_without_database_error("auto-dispatch task A", outcome_a);
    assert_blocked_without_database_error("auto-dispatch task B", outcome_b);
}
