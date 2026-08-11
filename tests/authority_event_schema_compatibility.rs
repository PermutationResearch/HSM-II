//! Registry-aware schema evolution coverage for authority event replay.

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
        .bind(format!("authority-schema-{label}-{}", Uuid::new_v4()))
        .fetch_one(pool)
        .await
        .expect("company")
}

async fn seed_agent(pool: &PgPool, company_id: Uuid) -> Uuid {
    sqlx::query_scalar(
        "INSERT INTO company_agents(company_id,name,role,status)
         VALUES($1,'schema-owner','owner','active') RETURNING id",
    )
    .bind(company_id)
    .fetch_one(pool)
    .await
    .expect("agent")
}

#[sqlx::test(migrations = "./migrations")]
async fn registered_authority_v2_transition_is_upcast_during_replay(pool: PgPool) {
    let company_id = seed_company(&pool, "transition").await;
    let owner_id = seed_agent(&pool, company_id).await;
    let token_id: Uuid = sqlx::query_scalar(
        "INSERT INTO company_principal_tokens(
             company_id,principal,token_hash,status,created_by,principal_kind,principal_id
         ) VALUES($1,'schema-owner',$2,'active','schema-owner','company_agent',$3)
         RETURNING id",
    )
    .bind(company_id)
    .bind("schema-authority-token")
    .bind(owner_id)
    .fetch_one(&pool)
    .await
    .expect("token");

    let baseline: SqlxJson<Value> =
        sqlx::query_scalar("SELECT snapshot FROM company_replay_principal_token($1,$2)")
            .bind(company_id)
            .bind(token_id)
            .fetch_one(&pool)
            .await
            .expect("baseline replay");
    let mut current = baseline.0.clone();
    current["status"] = json!("revoked");

    sqlx::query(
        "INSERT INTO company_authority_events(
             company_id,aggregate_kind,aggregate_id,aggregate_version,event_type,
             schema_version,from_snapshot,snapshot,event_payload,actor
         ) VALUES($1,'principal_token',$2,2,'principal_token_changed.v2',2,NULL,NULL,$3,'schema-v2')",
    )
    .bind(company_id)
    .bind(token_id)
    .bind(SqlxJson(json!({
        "previous": baseline.0,
        "current": current,
    })))
    .execute(&pool)
    .await
    .expect("append v2 authority event");

    let replay: (SqlxJson<Value>, i64, bool) = sqlx::query_as(
        "SELECT snapshot,aggregate_version,deleted
           FROM company_replay_principal_token($1,$2)",
    )
    .bind(company_id)
    .bind(token_id)
    .fetch_one(&pool)
    .await
    .expect("replay v1 plus v2 authority history");
    assert_eq!(replay.1, 2);
    assert!(!replay.2);
    assert_eq!(replay.0 .0["status"], "revoked");
    assert!(!replay.0 .0.to_string().contains("schema-authority-token"));

    let normalized: SqlxJson<Value> = sqlx::query_scalar(
        "SELECT company_authority_event_replay_payload(
             'principal_token',event_type,schema_version,to_jsonb(event)
           )
           FROM company_authority_events AS event
          WHERE company_id=$1 AND aggregate_id=$2 AND schema_version=2",
    )
    .bind(company_id)
    .bind(token_id)
    .fetch_one(&pool)
    .await
    .expect("normalize v2 authority event");
    assert_eq!(normalized.0["event_type"], "principal_token_changed.v1");
    assert_eq!(normalized.0["schema_version"], 1);
    assert_eq!(normalized.0["from_snapshot"]["status"], "active");
    assert_eq!(normalized.0["snapshot"]["status"], "revoked");
    assert_eq!(
        normalized.0["upcaster_ref"],
        "company_upcast_authority_v2_to_replay"
    );
}

#[sqlx::test(migrations = "./migrations")]
async fn authority_replay_rejects_an_unallowlisted_registered_upcaster(pool: PgPool) {
    let _: SqlxJson<Value> = sqlx::query_scalar(
        "SELECT company_register_event_schema(
             'principal_token','principal_token_changed.v3',3,
             'company_replay_authority_v3','upcast',2,
             'company_upcast_not_reviewed','migration:test-authority-v3'
         )",
    )
    .fetch_one(&pool)
    .await
    .expect("register metadata for unallowlisted authority upcaster");

    let rejected = sqlx::query_scalar::<_, SqlxJson<Value>>(
        r#"SELECT company_event_replay_payload(
               'principal_token','principal_token_changed.v3',3,
               '{"aggregate_kind":"principal_token",
                 "event_type":"principal_token_changed.v3",
                 "schema_version":3}'::jsonb
           )"#,
    )
    .fetch_one(&pool)
    .await
    .expect_err("unknown authority upcaster must fail closed");
    assert_eq!(database_code(&rejected).as_deref(), Some("0A000"));
}
