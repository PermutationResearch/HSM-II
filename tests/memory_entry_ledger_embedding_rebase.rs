//! Contract tests for the memory-entry ledger rebase after 20260927010000.
//!
//! 20260927010000 added three columns to company_memory_entries_stored without
//! appending ledger events, so a row written before it no longer matches its
//! last event snapshot and its next UPDATE or DELETE is refused as projection
//! drift. These tests stop the migration chain just before that column change,
//! write rows the way the old schema did, and then apply the rest of the chain.

use serde_json::Value;
use sqlx::{types::Json as SqlxJson, PgPool};
use std::path::{Path, PathBuf};
use uuid::Uuid;

const EMBEDDING_IDENTITY_COLUMNS: i64 = 20260927010000;
const REBASE_ACTOR: &str = "migration:20261013120000";

fn migrations_dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("migrations")
}

async fn migrate_before(pool: &PgPool, version: i64) {
    let staged = tempfile::tempdir().expect("staged migration directory");
    let mut copied = 0;
    for entry in std::fs::read_dir(migrations_dir()).expect("read migrations") {
        let path = entry.expect("migration entry").path();
        let name = path.file_name().unwrap().to_string_lossy().into_owned();
        let Some(prefix) = name.split("__").next() else {
            continue;
        };
        let Ok(migration_version) = prefix.parse::<i64>() else {
            continue;
        };
        if migration_version < version {
            std::fs::copy(&path, staged.path().join(&name)).expect("stage migration");
            copied += 1;
        }
    }
    assert!(copied > 0, "no migrations staged before {version}");
    sqlx::migrate::Migrator::new(staged.path())
        .await
        .expect("load staged migrations")
        .run(pool)
        .await
        .expect("apply migrations before the column change");
}

async fn migrate_rest(pool: &PgPool) -> Result<(), sqlx::migrate::MigrateError> {
    sqlx::migrate::Migrator::new(migrations_dir())
        .await
        .expect("load migrations")
        .run(pool)
        .await
}

async fn seed_company(pool: &PgPool, slug: &str) -> Uuid {
    sqlx::query_scalar("INSERT INTO companies(slug,display_name) VALUES($1,$1) RETURNING id")
        .bind(slug)
        .fetch_one(pool)
        .await
        .expect("seed company")
}

async fn seed_memory(pool: &PgPool, company_id: Uuid, title: &str) -> Uuid {
    sqlx::query_scalar(
        "INSERT INTO company_memory_entries(company_id,scope,title,body,kind,context_key)
         VALUES($1,'shared',$2,'body','broadcast','ops') RETURNING id",
    )
    .bind(company_id)
    .bind(title)
    .fetch_one(pool)
    .await
    .expect("seed memory entry")
}

async fn latest_event(pool: &PgPool, memory_id: Uuid) -> (i64, String, String, SqlxJson<Value>) {
    sqlx::query_as(
        "SELECT aggregate_version,event_type,actor,snapshot
         FROM company_memory_entry_events WHERE memory_id=$1
         ORDER BY aggregate_version DESC LIMIT 1",
    )
    .bind(memory_id)
    .fetch_one(pool)
    .await
    .expect("read latest memory entry event")
}

#[sqlx::test(migrations = false)]
async fn memory_entries_written_before_embedding_columns_accept_update_and_delete(pool: PgPool) {
    migrate_before(&pool, EMBEDDING_IDENTITY_COLUMNS).await;
    let company_id = seed_company(&pool, "memory-ledger-rebase").await;
    let updated_id = seed_memory(&pool, company_id, "kept").await;
    let deleted_id = seed_memory(&pool, company_id, "removed").await;
    let (_, _, _, baseline) = latest_event(&pool, updated_id).await;
    assert!(
        baseline.0.get("embedding_space").is_none(),
        "the pre-column baseline must lack embedding_space for this test to mean anything"
    );

    migrate_rest(&pool)
        .await
        .expect("apply remaining migrations");

    let (version, event_type, actor, snapshot) = latest_event(&pool, updated_id).await;
    assert_eq!(
        (version, event_type.as_str(), actor.as_str()),
        (2, "memory_entry_changed.v1", REBASE_ACTOR),
        "each pre-column row gets one attributed rebase event"
    );
    assert_eq!(snapshot.0["embedding_space"], Value::Null);
    assert_eq!(snapshot.0["title"], "kept");

    sqlx::query("UPDATE company_memory_entries SET title='kept-v2' WHERE id=$1")
        .bind(updated_id)
        .execute(&pool)
        .await
        .expect("update a memory entry written before the column change");
    sqlx::query("DELETE FROM company_memory_entries_stored WHERE id=$1")
        .bind(deleted_id)
        .execute(&pool)
        .await
        .expect("delete a memory entry written before the column change");

    let replay: (SqlxJson<Value>, i64, bool) = sqlx::query_as(
        "SELECT snapshot,aggregate_version,deleted FROM company_replay_memory_entry($1,$2)",
    )
    .bind(company_id)
    .bind(updated_id)
    .fetch_one(&pool)
    .await
    .expect("replay rebased memory entry");
    assert_eq!(
        (replay.0 .0["title"].as_str(), replay.1, replay.2),
        (Some("kept-v2"), 3, false)
    );

    let drift: Vec<(Uuid, String)> = sqlx::query_as(
        "SELECT memory_id,drift_kind FROM company_memory_entry_projection_drift($1)
         WHERE has_drift",
    )
    .bind(company_id)
    .fetch_all(&pool)
    .await
    .expect("read memory projection drift");
    assert!(drift.is_empty(), "rebased ledger still drifts: {drift:?}");
}

#[sqlx::test(migrations = false)]
async fn memory_entry_ledger_rebase_refuses_drift_it_did_not_cause(pool: PgPool) {
    migrate_before(&pool, EMBEDDING_IDENTITY_COLUMNS).await;
    let company_id = seed_company(&pool, "memory-ledger-foreign-drift").await;
    let memory_id = seed_memory(&pool, company_id, "ledgered").await;

    let mut corrupt_tx = pool.begin().await.expect("begin projection corruption");
    sqlx::query(
        "ALTER TABLE company_memory_entries_stored
         DISABLE TRIGGER company_memory_entries_event_before_update",
    )
    .execute(&mut *corrupt_tx)
    .await
    .expect("disable memory event trigger");
    sqlx::query("UPDATE company_memory_entries_stored SET title='unledgered' WHERE id=$1")
        .bind(memory_id)
        .execute(&mut *corrupt_tx)
        .await
        .expect("change the projection outside the ledger");
    sqlx::query(
        "ALTER TABLE company_memory_entries_stored
         ENABLE TRIGGER company_memory_entries_event_before_update",
    )
    .execute(&mut *corrupt_tx)
    .await
    .expect("restore memory event trigger");
    corrupt_tx
        .commit()
        .await
        .expect("commit projection corruption");

    let error = migrate_rest(&pool)
        .await
        .expect_err("the rebase must not bless drift beyond the new columns");
    assert!(
        error
            .to_string()
            .contains("drifted beyond the 20260927010000 columns"),
        "unexpected migration error: {error}"
    );
    let rebased: i64 =
        sqlx::query_scalar("SELECT count(*) FROM company_memory_entry_events WHERE actor=$1")
            .bind(REBASE_ACTOR)
            .fetch_one(&pool)
            .await
            .expect("count rebase events");
    assert_eq!(rebased, 0, "a refused rebase must leave no events behind");
}
