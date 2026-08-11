//! Contract coverage for connector-session history.
//!
//! Connector accounts/OAuth state are deliberately excluded because they can
//! contain credentials. A connector session is non-secret routing/context
//! state and is therefore captured as a complete immutable row stream.

use serde_json::{json, Value};
use sqlx::{types::Json as SqlxJson, PgPool};
use uuid::Uuid;

async fn seed_company(pool: &PgPool) -> Uuid {
    sqlx::query_scalar("INSERT INTO companies(slug,display_name) VALUES($1,$1) RETURNING id")
        .bind(format!("connector-session-{}", Uuid::new_v4()))
        .fetch_one(pool)
        .await
        .expect("company")
}

fn database_code(error: &sqlx::Error) -> Option<String> {
    error
        .as_database_error()
        .and_then(|database| database.code())
        .map(|code| code.into_owned())
}

async fn seed_session(pool: &PgPool, company_id: Uuid) -> Uuid {
    sqlx::query_scalar(
        r#"INSERT INTO company_connector_sessions(
               company_id, session_key, user_ref, thread_id,
               linked_accounts, preferred_connectors, allowed_toolkits, context_meta
           ) VALUES($1,'operator-session','user-1','thread-1',$2,$3,$4,$5)
           RETURNING id"#,
    )
    .bind(company_id)
    .bind(SqlxJson(json!(["github:primary"])))
    .bind(SqlxJson(json!(["github"])))
    .bind(SqlxJson(json!(["issues", "pulls"])))
    .bind(SqlxJson(json!({"surface":"console"})))
    .fetch_one(pool)
    .await
    .expect("connector session")
}

#[sqlx::test(migrations = "./migrations")]
async fn connector_sessions_append_replay_checkpoint_and_external_head(pool: PgPool) {
    let company_id = seed_company(&pool).await;
    let session_id = seed_session(&pool, company_id).await;

    sqlx::query(
        "UPDATE company_connector_sessions
            SET status='paused', context_meta=$3, last_active_at=clock_timestamp()
          WHERE company_id=$1 AND id=$2",
    )
    .bind(company_id)
    .bind(session_id)
    .bind(SqlxJson(json!({"surface":"console","reason":"idle"})))
    .execute(&pool)
    .await
    .expect("session transition");

    let replay: (SqlxJson<Value>, i64, bool) = sqlx::query_as(
        "SELECT snapshot,aggregate_version,deleted
           FROM company_replay_connector_session($1,$2)",
    )
    .bind(company_id)
    .bind(session_id)
    .fetch_one(&pool)
    .await
    .expect("session replay");
    assert_eq!(replay.1, 2);
    assert!(!replay.2);
    assert_eq!(replay.0 .0["status"], "paused");
    assert_eq!(replay.0 .0["context_meta"]["reason"], "idle");

    let drift: (bool, String) = sqlx::query_as(
        "SELECT has_drift,drift_kind
           FROM company_connector_session_projection_drift($1,$2)",
    )
    .bind(company_id)
    .bind(session_id)
    .fetch_one(&pool)
    .await
    .expect("session drift");
    assert_eq!(drift, (false, "in_sync".to_owned()));

    let checkpoint: SqlxJson<Value> =
        sqlx::query_scalar("SELECT company_record_replay_checkpoint($1,'connector_session',$2,$3)")
            .bind(company_id)
            .bind(session_id)
            .bind(Uuid::new_v4())
            .fetch_one(&pool)
            .await
            .expect("session checkpoint");
    assert_eq!(checkpoint.0["aggregate_version"], 2);

    let current: (Uuid, i64, bool) = sqlx::query_as(
        "SELECT checkpoint_id,aggregate_version,deleted
           FROM company_current_replay_checkpoint($1,'connector_session',$2)",
    )
    .bind(company_id)
    .bind(session_id)
    .fetch_one(&pool)
    .await
    .expect("current session checkpoint");
    assert_eq!(current.1, 2);
    assert!(!current.2);

    let exported: SqlxJson<Value> =
        sqlx::query_scalar("SELECT company_export_event_stream_head($1,'connector_session',$2)")
            .bind(company_id)
            .bind(session_id)
            .fetch_one(&pool)
            .await
            .expect("session external head");
    assert_eq!(exported.0["aggregate_kind"], "connector_session");
    assert_eq!(exported.0["aggregate_version"], 2);
    assert_eq!(exported.0["event_count"], 2);
    assert_eq!(exported.0["head_hash"].as_str().map(str::len), Some(64));

    let registered: SqlxJson<Value> = sqlx::query_scalar(
        "SELECT company_register_event_schema(
            'connector_session','connector_session_baseline.v1',1,
            'company_replay_connector_session','baseline',NULL,NULL,
            'migration:20260810150000')",
    )
    .fetch_one(&pool)
    .await
    .expect("idempotent connector-session schema registration");
    assert_eq!(registered.0["idempotent"], true);

    let anchored: SqlxJson<Value> = sqlx::query_scalar(
        "SELECT company_record_event_stream_anchor(
            $1,'connector_session',$2,$3,'test-connector-session','session/0001',$4)",
    )
    .bind(company_id)
    .bind(session_id)
    .bind(Uuid::new_v4())
    .bind(SqlxJson(json!({
        "schema": "company_os.external_event_stream_anchor.v1",
        "namespace": "test-connector-session",
        "reference": "session/0001",
        "company_id": company_id.to_string(),
        "aggregate_kind": "connector_session",
        "aggregate_id": session_id.to_string(),
        "aggregate_version": exported.0["aggregate_version"],
        "event_count": exported.0["event_count"],
        "source_event_id": exported.0["source_event_id"],
        "head_hash": exported.0["head_hash"],
        "proof": {"signature": "independent-test-store-proof"}
    })))
    .fetch_one(&pool)
    .await
    .expect("record connector-session external anchor");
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
    .expect("verify connector-session external anchor");
    assert_eq!(verification, (true, "in_sync".to_owned()));

    let idempotency = Uuid::new_v4();
    let mut tx = pool.begin().await.expect("begin provenance transaction");
    sqlx::query("SELECT set_config('hsm.event_idempotency_key',$1,true)")
        .bind(idempotency.to_string())
        .execute(&mut *tx)
        .await
        .expect("set event idempotency");
    sqlx::query(
        "UPDATE company_connector_sessions SET last_active_at=clock_timestamp()
           WHERE company_id=$1 AND id=$2",
    )
    .bind(company_id)
    .bind(session_id)
    .execute(&mut *tx)
    .await
    .expect("idempotent-keyed transition");
    tx.commit().await.expect("commit provenance transition");
    let stored_key: Option<Uuid> = sqlx::query_scalar(
        "SELECT idempotency_key::uuid FROM company_connector_session_events
          WHERE company_id=$1 AND session_id=$2 AND idempotency_key IS NOT NULL",
    )
    .bind(company_id)
    .bind(session_id)
    .fetch_one(&pool)
    .await
    .expect("stored idempotency key");
    assert_eq!(stored_key, Some(idempotency));
}

#[sqlx::test(migrations = "./migrations")]
async fn connector_session_repair_is_projection_only_and_identity_tampering_fails(pool: PgPool) {
    let company_id = seed_company(&pool).await;
    let session_id = seed_session(&pool, company_id).await;
    sqlx::query("UPDATE company_connector_sessions SET status='paused' WHERE id=$1")
        .bind(session_id)
        .execute(&pool)
        .await
        .expect("session transition");

    let mut corrupt_tx = pool.begin().await.expect("begin cache corruption");
    sqlx::query("ALTER TABLE company_connector_sessions DISABLE TRIGGER USER")
        .execute(&mut *corrupt_tx)
        .await
        .expect("disable session projection trigger");
    sqlx::query("UPDATE company_connector_sessions SET status='expired' WHERE id=$1")
        .bind(session_id)
        .execute(&mut *corrupt_tx)
        .await
        .expect("corrupt session cache");
    sqlx::query("ALTER TABLE company_connector_sessions ENABLE TRIGGER USER")
        .execute(&mut *corrupt_tx)
        .await
        .expect("restore session projection trigger");
    corrupt_tx.commit().await.expect("commit cache corruption");

    let repair: SqlxJson<Value> =
        sqlx::query_scalar("SELECT company_rebuild_projection($1,'connector_session',$2,$3)")
            .bind(company_id)
            .bind(session_id)
            .bind(Uuid::new_v4())
            .fetch_one(&pool)
            .await
            .expect("repair session projection");
    assert_eq!(repair.0["aggregate_version"], 2);
    assert_eq!(repair.0["idempotent"], false);
    let status: String = sqlx::query_scalar(
        "SELECT status FROM company_connector_sessions WHERE company_id=$1 AND id=$2",
    )
    .bind(company_id)
    .bind(session_id)
    .fetch_one(&pool)
    .await
    .expect("repaired session status");
    assert_eq!(status, "paused");

    let event_count: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM company_connector_session_events WHERE company_id=$1 AND session_id=$2",
    )
    .bind(company_id)
    .bind(session_id)
    .fetch_one(&pool)
    .await
    .expect("session event count");
    assert_eq!(event_count, 2, "repair must not append an event");

    let mutation = sqlx::query(
        "UPDATE company_connector_session_events SET actor='tampered'
          WHERE company_id=$1 AND session_id=$2 AND aggregate_version=2",
    )
    .bind(company_id)
    .bind(session_id)
    .execute(&pool)
    .await
    .expect_err("session event ledger must be append-only");
    assert_eq!(database_code(&mutation).as_deref(), Some("23514"));

    let mut tamper_tx = pool.begin().await.expect("begin identity tamper");
    sqlx::query("ALTER TABLE company_connector_session_events DISABLE TRIGGER USER")
        .execute(&mut *tamper_tx)
        .await
        .expect("disable session event guard");
    let forged_id = Uuid::new_v4();
    sqlx::query(
        "UPDATE company_connector_session_events
            SET snapshot=jsonb_set(snapshot,'{id}',to_jsonb($3::text),false)
          WHERE company_id=$1 AND session_id=$2 AND aggregate_version=2",
    )
    .bind(company_id)
    .bind(session_id)
    .bind(forged_id.to_string())
    .execute(&mut *tamper_tx)
    .await
    .expect_err("identity constraint must reject forged event");
    tamper_tx
        .rollback()
        .await
        .expect("rollback identity tamper");

    sqlx::query("DELETE FROM company_connector_sessions WHERE id=$1")
        .bind(session_id)
        .execute(&pool)
        .await
        .expect("session tombstone");
    let deleted: (Option<SqlxJson<Value>>, bool) =
        sqlx::query_as("SELECT snapshot,deleted FROM company_replay_connector_session($1,$2)")
            .bind(company_id)
            .bind(session_id)
            .fetch_one(&pool)
            .await
            .expect("deleted session replay");
    assert!(deleted.0.is_none());
    assert!(deleted.1);
}
