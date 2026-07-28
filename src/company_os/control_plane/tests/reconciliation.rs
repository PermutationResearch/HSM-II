use super::*;
use crate::company_os::bead_outbox::{begin_execution, settle_execution, ExecutionObservation};

#[sqlx::test(migrations = "./migrations")]
async fn ambiguous_external_operation_requires_server_observed_reconciliation(pool: PgPool) {
    let fixture = seed_claimable_work(&pool, "control-v2-reconcile").await;
    let (context_status, context_body) =
        get_context(state(&pool), &fixture, Some(&fixture.token)).await;
    assert_eq!(context_status, StatusCode::OK, "{context_body}");
    let context: QueryResultEnvelope = serde_json::from_value(context_body).unwrap();
    let claim_offer = context.allowed_action_offers.into_iter().next().unwrap();
    let claim = CommandEnvelope {
        schema: CONTROL_PROTOCOL_SCHEMA.into(),
        command_id: Uuid::new_v4(),
        company_id: fixture.company_id,
        work_id: fixture.work_id,
        run_id: None,
        idempotency_key: "control-v2-reconcile-claim".into(),
        offer_token: claim_offer.offer_token,
        command: ControlCommand::ClaimWork,
    };
    let (claim_status, claim_body) = request_json(
        state(&pool),
        COMPANY_CONTROL_V2_COMMAND_PATH,
        serde_json::to_value(claim).unwrap(),
        Some(&fixture.token),
    )
    .await;
    assert_eq!(claim_status, StatusCode::ACCEPTED, "{claim_body}");
    let claim_result: CommandResult = serde_json::from_value(claim_body).unwrap();
    let operation_id = claim_result.operation_id.unwrap();

    begin_execution(
        &pool,
        fixture.company_id,
        operation_id,
        "control-v2-reconcile-attempt",
        "test-beads-executor",
        "v1",
    )
    .await
    .unwrap();
    settle_execution(
        &pool,
        fixture.company_id,
        operation_id,
        ExecutionObservation {
            classification: "ambiguous".into(),
            external_status: Some("unknown".into()),
            exit_code: None,
            result_digest: Some("b".repeat(64)),
            gate_evidence_digest: None,
        },
    )
    .await
    .unwrap();

    let status_query = QueryEnvelope {
        schema: CONTROL_PROTOCOL_SCHEMA.into(),
        request_id: Uuid::new_v4(),
        company_id: fixture.company_id,
        query: ControlQuery::GetOperationStatus { operation_id },
    };
    let (status_code, status_body) = request_json(
        state(&pool),
        COMPANY_CONTROL_V2_QUERY_PATH,
        serde_json::to_value(status_query).unwrap(),
        Some(&fixture.token),
    )
    .await;
    assert_eq!(status_code, StatusCode::OK, "{status_body}");
    let status_result: QueryResultEnvelope = serde_json::from_value(status_body).unwrap();
    status_result.validate().unwrap();
    let reconciliation_offer = status_result
        .allowed_action_offers
        .into_iter()
        .next()
        .expect("an already ambiguous operation must expose reconciliation");
    assert_eq!(
        reconciliation_offer.binding.operation,
        ControlOperation::RecoverOrReconcile
    );
    assert_eq!(
        reconciliation_offer.binding.operation_id,
        Some(operation_id)
    );
    assert_eq!(
        reconciliation_offer.input,
        ActionInputContract::Reconciliation
    );

    let command = CommandEnvelope {
        schema: CONTROL_PROTOCOL_SCHEMA.into(),
        command_id: Uuid::new_v4(),
        company_id: fixture.company_id,
        work_id: fixture.work_id,
        run_id: None,
        idempotency_key: "control-v2-reconcile-request".into(),
        offer_token: reconciliation_offer.offer_token,
        command: ControlCommand::RecoverOrReconcile { operation_id },
    };
    let mut wrong_operation = command.clone();
    wrong_operation.command_id = Uuid::new_v4();
    wrong_operation.idempotency_key = "control-v2-reconcile-wrong-operation".into();
    wrong_operation.command = ControlCommand::RecoverOrReconcile {
        operation_id: Uuid::new_v4(),
    };
    let (wrong_status, _) = request_json(
        state(&pool),
        COMPANY_CONTROL_V2_COMMAND_PATH,
        serde_json::to_value(wrong_operation).unwrap(),
        Some(&fixture.token),
    )
    .await;
    assert_eq!(wrong_status, StatusCode::FORBIDDEN);

    let command_json = serde_json::to_value(&command).unwrap();
    let (first_status, first_body) = request_json(
        state(&pool),
        COMPANY_CONTROL_V2_COMMAND_PATH,
        command_json.clone(),
        Some(&fixture.token),
    )
    .await;
    assert_eq!(first_status, StatusCode::OK, "{first_body}");
    let result: CommandResult = serde_json::from_value(first_body.clone()).unwrap();
    result.validate().unwrap();
    assert_eq!(result.status, CommandStatus::ReconciliationRequired);
    assert_eq!(result.effect, EffectState::ReconciliationRequired);
    assert_eq!(result.operation_id, Some(operation_id));
    assert!(result.receipt_id.is_some());

    let (replay_status, replay_body) = request_json(
        state(&pool),
        COMPANY_CONTROL_V2_COMMAND_PATH,
        command_json,
        Some(&fixture.token),
    )
    .await;
    assert_eq!(replay_status, StatusCode::OK, "{replay_body}");
    assert_eq!(replay_body, first_body);

    let (operation_status, classification, request_receipts): (String, String, i64) =
        sqlx::query_as(
            r#"SELECT operation.status,
                      operation.external_observation->>'classification',
                      (SELECT count(*) FROM governance_events event
                       WHERE event.company_id=operation.company_id
                         AND event.action='control_reconciliation_requested'
                         AND event.subject_id=operation.id::text)
               FROM company_bead_outbox_operations operation
               WHERE operation.company_id=$1 AND operation.id=$2"#,
        )
        .bind(fixture.company_id)
        .bind(operation_id)
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(operation_status, "reconciliation_required");
    assert_eq!(classification, "ambiguous");
    assert_eq!(
        request_receipts, 1,
        "exact replay must not duplicate receipts"
    );
}
