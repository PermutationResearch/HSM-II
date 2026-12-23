use super::*;
use crate::company_os::{
    bead_outbox::{begin_execution, settle_execution, ExecutionObservation},
    flywheel_calibration, flywheel_selector,
    work_package_governance::{PRINCIPAL_TOKEN_HEADER, SCOPE_TASKS, SCOPE_VALIDATION},
};

async fn record_selection(pool: &PgPool, runtime: &PgPool, fixture: &Fixture) -> Uuid {
    sqlx::query(
        r#"WITH grantor AS (
               SELECT company_agent_seed_owner($1,'control-owner') AS id
           )
           INSERT INTO company_delegations(
               company_id,grantor,grantee,action_scope,expires_at,
               grantor_kind,grantor_id,grantee_kind,grantee_id
           ) SELECT $1,'control-owner',worker.name,authorized.scope,now()+interval '1 hour',
                    'company_agent',grantor.id,'company_agent',worker.id
               FROM grantor,company_agents worker,(VALUES ($2::text),($3::text)) authorized(scope)
              WHERE worker.company_id=$1 AND worker.name='control-worker'"#,
    )
    .bind(fixture.company_id)
    .bind(SCOPE_VALIDATION)
    .bind(SCOPE_TASKS)
    .execute(pool)
    .await
    .unwrap();

    let response = flywheel_selector::router()
        .with_state(state(runtime))
        .oneshot(
            Request::builder()
                .method(Method::POST)
                .uri(format!(
                    "/api/company/companies/{}/flywheel/selection-decisions",
                    fixture.company_id
                ))
                .header("content-type", "application/json")
                .header(PRINCIPAL_TOKEN_HEADER, fixture.token.as_str())
                .body(Body::from(
                    json!({"task_id": fixture.work_id, "idempotency_key": "control-v2-selection"})
                        .to_string(),
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    let status = response.status();
    let selection: Value =
        serde_json::from_slice(&to_bytes(response.into_body(), 1024 * 1024).await.unwrap())
            .unwrap();
    assert_eq!(status, StatusCode::OK, "selection: {selection}");
    assert_eq!(
        selection["recommendation"]["task_id"],
        json!(fixture.work_id)
    );
    assert_eq!(selection["recommendation"]["agent_ref"], "control-worker");
    serde_json::from_value(selection["decision_id"].clone()).unwrap()
}

async fn control_operation(
    pool: &PgPool,
    fixture: &Fixture,
    operation: ControlOperation,
    command: Value,
    key: &str,
) -> Uuid {
    let (status, body) = get_context(state(pool), fixture, Some(&fixture.token)).await;
    assert_eq!(status, StatusCode::OK, "operating context: {body}");
    let query: QueryResultEnvelope = serde_json::from_value(body).unwrap();
    let offer = query
        .allowed_action_offers
        .into_iter()
        .find(|offer| offer.binding.operation == operation)
        .expect("expected a live server offer");
    let envelope = json!({
        "schema": CONTROL_PROTOCOL_SCHEMA,
        "command_id": Uuid::new_v4(),
        "company_id": fixture.company_id,
        "work_id": fixture.work_id,
        "run_id": offer.binding.run_id,
        "idempotency_key": key,
        "offer_token": offer.offer_token,
        "command": command,
    });
    let (status, body) = request_json(
        state(pool),
        COMPANY_CONTROL_V2_COMMAND_PATH,
        envelope.clone(),
        Some(&fixture.token),
    )
    .await;
    assert_eq!(status, StatusCode::ACCEPTED, "command: {body}");
    let replay = request_json(
        state(pool),
        COMPANY_CONTROL_V2_COMMAND_PATH,
        envelope,
        Some(&fixture.token),
    )
    .await;
    assert_eq!(replay, (status, body.clone()), "exact command replay");
    let result: CommandResult = serde_json::from_value(body).unwrap();
    assert_eq!(result.effect, EffectState::Pending);
    result.operation_id.expect("expected a prepared operation")
}

async fn observe_applied(
    pool: &PgPool,
    fixture: &Fixture,
    operation_id: Uuid,
    external_status: &str,
) {
    begin_execution(
        pool,
        fixture.company_id,
        operation_id,
        &format!("guided-{external_status}"),
        "trusted-beads-executor",
        "v1",
    )
    .await
    .unwrap();
    let (settled, recorded) = settle_execution(
        pool,
        fixture.company_id,
        operation_id,
        ExecutionObservation {
            classification: "applied".into(),
            external_status: Some(external_status.into()),
            exit_code: Some(0),
            result_digest: Some("a".repeat(64)),
            gate_evidence_digest: Some("b".repeat(64)),
        },
    )
    .await
    .unwrap();
    assert!(recorded);
    assert_eq!(settled.status, "applied");
}

#[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
async fn guided_control_claim_outcome_is_attributed_to_selection_in_calibration(pool: PgPool) {
    let slug = "control-v2-guided-calibration";
    let fixture = seed_claimable_work(&pool, slug).await;
    let runtime = sqlx::postgres::PgPoolOptions::new()
        .after_connect(|connection, _| {
            Box::pin(async move {
                sqlx::query("SET ROLE hsm_company_runtime")
                    .execute(connection)
                    .await?;
                Ok(())
            })
        })
        .connect_with(pool.connect_options().as_ref().clone())
        .await
        .unwrap();
    let selection_id = record_selection(&pool, &runtime, &fixture).await;
    let claim_id = control_operation(
        &runtime,
        &fixture,
        ControlOperation::ClaimWork,
        json!({"operation": "claim_work", "selection_decision_id": selection_id}),
        "control-v2-guided-claim",
    )
    .await;
    observe_applied(&pool, &fixture, claim_id, "in_progress").await;

    // The synthetic worker result uses the same authoritative run binding as
    // live dispatch. The close and observed effect follow the normal paths.
    let (run_id, _) = super::settlement::stage_close_pending(&pool, &fixture, slug).await;
    let close_id = control_operation(
        &runtime,
        &fixture,
        ControlOperation::SettleWork,
        json!({"operation": "settle_work", "requested": "complete", "evidence_refs": ["receipt:server-attested-completion"]}),
        "control-v2-guided-close",
    )
    .await;
    observe_applied(&pool, &fixture, close_id, "closed").await;

    let (exploration_id, applied_claim, bound_run, terminal_receipt, linked_close): (
        Uuid,
        Option<Uuid>,
        Option<Uuid>,
        Option<Uuid>,
        Option<Uuid>,
    ) = sqlx::query_as(
        r#"SELECT decision.id,outcome.claim_operation_id,outcome.run_id,
                  outcome.terminal_receipt_id,settlement.close_operation_id
             FROM company_flywheel_exploration_decisions decision
             JOIN company_flywheel_exploration_outcomes($1,clock_timestamp()) outcome
               ON outcome.exploration_decision_id=decision.id
             LEFT JOIN company_flywheel_outcome_settlements settlement
               ON settlement.company_id=decision.company_id
              AND settlement.terminal_receipt_id=outcome.terminal_receipt_id
            WHERE decision.company_id=$1 AND decision.selection_decision_id=$2"#,
    )
    .bind(fixture.company_id)
    .bind(selection_id)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(applied_claim, Some(claim_id));
    assert_eq!(bound_run, Some(run_id));
    assert!(terminal_receipt.is_some());
    assert_eq!(linked_close, Some(close_id));

    let response = flywheel_calibration::router()
        .with_state(state(&runtime))
        .oneshot(
            Request::builder()
                .uri(format!(
                    "/api/company/companies/{}/flywheel/calibration-report",
                    fixture.company_id
                ))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    let status = response.status();
    let report: Value =
        serde_json::from_slice(&to_bytes(response.into_body(), 1024 * 1024).await.unwrap())
            .unwrap();
    assert_eq!(status, StatusCode::OK, "calibration report: {report}");
    let points = report["points"].as_array().unwrap();
    assert_eq!(points.len(), 1);
    let point = &points[0];
    assert_eq!(point["selectionDecisionId"], json!(selection_id));
    assert_eq!(point["decisionId"], json!(exploration_id));
    assert_eq!(point["taskId"], json!(fixture.work_id));
    assert_eq!(point["outcomeReason"], "definitive_terminal_settlement");
    assert_eq!(point["outcomeScore"], 1.0);
    assert_eq!(point["scorable"], true);
    assert_eq!(point["censored"], false);
    assert_eq!(report["summary"]["observedOutcomes"], 1);
    assert_eq!(report["changesSelectorScore"], false);
    runtime.close().await;
}
