//! Fail-closed identity checks for immutable run and task-run-snapshot replay.

use serde_json::Value;
use sqlx::{types::Json as SqlxJson, PgPool};
use uuid::Uuid;

fn database_code(error: &sqlx::Error) -> Option<String> {
    error
        .as_database_error()
        .and_then(|database| database.code())
        .map(|code| code.into_owned())
}

async fn seed_company(pool: &PgPool, slug: &str) -> Uuid {
    sqlx::query_scalar("INSERT INTO companies(slug,display_name) VALUES($1,$1) RETURNING id")
        .bind(slug)
        .fetch_one(pool)
        .await
        .expect("seed company")
}

async fn seed_run(pool: &PgPool, company_id: Uuid) -> Uuid {
    sqlx::query_scalar(
        "INSERT INTO agent_runs(company_id,external_system,status,summary)
         VALUES($1,'hsm','running','identity-canonical') RETURNING id",
    )
    .bind(company_id)
    .fetch_one(pool)
    .await
    .expect("seed run")
}

async fn seed_task(pool: &PgPool, company_id: Uuid) -> Uuid {
    sqlx::query_scalar(
        "INSERT INTO tasks(company_id,title,state,display_number)
         VALUES($1,'identity task','open',1) RETURNING id",
    )
    .bind(company_id)
    .fetch_one(pool)
    .await
    .expect("seed task")
}

#[sqlx::test(migrations = "./migrations")]
async fn run_replay_and_repair_reject_cross_identity_snapshot(pool: PgPool) {
    let company_id = seed_company(&pool, "identity-run-canonical").await;
    let foreign_company_id = seed_company(&pool, "identity-run-foreign").await;
    let run_id = seed_run(&pool, company_id).await;
    let foreign_run_id = Uuid::new_v4();

    let mut blocked_tx = pool.begin().await.expect("begin constraint probe");
    sqlx::query(
        "ALTER TABLE company_run_lifecycle_events
         DISABLE TRIGGER company_run_lifecycle_events_append_only",
    )
    .execute(&mut *blocked_tx)
    .await
    .expect("disable append-only trigger for constraint probe");
    let blocked = sqlx::query(
        "UPDATE company_run_lifecycle_events
         SET snapshot=jsonb_set(snapshot,'{company_id}',to_jsonb($1::text),true)
         WHERE company_id=$2 AND run_id=$3 AND aggregate_version=1",
    )
    .bind(foreign_company_id)
    .bind(company_id)
    .bind(run_id)
    .execute(&mut *blocked_tx)
    .await
    .expect_err("event identity check must reject a forged snapshot");
    blocked_tx
        .rollback()
        .await
        .expect("rollback failed constraint probe");
    assert_eq!(database_code(&blocked).as_deref(), Some("23514"));

    sqlx::query("ALTER TABLE company_run_lifecycle_events DROP CONSTRAINT company_run_lifecycle_events_snapshot_identity_chk")
        .execute(&pool)
        .await
        .expect("drop identity check only inside disposable test database");
    sqlx::query("ALTER TABLE company_run_lifecycle_events DISABLE TRIGGER company_run_lifecycle_events_append_only")
        .execute(&pool)
        .await
        .expect("disable append-only trigger for adversarial fixture");
    sqlx::query(
        "UPDATE company_run_lifecycle_events
         SET snapshot=jsonb_set(
             jsonb_set(snapshot,'{company_id}',to_jsonb($1::text),true),
             '{id}',to_jsonb($2::text),true)
         WHERE company_id=$3 AND run_id=$4 AND aggregate_version=1",
    )
    .bind(foreign_company_id)
    .bind(foreign_run_id)
    .bind(company_id)
    .bind(run_id)
    .execute(&pool)
    .await
    .expect("forge event only after dropping the identity constraint");
    sqlx::query("ALTER TABLE company_run_lifecycle_events ENABLE TRIGGER company_run_lifecycle_events_append_only")
        .execute(&pool)
        .await
        .expect("restore append-only trigger");

    let replay = sqlx::query_as::<_, (SqlxJson<Value>, i64, bool)>(
        "SELECT snapshot,aggregate_version,deleted FROM company_replay_run($1,$2)",
    )
    .bind(company_id)
    .bind(run_id)
    .fetch_one(&pool)
    .await
    .expect_err("run replay must reject forged immutable identity");
    assert_eq!(database_code(&replay).as_deref(), Some("23514"));

    let repair = sqlx::query_scalar::<_, SqlxJson<Value>>(
        "SELECT company_rebuild_projection($1,'run',$2,$3)",
    )
    .bind(company_id)
    .bind(run_id)
    .bind(Uuid::new_v4())
    .fetch_one(&pool)
    .await
    .expect_err("run repair must fail closed on forged immutable identity");
    assert_eq!(database_code(&repair).as_deref(), Some("23514"));

    let summary: String =
        sqlx::query_scalar("SELECT summary FROM agent_runs_stored WHERE company_id=$1 AND id=$2")
            .bind(company_id)
            .bind(run_id)
            .fetch_one(&pool)
            .await
            .expect("read untouched run projection");
    assert_eq!(summary, "identity-canonical");
    let receipts: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM company_projection_repair_receipts
         WHERE company_id=$1 AND aggregate_kind='run' AND aggregate_id=$2",
    )
    .bind(company_id)
    .bind(run_id)
    .fetch_one(&pool)
    .await
    .expect("count failed repair receipts");
    assert_eq!(receipts, 0, "failed repair must not emit a receipt");
}

#[sqlx::test(migrations = "./migrations")]
async fn task_run_snapshot_replay_and_repair_reject_cross_identity_snapshot(pool: PgPool) {
    let company_id = seed_company(&pool, "identity-snapshot-canonical").await;
    let foreign_company_id = seed_company(&pool, "identity-snapshot-foreign").await;
    let task_id = seed_task(&pool, company_id).await;
    let foreign_task_id = Uuid::new_v4();
    sqlx::query(
        "INSERT INTO task_run_snapshots(task_id,company_id,run_status,tool_calls,log_tail)
         VALUES($1,$2,'running',1,'identity-canonical')",
    )
    .bind(task_id)
    .bind(company_id)
    .execute(&pool)
    .await
    .expect("seed task-run snapshot");

    let mut blocked_tx = pool.begin().await.expect("begin constraint probe");
    sqlx::query(
        "ALTER TABLE company_task_run_snapshot_events
         DISABLE TRIGGER company_task_run_snapshot_events_append_only",
    )
    .execute(&mut *blocked_tx)
    .await
    .expect("disable append-only trigger for constraint probe");
    let blocked = sqlx::query(
        "UPDATE company_task_run_snapshot_events
         SET snapshot=jsonb_set(snapshot,'{company_id}',to_jsonb($1::text),true)
         WHERE company_id=$2 AND task_id=$3 AND aggregate_version=1",
    )
    .bind(foreign_company_id)
    .bind(company_id)
    .bind(task_id)
    .execute(&mut *blocked_tx)
    .await
    .expect_err("task snapshot identity check must reject a forged snapshot");
    blocked_tx
        .rollback()
        .await
        .expect("rollback failed constraint probe");
    assert_eq!(database_code(&blocked).as_deref(), Some("23514"));

    sqlx::query("ALTER TABLE company_task_run_snapshot_events DROP CONSTRAINT company_task_run_snapshot_events_snapshot_identity_chk")
        .execute(&pool)
        .await
        .expect("drop identity check only inside disposable test database");
    sqlx::query("ALTER TABLE company_task_run_snapshot_events DISABLE TRIGGER company_task_run_snapshot_events_append_only")
        .execute(&pool)
        .await
        .expect("disable append-only trigger for adversarial fixture");
    sqlx::query(
        "UPDATE company_task_run_snapshot_events
         SET snapshot=jsonb_set(
             jsonb_set(snapshot,'{company_id}',to_jsonb($1::text),true),
             '{task_id}',to_jsonb($2::text),true)
         WHERE company_id=$3 AND task_id=$4 AND aggregate_version=1",
    )
    .bind(foreign_company_id)
    .bind(foreign_task_id)
    .bind(company_id)
    .bind(task_id)
    .execute(&pool)
    .await
    .expect("forge task snapshot event only after dropping identity constraint");
    sqlx::query("ALTER TABLE company_task_run_snapshot_events ENABLE TRIGGER company_task_run_snapshot_events_append_only")
        .execute(&pool)
        .await
        .expect("restore append-only trigger");

    let replay = sqlx::query_as::<_, (SqlxJson<Value>, i64, bool)>(
        "SELECT snapshot,aggregate_version,deleted
         FROM company_replay_task_run_snapshot($1,$2)",
    )
    .bind(company_id)
    .bind(task_id)
    .fetch_one(&pool)
    .await
    .expect_err("task snapshot replay must reject forged immutable identity");
    assert_eq!(database_code(&replay).as_deref(), Some("23514"));

    let repair = sqlx::query_scalar::<_, SqlxJson<Value>>(
        "SELECT company_rebuild_projection($1,'task_run_snapshot',$2,$3)",
    )
    .bind(company_id)
    .bind(task_id)
    .bind(Uuid::new_v4())
    .fetch_one(&pool)
    .await
    .expect_err("task snapshot repair must fail closed on forged immutable identity");
    assert_eq!(database_code(&repair).as_deref(), Some("23514"));

    let log_tail: String = sqlx::query_scalar(
        "SELECT log_tail FROM task_run_snapshots WHERE company_id=$1 AND task_id=$2",
    )
    .bind(company_id)
    .bind(task_id)
    .fetch_one(&pool)
    .await
    .expect("read untouched task snapshot projection");
    assert_eq!(log_tail, "identity-canonical");
    let receipts: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM company_projection_repair_receipts
         WHERE company_id=$1 AND aggregate_kind='task_run_snapshot' AND aggregate_id=$2",
    )
    .bind(company_id)
    .bind(task_id)
    .fetch_one(&pool)
    .await
    .expect("count failed snapshot repair receipts");
    assert_eq!(receipts, 0, "failed repair must not emit a receipt");
}
