use super::*;
use axum::{
    body::{to_bytes, Body},
    http::{Method, Request},
};
use company_os_api::control_plane::{ExternalTransitionState, WorkLifecycleState};
use sqlx::PgPool;
use std::path::PathBuf;
use tower::ServiceExt;

struct Fixture {
    company_id: Uuid,
    work_id: Uuid,
    token: String,
}

async fn seed_claimable_work(pool: &PgPool, slug: &str) -> Fixture {
    use crate::company_os::bead_correlation::link_bead_to_task;
    use crate::company_os::work_package_governance::hash_principal_token;

    let company_id: Uuid =
        sqlx::query_scalar("INSERT INTO companies(slug,display_name) VALUES($1,$2) RETURNING id")
            .bind(slug)
            .bind(slug)
            .fetch_one(pool)
            .await
            .unwrap();
    sqlx::query(
        "INSERT INTO company_autonomy_policies(company_id,max_concurrent_runs,daily_budget_usd) VALUES($1,2,10)",
    )
    .bind(company_id)
    .execute(pool)
    .await
    .unwrap();
    let agent_id: Uuid = sqlx::query_scalar(
        "INSERT INTO company_agents(company_id,name,status,budget_monthly_cents) VALUES($1,'control-worker','active',1000) RETURNING id",
    )
    .bind(company_id)
    .fetch_one(pool)
    .await
    .unwrap();
    let token = format!("hsmp_{slug}_control_worker");
    sqlx::query(
        "INSERT INTO company_principal_tokens(company_id,principal,token_hash,created_by,principal_kind,principal_id) VALUES($1,'control-worker',$2,'test','company_agent',$3)",
    )
    .bind(company_id)
    .bind(hash_principal_token(&token))
    .bind(agent_id)
    .execute(pool)
    .await
    .unwrap();
    let work_id: Uuid = sqlx::query_scalar(
        "INSERT INTO tasks(company_id,title,specification,state,display_number,owner_persona) VALUES($1,'Bind control v2','Use the canonical claim service','open',1,'control-worker') RETURNING id",
    )
    .bind(company_id)
    .fetch_one(pool)
    .await
    .unwrap();
    let bead_id = format!("{slug}-bead");
    link_bead_to_task(
        pool,
        company_id,
        &bead_id,
        work_id,
        "test",
        "control-worker",
    )
    .await
    .unwrap();
    let receipt_id: Uuid = sqlx::query_scalar(
        r#"INSERT INTO governance_events(
               company_id,actor,action,subject_type,subject_id,payload,origin
           ) VALUES($1,'control-worker','authored_flywheel_bead_evidence_recorded',
                    'bead',$2,'{}','system') RETURNING id"#,
    )
    .bind(company_id)
    .bind(&bead_id)
    .fetch_one(pool)
    .await
    .unwrap();
    sqlx::query(
        r#"INSERT INTO company_flywheel_bead_evidence(
               company_id,bead_id,task_id,snapshot_digest,captured_at,expires_at,
               gate_summary,capacity_summary,source_revision,recorded_by,receipt_id
           ) VALUES($1,$2,$3,$4,now(),now()+interval '1 hour',
                    '{"all_required_passed":true,"critical":0}',
                    '{"agents":1}','test:control-v2','control-worker',$5)"#,
    )
    .bind(company_id)
    .bind(&bead_id)
    .bind(work_id)
    .bind("a".repeat(64))
    .bind(receipt_id)
    .execute(pool)
    .await
    .unwrap();
    Fixture {
        company_id,
        work_id,
        token,
    }
}

fn state(pool: &PgPool) -> ConsoleState {
    ConsoleState::new(
        PathBuf::from("/tmp/hsm-control-v2-tests"),
        Some(pool.clone()),
    )
}

async fn request_json(
    state: ConsoleState,
    path: &str,
    body: Value,
    token: Option<&str>,
) -> (StatusCode, Value) {
    let mut request = Request::builder()
        .method(Method::POST)
        .uri(path)
        .header("content-type", "application/json");
    if let Some(token) = token {
        request = request.header(
            crate::company_os::work_package_governance::PRINCIPAL_TOKEN_HEADER,
            token,
        );
    }
    let response = router()
        .with_state(state)
        .oneshot(
            request
                .body(Body::from(serde_json::to_vec(&body).unwrap()))
                .unwrap(),
        )
        .await
        .unwrap();
    let status = response.status();
    let body = to_bytes(response.into_body(), 1024 * 1024).await.unwrap();
    (status, serde_json::from_slice(&body).unwrap())
}

async fn get_context(
    state: ConsoleState,
    fixture: &Fixture,
    token: Option<&str>,
) -> (StatusCode, Value) {
    request_json(
        state,
        COMPANY_CONTROL_V2_QUERY_PATH,
        serde_json::to_value(QueryEnvelope {
            schema: CONTROL_PROTOCOL_SCHEMA.into(),
            request_id: Uuid::new_v4(),
            company_id: fixture.company_id,
            query: ControlQuery::GetOperatingContext {
                work_id: fixture.work_id,
            },
        })
        .unwrap(),
        token,
    )
    .await
}

#[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
async fn operating_context_requires_principal_and_issues_effect_free_hashed_offer(pool: PgPool) {
    let fixture = seed_claimable_work(&pool, "control-v2-context").await;
    let (missing_status, _) = get_context(state(&pool), &fixture, None).await;
    assert_eq!(missing_status, StatusCode::UNAUTHORIZED);

    let foreign = seed_claimable_work(&pool, "control-v2-foreign").await;
    let (foreign_status, _) = get_context(state(&pool), &fixture, Some(&foreign.token)).await;
    assert_eq!(foreign_status, StatusCode::UNAUTHORIZED);

    let (status, body) = get_context(state(&pool), &fixture, Some(&fixture.token)).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let result: QueryResultEnvelope = serde_json::from_value(body).unwrap();
    result.validate().unwrap();
    let ControlQueryResult::OperatingContext(context) = &result.result else {
        panic!("expected operating context")
    };
    assert_eq!(context.work_id, fixture.work_id);
    assert_eq!(context.lifecycle, WorkLifecycleState::Available);
    assert_eq!(
        context.external_transition,
        ExternalTransitionState::LinkedAvailable
    );
    assert_eq!(result.allowed_action_offers.len(), 1);
    assert_eq!(result.versions.authorities.len(), 4);
    assert!(result
        .versions
        .authorities
        .iter()
        .any(|authority| authority.role == FieldAuthorityRole::ContextStore));
    assert!(context
        .authority_map
        .iter()
        .any(|authority| authority.role == FieldAuthorityRole::ContextStore));
    let offer = &result.allowed_action_offers[0];
    assert_eq!(offer.binding.company_id, fixture.company_id);
    assert_eq!(offer.binding.work_id, fixture.work_id);

    let outbox_count: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM company_bead_outbox_operations WHERE company_id=$1",
    )
    .bind(fixture.company_id)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(outbox_count, 0, "a query must not initiate an effect");
    let (stored_hash, contains_plaintext): (String, bool) = sqlx::query_as(
        r#"SELECT token_hash,position($2 in to_jsonb(offer)::text)>0
           FROM company_control_action_offers offer WHERE company_id=$1"#,
    )
    .bind(fixture.company_id)
    .bind(&offer.offer_token)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(stored_hash, token_hash(&offer.offer_token));
    assert!(
        !contains_plaintext,
        "plaintext offers must never enter Postgres"
    );

    let active_work_id: Uuid = sqlx::query_scalar(
        "INSERT INTO tasks(company_id,title,state,display_number,owner_persona) VALUES($1,'Active work','in_progress',2,'control-worker') RETURNING id",
    )
    .bind(fixture.company_id)
    .fetch_one(&pool)
    .await
    .unwrap();
    let active_run_id: Uuid = sqlx::query_scalar(
        "INSERT INTO agent_runs(company_id,task_id,status,external_system) VALUES($1,$2,'running','hsm') RETURNING id",
    )
    .bind(fixture.company_id)
    .bind(active_work_id)
    .fetch_one(&pool)
    .await
    .unwrap();
    sqlx::query(
        "INSERT INTO task_run_snapshots(task_id,company_id,run_id,run_status) VALUES($1,$2,$3,'running')",
    )
    .bind(active_work_id)
    .bind(fixture.company_id)
    .bind(active_run_id)
    .execute(&pool)
    .await
    .unwrap();
    let active_fixture = Fixture {
        company_id: fixture.company_id,
        work_id: active_work_id,
        token: fixture.token.clone(),
    };
    let (active_status, active_body) =
        get_context(state(&pool), &active_fixture, Some(&active_fixture.token)).await;
    assert_eq!(active_status, StatusCode::OK, "{active_body}");
    let active: QueryResultEnvelope = serde_json::from_value(active_body).unwrap();
    let ControlQueryResult::OperatingContext(active_context) = active.result else {
        panic!("expected active operating context")
    };
    assert_eq!(active_context.run_id, Some(active_run_id));
    assert_eq!(active_context.lifecycle, WorkLifecycleState::Active);
    assert_eq!(
        active_context.external_transition,
        ExternalTransitionState::NotLinked
    );

    sqlx::query(
        "INSERT INTO agent_runs(company_id,task_id,status,external_system) VALUES($1,$2,'waiting','hsm')",
    )
    .bind(fixture.company_id)
    .bind(active_work_id)
    .execute(&pool)
    .await
    .unwrap();
    let (ambiguous_status, ambiguous_body) =
        get_context(state(&pool), &active_fixture, Some(&active_fixture.token)).await;
    assert_eq!(ambiguous_status, StatusCode::OK, "{ambiguous_body}");
    let ambiguous: QueryResultEnvelope = serde_json::from_value(ambiguous_body).unwrap();
    let ControlQueryResult::OperatingContext(ambiguous_context) = ambiguous.result else {
        panic!("expected ambiguous operating context")
    };
    assert_eq!(ambiguous_context.run_id, None);
    assert_eq!(
        ambiguous_context.lifecycle,
        WorkLifecycleState::ReconciliationRequired
    );
    assert_eq!(
        ambiguous_context.external_transition,
        ExternalTransitionState::NotLinked,
        "internal run ambiguity must not fabricate external-ledger state"
    );
}

#[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
async fn unused_offer_allows_company_level_erasure(pool: PgPool) {
    let company_id: Uuid = sqlx::query_scalar(
        "INSERT INTO companies(slug,display_name) VALUES('control-v2-erasure','Control v2 erasure') RETURNING id",
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    let principal_id: Uuid = sqlx::query_scalar(
        "INSERT INTO company_agents(company_id,name,status) VALUES($1,'eraser','active') RETURNING id",
    )
    .bind(company_id)
    .fetch_one(&pool)
    .await
    .unwrap();
    let principal_token_id: Uuid = sqlx::query_scalar(
        "INSERT INTO company_principal_tokens(company_id,principal,token_hash,created_by,principal_kind,principal_id) VALUES($1,'eraser',$2,'test','company_agent',$3) RETURNING id",
    )
    .bind(company_id)
    .bind("c".repeat(64))
    .bind(principal_id)
    .fetch_one(&pool)
    .await
    .unwrap();
    let work_id: Uuid = sqlx::query_scalar(
        "INSERT INTO tasks(company_id,title,state,display_number) VALUES($1,'Disposable offer','open',1) RETURNING id",
    )
    .bind(company_id)
    .fetch_one(&pool)
    .await
    .unwrap();
    sqlx::query(
        r#"INSERT INTO company_control_action_offers(
               company_id,token_hash,principal_token_id,principal_id,principal_snapshot,
               work_id,operation,bead_id,terminal_generation,expected_versions,input_contract,
               issued_at,expires_at
           ) VALUES($1,$2,$3,$4,'eraser',$5,'claim_work','control-v2-erasure-bead',0,
                    '{"authorities":[],"evaluated_at":"2026-07-27T00:00:00Z"}',
                    '{"input_type":"no_input"}',now(),now()+interval '5 minutes')"#,
    )
    .bind(company_id)
    .bind("d".repeat(64))
    .bind(principal_token_id)
    .bind(principal_id)
    .bind(work_id)
    .execute(&pool)
    .await
    .unwrap();
    sqlx::query("DELETE FROM companies WHERE id=$1")
        .bind(company_id)
        .execute(&pool)
        .await
        .unwrap();
    let count: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM company_control_action_offers WHERE company_id=$1",
    )
    .bind(company_id)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(count, 0);
}

#[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
async fn claim_offer_prepares_one_effect_and_exact_replay_is_stable(pool: PgPool) {
    let fixture = seed_claimable_work(&pool, "control-v2-claim").await;
    let (query_status, query_body) =
        get_context(state(&pool), &fixture, Some(&fixture.token)).await;
    assert_eq!(query_status, StatusCode::OK, "{query_body}");
    let query: QueryResultEnvelope = serde_json::from_value(query_body).unwrap();
    let offer = query.allowed_action_offers.into_iter().next().unwrap();
    let command = CommandEnvelope {
        schema: CONTROL_PROTOCOL_SCHEMA.into(),
        command_id: Uuid::new_v4(),
        company_id: fixture.company_id,
        work_id: fixture.work_id,
        run_id: None,
        idempotency_key: "control-v2-claim-1".into(),
        offer_token: offer.offer_token,
        command: ControlCommand::ClaimWork {
            selection_decision_id: None,
        },
    };
    let command_json = serde_json::to_value(&command).unwrap();
    let first_state = state(&pool);
    let replay_state = state(&pool);
    let first_token = fixture.token.clone();
    let replay_token = fixture.token.clone();
    let (first_response, replay_response) = tokio::join!(
        request_json(
            first_state,
            COMPANY_CONTROL_V2_COMMAND_PATH,
            command_json.clone(),
            Some(&first_token),
        ),
        request_json(
            replay_state,
            COMPANY_CONTROL_V2_COMMAND_PATH,
            command_json.clone(),
            Some(&replay_token),
        ),
    );
    let (first_status, first_body) = first_response;
    assert_eq!(first_status, StatusCode::ACCEPTED, "{first_body}");
    let first: CommandResult = serde_json::from_value(first_body.clone()).unwrap();
    first.validate().unwrap();
    assert_eq!(first.status, CommandStatus::Pending);
    assert_eq!(first.effect, EffectState::Pending);
    assert_eq!(first.lifecycle, WorkLifecycleState::ClaimPending);
    assert_eq!(
        first.external_transition,
        ExternalTransitionState::ClaimPending
    );

    let operation_id = first.operation_id.expect("pending claim has an operation");
    let status_query = QueryEnvelope {
        schema: CONTROL_PROTOCOL_SCHEMA.into(),
        request_id: Uuid::new_v4(),
        company_id: fixture.company_id,
        query: ControlQuery::GetOperationStatus { operation_id },
    };
    let (missing_status_auth, _) = request_json(
        state(&pool),
        COMPANY_CONTROL_V2_QUERY_PATH,
        serde_json::to_value(&status_query).unwrap(),
        None,
    )
    .await;
    assert_eq!(missing_status_auth, StatusCode::UNAUTHORIZED);
    let (status_status, status_body) = request_json(
        state(&pool),
        COMPANY_CONTROL_V2_QUERY_PATH,
        serde_json::to_value(status_query).unwrap(),
        Some(&fixture.token),
    )
    .await;
    assert_eq!(status_status, StatusCode::OK, "{status_body}");
    let status_result: QueryResultEnvelope = serde_json::from_value(status_body).unwrap();
    status_result.validate().unwrap();
    let ControlQueryResult::OperationStatus(operation_status) = status_result.result else {
        panic!("expected operation status")
    };
    assert_eq!(operation_status.operation_id, operation_id);
    assert_eq!(operation_status.command_id, Some(command.command_id));
    assert_eq!(operation_status.effect, EffectState::Pending);
    assert_eq!(operation_status.lifecycle, WorkLifecycleState::ClaimPending);
    assert_eq!(
        operation_status.external_transition,
        ExternalTransitionState::ClaimPending
    );

    let (replay_status, replay_body) = replay_response;
    assert_eq!(replay_status, StatusCode::ACCEPTED, "{replay_body}");
    assert_eq!(replay_body, first_body);

    let other_agent_id: Uuid = sqlx::query_scalar(
        "INSERT INTO company_agents(company_id,name,status,budget_monthly_cents) VALUES($1,'other-control-worker','active',1000) RETURNING id",
    )
    .bind(fixture.company_id)
    .fetch_one(&pool)
    .await
    .unwrap();
    let other_token = "hsmp_control_v2_other_worker";
    sqlx::query(
        "INSERT INTO company_principal_tokens(company_id,principal,token_hash,created_by,principal_kind,principal_id) VALUES($1,'other-control-worker',$2,'test','company_agent',$3)",
    )
    .bind(fixture.company_id)
    .bind(crate::company_os::work_package_governance::hash_principal_token(other_token))
    .bind(other_agent_id)
    .execute(&pool)
    .await
    .unwrap();
    let (foreign_principal_status, _) = request_json(
        state(&pool),
        COMPANY_CONTROL_V2_COMMAND_PATH,
        serde_json::to_value(&command).unwrap(),
        Some(other_token),
    )
    .await;
    assert_eq!(foreign_principal_status, StatusCode::CONFLICT);

    let (outbox_count, command_count): (i64, i64) = sqlx::query_as(
        r#"SELECT
               (SELECT count(*) FROM company_bead_outbox_operations WHERE company_id=$1),
               (SELECT count(*) FROM company_control_commands WHERE company_id=$1)"#,
    )
    .bind(fixture.company_id)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(outbox_count, 1);
    assert_eq!(command_count, 1);
    let task_state: String = sqlx::query_scalar("SELECT state FROM tasks WHERE id=$1")
        .bind(fixture.work_id)
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(task_state, "open", "pending external work is not active");

    let mut tampered = command.clone();
    tampered.idempotency_key = "control-v2-tampered-replay".into();
    let (tampered_status, _) = request_json(
        state(&pool),
        COMPANY_CONTROL_V2_COMMAND_PATH,
        serde_json::to_value(tampered).unwrap(),
        Some(&fixture.token),
    )
    .await;
    assert_eq!(tampered_status, StatusCode::CONFLICT);

    let mut changed = command;
    changed.command_id = Uuid::new_v4();
    changed.idempotency_key = "control-v2-claim-2".into();
    let (changed_status, _) = request_json(
        state(&pool),
        COMPANY_CONTROL_V2_COMMAND_PATH,
        serde_json::to_value(changed).unwrap(),
        Some(&fixture.token),
    )
    .await;
    assert_eq!(changed_status, StatusCode::CONFLICT);
    let unchanged_count: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM company_bead_outbox_operations WHERE company_id=$1",
    )
    .bind(fixture.company_id)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(unchanged_count, 1);
}

#[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
async fn claim_offer_denies_stale_authority_without_creating_an_effect(pool: PgPool) {
    let fixture = seed_claimable_work(&pool, "control-v2-stale").await;
    let (query_status, query_body) =
        get_context(state(&pool), &fixture, Some(&fixture.token)).await;
    assert_eq!(query_status, StatusCode::OK, "{query_body}");
    let query: QueryResultEnvelope = serde_json::from_value(query_body).unwrap();
    let offer = query.allowed_action_offers.into_iter().next().unwrap();

    sqlx::query("UPDATE tasks SET title='Authority changed' WHERE id=$1")
        .bind(fixture.work_id)
        .execute(&pool)
        .await
        .unwrap();
    let command = CommandEnvelope {
        schema: CONTROL_PROTOCOL_SCHEMA.into(),
        command_id: Uuid::new_v4(),
        company_id: fixture.company_id,
        work_id: fixture.work_id,
        run_id: None,
        idempotency_key: "control-v2-stale-claim".into(),
        offer_token: offer.offer_token,
        command: ControlCommand::ClaimWork {
            selection_decision_id: None,
        },
    };
    let (status, body) = request_json(
        state(&pool),
        COMPANY_CONTROL_V2_COMMAND_PATH,
        serde_json::to_value(command).unwrap(),
        Some(&fixture.token),
    )
    .await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    let result: CommandResult = serde_json::from_value(body).unwrap();
    result.validate().unwrap();
    assert_eq!(result.status, CommandStatus::Denied);
    assert!(matches!(
        result.reason,
        Some(OutcomeReason::Denial {
            class: DenialReasonClass::StaleVersion,
            ..
        })
    ));
    let (outbox_count, command_count): (i64, i64) = sqlx::query_as(
        r#"SELECT
               (SELECT count(*) FROM company_bead_outbox_operations WHERE company_id=$1),
               (SELECT count(*) FROM company_control_commands WHERE company_id=$1)"#,
    )
    .bind(fixture.company_id)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(outbox_count, 0);
    assert_eq!(command_count, 1, "the exact denial remains replayable");
}

#[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
async fn expired_offer_denial_is_immutable_and_cannot_be_reused(pool: PgPool) {
    let fixture = seed_claimable_work(&pool, "control-v2-expired").await;
    let (query_status, query_body) =
        get_context(state(&pool), &fixture, Some(&fixture.token)).await;
    assert_eq!(query_status, StatusCode::OK, "{query_body}");
    let query: QueryResultEnvelope = serde_json::from_value(query_body).unwrap();
    let expected = query.versions.clone();
    let (principal_token_id, principal_id, bead_id, terminal_generation): (
        Uuid,
        Uuid,
        String,
        i64,
    ) = sqlx::query_as(
        r#"SELECT token.id,token.principal_id,correlation.bead_id,task.terminal_generation
           FROM company_principal_tokens token
           JOIN tasks task ON task.company_id=token.company_id AND task.id=$2
           JOIN bead_task_correlations correlation
             ON correlation.company_id=task.company_id AND correlation.task_id=task.id
           WHERE token.company_id=$1 AND token.token_hash=$3 AND correlation.phase='linked'"#,
    )
    .bind(fixture.company_id)
    .bind(fixture.work_id)
    .bind(crate::company_os::work_package_governance::hash_principal_token(&fixture.token))
    .fetch_one(&pool)
    .await
    .unwrap();
    let expired_token = format!("hsmco_expired_{}", Uuid::new_v4().simple());
    sqlx::query(
        r#"INSERT INTO company_control_action_offers(
               company_id,token_hash,principal_token_id,principal_id,principal_snapshot,
               work_id,operation,bead_id,terminal_generation,expected_versions,input_contract,
               issued_at,expires_at
           ) VALUES($1,$2,$3,$4,'control-worker',$5,'claim_work',$6,$7,$8,$9,
                    clock_timestamp()-interval '2 minutes',
                    clock_timestamp()-interval '1 minute')"#,
    )
    .bind(fixture.company_id)
    .bind(token_hash(&expired_token))
    .bind(principal_token_id)
    .bind(principal_id)
    .bind(fixture.work_id)
    .bind(&bead_id)
    .bind(terminal_generation)
    .bind(SqlxJson(serde_json::to_value(expected).unwrap()))
    .bind(SqlxJson(json!({"input_type":"no_input"})))
    .execute(&pool)
    .await
    .unwrap();

    let command = CommandEnvelope {
        schema: CONTROL_PROTOCOL_SCHEMA.into(),
        command_id: Uuid::new_v4(),
        company_id: fixture.company_id,
        work_id: fixture.work_id,
        run_id: None,
        idempotency_key: "control-v2-expired-claim".into(),
        offer_token: expired_token,
        command: ControlCommand::ClaimWork {
            selection_decision_id: None,
        },
    };
    let command_json = serde_json::to_value(&command).unwrap();
    let (first_status, first_body) = request_json(
        state(&pool),
        COMPANY_CONTROL_V2_COMMAND_PATH,
        command_json.clone(),
        Some(&fixture.token),
    )
    .await;
    assert_eq!(first_status, StatusCode::GONE, "{first_body}");
    let first: CommandResult = serde_json::from_value(first_body.clone()).unwrap();
    first.validate().unwrap();
    assert_eq!(first.status, CommandStatus::Denied);
    assert_eq!(first.effect, EffectState::NoEffect);
    assert!(matches!(
        first.reason,
        Some(OutcomeReason::Denial {
            class: DenialReasonClass::ExpiredOffer,
            ..
        })
    ));

    let (replay_status, replay_body) = request_json(
        state(&pool),
        COMPANY_CONTROL_V2_COMMAND_PATH,
        command_json,
        Some(&fixture.token),
    )
    .await;
    assert_eq!(replay_status, StatusCode::GONE, "{replay_body}");
    assert_eq!(replay_body, first_body);

    let (fresh_status, fresh_body) =
        get_context(state(&pool), &fixture, Some(&fixture.token)).await;
    assert_eq!(fresh_status, StatusCode::OK, "{fresh_body}");
    let fresh: QueryResultEnvelope = serde_json::from_value(fresh_body).unwrap();
    let fresh_offer = fresh.allowed_action_offers.into_iter().next().unwrap();
    let mut reused = command;
    reused.offer_token = fresh_offer.offer_token;
    let (reused_status, _) = request_json(
        state(&pool),
        COMPANY_CONTROL_V2_COMMAND_PATH,
        serde_json::to_value(reused).unwrap(),
        Some(&fixture.token),
    )
    .await;
    assert_eq!(reused_status, StatusCode::CONFLICT);

    let (outbox_count, command_count): (i64, i64) = sqlx::query_as(
        r#"SELECT
               (SELECT count(*) FROM company_bead_outbox_operations WHERE company_id=$1),
               (SELECT count(*) FROM company_control_commands WHERE company_id=$1)"#,
    )
    .bind(fixture.company_id)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(outbox_count, 0);
    assert_eq!(command_count, 1);
}

#[path = "tests/concurrency.rs"]
mod concurrency;

#[path = "tests/claim_result.rs"]
mod claim_result;

#[path = "tests/guided_claim.rs"]
mod guided_claim;

#[path = "tests/reconciliation.rs"]
mod reconciliation;

#[path = "tests/settlement.rs"]
mod settlement;

#[path = "tests/settlement_expiry.rs"]
mod settlement_expiry;
