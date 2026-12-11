use super::*;
use crate::company_os::{
    bead_correlation::stamp_completion,
    bead_outbox::{begin_execution, settle_execution, ExecutionObservation},
    flywheel_outcome_lineage::bind_authoritative_run_tx,
};

pub(super) async fn stage_close_pending(
    pool: &PgPool,
    fixture: &Fixture,
    slug: &str,
) -> (Uuid, String) {
    let bead_id = format!("{slug}-bead");
    let mut tx = pool.begin().await.unwrap();
    sqlx::query("SELECT id FROM tasks WHERE company_id=$1 AND id=$2 FOR UPDATE")
        .bind(fixture.company_id)
        .bind(fixture.work_id)
        .fetch_one(&mut *tx)
        .await
        .unwrap();
    let run_id: Uuid = sqlx::query_scalar(
        "INSERT INTO agent_runs(company_id,task_id,status,external_system) VALUES($1,$2,'settlement_pending','hsm') RETURNING id",
    )
    .bind(fixture.company_id)
    .bind(fixture.work_id)
    .fetch_one(&mut *tx)
    .await
    .unwrap();
    bind_authoritative_run_tx(&mut tx, fixture.company_id, fixture.work_id, run_id)
        .await
        .unwrap();
    tx.commit().await.unwrap();
    stamp_completion(pool, fixture.company_id, &bead_id, run_id, "control-worker")
        .await
        .unwrap();
    sqlx::query(
        r#"INSERT INTO task_run_snapshots(
               task_id,company_id,run_status,finished_at,run_id
           ) VALUES($1,$2,'settlement_pending',NULL,$3)"#,
    )
    .bind(fixture.work_id)
    .bind(fixture.company_id)
    .bind(run_id)
    .execute(pool)
    .await
    .unwrap();
    sqlx::query(
        "UPDATE tasks SET state='close_pending',terminal_run_id=$2 WHERE company_id=$1 AND id=$3",
    )
    .bind(fixture.company_id)
    .bind(run_id)
    .bind(fixture.work_id)
    .execute(pool)
    .await
    .unwrap();
    (run_id, bead_id)
}

#[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
async fn complete_settlement_prepares_close_and_terminalizes_only_after_trusted_observation(
    pool: PgPool,
) {
    let slug = "control-v2-settle";
    let fixture = seed_claimable_work(&pool, slug).await;
    let (run_id, bead_id) = stage_close_pending(&pool, &fixture, slug).await;

    let (query_status, query_body) =
        get_context(state(&pool), &fixture, Some(&fixture.token)).await;
    assert_eq!(query_status, StatusCode::OK, "{query_body}");
    let query: QueryResultEnvelope = serde_json::from_value(query_body).unwrap();
    let ControlQueryResult::OperatingContext(context) = &query.result else {
        panic!("expected operating context")
    };
    assert_eq!(context.lifecycle, WorkLifecycleState::ClosePending);
    assert_eq!(
        context.external_transition,
        ExternalTransitionState::ClosePending
    );
    let offer = query
        .allowed_action_offers
        .into_iter()
        .find(|offer| offer.binding.operation == ControlOperation::SettleWork)
        .expect("close-ready work exposes a complete settlement offer");
    assert_eq!(offer.binding.run_id, Some(run_id));
    assert_eq!(offer.input, ActionInputContract::Settlement);

    let command = CommandEnvelope {
        schema: CONTROL_PROTOCOL_SCHEMA.into(),
        command_id: Uuid::new_v4(),
        company_id: fixture.company_id,
        work_id: fixture.work_id,
        run_id: Some(run_id),
        idempotency_key: "control-v2-complete".into(),
        offer_token: offer.offer_token,
        command: ControlCommand::SettleWork {
            requested: SettlementRequest::Complete,
            evidence_refs: vec!["receipt:server-attested-completion".into()],
        },
    };
    let command_body = serde_json::to_value(&command).unwrap();
    let (status, body) = request_json(
        state(&pool),
        COMPANY_CONTROL_V2_COMMAND_PATH,
        command_body.clone(),
        Some(&fixture.token),
    )
    .await;
    assert_eq!(status, StatusCode::ACCEPTED, "{body}");
    let result: CommandResult = serde_json::from_value(body.clone()).unwrap();
    result.validate().unwrap();
    assert_eq!(result.status, CommandStatus::Pending);
    assert_eq!(result.effect, EffectState::Pending);
    assert_eq!(result.lifecycle, WorkLifecycleState::ClosePending);
    assert_eq!(
        result.external_transition,
        ExternalTransitionState::ClosePending
    );
    let operation_id = result.operation_id.expect("close intent has an operation");

    let task_before: String = sqlx::query_scalar("SELECT state FROM tasks WHERE id=$1")
        .bind(fixture.work_id)
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(task_before, "close_pending");
    let operation: (String, String, String, Option<Uuid>) = sqlx::query_as(
        "SELECT operation,status,bead_id,run_id FROM company_bead_outbox_operations WHERE id=$1",
    )
    .bind(operation_id)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(operation.0, "close");
    assert_eq!(operation.1, "prepared");
    assert_eq!(operation.2, bead_id);
    assert_eq!(operation.3, Some(run_id));

    let (replay_status, replay_body) = request_json(
        state(&pool),
        COMPANY_CONTROL_V2_COMMAND_PATH,
        command_body,
        Some(&fixture.token),
    )
    .await;
    assert_eq!(replay_status, StatusCode::ACCEPTED);
    assert_eq!(replay_body, body);

    begin_execution(
        &pool,
        fixture.company_id,
        operation_id,
        "control-v2-complete-execution",
        "trusted-beads-executor",
        "v1",
    )
    .await
    .unwrap();
    settle_execution(
        &pool,
        fixture.company_id,
        operation_id,
        ExecutionObservation {
            classification: "applied".into(),
            external_status: Some("closed".into()),
            exit_code: Some(0),
            result_digest: Some("b".repeat(64)),
            gate_evidence_digest: Some("c".repeat(64)),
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
    let ControlQueryResult::OperationStatus(operation_status) = status_result.result else {
        panic!("expected operation status")
    };
    assert_eq!(operation_status.effect, EffectState::Applied);
    assert_eq!(operation_status.lifecycle, WorkLifecycleState::Completed);
    assert_eq!(
        operation_status.external_transition,
        ExternalTransitionState::Settled
    );
    let task_after: String = sqlx::query_scalar("SELECT state FROM tasks WHERE id=$1")
        .bind(fixture.work_id)
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(task_after, "done");
}
