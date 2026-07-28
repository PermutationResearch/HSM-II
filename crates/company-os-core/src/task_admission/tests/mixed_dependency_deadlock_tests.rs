use super::*;
use std::time::Duration;

async fn backend_is_waiting_on_lock(pool: &sqlx::PgPool, backend_pid: i32) -> bool {
    sqlx::query_scalar(
        r#"SELECT EXISTS(
               SELECT 1
                 FROM pg_stat_activity
                WHERE pid=$1 AND wait_event_type='Lock'
           )"#,
    )
    .bind(backend_pid)
    .fetch_one(pool)
    .await
    .unwrap()
}

async fn wait_for_lock_wait(pool: &sqlx::PgPool, backend_pid: i32, label: &str) {
    tokio::time::timeout(Duration::from_secs(3), async {
        loop {
            if backend_is_waiting_on_lock(pool, backend_pid).await {
                break;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .unwrap_or_else(|_| panic!("{label} never reached the forced PostgreSQL lock wait"));
}

async fn wait_until_finished_or_lock_wait<T>(
    pool: &sqlx::PgPool,
    backend_pid: i32,
    task: &tokio::task::JoinHandle<T>,
    label: &str,
) {
    tokio::time::timeout(Duration::from_secs(3), async {
        loop {
            if task.is_finished() || backend_is_waiting_on_lock(pool, backend_pid).await {
                break;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .unwrap_or_else(|_| panic!("{label} neither completed nor reached a PostgreSQL lock wait"));
}

fn assert_dependency_refusal(
    label: &str,
    outcome: Result<Result<TaskAdmissionKind, TaskAdmissionRefusal>, sqlx::Error>,
) {
    match outcome {
        Ok(Err(TaskAdmissionRefusal::DependencyBlocked)) => {}
        Ok(other) => panic!("{label} returned unexpected admission result: {other:?}"),
        Err(error) => panic!(
            "{label} admission failed at the database boundary: code={:?} error={error}",
            error
                .as_database_error()
                .and_then(|database| database.code())
        ),
    }
}

#[sqlx::test(migrations = "../../migrations")]
async fn opposing_mixed_dependency_admissions_do_not_deadlock(pool: sqlx::PgPool) {
    let company_id: Uuid = sqlx::query_scalar(
        "INSERT INTO companies(slug,display_name) VALUES('mixed-edge-deadlock','Mixed edge deadlock') RETURNING id",
    )
    .fetch_one(&pool)
    .await
    .unwrap();

    // Fixed UUID ordering makes the staged predecessor the first member of the
    // canonical lock set. The old implementation ignored that order: it locked
    // each current task first and traversed the two edge representations in
    // separate passes.
    let staged_predecessor = Uuid::parse_str("00000000-0000-0000-0000-000000000001").unwrap();
    let task_a = Uuid::parse_str("00000000-0000-0000-0000-000000000002").unwrap();
    let task_b = Uuid::parse_str("00000000-0000-0000-0000-000000000003").unwrap();
    sqlx::query(
        r#"INSERT INTO tasks(id,company_id,title,state,display_number,blocked_by_task_id)
           VALUES($1,$4,'staged predecessor','open',1,NULL),
                 ($2,$4,'task a','open',2,$1),
                 ($3,$4,'task b','open',3,$2)"#,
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

    let (a_pid_tx, a_pid_rx) = tokio::sync::oneshot::channel();
    let a_pool = pool.clone();
    let admission_a = tokio::spawn(async move {
        let mut tx = a_pool.begin().await.unwrap();
        sqlx::query("SET LOCAL deadlock_timeout='100ms'")
            .execute(&mut *tx)
            .await
            .unwrap();
        let pid: i32 = sqlx::query_scalar("SELECT pg_backend_pid()")
            .fetch_one(&mut *tx)
            .await
            .unwrap();
        a_pid_tx.send(pid).unwrap();
        let outcome = check_task_readiness_tx(&mut tx, company_id, task_a, "worker-a").await;
        let _ = tx.rollback().await;
        outcome
    });
    let a_pid = a_pid_rx.await.unwrap();
    wait_for_lock_wait(&pool, a_pid, "task A").await;

    let (b_pid_tx, b_pid_rx) = tokio::sync::oneshot::channel();
    let b_pool = pool.clone();
    let admission_b = tokio::spawn(async move {
        let mut tx = b_pool.begin().await.unwrap();
        sqlx::query("SET LOCAL deadlock_timeout='100ms'")
            .execute(&mut *tx)
            .await
            .unwrap();
        let pid: i32 = sqlx::query_scalar("SELECT pg_backend_pid()")
            .fetch_one(&mut *tx)
            .await
            .unwrap();
        b_pid_tx.send(pid).unwrap();
        let outcome = check_task_readiness_tx(&mut tx, company_id, task_b, "worker-b").await;
        let _ = tx.rollback().await;
        outcome
    });
    let b_pid = b_pid_rx.await.unwrap();
    wait_until_finished_or_lock_wait(&pool, b_pid, &admission_b, "task B").await;

    stage.rollback().await.unwrap();

    let outcome_a = tokio::time::timeout(Duration::from_secs(5), admission_a)
        .await
        .expect("task A admission remained blocked")
        .unwrap();
    let outcome_b = tokio::time::timeout(Duration::from_secs(5), admission_b)
        .await
        .expect("task B admission remained blocked")
        .unwrap();
    assert_dependency_refusal("task A", outcome_a);
    assert_dependency_refusal("task B", outcome_b);
}
