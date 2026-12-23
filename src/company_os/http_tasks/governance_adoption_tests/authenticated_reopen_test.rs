use super::{test_company_and_task, PgPool, Uuid};

#[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
async fn runtime_reopens_only_with_owner_credential_and_retains_terminal_receipt(pool: PgPool) {
    let (company_id, task_id) = test_company_and_task(&pool, "authenticated-task-reopen").await;
    let token_hash = "d".repeat(64);
    let mut tx = pool.begin().await.unwrap();
    sqlx::query(
        r#"WITH owner AS (
               SELECT company_agent_seed_owner($1,'reopen-owner') AS id
           )
           INSERT INTO company_principal_tokens
               (company_id,principal,token_hash,created_by,principal_kind,principal_id)
           SELECT $1,'reopen-owner',$2,'test','company_agent',id FROM owner"#,
    )
    .bind(company_id)
    .bind(&token_hash)
    .execute(&mut *tx)
    .await
    .unwrap();
    sqlx::query("UPDATE tasks SET state='done' WHERE company_id=$1 AND id=$2")
        .bind(company_id)
        .bind(task_id)
        .execute(&mut *tx)
        .await
        .unwrap();
    let terminal_receipt_id: Uuid = sqlx::query_scalar(
        "SELECT id FROM company_terminal_receipts WHERE company_id=$1 AND task_id=$2",
    )
    .bind(company_id)
    .bind(task_id)
    .fetch_one(&mut *tx)
    .await
    .unwrap();
    sqlx::query("SET LOCAL ROLE hsm_company_runtime")
        .execute(&mut *tx)
        .await
        .unwrap();
    sqlx::query("SELECT company_set_tenant_context($1)")
        .bind(company_id)
        .execute(&mut *tx)
        .await
        .unwrap();
    let reopen = r#"SELECT company_runtime_reopen_task(
        $1,$2,'done',2,'reopen-owner',$3,'review reopened','test:revision'
    )"#;
    let refusal: Option<String> = sqlx::query_scalar(reopen)
        .bind(company_id)
        .bind(task_id)
        .bind("0".repeat(64))
        .fetch_one(&mut *tx)
        .await
        .unwrap();
    assert_eq!(refusal.as_deref(), Some("task_reopen_authority_required"));

    let success: Option<String> = sqlx::query_scalar(reopen)
        .bind(company_id)
        .bind(task_id)
        .bind(token_hash)
        .fetch_one(&mut *tx)
        .await
        .unwrap();
    assert_eq!(success, None);
    let persisted: (String, String, Uuid) = sqlx::query_as(
        r#"SELECT task.state, event.actor, reopened.terminal_receipt_id
             FROM tasks task
             JOIN company_task_state_events event ON event.company_id=task.company_id AND event.task_id=task.id
             JOIN company_flywheel_task_reopens reopened ON reopened.company_id=task.company_id AND reopened.task_id=task.id
            WHERE task.company_id=$1 AND task.id=$2 AND event.aggregate_version=3"#,
    )
    .bind(company_id)
    .bind(task_id)
    .fetch_one(&mut *tx)
    .await
    .unwrap();
    assert_eq!(
        persisted,
        ("open".into(), "reopen-owner".into(), terminal_receipt_id)
    );
}
