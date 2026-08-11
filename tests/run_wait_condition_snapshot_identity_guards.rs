//! Fail-closed identity checks for immutable wait-condition replay.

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

async fn seed_run(pool: &PgPool, company_id: Uuid) -> Uuid {
    sqlx::query_scalar(
        "INSERT INTO agent_runs(company_id,external_system,status,summary)
         VALUES($1,'hsm','running','wait identity-canonical') RETURNING id",
    )
    .bind(company_id)
    .fetch_one(pool)
    .await
    .expect("seed run")
}

#[sqlx::test(migrations = "./migrations")]
async fn wait_condition_replay_rejects_cross_identity_snapshots(pool: PgPool) {
    let company_id = seed_company(&pool, "identity-wait-canonical").await;
    let foreign_company_id = seed_company(&pool, "identity-wait-foreign").await;
    let run_id = seed_run(&pool, company_id).await;
    sqlx::query(
        "INSERT INTO run_wait_conditions(
             company_id,run_id,run_generation,predicate,next_evaluation_at,deadline_at
         ) VALUES($1,$2,0,'human_approval',clock_timestamp()+interval '1 hour',clock_timestamp()+interval '2 hours')",
    )
    .bind(company_id)
    .bind(run_id)
    .execute(&pool)
    .await
    .expect("seed wait condition");
    sqlx::query(
        "UPDATE run_wait_conditions
         SET evaluation_count=1,updated_at=clock_timestamp()
         WHERE company_id=$1 AND run_id=$2",
    )
    .bind(company_id)
    .bind(run_id)
    .execute(&pool)
    .await
    .expect("append wait condition transition");

    // The table CHECK must reject each snapshot side before the append-only
    // trigger is bypassed. Each failed statement is isolated in a rollback.
    for column in ["from_snapshot", "snapshot"] {
        let mut blocked_tx = pool.begin().await.expect("begin constraint probe");
        sqlx::query(
            "ALTER TABLE company_wait_condition_events
             DISABLE TRIGGER company_wait_condition_events_append_only",
        )
        .execute(&mut *blocked_tx)
        .await
        .expect("disable append-only trigger for constraint probe");
        let statement = format!(
            "UPDATE company_wait_condition_events
             SET {column}=jsonb_set({column},'{{company_id}}',to_jsonb($1::text),true)
             WHERE company_id=$2 AND run_id=$3 AND aggregate_version=2"
        );
        let blocked = sqlx::query(&statement)
            .bind(foreign_company_id)
            .bind(company_id)
            .bind(run_id)
            .execute(&mut *blocked_tx)
            .await
            .expect_err("wait snapshot identity check must reject a forged snapshot");
        blocked_tx
            .rollback()
            .await
            .expect("rollback failed constraint probe");
        assert_eq!(database_code(&blocked).as_deref(), Some("23514"));
    }

    // Drop only the disposable test constraint, then forge each side in turn
    // to prove replay itself also rejects history if a privileged bypass occurs.
    sqlx::query(
        "ALTER TABLE company_wait_condition_events
         DROP CONSTRAINT company_wait_condition_events_snapshot_identity_chk",
    )
    .execute(&pool)
    .await
    .expect("drop identity check only inside disposable test database");
    sqlx::query(
        "ALTER TABLE company_wait_condition_events
         DISABLE TRIGGER company_wait_condition_events_append_only",
    )
    .execute(&pool)
    .await
    .expect("disable append-only trigger for adversarial fixture");
    sqlx::query(
        "UPDATE company_wait_condition_events
         SET from_snapshot=jsonb_set(from_snapshot,'{company_id}',to_jsonb($1::text),true)
         WHERE company_id=$2 AND run_id=$3 AND aggregate_version=2",
    )
    .bind(foreign_company_id)
    .bind(company_id)
    .bind(run_id)
    .execute(&pool)
    .await
    .expect("forge predecessor only after dropping identity constraint");
    sqlx::query(
        "ALTER TABLE company_wait_condition_events
         ENABLE TRIGGER company_wait_condition_events_append_only",
    )
    .execute(&pool)
    .await
    .expect("restore append-only trigger");

    let predecessor_replay = sqlx::query_as::<_, (SqlxJson<Value>, i64, bool)>(
        "SELECT snapshot,aggregate_version,deleted
         FROM company_replay_wait_condition($1,$2)",
    )
    .bind(company_id)
    .bind(run_id)
    .fetch_one(&pool)
    .await
    .expect_err("wait replay must reject forged predecessor identity");
    assert_eq!(database_code(&predecessor_replay).as_deref(), Some("23514"));

    // Restore the predecessor while leaving the current snapshot forged, then
    // verify the second assertion independently.
    let canonical_from: SqlxJson<Value> = sqlx::query_scalar(
        "SELECT snapshot FROM company_wait_condition_events
         WHERE company_id=$1 AND run_id=$2 AND aggregate_version=1",
    )
    .bind(company_id)
    .bind(run_id)
    .fetch_one(&pool)
    .await
    .expect("read canonical predecessor");
    sqlx::query(
        "ALTER TABLE company_wait_condition_events
         DISABLE TRIGGER company_wait_condition_events_append_only",
    )
    .execute(&pool)
    .await
    .expect("disable append-only trigger for second adversarial fixture");
    sqlx::query(
        "UPDATE company_wait_condition_events
         SET from_snapshot=$1,
             snapshot=jsonb_set(snapshot,'{company_id}',to_jsonb($2::text),true)
         WHERE company_id=$3 AND run_id=$4 AND aggregate_version=2",
    )
    .bind(canonical_from)
    .bind(foreign_company_id)
    .bind(company_id)
    .bind(run_id)
    .execute(&pool)
    .await
    .expect("forge current snapshot only after dropping identity constraint");
    sqlx::query(
        "ALTER TABLE company_wait_condition_events
         ENABLE TRIGGER company_wait_condition_events_append_only",
    )
    .execute(&pool)
    .await
    .expect("restore append-only trigger after second fixture");

    let snapshot_replay = sqlx::query_as::<_, (SqlxJson<Value>, i64, bool)>(
        "SELECT snapshot,aggregate_version,deleted
         FROM company_replay_wait_condition($1,$2)",
    )
    .bind(company_id)
    .bind(run_id)
    .fetch_one(&pool)
    .await
    .expect_err("wait replay must reject forged current snapshot identity");
    assert_eq!(database_code(&snapshot_replay).as_deref(), Some("23514"));

    let repair = sqlx::query_scalar::<_, SqlxJson<Value>>(
        "SELECT company_rebuild_projection($1,'run_wait_condition',$2,$3)",
    )
    .bind(company_id)
    .bind(run_id)
    .bind(Uuid::new_v4())
    .fetch_one(&pool)
    .await
    .expect_err("wait repair must fail closed on forged immutable identity");
    assert_eq!(database_code(&repair).as_deref(), Some("23514"));

    let receipts: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM company_projection_repair_receipts
         WHERE company_id=$1 AND aggregate_kind='run_wait_condition' AND aggregate_id=$2",
    )
    .bind(company_id)
    .bind(run_id)
    .fetch_one(&pool)
    .await
    .expect("count failed repair receipts");
    assert_eq!(receipts, 0, "failed repair must not emit a receipt");
}
