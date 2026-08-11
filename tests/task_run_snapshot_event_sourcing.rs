//! Contract tests for immutable task-run telemetry snapshot history.

use serde_json::Value;
use sqlx::{types::Json as SqlxJson, PgPool};
use std::time::Duration;
use uuid::Uuid;

async fn seed_company(pool: &PgPool, slug: &str) -> Uuid {
    sqlx::query_scalar("INSERT INTO companies(slug,display_name) VALUES($1,$1) RETURNING id")
        .bind(slug)
        .fetch_one(pool)
        .await
        .expect("seed company")
}

async fn seed_task(pool: &PgPool, company_id: Uuid) -> Uuid {
    sqlx::query_scalar(
        "INSERT INTO tasks(company_id,title,state,display_number)
         VALUES($1,'telemetry task','open',1) RETURNING id",
    )
    .bind(company_id)
    .fetch_one(pool)
    .await
    .expect("seed task")
}

#[sqlx::test(migrations = "./migrations")]
async fn task_run_snapshot_replays_and_repairs_complete_projection(pool: PgPool) {
    let company_id = seed_company(&pool, "snapshot-history").await;
    let task_id = seed_task(&pool, company_id).await;
    sqlx::query(
        "INSERT INTO task_run_snapshots(
             task_id,company_id,run_status,tool_calls,log_tail,run_id,dispatch_generation
         ) VALUES($1,$2,'running',1,'first',$3,$4)",
    )
    .bind(task_id)
    .bind(company_id)
    .bind(Uuid::new_v4())
    .bind(Uuid::new_v4())
    .execute(&pool)
    .await
    .expect("seed telemetry projection");

    sqlx::query(
        "UPDATE task_run_snapshots
         SET run_status='success',tool_calls=4,log_tail='complete',finished_at=clock_timestamp()
         WHERE company_id=$1 AND task_id=$2",
    )
    .bind(company_id)
    .bind(task_id)
    .execute(&pool)
    .await
    .expect("append telemetry transition");

    let replay: (SqlxJson<Value>, i64, bool) = sqlx::query_as(
        "SELECT snapshot,aggregate_version,deleted
         FROM company_replay_task_run_snapshot($1,$2)",
    )
    .bind(company_id)
    .bind(task_id)
    .fetch_one(&pool)
    .await
    .expect("replay task-run snapshot");
    assert_eq!(replay.1, 2);
    assert!(!replay.2);
    assert_eq!(replay.0 .0["run_status"], "success");
    assert_eq!(replay.0 .0["tool_calls"], 4);
    assert_eq!(replay.0 .0["log_tail"], "complete");

    let drift: (bool, String) = sqlx::query_as(
        "SELECT has_drift,drift_kind
         FROM company_task_run_snapshot_projection_drift($1,$2)",
    )
    .bind(company_id)
    .bind(task_id)
    .fetch_one(&pool)
    .await
    .expect("read telemetry drift");
    assert!(!drift.0);
    assert_eq!(drift.1, "in_sync");

    let checkpoint_request = Uuid::new_v4();
    let checkpoint: SqlxJson<Value> =
        sqlx::query_scalar("SELECT company_record_replay_checkpoint($1,'task_run_snapshot',$2,$3)")
            .bind(company_id)
            .bind(task_id)
            .bind(checkpoint_request)
            .fetch_one(&pool)
            .await
            .expect("record telemetry checkpoint");
    assert_eq!(checkpoint.0["aggregate_version"], 2);

    let mut corrupt_tx = pool.begin().await.expect("begin telemetry corruption");
    sqlx::query(
        "ALTER TABLE task_run_snapshots DISABLE TRIGGER task_run_snapshots_lifecycle_before_update",
    )
    .execute(&mut *corrupt_tx)
    .await
    .expect("disable telemetry trigger");
    sqlx::query(
        "UPDATE task_run_snapshots SET run_status='error',log_tail='corrupt-cache'
         WHERE company_id=$1 AND task_id=$2",
    )
    .bind(company_id)
    .bind(task_id)
    .execute(&mut *corrupt_tx)
    .await
    .expect("corrupt telemetry projection");
    sqlx::query(
        "ALTER TABLE task_run_snapshots ENABLE TRIGGER task_run_snapshots_lifecycle_before_update",
    )
    .execute(&mut *corrupt_tx)
    .await
    .expect("restore telemetry trigger");
    corrupt_tx
        .commit()
        .await
        .expect("commit telemetry corruption");

    let drift_after_corruption: (bool, String) = sqlx::query_as(
        "SELECT has_drift,drift_kind
         FROM company_task_run_snapshot_projection_drift($1,$2)",
    )
    .bind(company_id)
    .bind(task_id)
    .fetch_one(&pool)
    .await
    .expect("read corrupted telemetry drift");
    assert!(drift_after_corruption.0);
    assert_eq!(drift_after_corruption.1, "snapshot_mismatch");

    let repair_request = Uuid::new_v4();
    let repaired: SqlxJson<Value> =
        sqlx::query_scalar("SELECT company_rebuild_projection($1,'task_run_snapshot',$2,$3)")
            .bind(company_id)
            .bind(task_id)
            .bind(repair_request)
            .fetch_one(&pool)
            .await
            .expect("repair telemetry projection");
    assert_eq!(repaired.0["aggregate_version"], 2);
    assert_eq!(repaired.0["idempotent"], false);

    let repaired_row: (String, i32, String) = sqlx::query_as(
        "SELECT run_status,tool_calls,log_tail
         FROM task_run_snapshots WHERE company_id=$1 AND task_id=$2",
    )
    .bind(company_id)
    .bind(task_id)
    .fetch_one(&pool)
    .await
    .expect("read repaired telemetry projection");
    assert_eq!(
        repaired_row,
        ("success".to_string(), 4, "complete".to_string())
    );

    let event_count: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM company_task_run_snapshot_events
         WHERE company_id=$1 AND task_id=$2",
    )
    .bind(company_id)
    .bind(task_id)
    .fetch_one(&pool)
    .await
    .expect("count telemetry events");
    assert_eq!(event_count, 2, "repair must not append a synthetic event");

    let retry: SqlxJson<Value> =
        sqlx::query_scalar("SELECT company_rebuild_projection($1,'task_run_snapshot',$2,$3)")
            .bind(company_id)
            .bind(task_id)
            .bind(repair_request)
            .fetch_one(&pool)
            .await
            .expect("retry telemetry repair");
    assert_eq!(retry.0["idempotent"], true);
}

#[sqlx::test(migrations = "./migrations")]
async fn task_run_snapshot_tombstones_and_event_rows_are_append_only(pool: PgPool) {
    let company_id = seed_company(&pool, "snapshot-tombstone").await;
    let task_id = seed_task(&pool, company_id).await;
    sqlx::query(
        "INSERT INTO task_run_snapshots(task_id,company_id)
         VALUES($1,$2)",
    )
    .bind(task_id)
    .bind(company_id)
    .execute(&pool)
    .await
    .expect("seed telemetry projection");

    let event_id: Uuid = sqlx::query_scalar(
        "SELECT id FROM company_task_run_snapshot_events
         WHERE company_id=$1 AND task_id=$2 ORDER BY aggregate_version DESC LIMIT 1",
    )
    .bind(company_id)
    .bind(task_id)
    .fetch_one(&pool)
    .await
    .expect("read telemetry event id");
    let mutation =
        sqlx::query("UPDATE company_task_run_snapshot_events SET reason='tampered' WHERE id=$1")
            .bind(event_id)
            .execute(&pool)
            .await
            .expect_err("telemetry events must be append-only");
    assert_eq!(
        mutation
            .as_database_error()
            .and_then(|error| error.code())
            .map(|code| code.into_owned())
            .as_deref(),
        Some("23514")
    );

    sqlx::query("DELETE FROM task_run_snapshots WHERE company_id=$1 AND task_id=$2")
        .bind(company_id)
        .bind(task_id)
        .execute(&pool)
        .await
        .expect("delete telemetry projection");
    let replay: (Option<SqlxJson<Value>>, i64, bool) = sqlx::query_as(
        "SELECT snapshot,aggregate_version,deleted
         FROM company_replay_task_run_snapshot($1,$2)",
    )
    .bind(company_id)
    .bind(task_id)
    .fetch_one(&pool)
    .await
    .expect("replay deleted telemetry");
    assert!(replay.0.is_none());
    assert_eq!(replay.1, 2);
    assert!(replay.2);

    let drift: (bool, String) = sqlx::query_as(
        "SELECT has_drift,drift_kind
         FROM company_task_run_snapshot_projection_drift($1,$2)",
    )
    .bind(company_id)
    .bind(task_id)
    .fetch_one(&pool)
    .await
    .expect("read deleted telemetry drift");
    assert!(!drift.0);
    assert_eq!(drift.1, "deleted_in_sync");
}

#[sqlx::test(migrations = "./migrations")]
async fn task_run_snapshot_repair_serializes_with_an_uncommitted_writer(pool: PgPool) {
    let company_id = seed_company(&pool, "snapshot-repair-locking").await;
    let task_id = seed_task(&pool, company_id).await;
    sqlx::query(
        "INSERT INTO task_run_snapshots(task_id,company_id,run_status,log_tail)
         VALUES($1,$2,'running','version-1')",
    )
    .bind(task_id)
    .bind(company_id)
    .execute(&pool)
    .await
    .expect("seed task-run snapshot projection");

    let mut writer = pool
        .begin()
        .await
        .expect("begin concurrent task-run snapshot writer");
    sqlx::query(
        "UPDATE task_run_snapshots
         SET run_status='success',log_tail='writer-version-2',tool_calls=3
         WHERE company_id=$1 AND task_id=$2",
    )
    .bind(company_id)
    .bind(task_id)
    .execute(&mut *writer)
    .await
    .expect("append uncommitted task-run snapshot transition");

    let (pid_sender, pid_receiver) = tokio::sync::oneshot::channel();
    let repair_pool = pool.clone();
    let repair_request = Uuid::new_v4();
    let repair = tokio::spawn(async move {
        let mut connection = repair_pool.acquire().await?;
        let backend_pid: i32 = sqlx::query_scalar("SELECT pg_backend_pid()")
            .fetch_one(&mut *connection)
            .await?;
        let _ = pid_sender.send(backend_pid);
        sqlx::query_scalar::<_, SqlxJson<Value>>(
            "SELECT company_rebuild_projection($1,'task_run_snapshot',$2,$3)",
        )
        .bind(company_id)
        .bind(task_id)
        .bind(repair_request)
        .fetch_one(&mut *connection)
        .await
    });
    let repair_pid = pid_receiver
        .await
        .expect("receive task-run repair backend pid");

    let mut observed_wait = false;
    for _ in 0..100 {
        let waiting: bool = sqlx::query_scalar(
            "SELECT EXISTS(
                 SELECT 1 FROM pg_locks
                  WHERE pid=$1 AND NOT granted
             )",
        )
        .bind(repair_pid)
        .fetch_one(&pool)
        .await
        .expect("inspect task-run repair lock wait");
        if waiting {
            observed_wait = true;
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    assert!(
        observed_wait,
        "task-run repair must wait for the in-flight writer"
    );
    writer
        .commit()
        .await
        .expect("commit concurrent task-run snapshot writer");
    repair
        .await
        .expect("join task-run repair task")
        .expect("complete serialized task-run repair");

    let replay: (SqlxJson<Value>, i64, bool) = sqlx::query_as(
        "SELECT snapshot,aggregate_version,deleted
         FROM company_replay_task_run_snapshot($1,$2)",
    )
    .bind(company_id)
    .bind(task_id)
    .fetch_one(&pool)
    .await
    .expect("replay serialized task-run history");
    assert_eq!(replay.1, 2);
    assert!(!replay.2);
    assert_eq!(replay.0 .0["log_tail"], "writer-version-2");

    let projection: (String, String, i32) = sqlx::query_as(
        "SELECT run_status,log_tail,tool_calls
         FROM task_run_snapshots WHERE company_id=$1 AND task_id=$2",
    )
    .bind(company_id)
    .bind(task_id)
    .fetch_one(&pool)
    .await
    .expect("read serialized task-run projection");
    assert_eq!(
        projection,
        ("success".to_string(), "writer-version-2".to_string(), 3)
    );
}
