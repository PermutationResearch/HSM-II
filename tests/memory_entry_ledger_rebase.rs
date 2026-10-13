//! Upgrade-path regression for the memory-entry ledger.
//!
//! 20260927010000 added columns to company_memory_entries_stored without an
//! event, so a row written before it no longer matched its last ledger
//! snapshot and every later UPDATE failed with "memory entry projection
//! drift". A fresh database cannot show this: its rows are born with the
//! columns. The test stops the migration chain just before that version,
//! writes a row, then finishes the chain the way an upgraded database did.

use std::borrow::Cow;
use std::path::Path;

use sqlx::migrate::Migrator;
use sqlx::PgPool;
use uuid::Uuid;

const EMBEDDING_COLUMNS_ADDED: i64 = 20260927010000;

async fn committed_migrations() -> Migrator {
    let migrations = std::env::var("HSM_COMMITTED_MIGRATIONS_DIR")
        .unwrap_or_else(|_| format!("{}/migrations", env!("CARGO_MANIFEST_DIR")));
    Migrator::new(Path::new(&migrations))
        .await
        .expect("load committed migrations")
}

async fn migrate_up_to_before(pool: &PgPool, version: i64) {
    let mut migrator = committed_migrations().await;
    let earlier: Vec<_> = migrator
        .migrations
        .iter()
        .filter(|migration| migration.version < version)
        .cloned()
        .collect();
    migrator.migrations = Cow::Owned(earlier);
    migrator
        .run(pool)
        .await
        .expect("apply migrations before the embedding columns");
}

#[sqlx::test(migrations = false)]
async fn memory_written_before_embedding_columns_stays_updatable_after_upgrade(pool: PgPool) {
    migrate_up_to_before(&pool, EMBEDDING_COLUMNS_ADDED).await;
    let company_id: Uuid = sqlx::query_scalar(
        "INSERT INTO companies(slug,display_name) VALUES('memory-ledger-rebase','memory-ledger-rebase') RETURNING id",
    )
    .fetch_one(&pool)
    .await
    .expect("seed company");
    let memory_id: Uuid = sqlx::query_scalar(
        "INSERT INTO company_memory_entries(company_id,scope,title,body,source)
         VALUES($1,'shared','Alice role','Alice is CFO','memory-ledger-rebase') RETURNING id",
    )
    .bind(company_id)
    .fetch_one(&pool)
    .await
    .expect("seed memory entry before the embedding columns exist");

    committed_migrations()
        .await
        .run(&pool)
        .await
        .expect("apply the remaining migrations as an upgrade");

    // The supersession write memory_arbitrator issues for a predecessor.
    sqlx::query(
        "UPDATE company_memory_entries
            SET is_latest = false, updated_at = NOW()
          WHERE company_id = $1 AND id = $2",
    )
    .bind(company_id)
    .bind(memory_id)
    .execute(&pool)
    .await
    .expect("a memory row written before 20260927010000 must stay updatable after upgrade");

    let drifted: Vec<(Uuid, String)> = sqlx::query_as(
        "SELECT memory_id, drift_kind
           FROM company_memory_entry_projection_drift($1)
          WHERE has_drift",
    )
    .bind(company_id)
    .fetch_all(&pool)
    .await
    .expect("read memory projection drift");
    assert!(
        drifted.is_empty(),
        "replaying the memory ledger must reproduce the projection after the update: {drifted:?}"
    );
}
