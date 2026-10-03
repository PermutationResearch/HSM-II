use super::*;

#[sqlx::test(migrations = "./migrations")]
async fn terminal_outbox_projection_is_immutable_and_company_cascade_survives(pool: PgPool) {
    let (company_id, task_id) = seed(&pool, "terminal-outbox-cascade").await;
    let bead_id = "hsm-terminal-outbox-cascade";
    link_bead_to_task(&pool, company_id, bead_id, task_id, "test", "owner")
        .await
        .unwrap();
    let (operation, _) = prepare(
        &pool,
        PrepareRequest {
            company_id,
            bead_id,
            task_id,
            run_id: None,
            operation: Operation::Claim,
            idempotency_key: "terminal-outbox-cascade",
            actor: "owner",
        },
    )
    .await
    .unwrap();
    let (attempt, _) = begin_execution(
        &pool,
        company_id,
        operation.id,
        "terminal-outbox-cascade-attempt",
        "console",
        "v1",
    )
    .await
    .unwrap();
    let (settled, _) = settle_execution(
        &pool,
        company_id,
        operation.id,
        ExecutionObservation {
            classification: "applied".into(),
            external_status: Some("in_progress".into()),
            exit_code: Some(0),
            result_digest: Some("d".repeat(64)),
            gate_evidence_digest: None,
        },
    )
    .await
    .unwrap();
    assert_eq!(settled.status, "applied");

    for mutation in [
        "UPDATE company_bead_outbox_operations SET status='refused' WHERE id=$1",
        "UPDATE company_bead_outbox_operations SET external_observation='{}' WHERE id=$1",
        "UPDATE company_bead_outbox_operations SET resolution_hash=repeat('e',64) WHERE id=$1",
    ] {
        assert!(
            sqlx::query(mutation)
                .bind(operation.id)
                .execute(&pool)
                .await
                .is_err()
        );
    }

    let event_id: Uuid = sqlx::query_scalar(
        "SELECT id FROM company_bead_outbox_events WHERE operation_id=$1 AND kind='applied'",
    )
    .bind(operation.id)
    .fetch_one(&pool)
    .await
    .unwrap();
    let result_id: Uuid = sqlx::query_scalar(
        "SELECT id FROM company_bead_outbox_attempt_results WHERE attempt_id=$1",
    )
    .bind(attempt.id)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert!(
        sqlx::query("DELETE FROM company_bead_outbox_events WHERE id=$1")
            .bind(event_id)
            .execute(&pool)
            .await
            .is_err()
    );
    assert!(
        sqlx::query("DELETE FROM company_bead_outbox_attempt_results WHERE id=$1")
            .bind(result_id)
            .execute(&pool)
            .await
            .is_err()
    );
    assert!(
        sqlx::query("DELETE FROM company_bead_outbox_attempts WHERE id=$1")
            .bind(attempt.id)
            .execute(&pool)
            .await
            .is_err()
    );
    assert!(
        sqlx::query("DELETE FROM company_bead_outbox_operations WHERE id=$1")
            .bind(operation.id)
            .execute(&pool)
            .await
            .is_err()
    );

    sqlx::query("DELETE FROM companies WHERE id=$1")
        .bind(company_id)
        .execute(&pool)
        .await
        .expect("company cascade must delete operation, event, attempt, and result");
}
