//! Generic event-head export must honor the caller's signed tenant context.

use serde_json::{json, Value};
use sqlx::{types::Json as SqlxJson, PgPool};
use uuid::Uuid;

fn database_code(error: &sqlx::Error) -> Option<String> {
    error
        .as_database_error()
        .and_then(|database| database.code())
        .map(|code| code.into_owned())
}

#[sqlx::test(migrations = "./migrations")]
async fn readonly_event_head_export_cannot_cross_signed_tenant(pool: PgPool) {
    let company_a: Uuid =
        sqlx::query_scalar("INSERT INTO companies(slug,display_name) VALUES($1,$1) RETURNING id")
            .bind(format!("head-tenant-a-{}", Uuid::new_v4()))
            .fetch_one(&pool)
            .await
            .expect("company a");
    let company_b: Uuid =
        sqlx::query_scalar("INSERT INTO companies(slug,display_name) VALUES($1,$1) RETURNING id")
            .bind(format!("head-tenant-b-{}", Uuid::new_v4()))
            .fetch_one(&pool)
            .await
            .expect("company b");
    let task_b: Uuid = sqlx::query_scalar(
        "INSERT INTO tasks(company_id,title,state,display_number)
         VALUES($1,'tenant-b head','open',1) RETURNING id",
    )
    .bind(company_b)
    .fetch_one(&pool)
    .await
    .expect("tenant-b task");

    let exported_b: SqlxJson<Value> =
        sqlx::query_scalar("SELECT company_export_event_stream_head($1,'task_state',$2)")
            .bind(company_b)
            .bind(task_b)
            .fetch_one(&pool)
            .await
            .expect("admin fixture export");
    assert_eq!(exported_b.0["company_id"], json!(company_b.to_string()));

    let mut tx = pool.begin().await.expect("role transaction");
    sqlx::query("SET LOCAL SESSION AUTHORIZATION 'hsm_company_readonly'")
        .execute(&mut *tx)
        .await
        .expect("readonly role");
    sqlx::query("SELECT company_set_tenant_context($1)")
        .bind(company_a)
        .execute(&mut *tx)
        .await
        .expect("signed tenant context");

    sqlx::query("SAVEPOINT public_export_rejection")
        .execute(&mut *tx)
        .await
        .expect("public-export savepoint");
    let rejection = sqlx::query_scalar::<_, SqlxJson<Value>>(
        "SELECT company_export_event_stream_head($1,'task_state',$2)",
    )
    .bind(company_b)
    .bind(task_b)
    .fetch_one(&mut *tx)
    .await
    .expect_err("readonly export must reject a foreign tenant");
    assert_eq!(database_code(&rejection).as_deref(), Some("42501"));
    sqlx::query("ROLLBACK TO SAVEPOINT public_export_rejection")
        .execute(&mut *tx)
        .await
        .expect("restore after public-export rejection");

    sqlx::query("SAVEPOINT unbound_export_rejection")
        .execute(&mut *tx)
        .await
        .expect("unbound-export savepoint");
    let unbound_rejection = sqlx::query_scalar::<_, SqlxJson<Value>>(
        "SELECT company_export_event_stream_head_unbound_v17($1,'task_state',$2)",
    )
    .bind(company_b)
    .bind(task_b)
    .fetch_one(&mut *tx)
    .await
    .expect_err("readonly callers must not reach the unbound compatibility dispatcher");
    assert_eq!(database_code(&unbound_rejection).as_deref(), Some("42501"));
    sqlx::query("ROLLBACK TO SAVEPOINT unbound_export_rejection")
        .execute(&mut *tx)
        .await
        .expect("restore after unbound-export rejection");
    tx.rollback().await.expect("role rollback");
}
