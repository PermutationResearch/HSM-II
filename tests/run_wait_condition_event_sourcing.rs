//! Contract tests for immutable wait-condition history.

use serde_json::Value;
use sqlx::{types::Json as SqlxJson, PgPool};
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
        "INSERT INTO agent_runs(company_id,external_system,status,summary)
         VALUES($1,'hsm','running','wait owner') RETURNING id",
    )
    .bind(company_id)
    .fetch_one(pool)
    .await
    .expect("seed run")
}

#[sqlx::test(migrations = "./migrations")]
async fn wait_condition_replays_and_repairs_complete_projection(pool: PgPool) {
    let company_id = seed_company(&pool, "wait-history").await;
    let run_id = seed_run(&pool, company_id).await;
    sqlx::query(
        "INSERT INTO run_wait_conditions(
             company_id,run_id,run_generation,predicate,args,schedule,
             next_evaluation_at,deadline_at
         ) VALUES($1,$2,0,'http_probe',$3,$4,clock_timestamp()+interval '1 hour',clock_timestamp()+interval '2 hours')",
    )
    .bind(company_id)
    .bind(run_id)
    .bind(SqlxJson(serde_json::json!({"url":"https://example.invalid"})))
    .bind(SqlxJson(serde_json::json!({"interval_seconds":60})))
    .execute(&pool)
    .await
    .expect("seed wait condition");

    sqlx::query(
        "UPDATE run_wait_conditions
         SET evaluation_count=2,args=$1,updated_at=clock_timestamp()
         WHERE company_id=$2 AND run_id=$3",
    )
    .bind(SqlxJson(
        serde_json::json!({"url":"https://example.invalid","attempt":2}),
    ))
    .bind(company_id)
    .bind(run_id)
    .execute(&pool)
    .await
    .expect("append wait condition transition");

    let replay: (SqlxJson<Value>, i64, bool) = sqlx::query_as(
        "SELECT snapshot,aggregate_version,deleted
         FROM company_replay_wait_condition($1,$2)",
    )
    .bind(company_id)
    .bind(run_id)
    .fetch_one(&pool)
    .await
    .expect("replay wait condition");
    assert_eq!(replay.1, 2);
    assert!(!replay.2);
    assert_eq!(replay.0 .0["evaluation_count"], 2);
    assert_eq!(replay.0 .0["args"]["attempt"], 2);

    let drift: (bool, String) = sqlx::query_as(
        "SELECT has_drift,drift_kind
         FROM company_wait_condition_projection_drift($1,$2)",
    )
    .bind(company_id)
    .bind(run_id)
    .fetch_one(&pool)
    .await
    .expect("read wait condition drift");
    assert!(!drift.0);
    assert_eq!(drift.1, "in_sync");

    let checkpoint_request = Uuid::new_v4();
    let checkpoint: SqlxJson<Value> = sqlx::query_scalar(
        "SELECT company_record_replay_checkpoint($1,'run_wait_condition',$2,$3)",
    )
    .bind(company_id)
    .bind(run_id)
    .bind(checkpoint_request)
    .fetch_one(&pool)
    .await
    .expect("record wait condition checkpoint");
    assert_eq!(checkpoint.0["aggregate_version"], 2);

    let mut corrupt_tx = pool.begin().await.expect("begin wait condition corruption");
    sqlx::query(
        "ALTER TABLE run_wait_conditions DISABLE TRIGGER run_wait_conditions_lifecycle_before_update",
    )
    .execute(&mut *corrupt_tx)
    .await
    .expect("disable wait condition trigger");
    sqlx::query(
        "UPDATE run_wait_conditions SET evaluation_count=99
         WHERE company_id=$1 AND run_id=$2",
    )
    .bind(company_id)
    .bind(run_id)
    .execute(&mut *corrupt_tx)
    .await
    .expect("corrupt wait condition projection");
    sqlx::query(
        "ALTER TABLE run_wait_conditions ENABLE TRIGGER run_wait_conditions_lifecycle_before_update",
    )
    .execute(&mut *corrupt_tx)
    .await
    .expect("restore wait condition trigger");
    corrupt_tx.commit().await.expect("commit wait corruption");

    let drift_after_corruption: (bool, String) = sqlx::query_as(
        "SELECT has_drift,drift_kind
         FROM company_wait_condition_projection_drift($1,$2)",
    )
    .bind(company_id)
    .bind(run_id)
    .fetch_one(&pool)
    .await
    .expect("read corrupted wait condition drift");
    assert!(drift_after_corruption.0);
    assert_eq!(drift_after_corruption.1, "snapshot_mismatch");

    let repair_request = Uuid::new_v4();
    let repaired: SqlxJson<Value> =
        sqlx::query_scalar("SELECT company_rebuild_projection($1,'run_wait_condition',$2,$3)")
            .bind(company_id)
            .bind(run_id)
            .bind(repair_request)
            .fetch_one(&pool)
            .await
            .expect("repair wait condition projection");
    assert_eq!(repaired.0["aggregate_version"], 2);
    assert_eq!(repaired.0["idempotent"], false);

    let repaired_count: i32 = sqlx::query_scalar(
        "SELECT evaluation_count FROM run_wait_conditions
         WHERE company_id=$1 AND run_id=$2",
    )
    .bind(company_id)
    .bind(run_id)
    .fetch_one(&pool)
    .await
    .expect("read repaired wait condition");
    assert_eq!(repaired_count, 2);

    let event_count: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM company_wait_condition_events
         WHERE company_id=$1 AND run_id=$2",
    )
    .bind(company_id)
    .bind(run_id)
    .fetch_one(&pool)
    .await
    .expect("count wait condition events");
    assert_eq!(event_count, 2, "repair must not append a synthetic event");
}

#[sqlx::test(migrations = "./migrations")]
async fn wait_condition_tombstone_is_replayable_and_event_rows_are_immutable(pool: PgPool) {
    let company_id = seed_company(&pool, "wait-tombstone").await;
    let run_id = seed_run(&pool, company_id).await;
    sqlx::query(
        "INSERT INTO run_wait_conditions(
             company_id,run_id,run_generation,predicate,next_evaluation_at,deadline_at
         ) VALUES($1,$2,0,'human_approval',clock_timestamp()+interval '1 hour',clock_timestamp()+interval '2 hours')",
    )
    .bind(company_id)
    .bind(run_id)
    .execute(&pool)
    .await
    .expect("seed wait condition");

    let event_id: Uuid = sqlx::query_scalar(
        "SELECT id FROM company_wait_condition_events
         WHERE company_id=$1 AND run_id=$2 ORDER BY aggregate_version DESC LIMIT 1",
    )
    .bind(company_id)
    .bind(run_id)
    .fetch_one(&pool)
    .await
    .expect("read wait condition event id");
    let mutation =
        sqlx::query("UPDATE company_wait_condition_events SET reason='tampered' WHERE id=$1")
            .bind(event_id)
            .execute(&pool)
            .await
            .expect_err("wait condition events must be append-only");
    assert_eq!(
        mutation
            .as_database_error()
            .and_then(|error| error.code())
            .map(|code| code.into_owned())
            .as_deref(),
        Some("23514")
    );

    sqlx::query("DELETE FROM run_wait_conditions WHERE company_id=$1 AND run_id=$2")
        .bind(company_id)
        .bind(run_id)
        .execute(&pool)
        .await
        .expect("delete wait condition");
    let replay: (Option<SqlxJson<Value>>, i64, bool) = sqlx::query_as(
        "SELECT snapshot,aggregate_version,deleted
         FROM company_replay_wait_condition($1,$2)",
    )
    .bind(company_id)
    .bind(run_id)
    .fetch_one(&pool)
    .await
    .expect("replay deleted wait condition");
    assert!(replay.0.is_none());
    assert_eq!(replay.1, 2);
    assert!(replay.2);
}
