use super::*;

#[sqlx::test(migrations = "./migrations")]
async fn prepare_is_idempotent_and_mints_one_receipt(pool: PgPool) {
    let (company_id, task_id) = seed(&pool, "bead-outbox-idempotent").await;
    link_bead_to_task(
        &pool,
        company_id,
        "hsm-outbox-test",
        task_id,
        "test",
        "owner",
    )
    .await
    .unwrap();
    let request = PrepareRequest {
        company_id,
        bead_id: "hsm-outbox-test",
        task_id,
        run_id: None,
        operation: Operation::Claim,
        idempotency_key: "claim-1",
        actor: "owner",
    };
    let pool_a = pool.clone();
    let pool_b = pool.clone();
    let request_a = request.clone();
    let request_b = request.clone();
    let (left, right) = tokio::join!(prepare(&pool_a, request_a), prepare(&pool_b, request_b));
    let (first, created) = left.unwrap();
    let (replay, created_again) = right.unwrap();
    assert_ne!(created, created_again);
    assert_eq!(first.id, replay.id);
    let (third, third_created) = prepare(&pool, request).await.unwrap();
    assert!(!third_created);
    assert_eq!(first.id, third.id);
    let receipts: i64 = sqlx::query_scalar("SELECT count(*) FROM governance_events WHERE company_id=$1 AND action='authored_bead_outbox_prepared'")
        .bind(company_id).fetch_one(&pool).await.unwrap();
    let events: i64 =
        sqlx::query_scalar("SELECT count(*) FROM company_bead_outbox_events WHERE operation_id=$1")
            .bind(first.id)
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(receipts, 1);
    assert_eq!(events, 1);
}

#[sqlx::test(migrations = "./migrations")]
async fn direct_outbox_insert_cannot_fabricate_applied_evidence(pool: PgPool) {
    let (company_id, task_id) = seed(&pool, "bead-outbox-direct-applied").await;
    link_bead_to_task(
        &pool,
        company_id,
        "hsm-outbox-direct-applied",
        task_id,
        "test",
        "owner",
    )
    .await
    .unwrap();
    let (prepared, _) = prepare(
        &pool,
        PrepareRequest {
            company_id,
            bead_id: "hsm-outbox-direct-applied",
            task_id,
            run_id: None,
            operation: Operation::Claim,
            idempotency_key: "claim-direct-applied-source",
            actor: "owner",
        },
    )
    .await
    .unwrap();

    let fabricated = sqlx::query(
        r#"INSERT INTO company_bead_outbox_operations(
               company_id,bead_id,task_id,operation,idempotency_key,
               request_hash,status,receipt_id,created_by,
               external_observation,resolution_hash
           )
           VALUES($1,$2,$3,'claim','claim-direct-applied-fabricated',
                  $4,'applied',$5,'attacker',
                  '{"classification":"applied","external_status":"in_progress"}',
                  $6)"#,
    )
    .bind(company_id)
    .bind("hsm-outbox-direct-applied")
    .bind(task_id)
    .bind("f".repeat(64))
    .bind(prepared.receipt_id)
    .bind("a".repeat(64))
    .execute(&pool)
    .await
    .expect_err("database boundary must refuse a pre-settled operation insert");
    assert!(
        fabricated
            .to_string()
            .contains("must start prepared without resolution evidence")
    );
    sqlx::query("UPDATE company_bead_outbox_operations SET status='executing' WHERE id=$1")
        .bind(prepared.id)
        .execute(&pool)
        .await
        .unwrap();
    let fabricated_transition = sqlx::query(
        r#"UPDATE company_bead_outbox_operations
           SET status='applied',
               external_observation=jsonb_build_object(
                   'schema','company_os.bead_outbox_observation.v1',
                   'classification','applied','external_status','in_progress'
               ),
               resolution_hash=repeat('a',64)
           WHERE id=$1"#,
    )
    .bind(prepared.id)
    .execute(&pool)
    .await
    .expect_err("database boundary must refuse settlement without an execution result");
    assert!(
        fabricated_transition
            .to_string()
            .contains("requires an exact immutable execution result")
    );
    let count: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM company_bead_outbox_operations WHERE company_id=$1",
    )
    .bind(company_id)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(count, 1, "only the canonical prepared operation survives");
}
