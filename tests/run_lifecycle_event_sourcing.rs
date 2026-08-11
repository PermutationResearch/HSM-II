//! Contract tests for immutable AgentRun lifecycle history.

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

async fn seed_run(pool: &PgPool, company_id: Uuid) -> Uuid {
    sqlx::query_scalar(
        "INSERT INTO agent_runs(company_id,external_system,status,summary,meta)
         VALUES($1,'hsm','running','initial',$2)
         RETURNING id",
    )
    .bind(company_id)
    .bind(SqlxJson(
        serde_json::json!({"step": 1, "nested": {"ok": true}}),
    ))
    .fetch_one(pool)
    .await
    .expect("seed run")
}

#[sqlx::test(migrations = "./migrations")]
async fn run_lifecycle_replays_full_snapshot_and_repairs_projection(pool: PgPool) {
    let company_id = seed_company(&pool, "run-config").await;
    let run_id = seed_run(&pool, company_id).await;
    sqlx::query(
        "UPDATE agent_runs
         SET status='success', finished_at=clock_timestamp(), summary='completed',
             meta=$1, native_session_id='native-session-1'
         WHERE company_id=$2 AND id=$3",
    )
    .bind(SqlxJson(serde_json::json!({
        "step": 2,
        "nested": {"ok": true},
        "result": "accepted"
    })))
    .bind(company_id)
    .bind(run_id)
    .execute(&pool)
    .await
    .expect("append run lifecycle transition");

    let replay: (SqlxJson<Value>, i64, bool) = sqlx::query_as(
        "SELECT snapshot,aggregate_version,deleted
         FROM company_replay_run($1,$2)",
    )
    .bind(company_id)
    .bind(run_id)
    .fetch_one(&pool)
    .await
    .expect("replay run lifecycle");
    assert_eq!(replay.1, 2);
    assert!(!replay.2);
    assert_eq!(replay.0 .0["status"], "success");
    assert_eq!(replay.0 .0["summary"], "completed");
    assert_eq!(replay.0 .0["native_session_id"], "native-session-1");
    assert_eq!(replay.0 .0["meta"]["result"], "accepted");

    let drift: (bool, String) = sqlx::query_as(
        "SELECT has_drift,drift_kind
         FROM company_run_lifecycle_projection_drift($1,$2)",
    )
    .bind(company_id)
    .bind(run_id)
    .fetch_one(&pool)
    .await
    .expect("read run lifecycle drift");
    assert!(!drift.0);
    assert_eq!(drift.1, "in_sync");

    let checkpoint_request = Uuid::new_v4();
    let checkpoint: SqlxJson<Value> =
        sqlx::query_scalar("SELECT company_record_replay_checkpoint($1,'run',$2,$3)")
            .bind(company_id)
            .bind(run_id)
            .bind(checkpoint_request)
            .fetch_one(&pool)
            .await
            .expect("record run checkpoint");
    assert_eq!(checkpoint.0["aggregate_version"], 2);

    let mut corrupt_tx = pool.begin().await.expect("begin run projection corruption");
    sqlx::query("ALTER TABLE agent_runs_stored DISABLE TRIGGER agent_runs_lifecycle_before_update")
        .execute(&mut *corrupt_tx)
        .await
        .expect("disable run lifecycle trigger");
    sqlx::query(
        "UPDATE agent_runs_stored
         SET summary='corrupt-cache', status='error'
         WHERE company_id=$1 AND id=$2",
    )
    .bind(company_id)
    .bind(run_id)
    .execute(&mut *corrupt_tx)
    .await
    .expect("corrupt run projection");
    sqlx::query("ALTER TABLE agent_runs_stored ENABLE TRIGGER agent_runs_lifecycle_before_update")
        .execute(&mut *corrupt_tx)
        .await
        .expect("restore run lifecycle trigger");
    corrupt_tx.commit().await.expect("commit run corruption");

    let drift_after_corruption: (bool, String) = sqlx::query_as(
        "SELECT has_drift,drift_kind
         FROM company_run_lifecycle_projection_drift($1,$2)",
    )
    .bind(company_id)
    .bind(run_id)
    .fetch_one(&pool)
    .await
    .expect("read corrupted run drift");
    assert!(drift_after_corruption.0);
    assert_eq!(drift_after_corruption.1, "snapshot_mismatch");

    let repair_request = Uuid::new_v4();
    let repaired: SqlxJson<Value> =
        sqlx::query_scalar("SELECT company_rebuild_projection($1,'run',$2,$3)")
            .bind(company_id)
            .bind(run_id)
            .bind(repair_request)
            .fetch_one(&pool)
            .await
            .expect("repair run projection");
    assert_eq!(repaired.0["aggregate_version"], 2);
    assert_eq!(repaired.0["idempotent"], false);

    let repaired_row: (String, String) = sqlx::query_as(
        "SELECT status,summary FROM agent_runs_stored WHERE company_id=$1 AND id=$2",
    )
    .bind(company_id)
    .bind(run_id)
    .fetch_one(&pool)
    .await
    .expect("read repaired run projection");
    assert_eq!(repaired_row.0, "success");
    assert_eq!(repaired_row.1, "completed");

    let event_count: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM company_run_lifecycle_events
         WHERE company_id=$1 AND run_id=$2",
    )
    .bind(company_id)
    .bind(run_id)
    .fetch_one(&pool)
    .await
    .expect("count run lifecycle events");
    assert_eq!(event_count, 2, "repair must not append a synthetic event");

    let retry: SqlxJson<Value> =
        sqlx::query_scalar("SELECT company_rebuild_projection($1,'run',$2,$3)")
            .bind(company_id)
            .bind(run_id)
            .bind(repair_request)
            .fetch_one(&pool)
            .await
            .expect("retry run repair");
    assert_eq!(retry.0["idempotent"], true);

    sqlx::query("UPDATE agent_runs SET summary='post-checkpoint' WHERE company_id=$1 AND id=$2")
        .bind(company_id)
        .bind(run_id)
        .execute(&pool)
        .await
        .expect("append post-checkpoint run history");
    let stale = sqlx::query_as::<_, (Uuid,)>(
        "SELECT checkpoint_id
         FROM company_current_replay_checkpoint($1,'run',$2)",
    )
    .bind(company_id)
    .bind(run_id)
    .fetch_optional(&pool)
    .await
    .expect("read stale run checkpoint");
    assert!(stale.is_none(), "stale run checkpoints are unusable");
}

#[sqlx::test(migrations = "./migrations")]
async fn run_lifecycle_identity_and_tombstones_are_append_only(pool: PgPool) {
    let company_id = seed_company(&pool, "run-guards").await;
    let run_id = seed_run(&pool, company_id).await;

    let event_id: Uuid = sqlx::query_scalar(
        "SELECT id FROM company_run_lifecycle_events
         WHERE company_id=$1 AND run_id=$2 ORDER BY aggregate_version DESC LIMIT 1",
    )
    .bind(company_id)
    .bind(run_id)
    .fetch_one(&pool)
    .await
    .expect("read run event id");
    let mutation =
        sqlx::query("UPDATE company_run_lifecycle_events SET reason='tampered' WHERE id=$1")
            .bind(event_id)
            .execute(&pool)
            .await
            .expect_err("run lifecycle history must be append-only");
    assert_eq!(
        mutation
            .as_database_error()
            .and_then(|error| error.code())
            .map(|code| code.into_owned())
            .as_deref(),
        Some("23514")
    );

    sqlx::query("DELETE FROM agent_runs WHERE company_id=$1 AND id=$2")
        .bind(company_id)
        .bind(run_id)
        .execute(&pool)
        .await
        .expect("delete run projection");
    let replay: (Option<SqlxJson<Value>>, i64, bool) = sqlx::query_as(
        "SELECT snapshot,aggregate_version,deleted
         FROM company_replay_run($1,$2)",
    )
    .bind(company_id)
    .bind(run_id)
    .fetch_one(&pool)
    .await
    .expect("replay deleted run");
    assert!(replay.0.is_none());
    assert_eq!(replay.1, 2);
    assert!(replay.2);

    let drift: (bool, String) = sqlx::query_as(
        "SELECT has_drift,drift_kind
         FROM company_run_lifecycle_projection_drift($1,$2)",
    )
    .bind(company_id)
    .bind(run_id)
    .fetch_one(&pool)
    .await
    .expect("read deleted run drift");
    assert!(!drift.0);
    assert_eq!(drift.1, "deleted_in_sync");
}

#[sqlx::test(migrations = "./migrations")]
async fn run_repair_serializes_with_an_uncommitted_writer(pool: PgPool) {
    let company_id = seed_company(&pool, "run-repair-locking").await;
    let run_id = seed_run(&pool, company_id).await;

    // Leave the newer event and projection row uncommitted.  A repair that
    // replays before locking the aggregate head can observe version 1 and
    // later overwrite the writer's version-2 projection.
    let mut writer = pool.begin().await.expect("begin concurrent run writer");
    sqlx::query(
        "UPDATE agent_runs
         SET status='success',summary='writer-version-2'
         WHERE company_id=$1 AND id=$2",
    )
    .bind(company_id)
    .bind(run_id)
    .execute(&mut *writer)
    .await
    .expect("append uncommitted run transition");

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
            "SELECT company_rebuild_projection($1,'run',$2,$3)",
        )
        .bind(company_id)
        .bind(run_id)
        .bind(repair_request)
        .fetch_one(&mut *connection)
        .await
    });
    let repair_pid = pid_receiver.await.expect("receive repair backend pid");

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
        .expect("inspect repair lock wait");
        if waiting {
            observed_wait = true;
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    assert!(observed_wait, "repair must wait for the in-flight writer");
    writer.commit().await.expect("commit concurrent run writer");
    repair
        .await
        .expect("join run repair task")
        .expect("complete serialized run repair");

    let replay: (SqlxJson<Value>, i64, bool) = sqlx::query_as(
        "SELECT snapshot,aggregate_version,deleted
         FROM company_replay_run($1,$2)",
    )
    .bind(company_id)
    .bind(run_id)
    .fetch_one(&pool)
    .await
    .expect("replay serialized run history");
    assert_eq!(replay.1, 2);
    assert!(!replay.2);
    assert_eq!(replay.0 .0["summary"], "writer-version-2");

    let projection: (String, String) = sqlx::query_as(
        "SELECT status,summary FROM agent_runs_stored
         WHERE company_id=$1 AND id=$2",
    )
    .bind(company_id)
    .bind(run_id)
    .fetch_one(&pool)
    .await
    .expect("read serialized run projection");
    assert_eq!(
        projection,
        ("success".to_string(), "writer-version-2".to_string())
    );
}
