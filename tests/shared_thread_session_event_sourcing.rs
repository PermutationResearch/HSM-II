//! Immutable replay coverage for shared cross-operator thread sessions.
//!
//! The session projection remains the cache used by the workspace surface;
//! participants and arbitrary session state are captured in a complete,
//! append-only snapshot stream. Credential-bearing connector/OAuth state is
//! deliberately outside this aggregate.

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
        .bind(format!("shared-thread-events-{label}-{}", Uuid::new_v4()))
        .fetch_one(pool)
        .await
        .expect("company")
}

async fn seed_session(pool: &PgPool, company_id: Uuid) -> Uuid {
    sqlx::query_scalar(
        r#"INSERT INTO shared_thread_sessions(
               company_id, session_key, title, participants, state, is_active, created_by
           ) VALUES($1,'ops-room','Operations room',$2,$3,true,'operator-1')
           RETURNING id"#,
    )
    .bind(company_id)
    .bind(SqlxJson(json!(["operator-1", "operator-2"])))
    .bind(SqlxJson(json!({"topic":"incident-review","unread":2})))
    .fetch_one(pool)
    .await
    .expect("shared thread session")
}

#[sqlx::test(migrations = "./migrations")]
async fn shared_thread_sessions_replay_checkpoints_and_anchor(pool: PgPool) {
    let company_id = seed_company(&pool, "replay").await;
    let session_id = seed_session(&pool, company_id).await;

    sqlx::query(
        "UPDATE shared_thread_sessions
            SET title='Operations room v2', participants=$2, state=$3,
                is_active=false, updated_at=clock_timestamp()
          WHERE company_id=$1 AND id=$4",
    )
    .bind(company_id)
    .bind(SqlxJson(json!(["operator-1", "operator-2", "operator-3"])))
    .bind(SqlxJson(
        json!({"topic":"incident-review","unread":0,"resolved":true}),
    ))
    .bind(session_id)
    .execute(&pool)
    .await
    .expect("shared thread session transition");

    let replay: (SqlxJson<Value>, i64, bool) = sqlx::query_as(
        "SELECT snapshot,aggregate_version,deleted
           FROM company_replay_shared_thread_session($1,$2)",
    )
    .bind(company_id)
    .bind(session_id)
    .fetch_one(&pool)
    .await
    .expect("shared thread session replay");
    assert_eq!(replay.1, 2);
    assert!(!replay.2);
    assert_eq!(replay.0 .0["title"], "Operations room v2");
    assert_eq!(
        replay.0 .0["participants"],
        json!(["operator-1", "operator-2", "operator-3"])
    );
    assert_eq!(replay.0 .0["state"]["resolved"], true);
    assert_eq!(replay.0 .0["is_active"], false);

    let drift: (bool, String) = sqlx::query_as(
        "SELECT has_drift,drift_kind
           FROM company_shared_thread_session_projection_drift($1,$2)",
    )
    .bind(company_id)
    .bind(session_id)
    .fetch_one(&pool)
    .await
    .expect("shared thread session drift");
    assert_eq!(drift, (false, "in_sync".to_owned()));

    let checkpoint: SqlxJson<Value> = sqlx::query_scalar(
        "SELECT company_record_replay_checkpoint($1,'shared_thread_session',$2,$3)",
    )
    .bind(company_id)
    .bind(session_id)
    .bind(Uuid::new_v4())
    .fetch_one(&pool)
    .await
    .expect("shared thread session checkpoint");
    assert_eq!(checkpoint.0["aggregate_version"], 2);

    let current: (Uuid, i64, bool) = sqlx::query_as(
        "SELECT checkpoint_id,aggregate_version,deleted
           FROM company_current_replay_checkpoint($1,'shared_thread_session',$2)",
    )
    .bind(company_id)
    .bind(session_id)
    .fetch_one(&pool)
    .await
    .expect("current shared thread session checkpoint");
    assert_eq!(current.1, 2);
    assert!(!current.2);

    let head: SqlxJson<Value> = sqlx::query_scalar(
        "SELECT company_export_event_stream_head($1,'shared_thread_session',$2)",
    )
    .bind(company_id)
    .bind(session_id)
    .fetch_one(&pool)
    .await
    .expect("shared thread session stream head");
    assert_eq!(head.0["aggregate_kind"], "shared_thread_session");
    assert_eq!(head.0["aggregate_version"], 2);
    assert_eq!(head.0["event_count"], 2);
    assert_eq!(head.0["head_hash"].as_str().map(str::len), Some(64));

    let registered: SqlxJson<Value> = sqlx::query_scalar(
        "SELECT company_register_event_schema(
            'shared_thread_session','shared_thread_session_changed.v1',1,
            'company_replay_shared_thread_session','baseline',NULL,NULL,
            'migration:20260810172000')",
    )
    .fetch_one(&pool)
    .await
    .expect("idempotent shared-thread session schema registration");
    assert_eq!(registered.0["idempotent"], true);

    let anchored: SqlxJson<Value> = sqlx::query_scalar(
        "SELECT company_record_event_stream_anchor(
            $1,'shared_thread_session',$2,$3,'test-shared-thread','session/0001',$4)",
    )
    .bind(company_id)
    .bind(session_id)
    .bind(Uuid::new_v4())
    .bind(SqlxJson(json!({
        "schema": "company_os.external_event_stream_anchor.v1",
        "namespace": "test-shared-thread",
        "reference": "session/0001",
        "company_id": company_id.to_string(),
        "aggregate_kind": "shared_thread_session",
        "aggregate_id": session_id.to_string(),
        "aggregate_version": head.0["aggregate_version"],
        "event_count": head.0["event_count"],
        "source_event_id": head.0["source_event_id"],
        "head_hash": head.0["head_hash"],
        "proof": {"signature": "independent-test-proof"}
    })))
    .fetch_one(&pool)
    .await
    .expect("record shared-thread session external anchor");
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
    .expect("verify shared-thread session external anchor");
    assert_eq!(verification, (true, "in_sync".to_owned()));
}

#[sqlx::test(migrations = "./migrations")]
async fn shared_thread_session_repair_is_projection_only_and_history_is_immutable(pool: PgPool) {
    let company_id = seed_company(&pool, "repair").await;
    let other_company = seed_company(&pool, "other").await;
    let session_id = seed_session(&pool, company_id).await;

    let natural_identity = sqlx::query(
        "UPDATE shared_thread_sessions SET session_key='forged'
          WHERE company_id=$1 AND id=$2",
    )
    .bind(company_id)
    .bind(session_id)
    .execute(&pool)
    .await
    .expect_err("shared-thread session key must be immutable");
    assert_eq!(database_code(&natural_identity).as_deref(), Some("23514"));

    let mutation = sqlx::query(
        "UPDATE company_shared_thread_session_events SET actor='forged'
          WHERE company_id=$1 AND session_id=$2",
    )
    .bind(company_id)
    .bind(session_id)
    .execute(&pool)
    .await
    .expect_err("shared-thread session history must be append-only");
    assert_eq!(database_code(&mutation).as_deref(), Some("23514"));

    let mut corrupt_tx = pool.begin().await.expect("begin projection corruption");
    sqlx::query("ALTER TABLE shared_thread_sessions DISABLE TRIGGER USER")
        .execute(&mut *corrupt_tx)
        .await
        .expect("disable shared-thread projection trigger");
    sqlx::query(
        "UPDATE shared_thread_sessions
            SET title='corrupt', participants=$2, state=$3
          WHERE company_id=$1 AND id=$4",
    )
    .bind(company_id)
    .bind(SqlxJson(json!(["forged"])))
    .bind(SqlxJson(json!({"corrupt":true})))
    .bind(session_id)
    .execute(&mut *corrupt_tx)
    .await
    .expect("corrupt shared-thread projection");
    sqlx::query("ALTER TABLE shared_thread_sessions ENABLE TRIGGER USER")
        .execute(&mut *corrupt_tx)
        .await
        .expect("restore shared-thread projection trigger");
    corrupt_tx
        .commit()
        .await
        .expect("commit projection corruption");

    let drift: String = sqlx::query_scalar(
        "SELECT drift_kind FROM company_shared_thread_session_projection_drift($1,$2)",
    )
    .bind(company_id)
    .bind(session_id)
    .fetch_one(&pool)
    .await
    .expect("shared-thread projection drift");
    assert_eq!(drift, "snapshot_mismatch");

    let repaired: SqlxJson<Value> =
        sqlx::query_scalar("SELECT company_rebuild_projection($1,'shared_thread_session',$2,$3)")
            .bind(company_id)
            .bind(session_id)
            .bind(Uuid::new_v4())
            .fetch_one(&pool)
            .await
            .expect("repair shared-thread projection");
    assert_eq!(repaired.0["idempotent"], false);
    assert_eq!(repaired.0["aggregate_version"], 1);

    let state: (String, SqlxJson<Value>, SqlxJson<Value>) = sqlx::query_as(
        "SELECT title,participants,state FROM shared_thread_sessions
          WHERE company_id=$1 AND id=$2",
    )
    .bind(company_id)
    .bind(session_id)
    .fetch_one(&pool)
    .await
    .expect("repaired shared-thread projection");
    assert_eq!(state.0, "Operations room");
    assert_eq!(state.1 .0, json!(["operator-1", "operator-2"]));
    assert_eq!(state.2 .0["topic"], "incident-review");

    let event_count: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM company_shared_thread_session_events
          WHERE company_id=$1 AND session_id=$2",
    )
    .bind(company_id)
    .bind(session_id)
    .fetch_one(&pool)
    .await
    .expect("shared-thread event count");
    assert_eq!(event_count, 1, "repair must not append a history event");

    let cross_tenant = sqlx::query_scalar::<_, SqlxJson<Value>>(
        "SELECT company_rebuild_projection($1,'shared_thread_session',$2,$3)",
    )
    .bind(other_company)
    .bind(session_id)
    .bind(Uuid::new_v4())
    .fetch_one(&pool)
    .await
    .expect_err("cross-tenant shared-thread repair must fail closed");
    assert_eq!(database_code(&cross_tenant).as_deref(), Some("P0002"));

    sqlx::query("DELETE FROM shared_thread_sessions WHERE company_id=$1 AND id=$2")
        .bind(company_id)
        .bind(session_id)
        .execute(&pool)
        .await
        .expect("shared-thread session tombstone");
    let deleted: (Option<SqlxJson<Value>>, i64, bool) = sqlx::query_as(
        "SELECT snapshot,aggregate_version,deleted
           FROM company_replay_shared_thread_session($1,$2)",
    )
    .bind(company_id)
    .bind(session_id)
    .fetch_one(&pool)
    .await
    .expect("shared-thread tombstone replay");
    assert!(deleted.0.is_none());
    assert_eq!(deleted.1, 2);
    assert!(deleted.2);
}
