//! Fail-closed identity checks for immutable memory replay.

use serde_json::Value;
use sqlx::{types::Json as SqlxJson, PgPool};
use uuid::Uuid;

fn database_code(error: &sqlx::Error) -> Option<String> {
    error
        .as_database_error()
        .and_then(|database| database.code())
        .map(|code| code.into_owned())
}

async fn seed_company(pool: &PgPool, slug: &str) -> Uuid {
    sqlx::query_scalar("INSERT INTO companies(slug,display_name) VALUES($1,$1) RETURNING id")
        .bind(slug)
        .fetch_one(pool)
        .await
        .expect("seed company")
}

async fn assert_identity_constraint_rejects(
    pool: &PgPool,
    table: &str,
    trigger: &str,
    aggregate_column: &str,
    aggregate_id: Uuid,
    company_id: Uuid,
    foreign_company_id: Uuid,
    foreign_aggregate_id: Uuid,
    snapshot_column: &str,
) {
    let mut blocked_tx = pool.begin().await.expect("begin memory constraint probe");
    sqlx::query(&format!("ALTER TABLE {table} DISABLE TRIGGER {trigger}"))
        .execute(&mut *blocked_tx)
        .await
        .expect("disable append-only trigger for constraint probe");
    let statement = format!(
        "UPDATE {table}
         SET {snapshot_column}=jsonb_set(
             jsonb_set({snapshot_column},'{{company_id}}',to_jsonb($1::text),true),
             '{{id}}',to_jsonb($2::text),true)
         WHERE company_id=$3 AND {aggregate_column}=$4 AND aggregate_version=2"
    );
    let blocked = sqlx::query(&statement)
        .bind(foreign_company_id)
        .bind(foreign_aggregate_id)
        .bind(company_id)
        .bind(aggregate_id)
        .execute(&mut *blocked_tx)
        .await
        .expect_err("memory snapshot identity check must reject forged identity");
    blocked_tx
        .rollback()
        .await
        .expect("rollback failed memory constraint probe");
    assert_eq!(database_code(&blocked).as_deref(), Some("23514"));
}

#[sqlx::test(migrations = "./migrations")]
async fn memory_replay_rejects_cross_identity_snapshots(pool: PgPool) {
    let company_id = seed_company(&pool, "identity-memory-canonical").await;
    let foreign_company_id = seed_company(&pool, "identity-memory-foreign").await;
    let memory_id: Uuid = sqlx::query_scalar(
        "INSERT INTO company_memory_entries(company_id,scope,title,body)
         VALUES($1,'shared','memory','body') RETURNING id",
    )
    .bind(company_id)
    .fetch_one(&pool)
    .await
    .expect("seed memory entry");
    sqlx::query("UPDATE company_memory_entries SET title='memory-v2' WHERE id=$1")
        .bind(memory_id)
        .execute(&pool)
        .await
        .expect("append memory entry transition");

    let from_memory_id: Uuid = sqlx::query_scalar(
        "INSERT INTO company_memory_entries(company_id,scope,title,body)
         VALUES($1,'shared','from','body') RETURNING id",
    )
    .bind(company_id)
    .fetch_one(&pool)
    .await
    .expect("seed source memory entry");
    let to_memory_id: Uuid = sqlx::query_scalar(
        "INSERT INTO company_memory_entries(company_id,scope,title,body)
         VALUES($1,'shared','to','body') RETURNING id",
    )
    .bind(company_id)
    .fetch_one(&pool)
    .await
    .expect("seed target memory entry");
    let edge_id: Uuid = sqlx::query_scalar(
        "INSERT INTO memory_edges(
             company_id,from_memory_id,to_memory_id,relation_type,confidence
         ) VALUES($1,$2,$3,'supports',0.5) RETURNING id",
    )
    .bind(company_id)
    .bind(from_memory_id)
    .bind(to_memory_id)
    .fetch_one(&pool)
    .await
    .expect("seed memory edge");
    sqlx::query("UPDATE memory_edges SET confidence=0.9 WHERE id=$1")
        .bind(edge_id)
        .execute(&pool)
        .await
        .expect("append memory edge transition");

    let foreign_memory_id = Uuid::new_v4();
    let foreign_edge_id = Uuid::new_v4();
    let entry_baseline: SqlxJson<Value> = sqlx::query_scalar(
        "SELECT snapshot FROM company_memory_entry_events
         WHERE company_id=$1 AND memory_id=$2 AND aggregate_version=1",
    )
    .bind(company_id)
    .bind(memory_id)
    .fetch_one(&pool)
    .await
    .expect("read memory entry baseline");
    let edge_baseline: SqlxJson<Value> = sqlx::query_scalar(
        "SELECT snapshot FROM company_memory_edge_events
         WHERE company_id=$1 AND edge_id=$2 AND aggregate_version=1",
    )
    .bind(company_id)
    .bind(edge_id)
    .fetch_one(&pool)
    .await
    .expect("read memory edge baseline");

    for snapshot_column in ["from_snapshot", "snapshot"] {
        assert_identity_constraint_rejects(
            &pool,
            "company_memory_entry_events",
            "company_memory_entry_events_append_only",
            "memory_id",
            memory_id,
            company_id,
            foreign_company_id,
            foreign_memory_id,
            snapshot_column,
        )
        .await;
        assert_identity_constraint_rejects(
            &pool,
            "company_memory_edge_events",
            "company_memory_edge_events_append_only",
            "edge_id",
            edge_id,
            company_id,
            foreign_company_id,
            foreign_edge_id,
            snapshot_column,
        )
        .await;
    }

    sqlx::query(
        "ALTER TABLE company_memory_entry_events
         DROP CONSTRAINT company_memory_entry_events_snapshot_identity_chk",
    )
    .execute(&pool)
    .await
    .expect("drop entry identity check only inside disposable test database");
    sqlx::query(
        "ALTER TABLE company_memory_edge_events
         DROP CONSTRAINT company_memory_edge_events_snapshot_identity_chk",
    )
    .execute(&pool)
    .await
    .expect("drop edge identity check only inside disposable test database");

    sqlx::query(
        "ALTER TABLE company_memory_entry_events
         DISABLE TRIGGER company_memory_entry_events_append_only",
    )
    .execute(&pool)
    .await
    .expect("disable entry append-only trigger");
    sqlx::query(
        "UPDATE company_memory_entry_events
         SET from_snapshot=jsonb_set(
             jsonb_set(from_snapshot,'{company_id}',to_jsonb($1::text),true),
             '{id}',to_jsonb($2::text),true)
         WHERE company_id=$3 AND memory_id=$4 AND aggregate_version=2",
    )
    .bind(foreign_company_id)
    .bind(foreign_memory_id)
    .bind(company_id)
    .bind(memory_id)
    .execute(&pool)
    .await
    .expect("forge entry predecessor after dropping identity constraint");
    sqlx::query(
        "ALTER TABLE company_memory_entry_events
         ENABLE TRIGGER company_memory_entry_events_append_only",
    )
    .execute(&pool)
    .await
    .expect("restore entry append-only trigger");
    let entry_predecessor_replay = sqlx::query_as::<_, (SqlxJson<Value>, i64, bool)>(
        "SELECT snapshot,aggregate_version,deleted
         FROM company_replay_memory_entry($1,$2)",
    )
    .bind(company_id)
    .bind(memory_id)
    .fetch_one(&pool)
    .await
    .expect_err("entry replay must reject forged predecessor identity");
    assert_eq!(
        database_code(&entry_predecessor_replay).as_deref(),
        Some("23514")
    );

    sqlx::query(
        "ALTER TABLE company_memory_entry_events
         DISABLE TRIGGER company_memory_entry_events_append_only",
    )
    .execute(&pool)
    .await
    .expect("disable entry trigger for current snapshot fixture");
    sqlx::query(
        "UPDATE company_memory_entry_events
         SET from_snapshot=$1,
             snapshot=jsonb_set(
                 jsonb_set(snapshot,'{company_id}',to_jsonb($2::text),true),
                 '{id}',to_jsonb($3::text),true)
         WHERE company_id=$4 AND memory_id=$5 AND aggregate_version=2",
    )
    .bind(entry_baseline)
    .bind(foreign_company_id)
    .bind(foreign_memory_id)
    .bind(company_id)
    .bind(memory_id)
    .execute(&pool)
    .await
    .expect("forge entry current snapshot after dropping identity constraint");
    sqlx::query(
        "ALTER TABLE company_memory_entry_events
         ENABLE TRIGGER company_memory_entry_events_append_only",
    )
    .execute(&pool)
    .await
    .expect("restore entry trigger after current snapshot fixture");
    let entry_snapshot_replay = sqlx::query_as::<_, (SqlxJson<Value>, i64, bool)>(
        "SELECT snapshot,aggregate_version,deleted
         FROM company_replay_memory_entry($1,$2)",
    )
    .bind(company_id)
    .bind(memory_id)
    .fetch_one(&pool)
    .await
    .expect_err("entry replay must reject forged current snapshot identity");
    assert_eq!(
        database_code(&entry_snapshot_replay).as_deref(),
        Some("23514")
    );

    sqlx::query(
        "ALTER TABLE company_memory_edge_events
         DISABLE TRIGGER company_memory_edge_events_append_only",
    )
    .execute(&pool)
    .await
    .expect("disable edge append-only trigger");
    sqlx::query(
        "UPDATE company_memory_edge_events
         SET from_snapshot=jsonb_set(
             jsonb_set(from_snapshot,'{company_id}',to_jsonb($1::text),true),
             '{id}',to_jsonb($2::text),true)
         WHERE company_id=$3 AND edge_id=$4 AND aggregate_version=2",
    )
    .bind(foreign_company_id)
    .bind(foreign_edge_id)
    .bind(company_id)
    .bind(edge_id)
    .execute(&pool)
    .await
    .expect("forge edge predecessor after dropping identity constraint");
    sqlx::query(
        "ALTER TABLE company_memory_edge_events
         ENABLE TRIGGER company_memory_edge_events_append_only",
    )
    .execute(&pool)
    .await
    .expect("restore edge append-only trigger");
    let edge_predecessor_replay = sqlx::query_as::<_, (SqlxJson<Value>, i64, bool)>(
        "SELECT snapshot,aggregate_version,deleted
         FROM company_replay_memory_edge($1,$2)",
    )
    .bind(company_id)
    .bind(edge_id)
    .fetch_one(&pool)
    .await
    .expect_err("edge replay must reject forged predecessor identity");
    assert_eq!(
        database_code(&edge_predecessor_replay).as_deref(),
        Some("23514")
    );

    sqlx::query(
        "ALTER TABLE company_memory_edge_events
         DISABLE TRIGGER company_memory_edge_events_append_only",
    )
    .execute(&pool)
    .await
    .expect("disable edge trigger for current snapshot fixture");
    sqlx::query(
        "UPDATE company_memory_edge_events
         SET from_snapshot=$1,
             snapshot=jsonb_set(
                 jsonb_set(snapshot,'{company_id}',to_jsonb($2::text),true),
                 '{id}',to_jsonb($3::text),true)
         WHERE company_id=$4 AND edge_id=$5 AND aggregate_version=2",
    )
    .bind(edge_baseline)
    .bind(foreign_company_id)
    .bind(foreign_edge_id)
    .bind(company_id)
    .bind(edge_id)
    .execute(&pool)
    .await
    .expect("forge edge current snapshot after dropping identity constraint");
    sqlx::query(
        "ALTER TABLE company_memory_edge_events
         ENABLE TRIGGER company_memory_edge_events_append_only",
    )
    .execute(&pool)
    .await
    .expect("restore edge trigger after current snapshot fixture");
    let edge_snapshot_replay = sqlx::query_as::<_, (SqlxJson<Value>, i64, bool)>(
        "SELECT snapshot,aggregate_version,deleted
         FROM company_replay_memory_edge($1,$2)",
    )
    .bind(company_id)
    .bind(edge_id)
    .fetch_one(&pool)
    .await
    .expect_err("edge replay must reject forged current snapshot identity");
    assert_eq!(
        database_code(&edge_snapshot_replay).as_deref(),
        Some("23514")
    );

    let entry_repair = sqlx::query_scalar::<_, SqlxJson<Value>>(
        "SELECT company_rebuild_projection($1,'memory_entry',$2,$3)",
    )
    .bind(company_id)
    .bind(memory_id)
    .bind(Uuid::new_v4())
    .fetch_one(&pool)
    .await
    .expect_err("entry repair must fail closed on forged immutable identity");
    assert_eq!(database_code(&entry_repair).as_deref(), Some("23514"));
    let edge_repair = sqlx::query_scalar::<_, SqlxJson<Value>>(
        "SELECT company_rebuild_projection($1,'memory_edge',$2,$3)",
    )
    .bind(company_id)
    .bind(edge_id)
    .bind(Uuid::new_v4())
    .fetch_one(&pool)
    .await
    .expect_err("edge repair must fail closed on forged immutable identity");
    assert_eq!(database_code(&edge_repair).as_deref(), Some("23514"));

    let receipts: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM company_projection_repair_receipts
         WHERE company_id=$1 AND aggregate_kind IN ('memory_entry','memory_edge')",
    )
    .bind(company_id)
    .fetch_one(&pool)
    .await
    .expect("count failed memory repair receipts");
    assert_eq!(receipts, 0, "failed repairs must not emit receipts");
}
