//! Append-only replay coverage for non-secret task relationships and lineage.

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
        .bind(format!("task-context-events-{label}-{}", Uuid::new_v4()))
        .fetch_one(pool)
        .await
        .expect("company")
}

async fn seed_task(pool: &PgPool, company_id: Uuid) -> Uuid {
    sqlx::query_scalar(
        "INSERT INTO tasks(
             company_id,title,display_number,goal_ancestry,step_policy
         ) VALUES($1,'Context task',1,$2,$3) RETURNING id",
    )
    .bind(company_id)
    .bind(SqlxJson(json!(["goal-root"])))
    .bind(SqlxJson(json!({"trigger_rule":"all_done"})))
    .fetch_one(pool)
    .await
    .expect("task")
}

#[sqlx::test(migrations = "./migrations")]
async fn task_context_replays_and_routes_through_shared_contract(pool: PgPool) {
    let company_id = seed_company(&pool, "replay").await;
    let task_id = seed_task(&pool, company_id).await;

    sqlx::query(
        "UPDATE tasks SET goal_ancestry=$1, forked_from_seq=7, parent_task_id=$2,
                step_policy=$3, display_number=2
          WHERE company_id=$4 AND id=$5",
    )
    .bind(SqlxJson(json!(["goal-root", "goal-child"])))
    .bind(task_id)
    .bind(SqlxJson(
        json!({"trigger_rule":"all_done","retry":{"max":2}}),
    ))
    .bind(company_id)
    .bind(task_id)
    .execute(&pool)
    .await
    .expect("task context transition");

    let replay: (SqlxJson<Value>, i64, bool) = sqlx::query_as(
        "SELECT snapshot,aggregate_version,deleted FROM company_replay_task_context($1,$2)",
    )
    .bind(company_id)
    .bind(task_id)
    .fetch_one(&pool)
    .await
    .expect("task context replay");
    assert_eq!(replay.1, 2);
    assert!(!replay.2);
    assert_eq!(replay.0 .0["forked_from_seq"], 7);
    assert_eq!(replay.0 .0["display_number"], 2);
    assert_eq!(replay.0 .0["goal_ancestry"].as_array().unwrap().len(), 2);

    let drift: (bool, String) = sqlx::query_as(
        "SELECT has_drift,drift_kind FROM company_task_context_projection_drift($1,$2)",
    )
    .bind(company_id)
    .bind(task_id)
    .fetch_one(&pool)
    .await
    .expect("task context drift");
    assert_eq!(drift, (false, "in_sync".to_owned()));

    let checkpoint: SqlxJson<Value> =
        sqlx::query_scalar("SELECT company_record_replay_checkpoint($1,'task_context',$2,$3)")
            .bind(company_id)
            .bind(task_id)
            .bind(Uuid::new_v4())
            .fetch_one(&pool)
            .await
            .expect("task context checkpoint");
    assert_eq!(checkpoint.0["aggregate_version"], 2);

    let head: SqlxJson<Value> =
        sqlx::query_scalar("SELECT company_export_event_stream_head($1,'task_context',$2)")
            .bind(company_id)
            .bind(task_id)
            .fetch_one(&pool)
            .await
            .expect("task context stream head");
    assert_eq!(head.0["aggregate_kind"], "task_context");
    assert_eq!(head.0["event_count"], 2);

    let anchored: SqlxJson<Value> = sqlx::query_scalar(
        "SELECT company_record_event_stream_anchor(
            $1,'task_context',$2,$3,'test-task-context','task-context/0001',$4)",
    )
    .bind(company_id)
    .bind(task_id)
    .bind(Uuid::new_v4())
    .bind(SqlxJson(json!({
        "schema":"company_os.external_event_stream_anchor.v1",
        "namespace":"test-task-context","reference":"task-context/0001",
        "company_id":company_id.to_string(),"aggregate_kind":"task_context",
        "aggregate_id":task_id.to_string(),"aggregate_version":head.0["aggregate_version"],
        "event_count":head.0["event_count"],"source_event_id":head.0["source_event_id"],
        "head_hash":head.0["head_hash"],"proof":{"signature":"test"}
    })))
    .fetch_one(&pool)
    .await
    .expect("task context anchor");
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
    .expect("verify task context anchor");
    assert_eq!(verification, (true, "in_sync".to_owned()));

    let registered: SqlxJson<Value> = sqlx::query_scalar(
        "SELECT company_register_event_schema(
            'task_context','task_context_changed.v1',1,
            'company_replay_task_context','baseline',NULL,NULL,
            'migration:20260810175000')",
    )
    .fetch_one(&pool)
    .await
    .expect("idempotent task-context schema registration");
    assert_eq!(registered.0["idempotent"], true);
}

#[sqlx::test(migrations = "./migrations")]
async fn task_context_repair_is_projection_only_and_tombstones_survive(pool: PgPool) {
    let company_id = seed_company(&pool, "repair").await;
    let other_company = seed_company(&pool, "other").await;
    let task_id = seed_task(&pool, company_id).await;

    sqlx::query(
        "UPDATE tasks SET goal_ancestry=$1, forked_from_seq=11, step_policy=$2
          WHERE company_id=$3 AND id=$4",
    )
    .bind(SqlxJson(json!(["g1", "g2"])))
    .bind(SqlxJson(json!({"trigger_rule":"any_success"})))
    .bind(company_id)
    .bind(task_id)
    .execute(&pool)
    .await
    .expect("task context transition");

    let mutation = sqlx::query(
        "UPDATE company_task_context_events SET actor='forged'
          WHERE company_id=$1 AND task_id=$2",
    )
    .bind(company_id)
    .bind(task_id)
    .execute(&pool)
    .await
    .expect_err("task context history must be append-only");
    assert_eq!(database_code(&mutation).as_deref(), Some("23514"));

    let mut corrupt_tx = pool.begin().await.expect("begin projection corruption");
    sqlx::query("ALTER TABLE tasks DISABLE TRIGGER USER")
        .execute(&mut *corrupt_tx)
        .await
        .expect("disable task triggers");
    sqlx::query(
        "UPDATE tasks SET goal_ancestry='[\"forged\"]', forked_from_seq=99,
                step_policy='{}'::jsonb WHERE company_id=$1 AND id=$2",
    )
    .bind(company_id)
    .bind(task_id)
    .execute(&mut *corrupt_tx)
    .await
    .expect("corrupt task context projection");
    sqlx::query("ALTER TABLE tasks ENABLE TRIGGER USER")
        .execute(&mut *corrupt_tx)
        .await
        .expect("restore task triggers");
    corrupt_tx.commit().await.expect("commit task corruption");

    let drift: String =
        sqlx::query_scalar("SELECT drift_kind FROM company_task_context_projection_drift($1,$2)")
            .bind(company_id)
            .bind(task_id)
            .fetch_one(&pool)
            .await
            .expect("task context projection drift");
    assert_eq!(drift, "snapshot_mismatch");

    let repaired: SqlxJson<Value> =
        sqlx::query_scalar("SELECT company_rebuild_projection($1,'task_context',$2,$3)")
            .bind(company_id)
            .bind(task_id)
            .bind(Uuid::new_v4())
            .fetch_one(&pool)
            .await
            .expect("repair task context projection");
    assert_eq!(repaired.0["idempotent"], false);
    assert_eq!(repaired.0["aggregate_version"], 2);

    let state: (SqlxJson<Value>, i64) = sqlx::query_as(
        "SELECT goal_ancestry, forked_from_seq FROM tasks WHERE company_id=$1 AND id=$2",
    )
    .bind(company_id)
    .bind(task_id)
    .fetch_one(&pool)
    .await
    .expect("repaired task context projection");
    assert_eq!(state.0 .0, json!(["g1", "g2"]));
    assert_eq!(state.1, 11);

    let event_count: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM company_task_context_events WHERE company_id=$1 AND task_id=$2",
    )
    .bind(company_id)
    .bind(task_id)
    .fetch_one(&pool)
    .await
    .expect("task context event count");
    assert_eq!(event_count, 2, "repair must not append a history event");

    let cross_tenant = sqlx::query_scalar::<_, SqlxJson<Value>>(
        "SELECT company_rebuild_projection($1,'task_context',$2,$3)",
    )
    .bind(other_company)
    .bind(task_id)
    .bind(Uuid::new_v4())
    .fetch_one(&pool)
    .await
    .expect_err("cross-tenant task context repair must fail closed");
    assert_eq!(database_code(&cross_tenant).as_deref(), Some("P0002"));

    sqlx::query("DELETE FROM tasks WHERE company_id=$1 AND id=$2")
        .bind(company_id)
        .bind(task_id)
        .execute(&pool)
        .await
        .expect("task context tombstone");
    let deleted: (Option<SqlxJson<Value>>, i64, bool) = sqlx::query_as(
        "SELECT snapshot,aggregate_version,deleted FROM company_replay_task_context($1,$2)",
    )
    .bind(company_id)
    .bind(task_id)
    .fetch_one(&pool)
    .await
    .expect("task context tombstone replay");
    assert!(deleted.0.is_none());
    assert_eq!(deleted.1, 3);
    assert!(deleted.2);
}
