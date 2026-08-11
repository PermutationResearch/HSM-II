//! Immutable replay contract for the learned, non-secret HITL preference cache.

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
        .bind(format!("hitl-preference-events-{label}-{}", Uuid::new_v4()))
        .fetch_one(pool)
        .await
        .expect("company")
}

async fn seed_preference(pool: &PgPool, company_id: Uuid) -> Uuid {
    sqlx::query_scalar(
        "INSERT INTO hitl_preferences(company_id,user_ref,action_kind,mode,risk_threshold)
         VALUES($1,'operator','tool_execution','ask',0.5) RETURNING id",
    )
    .bind(company_id)
    .fetch_one(pool)
    .await
    .expect("preference")
}

#[sqlx::test(migrations = "./migrations")]
async fn hitl_preference_replays_repairs_checkpoints_and_anchors(pool: PgPool) {
    let company_id = seed_company(&pool, "replay").await;
    let preference_id = seed_preference(&pool, company_id).await;

    sqlx::query(
        "UPDATE hitl_preferences
            SET mode='auto', risk_threshold=0.8, confidence=0.9
          WHERE company_id=$1 AND id=$2",
    )
    .bind(company_id)
    .bind(preference_id)
    .execute(&pool)
    .await
    .expect("preference transition");

    let replay: (SqlxJson<Value>, i64, bool) = sqlx::query_as(
        "SELECT snapshot,aggregate_version,deleted
           FROM company_replay_hitl_preference($1,$2)",
    )
    .bind(company_id)
    .bind(preference_id)
    .fetch_one(&pool)
    .await
    .expect("preference replay");
    assert_eq!(replay.1, 2);
    assert!(!replay.2);
    assert_eq!(replay.0 .0["mode"], "auto");
    assert_eq!(replay.0 .0["confidence"], 0.9);

    let drift: (bool, String) = sqlx::query_as(
        "SELECT has_drift,drift_kind
           FROM company_hitl_preference_projection_drift($1,$2)",
    )
    .bind(company_id)
    .bind(preference_id)
    .fetch_one(&pool)
    .await
    .expect("preference drift");
    assert_eq!(drift, (false, "in_sync".to_owned()));

    let checkpoint: SqlxJson<Value> =
        sqlx::query_scalar("SELECT company_record_replay_checkpoint($1,'hitl_preference',$2,$3)")
            .bind(company_id)
            .bind(preference_id)
            .bind(Uuid::new_v4())
            .fetch_one(&pool)
            .await
            .expect("preference checkpoint");
    assert_eq!(checkpoint.0["aggregate_version"], 2);

    let head: SqlxJson<Value> =
        sqlx::query_scalar("SELECT company_export_event_stream_head($1,'hitl_preference',$2)")
            .bind(company_id)
            .bind(preference_id)
            .fetch_one(&pool)
            .await
            .expect("preference head");
    assert_eq!(head.0["aggregate_kind"], "hitl_preference");
    assert_eq!(head.0["event_count"], 2);
    assert_eq!(head.0["head_hash"].as_str().map(str::len), Some(64));

    let registered: SqlxJson<Value> = sqlx::query_scalar(
        "SELECT company_register_event_schema(
            'hitl_preference','hitl_preference_changed.v1',1,
            'company_replay_hitl_preference','baseline',NULL,NULL,
            'migration:20260810170000')",
    )
    .fetch_one(&pool)
    .await
    .expect("idempotent preference schema registration");
    assert_eq!(registered.0["idempotent"], true);

    let external_receipt = json!({
        "schema": "company_os.external_event_stream_anchor.v1",
        "namespace": "test-hitl",
        "reference": "hitl/0001",
        "company_id": company_id.to_string(),
        "aggregate_kind": "hitl_preference",
        "aggregate_id": preference_id.to_string(),
        "aggregate_version": head.0["aggregate_version"],
        "event_count": head.0["event_count"],
        "source_event_id": head.0["source_event_id"],
        "head_hash": head.0["head_hash"],
        "proof": {"signature": "test-proof"}
    });
    let anchored: SqlxJson<Value> = sqlx::query_scalar(
        "SELECT company_record_event_stream_anchor(
             $1,'hitl_preference',$2,$3,'test-hitl','hitl/0001',$4)",
    )
    .bind(company_id)
    .bind(preference_id)
    .bind(Uuid::new_v4())
    .bind(SqlxJson(external_receipt))
    .fetch_one(&pool)
    .await
    .expect("preference anchor");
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
    .expect("verify preference anchor");
    assert_eq!(verification, (true, "in_sync".to_owned()));
}

#[sqlx::test(migrations = "./migrations")]
async fn hitl_preference_history_is_immutable_and_repair_is_fail_closed(pool: PgPool) {
    let company_id = seed_company(&pool, "repair").await;
    let other_company = seed_company(&pool, "other").await;
    let preference_id = seed_preference(&pool, company_id).await;

    let mutation = sqlx::query(
        "UPDATE company_hitl_preference_events
            SET actor='forged' WHERE company_id=$1",
    )
    .bind(company_id)
    .execute(&pool)
    .await
    .expect_err("preference events must be append-only");
    assert_eq!(database_code(&mutation).as_deref(), Some("23514"));

    sqlx::query("ALTER TABLE hitl_preferences DISABLE TRIGGER hitl_preferences_before_update")
        .execute(&pool)
        .await
        .expect("disable preference projection trigger");
    sqlx::query("UPDATE hitl_preferences SET mode='always_ask',confidence=0.1 WHERE id=$1")
        .bind(preference_id)
        .execute(&pool)
        .await
        .expect("corrupt preference projection");
    sqlx::query("ALTER TABLE hitl_preferences ENABLE TRIGGER hitl_preferences_before_update")
        .execute(&pool)
        .await
        .expect("restore preference projection trigger");

    let drift: String = sqlx::query_scalar(
        "SELECT drift_kind FROM company_hitl_preference_projection_drift($1,$2)",
    )
    .bind(company_id)
    .bind(preference_id)
    .fetch_one(&pool)
    .await
    .expect("preference drift after corruption");
    assert_eq!(drift, "snapshot_mismatch");

    let repaired: SqlxJson<Value> =
        sqlx::query_scalar("SELECT company_rebuild_projection($1,'hitl_preference',$2,$3)")
            .bind(company_id)
            .bind(preference_id)
            .bind(Uuid::new_v4())
            .fetch_one(&pool)
            .await
            .expect("repair preference projection");
    assert_eq!(repaired.0["idempotent"], false);
    let mode: String = sqlx::query_scalar("SELECT mode FROM hitl_preferences WHERE id=$1")
        .bind(preference_id)
        .fetch_one(&pool)
        .await
        .expect("repaired preference");
    assert_eq!(mode, "ask");

    let cross_tenant = sqlx::query_scalar::<_, SqlxJson<Value>>(
        "SELECT company_rebuild_projection($1,'hitl_preference',$2,$3)",
    )
    .bind(other_company)
    .bind(preference_id)
    .bind(Uuid::new_v4())
    .fetch_one(&pool)
    .await
    .expect_err("cross-tenant repair must fail closed");
    assert_eq!(database_code(&cross_tenant).as_deref(), Some("P0002"));

    sqlx::query("DELETE FROM hitl_preferences WHERE company_id=$1 AND id=$2")
        .bind(company_id)
        .bind(preference_id)
        .execute(&pool)
        .await
        .expect("preference tombstone");
    let deleted: (Option<SqlxJson<Value>>, i64, bool) = sqlx::query_as(
        "SELECT snapshot,aggregate_version,deleted
           FROM company_replay_hitl_preference($1,$2)",
    )
    .bind(company_id)
    .bind(preference_id)
    .fetch_one(&pool)
    .await
    .expect("preference tombstone replay");
    assert!(deleted.0.is_none());
    assert_eq!(deleted.1, 2);
    assert!(deleted.2);
}
