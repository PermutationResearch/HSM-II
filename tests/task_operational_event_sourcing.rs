//! Immutable replay coverage for task queue/SLA/human-gate state.
//!
//! Task title/specification/ownership remain in the task metadata stream;
//! this aggregate covers the remaining queue-facing operational projection.

use serde_json::{json, Value};
use sqlx::{types::Json as SqlxJson, PgPool};
use uuid::Uuid;

fn database_code(error: &sqlx::Error) -> Option<String> {
    error
        .as_database_error()
        .and_then(|database| database.code())
        .map(|code| code.into_owned())
}

async fn seed_company(pool: &PgPool, label: &str) -> Uuid {
    sqlx::query_scalar("INSERT INTO companies(slug,display_name) VALUES($1,$1) RETURNING id")
        .bind(format!(
            "task-operational-events-{label}-{}",
            Uuid::new_v4()
        ))
        .fetch_one(pool)
        .await
        .expect("company")
}

async fn seed_task(pool: &PgPool, company_id: Uuid) -> Uuid {
    sqlx::query_scalar(
        "INSERT INTO tasks(
             company_id,title,specification,priority,display_number,due_at,sla_policy,
             escalate_after,status_reason,requires_human,context_notes
        ) VALUES(
             $1,'Queue task','initial specification',2,1,
             '2030-01-02T03:04:05Z','standard',
             '2030-01-01T03:04:05Z','queued',false,$2
         ) RETURNING id",
    )
    .bind(company_id)
    .bind(SqlxJson(json!([{"note":"handoff","author":"operator-1"}])))
    .fetch_one(pool)
    .await
    .expect("task")
}

#[sqlx::test(migrations = "./migrations")]
async fn task_operational_replays_checkpoints_and_anchors(pool: PgPool) {
    let company_id = seed_company(&pool, "replay").await;
    let task_id = seed_task(&pool, company_id).await;

    sqlx::query(
        "UPDATE tasks
            SET priority=9, due_at=NULL, sla_policy='urgent',
                escalate_after=NULL, status_reason='needs-review',
                requires_human=true, context_notes=$2
          WHERE company_id=$1 AND id=$3",
    )
    .bind(company_id)
    .bind(SqlxJson(json!([
        {"note":"handoff","author":"operator-1"},
        {"note":"escalated","author":"operator-2"}
    ])))
    .bind(task_id)
    .execute(&pool)
    .await
    .expect("task operational transition");

    let replay: (SqlxJson<Value>, i64, bool) = sqlx::query_as(
        "SELECT snapshot,aggregate_version,deleted
           FROM company_replay_task_operational($1,$2)",
    )
    .bind(company_id)
    .bind(task_id)
    .fetch_one(&pool)
    .await
    .expect("task operational replay");
    assert_eq!(replay.1, 2);
    assert!(!replay.2);
    assert_eq!(replay.0 .0["priority"], 9);
    assert!(replay.0 .0["due_at"].is_null());
    assert_eq!(replay.0 .0["sla_policy"], "urgent");
    assert!(replay.0 .0["requires_human"].as_bool().unwrap());
    assert_eq!(replay.0 .0["context_notes"].as_array().unwrap().len(), 2);

    let drift: (bool, String) = sqlx::query_as(
        "SELECT has_drift,drift_kind
           FROM company_task_operational_projection_drift($1,$2)",
    )
    .bind(company_id)
    .bind(task_id)
    .fetch_one(&pool)
    .await
    .expect("task operational drift");
    assert_eq!(drift, (false, "in_sync".to_owned()));

    let checkpoint: SqlxJson<Value> = sqlx::query_scalar(
        "SELECT company_record_replay_checkpoint(
            $1,'task_operational',$2,$3)",
    )
    .bind(company_id)
    .bind(task_id)
    .bind(Uuid::new_v4())
    .fetch_one(&pool)
    .await
    .expect("task operational checkpoint");
    assert_eq!(checkpoint.0["aggregate_version"], 2);

    let head: SqlxJson<Value> =
        sqlx::query_scalar("SELECT company_export_event_stream_head($1,'task_operational',$2)")
            .bind(company_id)
            .bind(task_id)
            .fetch_one(&pool)
            .await
            .expect("task operational stream head");
    assert_eq!(head.0["aggregate_kind"], "task_operational");
    assert_eq!(head.0["aggregate_version"], 2);
    assert_eq!(head.0["event_count"], 2);
    assert_eq!(head.0["head_hash"].as_str().map(str::len), Some(64));

    let registered: SqlxJson<Value> = sqlx::query_scalar(
        "SELECT company_register_event_schema(
            'task_operational','task_operational_changed.v1',1,
            'company_replay_task_operational','baseline',NULL,NULL,
            'migration:20260810174000')",
    )
    .fetch_one(&pool)
    .await
    .expect("idempotent task-operational schema registration");
    assert_eq!(registered.0["idempotent"], true);

    let anchored: SqlxJson<Value> = sqlx::query_scalar(
        "SELECT company_record_event_stream_anchor(
            $1,'task_operational',$2,$3,'test-task-operational','task/0001',$4)",
    )
    .bind(company_id)
    .bind(task_id)
    .bind(Uuid::new_v4())
    .bind(SqlxJson(json!({
        "schema":"company_os.external_event_stream_anchor.v1",
        "namespace":"test-task-operational","reference":"task/0001",
        "company_id":company_id.to_string(),"aggregate_kind":"task_operational",
        "aggregate_id":task_id.to_string(),"aggregate_version":head.0["aggregate_version"],
        "event_count":head.0["event_count"],"source_event_id":head.0["source_event_id"],
        "head_hash":head.0["head_hash"],"proof":{"signature":"test"}
    })))
    .fetch_one(&pool)
    .await
    .expect("task operational anchor");
    let anchor_id: Uuid = anchored.0["anchor_id"]
        .as_str()
        .expect("anchor id")
        .parse()
        .expect("anchor UUID");
    let verification: (bool, String) = sqlx::query_as(
        "SELECT valid,verification_kind FROM company_verify_event_stream_anchor($1)",
    )
    .bind(anchor_id)
    .fetch_one(&pool)
    .await
    .expect("verify task operational anchor");
    assert_eq!(verification, (true, "in_sync".to_owned()));
}

#[sqlx::test(migrations = "./migrations")]
async fn task_operational_repair_is_projection_only_and_tombstones_survive(pool: PgPool) {
    let company_id = seed_company(&pool, "repair").await;
    let other_company = seed_company(&pool, "other").await;
    let task_id = seed_task(&pool, company_id).await;
    sqlx::query(
        "UPDATE tasks SET priority=7, requires_human=true, status_reason='review'
          WHERE company_id=$1 AND id=$2",
    )
    .bind(company_id)
    .bind(task_id)
    .execute(&pool)
    .await
    .expect("task operational transition");

    let mutation = sqlx::query(
        "UPDATE company_task_operational_events SET actor='forged'
          WHERE company_id=$1 AND task_id=$2",
    )
    .bind(company_id)
    .bind(task_id)
    .execute(&pool)
    .await
    .expect_err("task operational history must be append-only");
    assert_eq!(database_code(&mutation).as_deref(), Some("23514"));

    let mut corrupt_tx = pool.begin().await.expect("begin projection corruption");
    sqlx::query("ALTER TABLE tasks DISABLE TRIGGER USER")
        .execute(&mut *corrupt_tx)
        .await
        .expect("disable task triggers");
    sqlx::query(
        "UPDATE tasks SET priority=-99, requires_human=false, status_reason='forged'
          WHERE company_id=$1 AND id=$2",
    )
    .bind(company_id)
    .bind(task_id)
    .execute(&mut *corrupt_tx)
    .await
    .expect("corrupt task operational projection");
    sqlx::query("ALTER TABLE tasks ENABLE TRIGGER USER")
        .execute(&mut *corrupt_tx)
        .await
        .expect("restore task triggers");
    corrupt_tx.commit().await.expect("commit task corruption");

    let drift: String = sqlx::query_scalar(
        "SELECT drift_kind FROM company_task_operational_projection_drift($1,$2)",
    )
    .bind(company_id)
    .bind(task_id)
    .fetch_one(&pool)
    .await
    .expect("task operational projection drift");
    assert_eq!(drift, "snapshot_mismatch");

    let repaired: SqlxJson<Value> =
        sqlx::query_scalar("SELECT company_rebuild_projection($1,'task_operational',$2,$3)")
            .bind(company_id)
            .bind(task_id)
            .bind(Uuid::new_v4())
            .fetch_one(&pool)
            .await
            .expect("repair task operational projection");
    assert_eq!(repaired.0["idempotent"], false);
    assert_eq!(repaired.0["aggregate_version"], 2);

    let state: (i32, bool, String) = sqlx::query_as(
        "SELECT priority,requires_human,status_reason FROM tasks
          WHERE company_id=$1 AND id=$2",
    )
    .bind(company_id)
    .bind(task_id)
    .fetch_one(&pool)
    .await
    .expect("repaired task operational projection");
    assert_eq!(state, (7, true, "review".to_owned()));

    let event_count: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM company_task_operational_events
          WHERE company_id=$1 AND task_id=$2",
    )
    .bind(company_id)
    .bind(task_id)
    .fetch_one(&pool)
    .await
    .expect("task operational event count");
    assert_eq!(event_count, 2, "repair must not append a history event");

    let cross_tenant = sqlx::query_scalar::<_, SqlxJson<Value>>(
        "SELECT company_rebuild_projection($1,'task_operational',$2,$3)",
    )
    .bind(other_company)
    .bind(task_id)
    .bind(Uuid::new_v4())
    .fetch_one(&pool)
    .await
    .expect_err("cross-tenant task operational repair must fail closed");
    assert_eq!(database_code(&cross_tenant).as_deref(), Some("P0002"));

    sqlx::query("DELETE FROM tasks WHERE company_id=$1 AND id=$2")
        .bind(company_id)
        .bind(task_id)
        .execute(&pool)
        .await
        .expect("task operational tombstone");
    let deleted: (Option<SqlxJson<Value>>, i64, bool) = sqlx::query_as(
        "SELECT snapshot,aggregate_version,deleted
           FROM company_replay_task_operational($1,$2)",
    )
    .bind(company_id)
    .bind(task_id)
    .fetch_one(&pool)
    .await
    .expect("task operational tombstone replay");
    assert!(deleted.0.is_none());
    assert_eq!(deleted.1, 3);
    assert!(deleted.2);
}
