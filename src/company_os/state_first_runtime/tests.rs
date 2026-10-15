use serde_json::json;

use super::*;

async fn company_and_run(pool: &PgPool) -> (Uuid, Uuid) {
    let company_id: Uuid =
        sqlx::query_scalar("INSERT INTO companies(slug, display_name) VALUES($1, $1) RETURNING id")
            .bind(format!("state-first-{}", Uuid::new_v4()))
            .fetch_one(pool)
            .await
            .expect("company");
    let task_id: Uuid = sqlx::query_scalar(
        "INSERT INTO tasks(company_id, title, display_number) VALUES($1, 'state-first', 1) RETURNING id",
    )
    .bind(company_id)
    .fetch_one(pool)
    .await
    .expect("task");
    let run_id: Uuid = sqlx::query_scalar(
        "INSERT INTO agent_runs(company_id, task_id, status) VALUES($1, $2, 'running') RETURNING id",
    )
    .bind(company_id)
    .bind(task_id)
    .fetch_one(pool)
    .await
    .expect("run");
    (company_id, run_id)
}

#[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
async fn prepare_turn_creates_a_replayable_shadow_head(pool: PgPool) {
    let (company_id, run_id) = company_and_run(&pool).await;
    let prepared = StateFirstRuntime::new(pool)
        .prepare_turn(PrepareTurnRequest {
            company_id,
            run_id,
            turn_key: "turn-1".into(),
            workflow_class: "engineering_verification".into(),
            runtime_policy: json!({
                "execution_context": {
                    "mode": "shadow",
                    "schema_ref": "engineering-verification.v1"
                }
            }),
            authoritative: json!({"task": {"status": "in_progress"}}),
            observation: json!({"kind": "user_message", "text": "implement it"}),
        })
        .await
        .expect("shadow preparation");

    assert_eq!(prepared.mode, ExecutionContextMode::Shadow);
    assert_eq!(prepared.state_version, 0);
    assert_eq!(prepared.working_state, json!({}));
    assert!(prepared.turn_id.is_some());
    assert_eq!(
        prepared.model_context.as_ref().unwrap()["working"],
        json!({})
    );
    assert_eq!(
        prepared.model_context.as_ref().unwrap()["authoritative"]["task"]["status"],
        "in_progress"
    );
}

#[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
async fn settle_turn_atomically_advances_the_head_and_replays_exactly(pool: PgPool) {
    let (company_id, run_id) = company_and_run(&pool).await;
    let runtime = StateFirstRuntime::new(pool.clone());
    runtime
        .prepare_turn(PrepareTurnRequest {
            company_id,
            run_id,
            turn_key: "turn-1".into(),
            workflow_class: "engineering_verification".into(),
            runtime_policy: json!({
                "execution_context": {
                    "mode": "shadow",
                    "schema_ref": "engineering-verification.v1"
                }
            }),
            authoritative: json!({"task": {"status": "in_progress"}}),
            observation: json!({"kind": "tool_result", "exit_code": 0}),
        })
        .await
        .expect("prepare");
    let proposal = StateTurnProposal {
        expected_state_version: 0,
        state_patch: vec![company_os_core::execution_state::StatePatchOperation {
            op: company_os_core::execution_state::PatchKind::Add,
            path: "/working/checks".into(),
            value: Some(json!({"focused": "passed"})),
        }],
        action: None,
        preconditions: vec![],
        evidence_refs: vec!["run-output:focused".into()],
        operator_summary: "Focused verification passed.".into(),
    };
    let settled = runtime
        .settle_turn(SettleTurnRequest {
            company_id,
            run_id,
            turn_key: "turn-1".into(),
            settlement: TurnSettlement::Proposal {
                proposal: proposal.clone(),
                current_runtime_action: Some(Value::Null),
            },
        })
        .await
        .expect("settle shadow patch");
    let replayed = runtime
        .settle_turn(SettleTurnRequest {
            company_id,
            run_id,
            turn_key: "turn-1".into(),
            settlement: TurnSettlement::Proposal {
                proposal,
                current_runtime_action: Some(Value::Null),
            },
        })
        .await
        .expect("exact settlement replay");

    let SettleTurnOutcome::Transition(settled) = settled else {
        panic!("expected transition settlement");
    };
    let SettleTurnOutcome::Transition(replayed) = replayed else {
        panic!("expected transition replay");
    };
    assert_eq!(settled.from_version, 0);
    assert_eq!(settled.to_version, 1);
    assert_eq!(settled.next_working_state["checks"]["focused"], "passed");
    assert_eq!(settled.action_drifted, Some(false));
    assert!(!settled.replayed);
    assert_eq!(replayed.transition_id, settled.transition_id);
    assert!(replayed.replayed);
    let head_version: i64 = sqlx::query_scalar(
        "SELECT state_version FROM company_execution_state_heads WHERE company_id=$1 AND run_id=$2",
    )
    .bind(company_id)
    .bind(run_id)
    .fetch_one(&pool)
    .await
    .expect("head");
    assert_eq!(head_version, 1);
    let transition_count: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM company_execution_state_transitions WHERE company_id=$1 AND run_id=$2",
    )
    .bind(company_id)
    .bind(run_id)
    .fetch_one(&pool)
    .await
    .expect("transition count");
    assert_eq!(transition_count, 1);
}

#[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
async fn conflicting_resettlement_is_refused_with_a_receipt_naming_the_turn(pool: PgPool) {
    let (company_id, run_id) = company_and_run(&pool).await;
    let runtime = StateFirstRuntime::new(pool.clone());
    let prepared = runtime
        .prepare_turn(PrepareTurnRequest {
            company_id,
            run_id,
            turn_key: "turn-1".into(),
            workflow_class: "engineering_verification".into(),
            runtime_policy: json!({
                "execution_context": {
                    "mode": "shadow",
                    "schema_ref": "engineering-verification.v1"
                }
            }),
            authoritative: json!({"task": {"status": "in_progress"}}),
            observation: json!({"kind": "tool_result", "exit_code": 0}),
        })
        .await
        .expect("prepare");
    let turn_id = prepared.turn_id.expect("shadow turn is persisted");
    let proposal = |summary: &str| StateTurnProposal {
        expected_state_version: 0,
        state_patch: vec![company_os_core::execution_state::StatePatchOperation {
            op: company_os_core::execution_state::PatchKind::Add,
            path: "/working/checks".into(),
            value: Some(json!({"focused": "passed"})),
        }],
        action: None,
        preconditions: vec![],
        evidence_refs: vec!["run-output:focused".into()],
        operator_summary: summary.into(),
    };
    runtime
        .settle_turn(SettleTurnRequest {
            company_id,
            run_id,
            turn_key: "turn-1".into(),
            settlement: TurnSettlement::Proposal {
                proposal: proposal("Focused verification passed."),
                current_runtime_action: Some(Value::Null),
            },
        })
        .await
        .expect("first settlement");

    let conflicting = runtime
        .settle_turn(SettleTurnRequest {
            company_id,
            run_id,
            turn_key: "turn-1".into(),
            settlement: TurnSettlement::Proposal {
                proposal: proposal("A different account of the same turn."),
                current_runtime_action: Some(Value::Null),
            },
        })
        .await;
    match conflicting {
        Err(StateFirstRuntimeError::Refused { code, .. }) => {
            assert_eq!(code, "settlement_idempotency_conflict")
        }
        Err(other) => panic!("expected an idempotency refusal, got {other}"),
        Ok(_) => panic!("a different settlement of a settled turn must be refused"),
    }

    let receipt_turn_ids: Vec<Option<String>> = sqlx::query_scalar(
        "SELECT payload->>'turn_id' FROM governance_events \
         WHERE company_id=$1 AND action='state_transition_refused' \
           AND payload->>'code'='settlement_idempotency_conflict'",
    )
    .bind(company_id)
    .fetch_all(&pool)
    .await
    .expect("refusal receipts");
    assert_eq!(
        receipt_turn_ids,
        vec![Some(turn_id.to_string())],
        "the refusal receipt must exist and name the turn it refused"
    );
}

#[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
async fn transcript_fallback_requires_a_recorded_allowlisted_reason_and_run_budget(pool: PgPool) {
    let (company_id, run_id) = company_and_run(&pool).await;
    let runtime = StateFirstRuntime::new(pool.clone());
    let policy = json!({
        "execution_context": {
            "mode": "state_first",
            "schema_ref": "engineering-verification.v1",
            "workflow_classes": ["engineering_verification"],
            "fallback": {
                "allowed": true,
                "max_per_run": 1,
                "reason_codes": ["schema_missing_required_fact"]
            }
        }
    });
    for turn_key in ["turn-1", "turn-2"] {
        runtime
            .prepare_turn(PrepareTurnRequest {
                company_id,
                run_id,
                turn_key: turn_key.into(),
                workflow_class: "engineering_verification".into(),
                runtime_policy: policy.clone(),
                authoritative: json!({"task": {"status": "in_progress"}}),
                observation: json!({"kind": "tool_result"}),
            })
            .await
            .expect("prepare state-first turn");
    }
    let first = runtime
        .settle_turn(SettleTurnRequest {
            company_id,
            run_id,
            turn_key: "turn-1".into(),
            settlement: TurnSettlement::TranscriptFallback {
                reason_code: "schema_missing_required_fact".into(),
            },
        })
        .await
        .expect("first admitted fallback");
    let SettleTurnOutcome::TranscriptFallback(first) = first else {
        panic!("expected fallback receipt");
    };
    assert_eq!(first.fallback_index, 1);
    assert!(!first.replayed);

    let refusal = runtime
        .settle_turn(SettleTurnRequest {
            company_id,
            run_id,
            turn_key: "turn-2".into(),
            settlement: TurnSettlement::TranscriptFallback {
                reason_code: "schema_missing_required_fact".into(),
            },
        })
        .await
        .expect_err("second fallback exceeds the run budget");
    assert!(matches!(
        refusal,
        StateFirstRuntimeError::Refused {
            code: "transcript_fallback_limit",
            ..
        }
    ));
    let replayed_refusal = runtime
        .settle_turn(SettleTurnRequest {
            company_id,
            run_id,
            turn_key: "turn-2".into(),
            settlement: TurnSettlement::TranscriptFallback {
                reason_code: "schema_missing_required_fact".into(),
            },
        })
        .await
        .expect_err("refused settlement remains terminal on exact retry");
    assert!(matches!(
        replayed_refusal,
        StateFirstRuntimeError::Refused {
            code: "turn_already_refused",
            ..
        }
    ));
    let refusal_receipts: i64 = sqlx::query_scalar(
        r#"SELECT count(*) FROM governance_events
           WHERE company_id=$1 AND action='state_transition_refused'
             AND subject_id=$2 AND payload->>'code'='transcript_fallback_limit'"#,
    )
    .bind(company_id)
    .bind(run_id.to_string())
    .fetch_one(&pool)
    .await
    .expect("refusal receipt count");
    assert_eq!(refusal_receipts, 1);
}

#[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
async fn concurrent_transcript_fallbacks_cannot_race_past_the_run_budget(pool: PgPool) {
    let (company_id, run_id) = company_and_run(&pool).await;
    let runtime = StateFirstRuntime::new(pool.clone());
    let policy = json!({
        "execution_context": {
            "mode": "state_first",
            "schema_ref": "engineering-verification.v1",
            "workflow_classes": ["engineering_verification"],
            "fallback": {
                "allowed": true,
                "max_per_run": 1,
                "reason_codes": ["schema_missing_required_fact"]
            }
        }
    });
    for turn_key in ["turn-concurrent-a", "turn-concurrent-b"] {
        runtime
            .prepare_turn(PrepareTurnRequest {
                company_id,
                run_id,
                turn_key: turn_key.into(),
                workflow_class: "engineering_verification".into(),
                runtime_policy: policy.clone(),
                authoritative: json!({"task": {"status": "in_progress"}}),
                observation: json!({"kind": "tool_result"}),
            })
            .await
            .expect("prepare concurrent state-first turn");
    }

    let settle = |runtime: StateFirstRuntime, turn_key: &'static str| async move {
        runtime
            .settle_turn(SettleTurnRequest {
                company_id,
                run_id,
                turn_key: turn_key.into(),
                settlement: TurnSettlement::TranscriptFallback {
                    reason_code: "schema_missing_required_fact".into(),
                },
            })
            .await
    };
    let (first, second) = tokio::join!(
        settle(runtime.clone(), "turn-concurrent-a"),
        settle(runtime, "turn-concurrent-b")
    );
    let mut admitted = 0;
    let mut refused = 0;
    for result in [first, second] {
        match result {
            Ok(SettleTurnOutcome::TranscriptFallback(receipt)) => {
                admitted += 1;
                assert_eq!(receipt.fallback_index, 1);
            }
            Err(StateFirstRuntimeError::Refused {
                code: "transcript_fallback_limit",
                ..
            }) => refused += 1,
            other => panic!("unexpected concurrent fallback result: {other:?}"),
        }
    }

    assert_eq!(admitted, 1);
    assert_eq!(refused, 1);
    let fallback_count: i64 = sqlx::query_scalar(
        r#"SELECT count(*) FROM company_execution_state_settlements
           WHERE company_id=$1 AND run_id=$2 AND status='fallback'"#,
    )
    .bind(company_id)
    .bind(run_id)
    .fetch_one(&pool)
    .await
    .expect("fallback settlement count");
    assert_eq!(fallback_count, 1);
}
