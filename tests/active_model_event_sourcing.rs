//! The active model projection must retain every adoption, not overwrite the
//! previous choice without a replayable source.

use serde_json::Value;
use sqlx::{types::Json as SqlxJson, PgPool};
use uuid::Uuid;

#[sqlx::test(migrations = "./migrations")]
async fn active_model_history_replays_repairs_and_exports(pool: PgPool) {
    let company_id: Uuid =
        sqlx::query_scalar("INSERT INTO companies(slug,display_name) VALUES($1,$1) RETURNING id")
            .bind(format!("active-model-events-{}", Uuid::new_v4()))
            .fetch_one(&pool)
            .await
            .expect("company");
    sqlx::query(
        "INSERT INTO company_active_model(company_id,model_id,adopted_by,forced)
         VALUES($1,'model-a','operator',false)",
    )
    .bind(company_id)
    .execute(&pool)
    .await
    .expect("baseline model");
    sqlx::query(
        "UPDATE company_active_model SET model_id='model-b',adopted_by='admin',forced=true
          WHERE company_id=$1",
    )
    .bind(company_id)
    .execute(&pool)
    .await
    .expect("model adoption transition");

    let replay: (SqlxJson<Value>, i64, bool) = sqlx::query_as(
        "SELECT snapshot,aggregate_version,deleted FROM company_replay_active_model($1)",
    )
    .bind(company_id)
    .fetch_one(&pool)
    .await
    .expect("replay active model");
    assert_eq!(replay.1, 2);
    assert!(!replay.2);
    assert_eq!(replay.0 .0["model_id"], "model-b");

    let mutation =
        sqlx::query("UPDATE company_active_model_events SET actor='forged' WHERE company_id=$1")
            .bind(company_id)
            .execute(&pool)
            .await
            .expect_err("active-model history must be append-only");
    assert_eq!(
        mutation
            .as_database_error()
            .and_then(|error| error.code())
            .map(|code| code.into_owned())
            .as_deref(),
        Some("23514")
    );

    sqlx::query(
        "ALTER TABLE company_active_model DISABLE TRIGGER company_active_model_before_update",
    )
    .execute(&pool)
    .await
    .expect("disable active-model trigger");
    sqlx::query("UPDATE company_active_model SET model_id='forged-model' WHERE company_id=$1")
        .bind(company_id)
        .execute(&pool)
        .await
        .expect("forge active-model projection");
    sqlx::query(
        "ALTER TABLE company_active_model ENABLE TRIGGER company_active_model_before_update",
    )
    .execute(&pool)
    .await
    .expect("restore active-model trigger");
    let drift: String =
        sqlx::query_scalar("SELECT drift_kind FROM company_active_model_projection_drift($1)")
            .bind(company_id)
            .fetch_one(&pool)
            .await
            .expect("active-model drift");
    assert_eq!(drift, "snapshot_mismatch");

    let repaired: SqlxJson<Value> =
        sqlx::query_scalar("SELECT company_rebuild_active_model($1,$2)")
            .bind(company_id)
            .bind(Uuid::new_v4())
            .fetch_one(&pool)
            .await
            .expect("repair active model");
    assert_eq!(repaired.0["idempotent"], false);
    let repaired_model: String =
        sqlx::query_scalar("SELECT model_id FROM company_active_model WHERE company_id=$1")
            .bind(company_id)
            .fetch_one(&pool)
            .await
            .expect("repaired model");
    assert_eq!(repaired_model, "model-b");

    let checkpoint: SqlxJson<Value> = sqlx::query_scalar(
        "SELECT company_record_run_fork_replay_checkpoint($1,'active_model',$1,$2)",
    )
    .bind(company_id)
    .bind(Uuid::new_v4())
    .fetch_one(&pool)
    .await
    .expect("active-model checkpoint");
    assert_eq!(checkpoint.0["aggregate_version"], 2);
    let generic_checkpoint: SqlxJson<Value> =
        sqlx::query_scalar("SELECT company_record_replay_checkpoint($1,'active_model',$1,$2)")
            .bind(company_id)
            .bind(Uuid::new_v4())
            .fetch_one(&pool)
            .await
            .expect("generic active-model checkpoint");
    assert_eq!(generic_checkpoint.0["aggregate_version"], 2);
    let generic_current: (Uuid, SqlxJson<Value>, i64, bool, Uuid) = sqlx::query_as(
        "SELECT checkpoint_id,snapshot,aggregate_version,deleted,source_event_id
           FROM company_current_replay_checkpoint($1,'active_model',$1)",
    )
    .bind(company_id)
    .fetch_one(&pool)
    .await
    .expect("generic current active-model checkpoint");
    assert_eq!(generic_current.2, 2);
    assert!(!generic_current.3);
    assert_eq!(generic_current.1 .0["model_id"], "model-b");
    let generic_repaired: SqlxJson<Value> =
        sqlx::query_scalar("SELECT company_rebuild_projection($1,'active_model',$1,$2)")
            .bind(company_id)
            .bind(Uuid::new_v4())
            .fetch_one(&pool)
            .await
            .expect("generic active-model projection repair");
    assert_eq!(generic_repaired.0["idempotent"], false);
    let exported: SqlxJson<Value> =
        sqlx::query_scalar("SELECT company_export_event_stream_head($1,'active_model',$1)")
            .bind(company_id)
            .fetch_one(&pool)
            .await
            .expect("active-model export");
    assert_eq!(exported.0["aggregate_kind"], "active_model");
    assert_eq!(exported.0["aggregate_version"], 2);

    sqlx::query("DELETE FROM companies WHERE id=$1")
        .bind(company_id)
        .execute(&pool)
        .await
        .expect("tenant erasure");
    let remaining: i64 =
        sqlx::query_scalar("SELECT count(*) FROM company_active_model_events WHERE company_id=$1")
            .bind(company_id)
            .fetch_one(&pool)
            .await
            .expect("active-model event erasure");
    assert_eq!(remaining, 0);
}
