//! Company configuration snapshots retain explicit tenant/aggregate identity
//! in v2 while mixed historical replay remains deterministic.

use serde_json::Value;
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
        .bind(format!("company-v2-{label}-{}", Uuid::new_v4()))
        .fetch_one(pool)
        .await
        .expect("company")
}

#[sqlx::test(migrations = "./migrations")]
async fn company_v2_identity_replays_and_mixed_v1_history_is_normalized(pool: PgPool) {
    let company_id = seed_company(&pool, "mixed").await;

    let baseline: (String, i16) = sqlx::query_as(
        "SELECT event_type,schema_version FROM company_configuration_events
         WHERE company_id=$1 ORDER BY aggregate_version LIMIT 1",
    )
    .bind(company_id)
    .fetch_one(&pool)
    .await
    .expect("baseline event");
    assert_eq!(baseline.0, "company_baseline.v2");
    assert_eq!(baseline.1, 2);

    sqlx::query("UPDATE companies SET context_markdown='identity-aware' WHERE id=$1")
        .bind(company_id)
        .execute(&pool)
        .await
        .expect("append v2 transition");

    let v2_snapshot: SqlxJson<Value> = sqlx::query_scalar(
        "SELECT snapshot FROM company_configuration_events
         WHERE company_id=$1 AND schema_version=2 AND aggregate_version=2",
    )
    .bind(company_id)
    .fetch_one(&pool)
    .await
    .expect("v2 snapshot");
    assert_eq!(v2_snapshot.0["id"], company_id.to_string());
    assert_eq!(v2_snapshot.0["company_id"], company_id.to_string());

    let replay: (SqlxJson<Value>, i64, bool) =
        sqlx::query_as("SELECT snapshot,aggregate_version,deleted FROM company_replay_company($1)")
            .bind(company_id)
            .fetch_one(&pool)
            .await
            .expect("v2 replay");
    assert_eq!(replay.1, 2);
    assert!(!replay.2);
    assert_eq!(replay.0 .0["id"], company_id.to_string());
    assert_eq!(replay.0 .0["company_id"], company_id.to_string());
    assert_eq!(replay.0 .0["context_markdown"], "identity-aware");

    // Simulate one historical v1 baseline followed by a current v2 change.
    // The event trigger remains active; only the baseline trigger is bypassed
    // for this fixture, exactly as a restored pre-migration history would be.
    let legacy_company_id = Uuid::new_v4();
    let mut legacy_tx = pool.begin().await.expect("legacy transaction");
    sqlx::query(
        "ALTER TABLE companies DISABLE TRIGGER companies_configuration_baseline_after_insert",
    )
    .execute(&mut *legacy_tx)
    .await
    .expect("disable baseline trigger for legacy fixture");
    sqlx::query(
        "INSERT INTO companies(id,slug,display_name,context_markdown)
         VALUES($1,$2,$2,'legacy-v1')",
    )
    .bind(legacy_company_id)
    .bind(format!("company-v2-legacy-{}", Uuid::new_v4()))
    .execute(&mut *legacy_tx)
    .await
    .expect("legacy projection");
    sqlx::query(
        "INSERT INTO company_configuration_events(
             company_id,aggregate_version,event_type,schema_version,
             snapshot,actor
         ) SELECT id,1,'company_baseline.v1',1,to_jsonb(companies),'legacy-fixture'
           FROM companies WHERE id=$1",
    )
    .bind(legacy_company_id)
    .execute(&mut *legacy_tx)
    .await
    .expect("legacy baseline event");
    sqlx::query(
        "ALTER TABLE companies ENABLE TRIGGER companies_configuration_baseline_after_insert",
    )
    .execute(&mut *legacy_tx)
    .await
    .expect("restore baseline trigger");
    legacy_tx.commit().await.expect("legacy commit");

    sqlx::query("UPDATE companies SET context_markdown='legacy-v2' WHERE id=$1")
        .bind(legacy_company_id)
        .execute(&pool)
        .await
        .expect("append v2 transition to v1 history");
    let mixed_types: Vec<String> = sqlx::query_scalar(
        "SELECT event_type FROM company_configuration_events
         WHERE company_id=$1 ORDER BY aggregate_version",
    )
    .bind(legacy_company_id)
    .fetch_all(&pool)
    .await
    .expect("mixed event types");
    assert_eq!(mixed_types, ["company_baseline.v1", "company_changed.v2"]);
    let mixed_replay: (SqlxJson<Value>, i64, bool) =
        sqlx::query_as("SELECT snapshot,aggregate_version,deleted FROM company_replay_company($1)")
            .bind(legacy_company_id)
            .fetch_one(&pool)
            .await
            .expect("mixed-history replay");
    assert_eq!(mixed_replay.1, 2);
    assert!(!mixed_replay.2);
    assert_eq!(mixed_replay.0 .0["id"], legacy_company_id.to_string());
    assert_eq!(
        mixed_replay.0 .0["company_id"],
        legacy_company_id.to_string()
    );
    assert_eq!(mixed_replay.0 .0["context_markdown"], "legacy-v2");
}

#[sqlx::test(migrations = "./migrations")]
async fn forged_company_v2_snapshot_identity_is_rejected(pool: PgPool) {
    let company_id = seed_company(&pool, "forged").await;
    let foreign_company_id = seed_company(&pool, "foreign").await;
    let valid_snapshot: SqlxJson<Value> = sqlx::query_scalar(
        "SELECT snapshot FROM company_configuration_events
         WHERE company_id=$1 AND aggregate_version=1",
    )
    .bind(company_id)
    .fetch_one(&pool)
    .await
    .expect("valid snapshot");
    let mut forged = valid_snapshot.0.clone();
    forged["id"] = Value::String(foreign_company_id.to_string());

    let rejected = sqlx::query(
        "INSERT INTO company_configuration_events(
             company_id,aggregate_version,event_type,schema_version,
             from_snapshot,snapshot,actor
         ) VALUES($1,2,'company_changed.v2',2,$2,$3,'forged')",
    )
    .bind(company_id)
    .bind(SqlxJson(valid_snapshot.0))
    .bind(SqlxJson(forged))
    .execute(&pool)
    .await
    .expect_err("foreign company identity must fail closed");
    assert_eq!(database_code(&rejected).as_deref(), Some("23514"));
}
