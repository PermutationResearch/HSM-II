use super::*;

#[sqlx::test(migrations = "../../migrations")]
async fn historical_newer_unsettled_claim_invalidates_older_settlement(pool: sqlx::PgPool) {
    let (company_id, _, task_id) =
        seed_company_and_tasks(&pool, "admission-newer-unsettled-claim").await;
    let bead_id = "hsm-newer-unsettled-claim";
    link_task(&pool, company_id, task_id, bead_id).await;

    // Current runtime principals cannot create this duplicate: the live claim
    // trigger refuses it. This isolated migration-owner fixture keeps the
    // read-path compatibility proof for rows imported from before that guard
    // existed without weakening the production invariant.
    sqlx::query(
        "ALTER TABLE company_bead_outbox_operations DISABLE TRIGGER company_bead_outbox_single_live_claim_guard_trigger",
    )
    .execute(&pool)
    .await
    .unwrap();

    // Begin this transaction first. Its `now()` value will be older even
    // though its claim INSERT happens after the settled claim below.
    let mut early_transaction = pool.begin().await.unwrap();
    let _: chrono::DateTime<Utc> = sqlx::query_scalar("SELECT now()")
        .fetch_one(&mut *early_transaction)
        .await
        .unwrap();

    let settled = insert_claim_operation(
        &pool,
        company_id,
        task_id,
        bead_id,
        "applied",
        Some("applied"),
        Some("in_progress"),
        Some("applied"),
    )
    .await;
    assert_eq!(
        execution_admission(&pool, company_id, task_id).await,
        Ok(TaskAdmissionKind::Fresh)
    );

    let receipt_id: Uuid = sqlx::query_scalar(
        r#"INSERT INTO governance_events(
               company_id,actor,action,subject_type,subject_id,payload,severity,origin
           ) VALUES($1,'test','authored_bead_outbox_prepared','bead',$2,'{}','info','system')
           RETURNING id"#,
    )
    .bind(company_id)
    .bind(bead_id)
    .fetch_one(&mut *early_transaction)
    .await
    .unwrap();
    let unsettled: Uuid = sqlx::query_scalar(
        r#"INSERT INTO company_bead_outbox_operations(
               company_id,bead_id,task_id,operation,idempotency_key,request_hash,
               status,receipt_id,created_by
           ) VALUES($1,$2,$3,'claim',$4,'test-request-hash','prepared',$5,'test')
           RETURNING id"#,
    )
    .bind(company_id)
    .bind(bead_id)
    .bind(task_id)
    .bind(format!("test-claim-{}", Uuid::new_v4()))
    .bind(receipt_id)
    .fetch_one(&mut *early_transaction)
    .await
    .unwrap();
    sqlx::query(
        "INSERT INTO company_bead_outbox_events(operation_id,sequence,kind) VALUES($1,0,'prepared')",
    )
    .bind(unsettled)
    .execute(&mut *early_transaction)
    .await
    .unwrap();
    early_transaction.commit().await.unwrap();

    let ordering: (bool, bool) = sqlx::query_as(
        r#"SELECT unsettled.created_at < settled.created_at,
                  unsettled.ledger_sequence > settled.ledger_sequence
           FROM company_bead_outbox_operations unsettled
           JOIN company_bead_outbox_operations settled ON settled.id=$2
           WHERE unsettled.id=$1"#,
    )
    .bind(unsettled)
    .bind(settled)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert!(
        ordering.0,
        "transaction time must demonstrate the inversion"
    );
    assert!(ordering.1, "ledger sequence must preserve INSERT order");
    assert_eq!(
        execution_admission(&pool, company_id, task_id).await,
        Err(TaskAdmissionRefusal::ExternalClaimUnsettled)
    );
}
