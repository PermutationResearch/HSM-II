//! Contract tests for immutable company context/configuration history.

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

#[sqlx::test(migrations = "./migrations")]
async fn company_projection_drift_normalizes_cross_timezone_timestamps(pool: PgPool) {
    let mut tx = pool.begin().await.expect("begin timezone regression");
    sqlx::query("SET LOCAL TIME ZONE 'America/Toronto'")
        .execute(&mut *tx)
        .await
        .expect("set creating timezone");
    let company_id: Uuid = sqlx::query_scalar(
        "INSERT INTO companies(slug,display_name) VALUES('timezone-drift','timezone-drift') RETURNING id",
    )
    .fetch_one(&mut *tx)
    .await
    .expect("create timezone regression company");
    sqlx::query("SET LOCAL TIME ZONE 'UTC'")
        .execute(&mut *tx)
        .await
        .expect("set updating timezone");
    sqlx::query("UPDATE companies SET context_markdown='updated' WHERE id=$1")
        .bind(company_id)
        .execute(&mut *tx)
        .await
        .expect("update company across timezone sessions");
    let raw_timestamps: (String, String) = sqlx::query_as(
        "SELECT to_jsonb(c)->>'updated_at', e.snapshot->>'updated_at'
         FROM companies c JOIN company_configuration_events e
           ON e.company_id=c.id
         WHERE c.id=$1 ORDER BY e.aggregate_version DESC LIMIT 1",
    )
    .bind(company_id)
    .fetch_one(&mut *tx)
    .await
    .expect("read raw timestamp representations");
    assert_ne!(raw_timestamps.0, raw_timestamps.1);
    let drift: (bool, String) = sqlx::query_as(
        "SELECT has_drift,drift_kind FROM company_configuration_projection_drift($1)",
    )
    .bind(company_id)
    .fetch_one(&mut *tx)
    .await
    .expect("read timezone-normalized drift");
    assert_eq!(drift, (false, "in_sync".into()));
    tx.rollback().await.expect("rollback timezone regression");
}

fn database_code(error: &sqlx::Error) -> Option<String> {
    error
        .as_database_error()
        .and_then(|database| database.code())
        .map(|code| code.into_owned())
}

#[sqlx::test(migrations = "./migrations")]
async fn runtime_company_patch_versions_nullable_operating_definitions(pool: PgPool) {
    let company_id = seed_company(&pool, "runtime-config-patch").await;
    let mut tx = pool
        .begin()
        .await
        .expect("begin runtime configuration patch");
    sqlx::query("SET LOCAL ROLE hsm_company_runtime")
        .execute(&mut *tx)
        .await
        .expect("use production runtime role");
    sqlx::query("SELECT set_config('app.current_company_id', $1, true)")
        .bind(company_id.to_string())
        .execute(&mut *tx)
        .await
        .expect("scope runtime patch to company");
    // A context-only HTTP PATCH still writes both nullable operating definitions.
    let updated: Uuid = sqlx::query_scalar(
        "UPDATE companies SET display_name=$2, hsmii_home=NULL,
             context_markdown=$3, attractor_definition=NULL,
             minimum_viable_operating_set=NULL, updated_at=now()
         WHERE id=$1 RETURNING id",
    )
    .bind(company_id)
    .bind("Runtime configuration")
    .bind("runtime context")
    .fetch_one(&mut *tx)
    .await
    .expect("runtime PATCH-shaped update must have its narrow column grants");
    assert_eq!(updated, company_id);
    tx.commit()
        .await
        .expect("commit runtime configuration patch");

    let replay: (SqlxJson<Value>, i64, bool) =
        sqlx::query_as("SELECT snapshot,aggregate_version,deleted FROM company_replay_company($1)")
            .bind(company_id)
            .fetch_one(&pool)
            .await
            .expect("replay runtime configuration patch");
    assert_eq!(
        replay.1, 2,
        "runtime patch must append a configuration event"
    );
    assert!(!replay.2);
    assert_eq!(replay.0 .0["context_markdown"], "runtime context");
    assert_eq!(replay.0 .0["display_name"], "Runtime configuration");
    assert_eq!(replay.0 .0["attractor_definition"], Value::Null);
    assert_eq!(replay.0 .0["minimum_viable_operating_set"], Value::Null);
}

#[sqlx::test(migrations = "./migrations")]
async fn runtime_company_patch_cannot_write_protected_metadata(pool: PgPool) {
    let company_id = seed_company(&pool, "runtime-config-metadata-denial").await;
    let mut tx = pool.begin().await.expect("begin protected metadata probe");
    sqlx::query("SET LOCAL ROLE hsm_company_runtime")
        .execute(&mut *tx)
        .await
        .expect("use production runtime role");
    sqlx::query("SELECT set_config('app.current_company_id', $1, true)")
        .bind(company_id.to_string())
        .execute(&mut *tx)
        .await
        .expect("scope metadata probe to company");
    let error = sqlx::query("UPDATE companies SET metadata='{}'::jsonb WHERE id=$1")
        .bind(company_id)
        .execute(&mut *tx)
        .await
        .expect_err("runtime must not bypass the protected metadata writer");
    assert_eq!(database_code(&error).as_deref(), Some("42501"));
    tx.rollback()
        .await
        .expect("rollback denied metadata update");
    let version: i64 = sqlx::query_scalar(
        "SELECT max(aggregate_version) FROM company_configuration_events WHERE company_id=$1",
    )
    .bind(company_id)
    .fetch_one(&pool)
    .await
    .expect("read unchanged configuration history");
    assert_eq!(version, 1, "denied metadata write must not append an event");
}

#[sqlx::test(migrations = "./migrations")]
async fn company_context_replays_full_snapshot_and_repairs_projection(pool: PgPool) {
    let company_id = seed_company(&pool, "company-config").await;
    sqlx::query(
        "UPDATE companies
         SET context_markdown='v1',
             default_workspace_root='/workspace/v1',
             webhook_url='https://example.invalid/v1',
             metadata=$1
         WHERE id=$2",
    )
    .bind(SqlxJson(serde_json::json!({"policy":"strict","version":1})))
    .bind(company_id)
    .execute(&pool)
    .await
    .expect("append company configuration");
    sqlx::query(
        "UPDATE companies
         SET context_markdown='v2',
             default_workspace_root='/workspace/v2',
             webhook_url='https://example.invalid/v2',
             metadata=$1
         WHERE id=$2",
    )
    .bind(SqlxJson(serde_json::json!({"policy":"strict","version":2})))
    .bind(company_id)
    .execute(&pool)
    .await
    .expect("append second company configuration");

    let replay: (SqlxJson<Value>, i64, bool) =
        sqlx::query_as("SELECT snapshot,aggregate_version,deleted FROM company_replay_company($1)")
            .bind(company_id)
            .fetch_one(&pool)
            .await
            .expect("replay company configuration");
    assert_eq!(replay.1, 3);
    assert!(!replay.2);
    assert_eq!(replay.0 .0["context_markdown"], "v2");
    assert_eq!(replay.0 .0["default_workspace_root"], "/workspace/v2");
    assert_eq!(replay.0 .0["webhook_url"], "https://example.invalid/v2");
    assert_eq!(replay.0 .0["metadata"]["version"], 2);

    let drift: (bool, String) = sqlx::query_as(
        "SELECT has_drift,drift_kind
         FROM company_configuration_projection_drift($1)",
    )
    .bind(company_id)
    .fetch_one(&pool)
    .await
    .expect("read company configuration drift");
    assert!(!drift.0);
    assert_eq!(drift.1, "in_sync");

    let checkpoint_request = Uuid::new_v4();
    let checkpoint: SqlxJson<Value> =
        sqlx::query_scalar("SELECT company_record_replay_checkpoint($1,'company',$1,$2)")
            .bind(company_id)
            .bind(checkpoint_request)
            .fetch_one(&pool)
            .await
            .expect("record company checkpoint");
    assert_eq!(checkpoint.0["aggregate_version"], 3);

    let current: (SqlxJson<Value>, i64, bool) = sqlx::query_as(
        "SELECT snapshot,aggregate_version,deleted
         FROM company_current_replay_checkpoint($1,'company',$1)",
    )
    .bind(company_id)
    .fetch_one(&pool)
    .await
    .expect("read company checkpoint");
    assert_eq!(current.0 .0["context_markdown"], "v2");
    assert_eq!(current.1, 3);
    assert!(!current.2);

    let mut corrupt_tx = pool
        .begin()
        .await
        .expect("begin company projection corruption");
    sqlx::query("ALTER TABLE companies DISABLE TRIGGER companies_configuration_before_update")
        .execute(&mut *corrupt_tx)
        .await
        .expect("disable company configuration trigger");
    sqlx::query(
        "UPDATE companies
         SET context_markdown='corrupt-cache', default_workspace_root='/corrupt'
         WHERE id=$1",
    )
    .bind(company_id)
    .execute(&mut *corrupt_tx)
    .await
    .expect("corrupt company projection");
    sqlx::query("ALTER TABLE companies ENABLE TRIGGER companies_configuration_before_update")
        .execute(&mut *corrupt_tx)
        .await
        .expect("restore company configuration trigger");
    corrupt_tx
        .commit()
        .await
        .expect("commit company corruption");

    let drift_after_corruption: (bool, String) = sqlx::query_as(
        "SELECT has_drift,drift_kind
         FROM company_configuration_projection_drift($1)",
    )
    .bind(company_id)
    .fetch_one(&pool)
    .await
    .expect("read corrupted company drift");
    assert!(drift_after_corruption.0);
    assert_eq!(drift_after_corruption.1, "snapshot_mismatch");

    let repair_request = Uuid::new_v4();
    let repaired: SqlxJson<Value> =
        sqlx::query_scalar("SELECT company_rebuild_projection($1,'company',$1,$2)")
            .bind(company_id)
            .bind(repair_request)
            .fetch_one(&pool)
            .await
            .expect("repair company projection");
    assert_eq!(repaired.0["aggregate_version"], 3);
    assert_eq!(repaired.0["idempotent"], false);

    let repaired_row: (String, String) =
        sqlx::query_as("SELECT context_markdown,default_workspace_root FROM companies WHERE id=$1")
            .bind(company_id)
            .fetch_one(&pool)
            .await
            .expect("read repaired company projection");
    assert_eq!(repaired_row.0, "v2");
    assert_eq!(repaired_row.1, "/workspace/v2");

    let event_count: i64 =
        sqlx::query_scalar("SELECT count(*) FROM company_configuration_events WHERE company_id=$1")
            .bind(company_id)
            .fetch_one(&pool)
            .await
            .expect("count company configuration events");
    assert_eq!(event_count, 3, "repair must not append a synthetic event");

    let retry: SqlxJson<Value> =
        sqlx::query_scalar("SELECT company_rebuild_projection($1,'company',$1,$2)")
            .bind(company_id)
            .bind(repair_request)
            .fetch_one(&pool)
            .await
            .expect("retry company repair");
    assert_eq!(retry.0["idempotent"], true);

    sqlx::query("UPDATE companies SET context_markdown='v3' WHERE id=$1")
        .bind(company_id)
        .execute(&pool)
        .await
        .expect("append post-checkpoint company history");
    let stale = sqlx::query_as::<_, (Uuid,)>(
        "SELECT checkpoint_id
         FROM company_current_replay_checkpoint($1,'company',$1)",
    )
    .bind(company_id)
    .fetch_optional(&pool)
    .await
    .expect("read stale company checkpoint");
    assert!(stale.is_none(), "stale company checkpoints are unusable");
}

#[sqlx::test(migrations = "./migrations")]
async fn company_configuration_identity_and_event_history_are_append_only(pool: PgPool) {
    let company_id = seed_company(&pool, "company-guards").await;
    let other_company_id = seed_company(&pool, "company-guards-other").await;

    let identity_error = sqlx::query("UPDATE companies SET id=$1 WHERE id=$2")
        .bind(other_company_id)
        .bind(company_id)
        .execute(&pool)
        .await
        .expect_err("company identity must be immutable");
    assert_eq!(database_code(&identity_error).as_deref(), Some("23514"));

    let event_id: Uuid = sqlx::query_scalar(
        "SELECT id FROM company_configuration_events
         WHERE company_id=$1 ORDER BY aggregate_version DESC LIMIT 1",
    )
    .bind(company_id)
    .fetch_one(&pool)
    .await
    .expect("read company event id");
    let mutation =
        sqlx::query("UPDATE company_configuration_events SET reason='tampered' WHERE id=$1")
            .bind(event_id)
            .execute(&pool)
            .await
            .expect_err("company configuration history must be append-only");
    assert_eq!(database_code(&mutation).as_deref(), Some("23514"));
}
