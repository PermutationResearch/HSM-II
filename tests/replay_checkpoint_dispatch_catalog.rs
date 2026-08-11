//! Every registered aggregate kind must have a generic checkpoint/repair route.
//!
//! The generic APIs are built as a versioned wrapper chain because some
//! aggregates have typed cache tables.  This catalog probe makes omission of a
//! newly registered kind fail closed in tests instead of silently falling into
//! the old four-aggregate implementation.

use serde_json::Value;
use sqlx::{types::Json as SqlxJson, PgPool};
use uuid::Uuid;

fn database_code(error: &sqlx::Error) -> Option<String> {
    error
        .as_database_error()
        .and_then(|database| database.code())
        .map(|code| code.into_owned())
}

#[sqlx::test(migrations = "./migrations")]
async fn generic_checkpoint_and_repair_dispatch_cover_registry(pool: PgPool) {
    let company_id: Uuid =
        sqlx::query_scalar("INSERT INTO companies(slug,display_name) VALUES($1,$1) RETURNING id")
            .bind(format!("checkpoint-dispatch-{}", Uuid::new_v4()))
            .fetch_one(&pool)
            .await
            .expect("company");

    let kinds: Vec<String> = sqlx::query_scalar(
        "SELECT DISTINCT aggregate_kind
           FROM company_event_schema_registry
          ORDER BY aggregate_kind",
    )
    .fetch_all(&pool)
    .await
    .expect("registered aggregate kinds");

    let mut tx = pool.begin().await.expect("admin transaction");
    sqlx::query("SET LOCAL SESSION AUTHORIZATION 'hsm_admin'")
        .execute(&mut *tx)
        .await
        .expect("admin role");
    sqlx::query("SELECT set_config('app.current_company_id',$1,true)")
        .bind(company_id.to_string())
        .execute(&mut *tx)
        .await
        .expect("tenant context");

    for kind in kinds {
        // Company-scoped singleton streams use the tenant UUID as their
        // aggregate identity.  This is part of the dispatch contract, not a
        // seeded-history requirement: the generic wrapper must reach the
        // typed route before it reports that the stream is unseeded.
        let aggregate_id = if matches!(kind.as_str(), "company" | "active_model") {
            company_id
        } else {
            Uuid::new_v4()
        };
        sqlx::query("SAVEPOINT checkpoint_dispatch_kind")
            .execute(&mut *tx)
            .await
            .expect("checkpoint savepoint");
        let checkpoint_result = sqlx::query_scalar::<_, SqlxJson<Value>>(
            "SELECT company_record_replay_checkpoint($1,$2,$3,$4)",
        )
        .bind(company_id)
        .bind(&kind)
        .bind(aggregate_id)
        .bind(Uuid::new_v4())
        .fetch_one(&mut *tx)
        .await;
        match checkpoint_result {
            Ok(checkpoint) => assert!(
                checkpoint.0.is_object(),
                "checkpoint dispatch for {kind} returned a non-object result"
            ),
            Err(checkpoint_error) => assert_eq!(
                database_code(&checkpoint_error).as_deref(),
                Some("P0002"),
                "checkpoint dispatch for {kind}: {checkpoint_error}"
            ),
        }
        sqlx::query("ROLLBACK TO SAVEPOINT checkpoint_dispatch_kind")
            .execute(&mut *tx)
            .await
            .expect("checkpoint rollback");

        sqlx::query("SAVEPOINT repair_dispatch_kind")
            .execute(&mut *tx)
            .await
            .expect("repair savepoint");
        let repair_result = sqlx::query_scalar::<_, SqlxJson<Value>>(
            "SELECT company_rebuild_projection($1,$2,$3,$4)",
        )
        .bind(company_id)
        .bind(&kind)
        .bind(aggregate_id)
        .bind(Uuid::new_v4())
        .fetch_one(&mut *tx)
        .await;
        match repair_result {
            Ok(repaired) => assert!(
                repaired.0.is_object(),
                "repair dispatch for {kind} returned a non-object result"
            ),
            Err(repair_error) => assert_eq!(
                database_code(&repair_error).as_deref(),
                Some("P0002"),
                "repair dispatch for {kind}: {repair_error}"
            ),
        }
        sqlx::query("ROLLBACK TO SAVEPOINT repair_dispatch_kind")
            .execute(&mut *tx)
            .await
            .expect("repair rollback");
    }
    tx.rollback().await.expect("admin rollback");
}
