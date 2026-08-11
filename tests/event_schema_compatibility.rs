//! Contract tests for append-only immutable-event schema evolution metadata.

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

#[sqlx::test(migrations = "./migrations")]
async fn schema_registration_requires_explicit_compatibility_evidence(pool: PgPool) {
    let registered: SqlxJson<Value> = sqlx::query_scalar(
        "SELECT company_register_event_schema(
             'task_state','task_state_changed.v2',2,
             'company_replay_task_state_v2','upcast',1,
             'company_upcast_task_state_v1_to_v2','migration:test-v2'
         )",
    )
    .fetch_one(&pool)
    .await
    .expect("register compatible event schema");
    assert_eq!(registered.0["aggregate_kind"], "task_state");
    assert_eq!(registered.0["schema_version"], 2);
    assert_eq!(registered.0["compatibility_mode"], "upcast");
    assert_eq!(registered.0["idempotent"], false);

    let retry: SqlxJson<Value> = sqlx::query_scalar(
        "SELECT company_register_event_schema(
             'task_state','task_state_changed.v2',2,
             'company_replay_task_state_v2','upcast',1,
             'company_upcast_task_state_v1_to_v2','migration:test-v2'
         )",
    )
    .fetch_one(&pool)
    .await
    .expect("retry schema registration");
    assert_eq!(retry.0["idempotent"], true);

    let workflow_version: SqlxJson<Value> = sqlx::query_scalar(
        "SELECT company_register_event_schema(
             'workflow_frame','workflow_frame_changed.v2',2,
             'company_replay_workflow_frame_v2','compatible',1,
             NULL,'migration:test-workflow-v2'
         )",
    )
    .fetch_one(&pool)
    .await
    .expect("register workflow-frame schema version");
    assert_eq!(workflow_version.0["aggregate_kind"], "workflow_frame");
    assert_eq!(workflow_version.0["compatibility_mode"], "compatible");

    let missing_upcaster = sqlx::query(
        "SELECT company_register_event_schema(
             'task_state','task_state_changed.v3',3,
             'company_replay_task_state_v3','upcast',2,NULL,'migration:test-v3'
         )",
    )
    .execute(&pool)
    .await
    .expect_err("upcast schema without an upcaster must fail");
    assert_eq!(
        missing_upcaster
            .as_database_error()
            .and_then(|error| error.code())
            .map(|code| code.into_owned())
            .as_deref(),
        Some("23514")
    );

    let missing_migration = sqlx::query(
        "SELECT company_register_event_schema(
             'task_state','task_state_changed.v4',4,
             'company_replay_task_state_v4','compatible',2,NULL,NULL
         )",
    )
    .execute(&pool)
    .await
    .expect_err("compatible schema without migration evidence must fail");
    assert_eq!(
        missing_migration
            .as_database_error()
            .and_then(|error| error.code())
            .map(|code| code.into_owned())
            .as_deref(),
        Some("23514")
    );
}

#[sqlx::test(migrations = "./migrations")]
async fn schema_registry_rows_are_append_only_and_unknown_kinds_fail(pool: PgPool) {
    let mutation = sqlx::query(
        "UPDATE company_event_schema_registry
         SET decoder_ref='forged' WHERE aggregate_kind='task_state'
           AND event_type='task_state_baseline.v1' AND schema_version=1",
    )
    .execute(&pool)
    .await
    .expect_err("schema registry rows must be append-only");
    assert_eq!(
        mutation
            .as_database_error()
            .and_then(|error| error.code())
            .map(|code| code.into_owned())
            .as_deref(),
        Some("23514")
    );

    let unknown_kind = sqlx::query(
        "SELECT company_register_event_schema(
             'unknown_kind','unknown.v1',1,
             'company_replay_unknown','baseline',NULL,NULL,'migration:unknown'
         )",
    )
    .execute(&pool)
    .await
    .expect_err("unknown aggregate kinds must fail closed");
    assert_eq!(
        unknown_kind
            .as_database_error()
            .and_then(|error| error.code())
            .map(|code| code.into_owned())
            .as_deref(),
        Some("23514")
    );
}

#[sqlx::test(migrations = "./migrations")]
async fn registered_v2_task_state_events_are_upcast_during_replay(pool: PgPool) {
    let company_id = seed_company(&pool, "schema-aware-task-state").await;
    let task_id: Uuid = sqlx::query_scalar(
        "INSERT INTO tasks(company_id,title,state,display_number) \
         VALUES($1,'schema-aware task','open',1) RETURNING id",
    )
    .bind(company_id)
    .fetch_one(&pool)
    .await
    .expect("create task projection");

    let registration: SqlxJson<Value> = sqlx::query_scalar(
        "SELECT company_register_event_schema(
             'task_state','task_state_changed.v2',2,
             'company_replay_task_state_v2','upcast',1,
             'company_upcast_task_state_v2_to_replay','migration:test-replay-v2'
         )",
    )
    .fetch_one(&pool)
    .await
    .expect("register executable v2 task-state schema");
    assert_eq!(registration.0["compatibility_mode"], "upcast");

    sqlx::query(
        r#"INSERT INTO company_task_state_events(
               company_id,task_id,aggregate_version,event_type,schema_version,
               from_state,to_state,event_payload,actor
           ) VALUES($1,$2,2,'task_state_changed.v2',2,NULL,NULL,$3,'test-v2')"#,
    )
    .bind(company_id)
    .bind(task_id)
    .bind(SqlxJson(serde_json::json!({
        "previous": "open",
        "next": "blocked"
    })))
    .execute(&pool)
    .await
    .expect("append schema-v2 event");

    let replay: (Option<String>, i64, bool) = sqlx::query_as(
        "SELECT state,aggregate_version,deleted \
         FROM company_replay_task_state($1,$2)",
    )
    .bind(company_id)
    .bind(task_id)
    .fetch_one(&pool)
    .await
    .expect("replay v1 and v2 task-state events");
    assert_eq!(replay, (Some("blocked".to_string()), 2, false));

    let normalized: SqlxJson<Value> = sqlx::query_scalar(
        r#"SELECT company_event_replay_payload(
               'task_state', event_type, schema_version, to_jsonb(event)
           )
           FROM company_task_state_events AS event
           WHERE event.company_id=$1 AND event.task_id=$2
             AND event.schema_version=2"#,
    )
    .bind(company_id)
    .bind(task_id)
    .fetch_one(&pool)
    .await
    .expect("load normalized v2 event");
    assert_eq!(normalized.0["event_type"], "task_state_changed.v1");
    assert_eq!(normalized.0["from_state"], "open");
    assert_eq!(normalized.0["to_state"], "blocked");
    assert_eq!(normalized.0["upcasted_from_schema_version"], 2);
}

#[sqlx::test(migrations = "./migrations")]
async fn replay_rejects_an_unallowlisted_registered_upcaster(pool: PgPool) {
    let _: SqlxJson<Value> = sqlx::query_scalar(
        "SELECT company_register_event_schema(
             'task_state','task_state_changed.v2',2,
             'company_replay_task_state_v2','upcast',1,
             'company_upcast_not_reviewed','migration:test-replay-v3'
         )",
    )
    .fetch_one(&pool)
    .await
    .expect("register metadata for unallowlisted upcaster");

    let rejected = sqlx::query_scalar::<_, SqlxJson<Value>>(
        r#"SELECT company_event_replay_payload(
               'task_state','task_state_changed.v2',2,
               '{"event_type":"task_state_changed.v2","schema_version":2}'::jsonb
           )"#,
    )
    .fetch_one(&pool)
    .await
    .expect_err("replay must reject an unallowlisted upcaster");
    assert_eq!(
        rejected
            .as_database_error()
            .and_then(|error| error.code())
            .map(|code| code.into_owned())
            .as_deref(),
        Some("0A000")
    );
}
