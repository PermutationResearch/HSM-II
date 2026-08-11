//! Role coverage for replay exports and current-checkpoint reads.
//!
//! Read-only is granted the SECURITY INVOKER event-head exports and therefore
//! must be able to reach the empty-history `no_data_found` branch.  Runtime is
//! intentionally limited to the SECURITY DEFINER current-checkpoint APIs; it
//! is not granted event-head export execution or direct event-table reads.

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
async fn readonly_can_export_heads_and_runtime_can_read_current_checkpoints(pool: PgPool) {
    let company_id: Uuid =
        sqlx::query_scalar("INSERT INTO companies(slug,display_name) VALUES($1,$1) RETURNING id")
            .bind(format!("replay-export-roles-{}", Uuid::new_v4()))
            .fetch_one(&pool)
            .await
            .expect("company");

    {
        let mut tx = pool.begin().await.expect("role transaction");
        sqlx::query("SET LOCAL SESSION AUTHORIZATION 'hsm_company_readonly'")
            .execute(&mut *tx)
            .await
            .expect("role");
        sqlx::query("SELECT company_set_tenant_context($1)")
            .bind(company_id)
            .execute(&mut *tx)
            .await
            .expect("tenant context");

        for (kind, aggregate_id) in [
            ("routine", Uuid::new_v4()),
            ("routine_run", Uuid::new_v4()),
            ("connector_session", Uuid::new_v4()),
        ] {
            sqlx::query("SAVEPOINT readonly_head_export")
                .execute(&mut *tx)
                .await
                .expect("head-export savepoint");
            let error = sqlx::query_scalar::<_, SqlxJson<Value>>(
                "SELECT company_export_event_stream_head($1,$2,$3)",
            )
            .bind(company_id)
            .bind(kind)
            .bind(aggregate_id)
            .fetch_one(&mut *tx)
            .await
            .expect_err("an empty stream should reach the typed exporter");
            sqlx::query("ROLLBACK TO SAVEPOINT readonly_head_export")
                .execute(&mut *tx)
                .await
                .expect("restore after expected no-data error");
            assert_eq!(
                database_code(&error).as_deref(),
                Some("P0002"),
                "readonly/{kind}: {error}"
            );
        }
        tx.rollback().await.expect("role rollback");
    }

    let routine_id = Uuid::new_v4();
    let routine_run_id = Uuid::new_v4();
    let connector_session_id = Uuid::new_v4();
    let mut tx = pool.begin().await.expect("runtime transaction");
    sqlx::query("SET LOCAL SESSION AUTHORIZATION 'hsm_company_runtime'")
        .execute(&mut *tx)
        .await
        .expect("runtime role");
    sqlx::query("SELECT company_set_tenant_context($1)")
        .bind(company_id)
        .execute(&mut *tx)
        .await
        .expect("runtime tenant context");

    for (kind, aggregate_id) in [("routine", routine_id), ("routine_run", routine_run_id)] {
        let rows =
            sqlx::query("SELECT * FROM public.company_current_routine_replay_checkpoint($1,$2,$3)")
                .bind(kind)
                .bind(company_id)
                .bind(aggregate_id)
                .fetch_all(&mut *tx)
                .await
                .expect("runtime routine checkpoint read");
        assert!(
            rows.is_empty(),
            "runtime/{kind}: empty history should have no current checkpoint"
        );
    }

    let rows = sqlx::query(
        "SELECT * FROM public.company_current_connector_session_replay_checkpoint($1,$2)",
    )
    .bind(company_id)
    .bind(connector_session_id)
    .fetch_all(&mut *tx)
    .await
    .expect("runtime connector-session checkpoint read");
    assert!(
        rows.is_empty(),
        "runtime/connector_session: empty history should have no current checkpoint"
    );
    tx.rollback().await.expect("runtime rollback");
}
