//! Immutable tool-capability catalog history and replay contracts.

use serde_json::{json, Value};
use sqlx::{types::Json as SqlxJson, PgPool};
use uuid::Uuid;

fn database_code(error: &sqlx::Error) -> Option<String> {
    error
        .as_database_error()
        .and_then(|database| database.code())
        .map(|code| code.into_owned())
}

async fn seed_company(pool: &PgPool, prefix: &str) -> Uuid {
    sqlx::query_scalar("INSERT INTO companies(slug,display_name) VALUES($1,$1) RETURNING id")
        .bind(format!("{prefix}-{}", Uuid::new_v4()))
        .fetch_one(pool)
        .await
        .expect("company")
}

#[sqlx::test(migrations = "./migrations")]
async fn tool_catalog_replay_preserves_schema_and_redacts_metadata(pool: PgPool) {
    let company_id = seed_company(&pool, "tool-catalog-replay").await;
    let source_id: Uuid = sqlx::query_scalar(
        "INSERT INTO company_tool_sources(company_id,kind,name,auth,config)
         VALUES($1,'openapi',$2,$3,$4) RETURNING id",
    )
    .bind(company_id)
    .bind(format!("source-{}", Uuid::new_v4()))
    .bind(SqlxJson(json!({"api_key":"source-auth-secret"})))
    .bind(SqlxJson(json!({"credential_key":"vault-ref"})))
    .fetch_one(&pool)
    .await
    .expect("tool source");
    let tool_id: Uuid = sqlx::query_scalar(
        "INSERT INTO company_tool_catalog(
             company_id,source_id,tool_key,display_name,description,schema,meta
         ) VALUES($1,$2,'billing.lookup','Billing lookup','initial',$3,$4)
         RETURNING id",
    )
    .bind(company_id)
    .bind(source_id)
    .bind(SqlxJson(json!({
        "type":"object",
        "properties":{"api_key":{"type":"string"}}
    })))
    .bind(SqlxJson(json!({
        "source_kind":"openapi",
        "credential_key":"vault-ref",
        "api_key":"catalog-secret",
        "nested":{"access_token":"nested-secret"}
    })))
    .fetch_one(&pool)
    .await
    .expect("tool catalog row");

    let baseline: (String, SqlxJson<Value>) = sqlx::query_as(
        "SELECT event_type,snapshot FROM company_tool_catalog_events
          WHERE company_id=$1 AND tool_id=$2 AND aggregate_version=1",
    )
    .bind(company_id)
    .bind(tool_id)
    .fetch_one(&pool)
    .await
    .expect("baseline event");
    assert_eq!(baseline.0, "tool_catalog_baseline.v1");
    assert_eq!(
        baseline.1 .0["schema"]["properties"]["api_key"]["type"],
        "string"
    );
    assert_eq!(baseline.1 .0["meta"]["credential_key"], "vault-ref");
    assert_eq!(baseline.1 .0["meta"]["api_key"]["_redacted"], true);
    assert_eq!(
        baseline.1 .0["meta"]["nested"]["access_token"]["_redacted"],
        true
    );
    assert!(!baseline.1 .0.to_string().contains("catalog-secret"));
    assert!(!baseline.1 .0.to_string().contains("nested-secret"));
    assert!(!baseline.1 .0.to_string().contains("source-auth-secret"));

    sqlx::query("UPDATE company_tool_catalog SET active=FALSE, display_name='Billing lookup v2' WHERE company_id=$1 AND id=$2")
        .bind(company_id)
        .bind(tool_id)
        .execute(&pool)
        .await
        .expect("append catalog transition");
    let replay: (SqlxJson<Value>, i64, bool) = sqlx::query_as(
        "SELECT snapshot,aggregate_version,deleted
           FROM company_replay_tool_catalog($1,$2)",
    )
    .bind(company_id)
    .bind(tool_id)
    .fetch_one(&pool)
    .await
    .expect("replay catalog");
    assert_eq!(replay.1, 2);
    assert!(!replay.2);
    assert_eq!(replay.0 .0["display_name"], "Billing lookup v2");
    assert_eq!(replay.0 .0["active"], false);
    assert_eq!(
        replay.0 .0["schema"]["properties"]["api_key"]["type"],
        "string"
    );

    sqlx::query("DELETE FROM company_tool_catalog WHERE company_id=$1 AND id=$2")
        .bind(company_id)
        .bind(tool_id)
        .execute(&pool)
        .await
        .expect("append catalog tombstone");
    let deleted: (Option<SqlxJson<Value>>, i64, bool) = sqlx::query_as(
        "SELECT snapshot,aggregate_version,deleted
           FROM company_replay_tool_catalog($1,$2)",
    )
    .bind(company_id)
    .bind(tool_id)
    .fetch_one(&pool)
    .await
    .expect("replay deleted catalog");
    assert!(deleted.0.is_none());
    assert_eq!(deleted.1, 3);
    assert!(deleted.2);
}

#[sqlx::test(migrations = "./migrations")]
async fn tool_catalog_append_boundary_rejects_identity_and_event_mutation(pool: PgPool) {
    let company_id = seed_company(&pool, "tool-catalog-boundary").await;
    let tool_id: Uuid = sqlx::query_scalar(
        "INSERT INTO company_tool_catalog(company_id,tool_key,display_name)
         VALUES($1,'fixture.tool','Fixture tool') RETURNING id",
    )
    .bind(company_id)
    .fetch_one(&pool)
    .await
    .expect("catalog row");
    let foreign_id = Uuid::new_v4();
    let bad_snapshot = json!({
        "id": foreign_id.to_string(),
        "company_id": company_id.to_string(),
        "source_id": null,
        "tool_key": "fixture.tool",
        "display_name": "Fixture tool",
        "description": null,
        "schema": {},
        "meta": {},
        "active": true,
        "created_at": "2026-01-01T00:00:00Z",
        "updated_at": "2026-01-01T00:00:00Z"
    });
    let error = sqlx::query(
        "INSERT INTO company_tool_catalog_events(
             company_id,tool_id,aggregate_version,event_type,from_snapshot,snapshot,actor
         ) VALUES($1,$2,99,'tool_catalog_changed.v1',$3,$3,'test')",
    )
    .bind(company_id)
    .bind(tool_id)
    .bind(SqlxJson(bad_snapshot))
    .execute(&pool)
    .await
    .expect_err("forged identity event must fail");
    assert_eq!(database_code(&error).as_deref(), Some("23514"));

    let event_id: Uuid = sqlx::query_scalar(
        "SELECT id FROM company_tool_catalog_events
          WHERE company_id=$1 AND tool_id=$2 AND aggregate_version=1",
    )
    .bind(company_id)
    .bind(tool_id)
    .fetch_one(&pool)
    .await
    .expect("baseline id");
    let error = sqlx::query("UPDATE company_tool_catalog_events SET actor='tampered' WHERE id=$1")
        .bind(event_id)
        .execute(&pool)
        .await
        .expect_err("event mutation must fail");
    assert_eq!(database_code(&error).as_deref(), Some("23514"));
}

#[sqlx::test(migrations = "./migrations")]
async fn tool_catalog_checkpoint_repair_and_external_head_are_idempotent(pool: PgPool) {
    let company_id = seed_company(&pool, "tool-catalog-checkpoint").await;
    sqlx::query("SELECT set_config('app.current_company_id',$1,true)")
        .bind(company_id.to_string())
        .execute(&pool)
        .await
        .expect("tenant context");
    let tool_id: Uuid = sqlx::query_scalar(
        "INSERT INTO company_tool_catalog(company_id,tool_key,display_name)
         VALUES($1,'fixture.tool','Fixture tool') RETURNING id",
    )
    .bind(company_id)
    .fetch_one(&pool)
    .await
    .expect("catalog row");
    sqlx::query(
        "UPDATE company_tool_catalog SET description='changed' WHERE company_id=$1 AND id=$2",
    )
    .bind(company_id)
    .bind(tool_id)
    .execute(&pool)
    .await
    .expect("catalog transition");

    let mut admin = pool.begin().await.expect("admin transaction");
    sqlx::query("SET LOCAL SESSION AUTHORIZATION 'hsm_admin'")
        .execute(&mut *admin)
        .await
        .expect("admin role");
    let request_id = Uuid::new_v4();
    let checkpoint: SqlxJson<Value> =
        sqlx::query_scalar("SELECT company_record_replay_checkpoint($1,'tool_catalog',$2,$3)")
            .bind(company_id)
            .bind(tool_id)
            .bind(request_id)
            .fetch_one(&mut *admin)
            .await
            .expect("generic tool checkpoint");
    assert_eq!(checkpoint.0["aggregate_version"], 2);
    assert_eq!(checkpoint.0["idempotent"], false);
    let retry: SqlxJson<Value> =
        sqlx::query_scalar("SELECT company_record_replay_checkpoint($1,'tool_catalog',$2,$3)")
            .bind(company_id)
            .bind(tool_id)
            .bind(request_id)
            .fetch_one(&mut *admin)
            .await
            .expect("checkpoint retry");
    assert_eq!(retry.0["idempotent"], true);
    admin.commit().await.expect("admin commit");

    let current: Option<(Uuid, i64, bool)> = sqlx::query_as(
        "SELECT checkpoint_id,aggregate_version,deleted
           FROM company_current_replay_checkpoint($1,'tool_catalog',$2)",
    )
    .bind(company_id)
    .bind(tool_id)
    .fetch_optional(&pool)
    .await
    .expect("current generic checkpoint");
    assert_eq!(current.map(|row| (row.1, row.2)), Some((2, false)));

    let mut corrupt = pool.begin().await.expect("corruption transaction");
    sqlx::query("ALTER TABLE company_tool_catalog DISABLE TRIGGER USER")
        .execute(&mut *corrupt)
        .await
        .expect("disable catalog projection triggers");
    sqlx::query(
        "UPDATE company_tool_catalog SET display_name='corrupt' WHERE company_id=$1 AND id=$2",
    )
    .bind(company_id)
    .bind(tool_id)
    .execute(&mut *corrupt)
    .await
    .expect("corrupt disposable projection");
    sqlx::query("ALTER TABLE company_tool_catalog ENABLE TRIGGER USER")
        .execute(&mut *corrupt)
        .await
        .expect("enable catalog projection triggers");
    corrupt.commit().await.expect("corruption commit");
    let drift: (bool, String) = sqlx::query_as(
        "SELECT has_drift,drift_kind
           FROM company_tool_catalog_projection_drift($1,$2)",
    )
    .bind(company_id)
    .bind(tool_id)
    .fetch_one(&pool)
    .await
    .expect("tool catalog drift");
    assert_eq!(drift, (true, "snapshot_mismatch".to_string()));

    let mut admin = pool.begin().await.expect("repair transaction");
    sqlx::query("SET LOCAL SESSION AUTHORIZATION 'hsm_admin'")
        .execute(&mut *admin)
        .await
        .expect("admin role for repair");
    let repaired: SqlxJson<Value> =
        sqlx::query_scalar("SELECT company_rebuild_projection($1,'tool_catalog',$2,$3)")
            .bind(company_id)
            .bind(tool_id)
            .bind(Uuid::new_v4())
            .fetch_one(&mut *admin)
            .await
            .expect("generic tool repair");
    assert_eq!(repaired.0["aggregate_version"], 2);
    admin.commit().await.expect("repair commit");

    let repaired_drift: (bool, String) = sqlx::query_as(
        "SELECT has_drift,drift_kind
           FROM company_tool_catalog_projection_drift($1,$2)",
    )
    .bind(company_id)
    .bind(tool_id)
    .fetch_one(&pool)
    .await
    .expect("repaired drift");
    assert_eq!(repaired_drift, (false, "in_sync".to_string()));

    let head: SqlxJson<Value> =
        sqlx::query_scalar("SELECT company_export_event_stream_head($1,'tool_catalog',$2)")
            .bind(company_id)
            .bind(tool_id)
            .fetch_one(&pool)
            .await
            .expect("tool catalog event head");
    assert_eq!(head.0["aggregate_version"], 2);
    assert_eq!(head.0["event_count"], 2);
    assert_eq!(head.0["aggregate_kind"], "tool_catalog");
}
