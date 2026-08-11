//! Registry-aware replay coverage for HITL preference schema evolution.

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
        .bind(format!("hitl-schema-{label}-{}", Uuid::new_v4()))
        .fetch_one(pool)
        .await
        .expect("company")
}

async fn seed_preference(pool: &PgPool, company_id: Uuid) -> Uuid {
    sqlx::query_scalar(
        "INSERT INTO hitl_preferences(company_id,user_ref,action_kind,mode,risk_threshold)
         VALUES($1,'schema-operator','tool_execution','ask',0.5) RETURNING id",
    )
    .bind(company_id)
    .fetch_one(pool)
    .await
    .expect("preference")
}

#[sqlx::test(migrations = "./migrations")]
async fn registered_hitl_v2_payloads_are_upcast_during_replay(pool: PgPool) {
    let company_id = seed_company(&pool, "upcast").await;
    let preference_id = seed_preference(&pool, company_id).await;

    let baseline: SqlxJson<Value> = sqlx::query_scalar(
        "SELECT snapshot FROM company_hitl_preference_events
         WHERE company_id=$1 AND hitl_preference_id=$2 AND aggregate_version=1",
    )
    .bind(company_id)
    .bind(preference_id)
    .fetch_one(&pool)
    .await
    .expect("baseline snapshot");
    let mut after = baseline.0.clone();
    after["mode"] = json!("auto");
    after["risk_threshold"] = json!(0.8);

    sqlx::query(
        r#"INSERT INTO company_hitl_preference_events(
               company_id,hitl_preference_id,aggregate_version,event_type,
               schema_version,from_snapshot,snapshot,event_payload,actor
           ) VALUES($1,$2,2,'hitl_preference_changed.v2',2,NULL,NULL,$3,'schema-test')"#,
    )
    .bind(company_id)
    .bind(preference_id)
    .bind(SqlxJson(json!({
        "before": baseline.0,
        "after": after,
    })))
    .execute(&pool)
    .await
    .expect("append v2 preference event");

    let replay: (SqlxJson<Value>, i64, bool) = sqlx::query_as(
        "SELECT snapshot,aggregate_version,deleted
         FROM company_replay_hitl_preference($1,$2)",
    )
    .bind(company_id)
    .bind(preference_id)
    .fetch_one(&pool)
    .await
    .expect("replay v1 baseline and v2 transition");
    assert_eq!(replay.1, 2);
    assert!(!replay.2);
    assert_eq!(replay.0 .0["mode"], "auto");
    assert_eq!(replay.0 .0["risk_threshold"], 0.8);

    let normalized: SqlxJson<Value> = sqlx::query_scalar(
        r#"SELECT company_event_replay_payload(
               'hitl_preference',event_type,schema_version,to_jsonb(event)
           )
           FROM company_hitl_preference_events AS event
           WHERE event.company_id=$1 AND event.hitl_preference_id=$2
             AND event.schema_version=2"#,
    )
    .bind(company_id)
    .bind(preference_id)
    .fetch_one(&pool)
    .await
    .expect("normalize v2 preference event");
    assert_eq!(normalized.0["event_type"], "hitl_preference_changed.v1");
    assert_eq!(normalized.0["snapshot"]["mode"], "auto");
    assert_eq!(normalized.0["upcasted_from_schema_version"], 2);

    let event_count: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM company_hitl_preference_events
         WHERE company_id=$1 AND hitl_preference_id=$2",
    )
    .bind(company_id)
    .bind(preference_id)
    .fetch_one(&pool)
    .await
    .expect("event count");
    assert_eq!(event_count, 2, "replay must not rewrite or compact history");
}

#[sqlx::test(migrations = "./migrations")]
async fn hitl_replay_rejects_a_registered_but_unimplemented_decoder(pool: PgPool) {
    sqlx::query(
        "INSERT INTO company_event_schema_registry(
             aggregate_kind,event_type,schema_version,decoder_ref,
             compatibility_mode,predecessor_schema_version,upcaster_ref,migration_ref
         ) VALUES(
             'hitl_preference','hitl_preference_changed.v3',3,
             'company_replay_hitl_preference_v3','upcast',2,
             'company_upcast_not_reviewed','migration:test-hitl-v3'
         )",
    )
    .execute(&pool)
    .await
    .expect("seed an explicit but unimplemented decoder contract");

    let rejected = sqlx::query_scalar::<_, SqlxJson<Value>>(
        r#"SELECT company_event_replay_payload(
               'hitl_preference','hitl_preference_changed.v3',3,
               '{"event_type":"hitl_preference_changed.v3","schema_version":3}'::jsonb
           )"#,
    )
    .fetch_one(&pool)
    .await
    .expect_err("unknown HITL decoder must fail closed");
    assert_eq!(database_code(&rejected).as_deref(), Some("0A000"));
}
