use super::*;
use crate::company_os::bead_outbox::{ExecutionObservation, begin_execution, settle_execution};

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

/// An operation that stopped being ambiguous between offer and command must be
/// refused, with no reconciliation receipt written.
///
/// Bead `hsm-verified-local-identity-ledger-convergence-tbh.2` requires that
/// "ambiguous or unavailable external state produces reconciliation-required
/// evidence". The converse is what makes that evidence worth anything: state
/// that is NO LONGER ambiguous must not produce it. Otherwise a caller holding
/// a still-valid offer manufactures a `control_reconciliation_requested`
/// receipt against an operation that already settled.
///
/// # `operation_not_ambiguous` is unreachable, and this test is why
///
/// `reconcile.rs` re-checks `target.status != "reconciliation_required"` and
/// denies with `operation_not_ambiguous`. That branch cannot fire. The offer
/// binds an `AuthorityVersionVector`, whose `external_work_ledger` entry is
/// `digest(&external)` over `external_links_tx` — a query that selects the
/// operation's own `status`, `external_observation` and `resolution_hash`
/// (`control_plane/projection.rs:519`). So any transition out of
/// `reconciliation_required` necessarily changes that digest, and the
/// `stale_authority_version` check sitting ABOVE it always wins.
///
/// I originally wrote this test asserting `operation_not_ambiguous` and it
/// failed with `stale_authority_version` (409, not 200) — which is the proof,
/// not a mishap. The test therefore asserts the guard that actually protects
/// the invariant. The ambiguity re-check is defensive code that reads like a
/// second layer and is not one; the property rests entirely on version
/// binding.
#[sqlx::test(migrations = "./migrations")]
async fn an_operation_that_settled_after_its_offer_cannot_be_reconciled(pool: PgPool) {
    let fixture = seed_claimable_work(&pool, "control-v2-reconcile-settled").await;
    let (_, context_body) = get_context(state(&pool), &fixture, Some(&fixture.token)).await;
    let context: QueryResultEnvelope = serde_json::from_value(context_body).unwrap();
    let claim_offer = context.allowed_action_offers.into_iter().next().unwrap();
    let claim = CommandEnvelope {
        schema: CONTROL_PROTOCOL_SCHEMA.into(),
        command_id: Uuid::new_v4(),
        company_id: fixture.company_id,
        work_id: fixture.work_id,
        run_id: None,
        idempotency_key: "control-v2-reconcile-settled-claim".into(),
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
        "control-v2-reconcile-settled-attempt",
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
            result_digest: Some("c".repeat(64)),
            gate_evidence_digest: None,
        },
    )
    .await
    .unwrap();

    // Mint the offer while the operation is still ambiguous.
    let status_query = QueryEnvelope {
        schema: CONTROL_PROTOCOL_SCHEMA.into(),
        request_id: Uuid::new_v4(),
        company_id: fixture.company_id,
        query: ControlQuery::GetOperationStatus { operation_id },
    };
    let (_, status_body) = request_json(
        state(&pool),
        COMPANY_CONTROL_V2_QUERY_PATH,
        serde_json::to_value(status_query).unwrap(),
        Some(&fixture.token),
    )
    .await;
    let status_result: QueryResultEnvelope = serde_json::from_value(status_body).unwrap();
    let reconciliation_offer = status_result
        .allowed_action_offers
        .into_iter()
        .next()
        .expect("an ambiguous operation must expose reconciliation");

    // Concurrent settlement: the operation stops being ambiguous while the
    // caller still holds a valid, unexpired, version-current offer.
    sqlx::query(
        "UPDATE company_bead_outbox_operations SET status='applied'
         WHERE company_id=$1 AND id=$2",
    )
    .bind(fixture.company_id)
    .bind(operation_id)
    .execute(&pool)
    .await
    .unwrap();

    let command = CommandEnvelope {
        schema: CONTROL_PROTOCOL_SCHEMA.into(),
        command_id: Uuid::new_v4(),
        company_id: fixture.company_id,
        work_id: fixture.work_id,
        run_id: None,
        idempotency_key: "control-v2-reconcile-settled-request".into(),
        offer_token: reconciliation_offer.offer_token,
        command: ControlCommand::RecoverOrReconcile { operation_id },
    };
    let (denied_status, denied_body) = request_json(
        state(&pool),
        COMPANY_CONTROL_V2_COMMAND_PATH,
        serde_json::to_value(command).unwrap(),
        Some(&fixture.token),
    )
    .await;
    // 409, not 200: the version guard rejects at the transport layer rather
    // than returning a denial envelope.
    assert_eq!(denied_status, StatusCode::CONFLICT, "{denied_body}");
    assert_eq!(
        denied_body["reason"]["code"], "stale_authority_version",
        "settling the operation moves the external_work_ledger digest, so this \
         is the guard that fires — see the doc comment on why \
         operation_not_ambiguous cannot"
    );
    assert_eq!(denied_body["status"], "denied");
    assert_eq!(denied_body["effect"], "no_effect");

    // The load-bearing assertion: a denial writes no reconciliation evidence.
    let receipts: i64 = sqlx::query_scalar(
        r#"SELECT count(*) FROM governance_events
           WHERE company_id=$1 AND action='control_reconciliation_requested'
             AND subject_id=$2"#,
    )
    .bind(fixture.company_id)
    .bind(operation_id.to_string())
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(
        receipts, 0,
        "a settled operation must not acquire reconciliation evidence"
    );
}
