//! Contract tests for memory replay checkpoints and projection-only repair.

use serde_json::Value;
use sqlx::{types::Json as SqlxJson, PgPool};
use std::time::Duration;
use uuid::Uuid;

async fn seed_company(pool: &PgPool, slug: &str) -> Uuid {
    sqlx::query_scalar("INSERT INTO companies(slug,display_name) VALUES($1,$1) RETURNING id")
        .bind(slug)
        .fetch_one(pool)
        .await
        .expect("seed company")
}

#[sqlx::test(migrations = "./migrations")]
async fn memory_entry_checkpoint_repairs_complete_row_without_events(pool: PgPool) {
    let company_id = seed_company(&pool, "memory-entry-repair").await;
    let memory_id: Uuid = sqlx::query_scalar(
        "INSERT INTO company_memory_entries(
             company_id,scope,title,body,kind,context_key,embedding_json
         ) VALUES($1,'shared','canonical','body','broadcast','ops',$2)
         RETURNING id",
    )
    .bind(company_id)
    .bind(SqlxJson(serde_json::json!([0.1, 0.2, 0.3])))
    .fetch_one(&pool)
    .await
    .expect("create memory entry");
    sqlx::query("UPDATE company_memory_entries SET title='canonical-v2' WHERE id=$1")
        .bind(memory_id)
        .execute(&pool)
        .await
        .expect("append memory entry transition");

    let checkpoint: SqlxJson<Value> =
        sqlx::query_scalar("SELECT company_record_replay_checkpoint($1,'memory_entry',$2,$3)")
            .bind(company_id)
            .bind(memory_id)
            .bind(Uuid::new_v4())
            .fetch_one(&pool)
            .await
            .expect("record memory entry checkpoint");
    assert_eq!(checkpoint.0["aggregate_version"], 2);

    let current: (SqlxJson<Value>, i64, bool) = sqlx::query_as(
        "SELECT snapshot,aggregate_version,deleted
         FROM company_current_replay_checkpoint($1,'memory_entry',$2)",
    )
    .bind(company_id)
    .bind(memory_id)
    .fetch_one(&pool)
    .await
    .expect("read memory entry checkpoint");
    assert_eq!(current.0 .0["title"], "canonical-v2");
    assert_eq!(
        current.0 .0["embedding_json"],
        serde_json::json!([0.1, 0.2, 0.3])
    );
    assert_eq!(current.1, 2);
    assert!(!current.2);

    let mut corrupt_tx = pool
        .begin()
        .await
        .expect("begin memory projection corruption");
    sqlx::query(
        "ALTER TABLE company_memory_entries_stored
         DISABLE TRIGGER company_memory_entries_event_before_update",
    )
    .execute(&mut *corrupt_tx)
    .await
    .expect("disable memory event trigger");
    sqlx::query(
        "UPDATE company_memory_entries_stored
         SET title='corrupt-cache',embedding_json=$1 WHERE id=$2",
    )
    .bind(SqlxJson(serde_json::json!([9.0])))
    .bind(memory_id)
    .execute(&mut *corrupt_tx)
    .await
    .expect("corrupt memory projection");
    sqlx::query(
        "ALTER TABLE company_memory_entries_stored
         ENABLE TRIGGER company_memory_entries_event_before_update",
    )
    .execute(&mut *corrupt_tx)
    .await
    .expect("restore memory event trigger");
    corrupt_tx.commit().await.expect("commit memory corruption");

    let repaired: SqlxJson<Value> =
        sqlx::query_scalar("SELECT company_rebuild_projection($1,'memory_entry',$2,$3)")
            .bind(company_id)
            .bind(memory_id)
            .bind(Uuid::new_v4())
            .fetch_one(&pool)
            .await
            .expect("repair memory entry projection");
    assert_eq!(repaired.0["aggregate_version"], 2);
    assert_eq!(repaired.0["idempotent"], false);

    let repaired_row: (String, SqlxJson<Value>) = sqlx::query_as(
        "SELECT title,embedding_json FROM company_memory_entries_stored WHERE id=$1",
    )
    .bind(memory_id)
    .fetch_one(&pool)
    .await
    .expect("read repaired memory entry");
    assert_eq!(repaired_row.0, "canonical-v2");
    assert_eq!(repaired_row.1 .0, serde_json::json!([0.1, 0.2, 0.3]));

    let event_count: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM company_memory_entry_events
         WHERE company_id=$1 AND memory_id=$2",
    )
    .bind(company_id)
    .bind(memory_id)
    .fetch_one(&pool)
    .await
    .expect("count memory entry history");
    assert_eq!(event_count, 2, "repair must not append a memory event");

    // The cache may be missing entirely after a partial restore. Recreate it
    // from the same complete JSON snapshot rather than inventing a new event.
    let mut missing_tx = pool.begin().await.expect("begin missing memory projection");
    sqlx::query("ALTER TABLE company_memory_entries_stored DISABLE TRIGGER USER")
        .execute(&mut *missing_tx)
        .await
        .expect("disable missing-memory triggers");
    sqlx::query("DELETE FROM company_memory_entries_stored WHERE company_id=$1 AND id=$2")
        .bind(company_id)
        .bind(memory_id)
        .execute(&mut *missing_tx)
        .await
        .expect("remove only the memory projection");
    sqlx::query("ALTER TABLE company_memory_entries_stored ENABLE TRIGGER USER")
        .execute(&mut *missing_tx)
        .await
        .expect("restore missing-memory triggers");
    missing_tx
        .commit()
        .await
        .expect("commit missing memory projection");

    let restored: SqlxJson<Value> =
        sqlx::query_scalar("SELECT company_rebuild_projection($1,'memory_entry',$2,$3)")
            .bind(company_id)
            .bind(memory_id)
            .bind(Uuid::new_v4())
            .fetch_one(&pool)
            .await
            .expect("recreate missing memory projection");
    assert_eq!(restored.0["result"]["projection_exists_before"], false);
    let restored_title: String = sqlx::query_scalar(
        "SELECT title FROM company_memory_entries_stored WHERE company_id=$1 AND id=$2",
    )
    .bind(company_id)
    .bind(memory_id)
    .fetch_one(&pool)
    .await
    .expect("read recreated memory projection");
    assert_eq!(restored_title, "canonical-v2");

    let repair_request = Uuid::new_v4();
    let first_repair: SqlxJson<Value> =
        sqlx::query_scalar("SELECT company_rebuild_projection($1,'memory_entry',$2,$3)")
            .bind(company_id)
            .bind(memory_id)
            .bind(repair_request)
            .fetch_one(&pool)
            .await
            .expect("record idempotent repair request");
    let retry: SqlxJson<Value> =
        sqlx::query_scalar("SELECT company_rebuild_projection($1,'memory_entry',$2,$3)")
            .bind(company_id)
            .bind(memory_id)
            .bind(repair_request)
            .fetch_one(&pool)
            .await
            .expect("retry idempotent memory repair");
    assert_eq!(first_repair.0["idempotent"], false);
    assert_eq!(retry.0["idempotent"], true);

    sqlx::query("UPDATE company_memory_entries SET title='canonical-v3' WHERE id=$1")
        .bind(memory_id)
        .execute(&pool)
        .await
        .expect("append post-checkpoint memory history");
    let stale = sqlx::query_as::<_, (Uuid,)>(
        "SELECT checkpoint_id
         FROM company_current_replay_checkpoint($1,'memory_entry',$2)",
    )
    .bind(company_id)
    .bind(memory_id)
    .fetch_optional(&pool)
    .await
    .expect("read stale memory checkpoint");
    assert!(
        stale.is_none(),
        "a checkpoint behind memory history is unusable"
    );
}

#[sqlx::test(migrations = "./migrations")]
async fn memory_edge_checkpoint_repairs_and_tombstone_stays_event_free(pool: PgPool) {
    let company_id = seed_company(&pool, "memory-edge-repair").await;
    let from_id: Uuid = sqlx::query_scalar(
        "INSERT INTO company_memory_entries(company_id,scope,title,body)
         VALUES($1,'shared','from','body') RETURNING id",
    )
    .bind(company_id)
    .fetch_one(&pool)
    .await
    .expect("create source memory");
    let to_id: Uuid = sqlx::query_scalar(
        "INSERT INTO company_memory_entries(company_id,scope,title,body)
         VALUES($1,'shared','to','body') RETURNING id",
    )
    .bind(company_id)
    .fetch_one(&pool)
    .await
    .expect("create target memory");
    let edge_id: Uuid = sqlx::query_scalar(
        "INSERT INTO memory_edges(
             company_id,from_memory_id,to_memory_id,relation_type,confidence,metadata
         ) VALUES($1,$2,$3,'supports',0.5,$4) RETURNING id",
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
        .expect("append edge transition");

    let checkpoint: SqlxJson<Value> =
        sqlx::query_scalar("SELECT company_record_replay_checkpoint($1,'memory_edge',$2,$3)")
            .bind(company_id)
            .bind(edge_id)
            .bind(Uuid::new_v4())
            .fetch_one(&pool)
            .await
            .expect("record memory edge checkpoint");
    assert_eq!(checkpoint.0["aggregate_version"], 2);

    let mut corrupt_tx = pool
        .begin()
        .await
        .expect("begin edge projection corruption");
    sqlx::query("ALTER TABLE memory_edges DISABLE TRIGGER USER")
        .execute(&mut *corrupt_tx)
        .await
        .expect("disable edge projection triggers");
    sqlx::query("UPDATE memory_edges SET confidence=0.1 WHERE id=$1")
        .bind(edge_id)
        .execute(&mut *corrupt_tx)
        .await
        .expect("corrupt edge projection");
    sqlx::query("ALTER TABLE memory_edges ENABLE TRIGGER USER")
        .execute(&mut *corrupt_tx)
        .await
        .expect("restore edge projection triggers");
    corrupt_tx.commit().await.expect("commit edge corruption");

    let repaired: SqlxJson<Value> =
        sqlx::query_scalar("SELECT company_rebuild_projection($1,'memory_edge',$2,$3)")
            .bind(company_id)
            .bind(edge_id)
            .bind(Uuid::new_v4())
            .fetch_one(&pool)
            .await
            .expect("repair edge projection");
    assert_eq!(repaired.0["aggregate_version"], 2);
    let confidence: f32 = sqlx::query_scalar("SELECT confidence FROM memory_edges WHERE id=$1")
        .bind(edge_id)
        .fetch_one(&pool)
        .await
        .expect("read repaired edge");
    assert!((confidence - 0.9).abs() < f32::EPSILON);

    sqlx::query("DELETE FROM memory_edges WHERE id=$1")
        .bind(edge_id)
        .execute(&pool)
        .await
        .expect("append edge tombstone");
    let tombstone_events: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM company_memory_edge_events
         WHERE company_id=$1 AND edge_id=$2",
    )
    .bind(company_id)
    .bind(edge_id)
    .fetch_one(&pool)
    .await
    .expect("count edge tombstone history");
    assert_eq!(tombstone_events, 3);

    // Reintroduce only the disposable row, with the canonical trigger lane
    // disabled.  Repair must remove it again without appending a fourth event.
    let mut stale_tx = pool.begin().await.expect("begin stale edge projection");
    sqlx::query("ALTER TABLE memory_edges DISABLE TRIGGER USER")
        .execute(&mut *stale_tx)
        .await
        .expect("disable stale edge triggers");
    sqlx::query(
        "INSERT INTO memory_edges(
             id,company_id,from_memory_id,to_memory_id,relation_type,confidence,metadata
         ) VALUES($1,$2,$3,$4,'supports',0.9,$5)",
    )
    .bind(edge_id)
    .bind(company_id)
    .bind(from_id)
    .bind(to_id)
    .bind(SqlxJson(serde_json::json!({"source":"test"})))
    .execute(&mut *stale_tx)
    .await
    .expect("insert stale edge projection");
    sqlx::query("ALTER TABLE memory_edges ENABLE TRIGGER USER")
        .execute(&mut *stale_tx)
        .await
        .expect("restore stale edge triggers");
    stale_tx
        .commit()
        .await
        .expect("commit stale edge projection");

    let repaired_tombstone: SqlxJson<Value> =
        sqlx::query_scalar("SELECT company_rebuild_projection($1,'memory_edge',$2,$3)")
            .bind(company_id)
            .bind(edge_id)
            .bind(Uuid::new_v4())
            .fetch_one(&pool)
            .await
            .expect("repair deleted edge projection");
    assert_eq!(repaired_tombstone.0["deleted"], true);
    let edge_exists: bool = sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM memory_edges WHERE company_id=$1 AND id=$2)",
    )
    .bind(company_id)
    .bind(edge_id)
    .fetch_one(&pool)
    .await
    .expect("check repaired deleted edge");
    assert!(!edge_exists);
    let final_event_count: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM company_memory_edge_events
         WHERE company_id=$1 AND edge_id=$2",
    )
    .bind(company_id)
    .bind(edge_id)
    .fetch_one(&pool)
    .await
    .expect("count final edge history");
    assert_eq!(final_event_count, 3, "repair must not append an edge event");
}

#[sqlx::test(migrations = "./migrations")]
async fn memory_entry_repair_serializes_with_an_uncommitted_writer(pool: PgPool) {
    let company_id = seed_company(&pool, "memory-repair-locking").await;
    let memory_id: Uuid = sqlx::query_scalar(
        "INSERT INTO company_memory_entries(company_id,scope,title,body)
         VALUES($1,'shared','writer-version-1','body') RETURNING id",
    )
    .bind(company_id)
    .fetch_one(&pool)
    .await
    .expect("seed memory projection");

    let mut writer = pool.begin().await.expect("begin concurrent memory writer");
    sqlx::query(
        "UPDATE company_memory_entries
         SET title='writer-version-2'
         WHERE company_id=$1 AND id=$2",
    )
    .bind(company_id)
    .bind(memory_id)
    .execute(&mut *writer)
    .await
    .expect("append uncommitted memory transition");

    let (pid_sender, pid_receiver) = tokio::sync::oneshot::channel();
    let repair_pool = pool.clone();
    let repair_request = Uuid::new_v4();
    let repair = tokio::spawn(async move {
        let mut connection = repair_pool.acquire().await?;
        let backend_pid: i32 = sqlx::query_scalar("SELECT pg_backend_pid()")
            .fetch_one(&mut *connection)
            .await?;
        let _ = pid_sender.send(backend_pid);
        sqlx::query_scalar::<_, SqlxJson<Value>>(
            "SELECT company_rebuild_projection($1,'memory_entry',$2,$3)",
        )
        .bind(company_id)
        .bind(memory_id)
        .bind(repair_request)
        .fetch_one(&mut *connection)
        .await
    });
    let repair_pid = pid_receiver
        .await
        .expect("receive memory repair backend pid");

    let mut observed_wait = false;
    for _ in 0..100 {
        let waiting: bool = sqlx::query_scalar(
            "SELECT EXISTS(
                 SELECT 1 FROM pg_locks
                  WHERE pid=$1 AND NOT granted
             )",
        )
        .bind(repair_pid)
        .fetch_one(&pool)
        .await
        .expect("inspect memory repair lock wait");
        if waiting {
            observed_wait = true;
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    assert!(
        observed_wait,
        "memory repair must wait for the in-flight writer"
    );
    writer
        .commit()
        .await
        .expect("commit concurrent memory writer");
    repair
        .await
        .expect("join memory repair task")
        .expect("complete serialized memory repair");

    let replay: (SqlxJson<Value>, i64, bool) = sqlx::query_as(
        "SELECT snapshot,aggregate_version,deleted
         FROM company_replay_memory_entry($1,$2)",
    )
    .bind(company_id)
    .bind(memory_id)
    .fetch_one(&pool)
    .await
    .expect("replay serialized memory history");
    assert_eq!(replay.1, 2);
    assert!(!replay.2);
    assert_eq!(replay.0 .0["title"], "writer-version-2");

    let projection_title: String = sqlx::query_scalar(
        "SELECT title FROM company_memory_entries_stored
         WHERE company_id=$1 AND id=$2",
    )
    .bind(company_id)
    .bind(memory_id)
    .fetch_one(&pool)
    .await
    .expect("read serialized memory projection");
    assert_eq!(projection_title, "writer-version-2");
}
