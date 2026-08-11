//! Regression coverage for the cross-aggregate replay registry guard.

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
        .bind(format!("registry-replay-{label}-{}", Uuid::new_v4()))
        .fetch_one(pool)
        .await
        .expect("company")
}

#[sqlx::test(migrations = "./migrations")]
async fn replay_reduces_only_registered_event_history(pool: PgPool) {
    let company_id = seed_company(&pool, "company").await;

    let before: i64 =
        sqlx::query_scalar("SELECT count(*) FROM company_configuration_events WHERE company_id=$1")
            .bind(company_id)
            .fetch_one(&pool)
            .await
            .expect("baseline history count");
    assert_eq!(before, 1);

    let replay: (SqlxJson<Value>, i64, bool) = sqlx::query_as(
        "SELECT snapshot,aggregate_version,deleted
         FROM company_replay_company($1)",
    )
    .bind(company_id)
    .fetch_one(&pool)
    .await
    .expect("registry-validated company replay");
    assert_eq!(replay.1, 1);
    assert!(!replay.2);
    assert_eq!(replay.0 .0["id"], company_id.to_string());

    let after: i64 =
        sqlx::query_scalar("SELECT count(*) FROM company_configuration_events WHERE company_id=$1")
            .bind(company_id)
            .fetch_one(&pool)
            .await
            .expect("history count after replay");
    assert_eq!(after, before, "replay must not rewrite immutable history");
}

#[sqlx::test(migrations = "./migrations")]
async fn replay_registry_guard_rejects_unknown_identity_and_covers_mappings(pool: PgPool) {
    let company_id = Uuid::new_v4();
    let aggregate_id = Uuid::new_v4();

    let kinds: Vec<String> = sqlx::query_scalar(
        "SELECT DISTINCT aggregate_kind
         FROM company_event_schema_registry
         ORDER BY aggregate_kind",
    )
    .fetch_all(&pool)
    .await
    .expect("registry kinds");
    for kind in kinds {
        sqlx::query("SELECT company_replay_registry_assert_history($1,$2,$3)")
            .bind(kind)
            .bind(company_id)
            .bind(aggregate_id)
            .execute(&pool)
            .await
            .expect("closed aggregate/table mapping");
    }

    let rejected = sqlx::query(
        "SELECT company_replay_registry_assert_event(
             'company','company_baseline.v1',2)",
    )
    .execute(&pool)
    .await
    .expect_err("schema-version mismatch must fail closed");
    assert_eq!(database_code(&rejected).as_deref(), Some("23514"));
}
