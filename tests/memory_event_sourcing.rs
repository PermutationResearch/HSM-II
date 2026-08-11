//! Contract tests for immutable memory-entry and memory-edge histories.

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

fn database_code(error: &sqlx::Error) -> Option<String> {
    error
        .as_database_error()
        .and_then(|database| database.code())
        .map(|code| code.into_owned())
}

#[sqlx::test(migrations = "./migrations")]
async fn memory_entry_replay_captures_complete_row_and_reports_projection_drift(pool: PgPool) {
    let company_id = seed_company(&pool, "memory-entry").await;
    let memory_id: Uuid = sqlx::query_scalar(
        "INSERT INTO company_memory_entries(company_id,scope,title,body,kind,context_key,embedding_json) VALUES($1,'shared','canonical','body','broadcast','ops',$2) RETURNING id",
    )
    .bind(company_id)
    .bind(SqlxJson(serde_json::json!([0.1, 0.2, 0.3])))
    .fetch_one(&pool)
    .await
    .expect("create memory entry");
    sqlx::query(
        "UPDATE company_memory_entries SET title='canonical-v2',summary_l0='summary' WHERE id=$1",
    )
    .bind(memory_id)
    .execute(&pool)
    .await
    .expect("append memory entry change");

    let replay: (SqlxJson<Value>, i64, bool) = sqlx::query_as(
        "SELECT snapshot,aggregate_version,deleted FROM company_replay_memory_entry($1,$2)",
    )
    .bind(company_id)
    .bind(memory_id)
    .fetch_one(&pool)
    .await
    .expect("replay memory entry");
    assert_eq!(replay.1, 2);
    assert!(!replay.2);
    assert_eq!(replay.0 .0["title"], "canonical-v2");
    assert_eq!(replay.0 .0["body"], "body");
    assert_eq!(replay.0 .0["kind"], "broadcast");
    assert_eq!(
        replay.0 .0["embedding_json"],
        serde_json::json!([0.1, 0.2, 0.3])
    );

    let drift: (bool, String) = sqlx::query_as(
        "SELECT has_drift,drift_kind FROM company_memory_entry_projection_drift($1) WHERE memory_id=$2",
    )
    .bind(company_id)
    .bind(memory_id)
    .fetch_one(&pool)
    .await
    .expect("read memory entry drift");
    assert!(!drift.0);
    assert_eq!(drift.1, "in_sync");

    let mut corrupt_tx = pool.begin().await.expect("begin memory corruption");
    sqlx::query(
        "ALTER TABLE company_memory_entries_stored DISABLE TRIGGER company_memory_entries_event_before_update",
    )
    .execute(&mut *corrupt_tx)
    .await
    .expect("disable memory event trigger");
    sqlx::query("UPDATE company_memory_entries_stored SET body='corrupt-cache' WHERE id=$1")
        .bind(memory_id)
        .execute(&mut *corrupt_tx)
        .await
        .expect("corrupt memory projection");
    sqlx::query(
        "ALTER TABLE company_memory_entries_stored ENABLE TRIGGER company_memory_entries_event_before_update",
    )
    .execute(&mut *corrupt_tx)
    .await
    .expect("restore memory event trigger");
    corrupt_tx.commit().await.expect("commit memory corruption");

    let drift: (bool, String) = sqlx::query_as(
        "SELECT has_drift,drift_kind FROM company_memory_entry_projection_drift($1) WHERE memory_id=$2",
    )
    .bind(company_id)
    .bind(memory_id)
    .fetch_one(&pool)
    .await
    .expect("read corrupted memory drift");
    assert!(drift.0);
    assert_eq!(drift.1, "snapshot_mismatch");
}

#[sqlx::test(migrations = "./migrations")]
async fn memory_edge_upsert_and_delete_replay_without_mutating_history(pool: PgPool) {
    let company_id = seed_company(&pool, "memory-edge").await;
    let from_id: Uuid = sqlx::query_scalar(
        "INSERT INTO company_memory_entries(company_id,scope,title,body) VALUES($1,'shared','from','body') RETURNING id",
    )
    .bind(company_id)
    .fetch_one(&pool)
    .await
    .expect("create source memory");
    let to_id: Uuid = sqlx::query_scalar(
        "INSERT INTO company_memory_entries(company_id,scope,title,body) VALUES($1,'shared','to','body') RETURNING id",
    )
    .bind(company_id)
    .fetch_one(&pool)
    .await
    .expect("create target memory");
    let edge_id: Uuid = sqlx::query_scalar(
        "INSERT INTO memory_edges(company_id,from_memory_id,to_memory_id,relation_type,confidence,metadata) VALUES($1,$2,$3,'supports',0.5,$4) RETURNING id",
    )
    .bind(company_id)
    .bind(from_id)
    .bind(to_id)
    .bind(SqlxJson(serde_json::json!({"source":"test"})))
    .fetch_one(&pool)
    .await
    .expect("create memory edge");
    sqlx::query("UPDATE memory_edges SET confidence=0.9 WHERE id=$1")
        .bind(edge_id)
        .execute(&pool)
        .await
        .expect("append edge change");

    let replay: (SqlxJson<Value>, i64, bool) = sqlx::query_as(
        "SELECT snapshot,aggregate_version,deleted FROM company_replay_memory_edge($1,$2)",
    )
    .bind(company_id)
    .bind(edge_id)
    .fetch_one(&pool)
    .await
    .expect("replay memory edge");
    assert_eq!(replay.1, 2);
    assert!(!replay.2);
    assert_eq!(replay.0 .0["confidence"], 0.9);
    assert_eq!(replay.0 .0["relation_type"], "supports");

    sqlx::query("DELETE FROM memory_edges WHERE id=$1")
        .bind(edge_id)
        .execute(&pool)
        .await
        .expect("append edge tombstone");
    let deleted: (Option<SqlxJson<Value>>, i64, bool) = sqlx::query_as(
        "SELECT snapshot,aggregate_version,deleted FROM company_replay_memory_edge($1,$2)",
    )
    .bind(company_id)
    .bind(edge_id)
    .fetch_one(&pool)
    .await
    .expect("replay deleted edge");
    assert!(deleted.0.is_none());
    assert_eq!(deleted.1, 3);
    assert!(deleted.2);

    let drift: (bool, String) = sqlx::query_as(
        "SELECT has_drift,drift_kind FROM company_memory_edge_projection_drift($1) WHERE edge_id=$2",
    )
    .bind(company_id)
    .bind(edge_id)
    .fetch_one(&pool)
    .await
    .expect("read deleted edge drift");
    assert!(!drift.0);
    assert_eq!(drift.1, "deleted_in_sync");
}

#[sqlx::test(migrations = "./migrations")]
async fn memory_event_identity_and_idempotency_guards_fail_closed(pool: PgPool) {
    let company_id = seed_company(&pool, "memory-identity").await;
    let other_company_id = seed_company(&pool, "memory-other").await;
    let memory_id: Uuid = sqlx::query_scalar(
        "INSERT INTO company_memory_entries(company_id,scope,title,body) VALUES($1,'shared','memory','body') RETURNING id",
    )
    .bind(company_id)
    .fetch_one(&pool)
    .await
    .expect("create memory");

    let mut first_tx = pool.begin().await.expect("begin memory command");
    sqlx::query("SELECT set_config('hsm.event_idempotency_key','memory-command-1',true)")
        .execute(&mut *first_tx)
        .await
        .expect("set memory idempotency key");
    sqlx::query("UPDATE company_memory_entries SET title='first' WHERE id=$1")
        .bind(memory_id)
        .execute(&mut *first_tx)
        .await
        .expect("append memory command");
    first_tx.commit().await.expect("commit memory command");

    let mut retry_tx = pool.begin().await.expect("begin memory retry");
    sqlx::query("SELECT set_config('hsm.event_idempotency_key','memory-command-1',true)")
        .execute(&mut *retry_tx)
        .await
        .expect("set retry idempotency key");
    let duplicate = sqlx::query("UPDATE company_memory_entries SET title='second' WHERE id=$1")
        .bind(memory_id)
        .execute(&mut *retry_tx)
        .await
        .expect_err("duplicate memory command must fail closed");
    assert_eq!(database_code(&duplicate).as_deref(), Some("23505"));
    retry_tx.rollback().await.expect("rollback memory retry");

    let identity_error = sqlx::query("UPDATE company_memory_entries SET company_id=$1 WHERE id=$2")
        .bind(other_company_id)
        .bind(memory_id)
        .execute(&pool)
        .await
        .expect_err("memory tenant identity must be immutable");
    assert_eq!(database_code(&identity_error).as_deref(), Some("23514"));

    let event_id: Uuid = sqlx::query_scalar(
        "SELECT id FROM company_memory_entry_events WHERE company_id=$1 AND memory_id=$2 ORDER BY aggregate_version DESC LIMIT 1",
    )
    .bind(company_id)
    .bind(memory_id)
    .fetch_one(&pool)
    .await
    .expect("read memory event id");
    let mutation =
        sqlx::query("UPDATE company_memory_entry_events SET reason='tampered' WHERE id=$1")
            .bind(event_id)
            .execute(&pool)
            .await
            .expect_err("memory event history must be append-only");
    assert_eq!(database_code(&mutation).as_deref(), Some("23514"));
}
