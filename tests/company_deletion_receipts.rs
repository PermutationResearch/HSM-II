//! The company-deletion receipt must outlive the tenant cascade.

use sqlx::PgPool;
use uuid::Uuid;

fn assert_append_only(error: sqlx::Error, operation: &str) {
    let code = error
        .as_database_error()
        .and_then(|database_error| database_error.code())
        .map(|code| code.into_owned());
    assert_eq!(
        code.as_deref(),
        Some("23514"),
        "{operation} must fail with the append-only check violation"
    );
}

#[sqlx::test(migrations = "./migrations")]
async fn deletion_receipt_survives_company_cascade(pool: PgPool) {
    let company_id: Uuid = sqlx::query_scalar(
        "INSERT INTO companies(slug, display_name) VALUES ('deletion-ledger', 'Deletion Ledger') RETURNING id",
    )
    .fetch_one(&pool)
    .await
    .expect("seed company");
    let receipt_id = Uuid::new_v4();
    let payload = serde_json::json!({
        "schema": "company_os.company_deleted.v1",
        "company_id": company_id,
    });

    let mut tx = pool.begin().await.expect("begin deletion transaction");
    sqlx::query(
        "INSERT INTO company_deletion_receipts
             (id, company_id, actor, action, subject_id, payload)
         VALUES ($1, $2, 'operator', 'company_deleted', $2, $3)",
    )
    .bind(receipt_id)
    .bind(company_id)
    .bind(sqlx::types::Json(payload.clone()))
    .execute(&mut *tx)
    .await
    .expect("write non-tenant deletion receipt");
    sqlx::query(
        "INSERT INTO governance_events
             (id, company_id, actor, action, subject_type, subject_id, payload, severity, origin)
         VALUES ($1, $2, 'operator', 'company_deleted', 'company', $2::text, $3, 'info', 'system')",
    )
    .bind(receipt_id)
    .bind(company_id)
    .bind(sqlx::types::Json(payload))
    .execute(&mut *tx)
    .await
    .expect("write tenant governance receipt");

    sqlx::query("SAVEPOINT deletion_receipt_update")
        .execute(&mut *tx)
        .await
        .expect("create update savepoint");
    let rewrite = sqlx::query(
        "UPDATE company_deletion_receipts
            SET actor = 'forged'
          WHERE id = $1",
    )
    .bind(receipt_id)
    .execute(&mut *tx)
    .await
    .expect_err("deletion receipts must reject UPDATE");
    sqlx::query("ROLLBACK TO SAVEPOINT deletion_receipt_update")
        .execute(&mut *tx)
        .await
        .expect("rollback rejected update to savepoint");
    assert_append_only(rewrite, "deletion receipt UPDATE");

    sqlx::query("SAVEPOINT deletion_receipt_delete")
        .execute(&mut *tx)
        .await
        .expect("create delete savepoint");
    let erase = sqlx::query("DELETE FROM company_deletion_receipts WHERE id = $1")
        .bind(receipt_id)
        .execute(&mut *tx)
        .await
        .expect_err("deletion receipts must reject DELETE");
    sqlx::query("ROLLBACK TO SAVEPOINT deletion_receipt_delete")
        .execute(&mut *tx)
        .await
        .expect("rollback rejected delete to savepoint");
    assert_append_only(erase, "deletion receipt DELETE");

    sqlx::query("DELETE FROM companies WHERE id = $1")
        .bind(company_id)
        .execute(&mut *tx)
        .await
        .expect("cascade company deletion");
    tx.commit().await.expect("commit deletion");

    let surviving: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM company_deletion_receipts WHERE id = $1 AND company_id = $2",
    )
    .bind(receipt_id)
    .bind(company_id)
    .fetch_one(&pool)
    .await
    .expect("read surviving deletion receipt");
    assert_eq!(surviving, 1);

    let tenant_events: i64 =
        sqlx::query_scalar("SELECT count(*) FROM governance_events WHERE id = $1")
            .bind(receipt_id)
            .fetch_one(&pool)
            .await
            .expect("read cascaded governance receipt");
    assert_eq!(tenant_events, 0, "tenant governance event must cascade");
}
