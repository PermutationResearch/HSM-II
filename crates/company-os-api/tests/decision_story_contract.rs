use company_os_api::decision_episodes::{
    outcome_observation_is_not_future, DecisionEpisodeCommandRequest, DecisionExecutionLinkState,
    DecisionSettlementLinkState, DecisionStoryV1, OutcomeEvidenceRequestStatus,
    OutcomeEvidenceRequestV1,
};
use company_os_core::decision_episode::{
    DecisionAlternative, DecisionEpisodeDocumentV1, DecisionEvent, DecisionMode,
    DecisionResolution, ExpectedOutcome, HumanIntervention, InterventionKind,
    InterventionReasonCode, OpenDecision, OutcomeComparison, OutcomeDirection, OutcomeMeasure,
    OutcomeObservation, OutcomeStatus, OutcomeValue, ProvenanceClass, Recommendation,
};
use company_os_core::decision_episode_store::{
    DecisionExecutionBindingRecord, DecisionExecutionSourceKind, DecisionOutcomeRequestRecord,
    DecisionSettlementBindingRecord, DecisionSettlementDisposition,
};
use uuid::Uuid;

#[test]
fn decision_command_defaults_to_no_learning_influence() {
    let request: DecisionEpisodeCommandRequest = serde_json::from_value(serde_json::json!({
        "command": {
            "command": "record_recommendation",
            "body": {
                "option_key": "customer-a",
                "rationale": "Customer A has the higher recorded service priority.",
                "confidence": 0.78,
                "evidence_refs": ["contract:customer-a:v4"],
                "recommended_at": "2026-09-13T12:01:00Z"
            }
        }
    }))
    .unwrap();

    assert!(request.learning_influence_episode_ids.is_empty());
}

fn open_decision() -> OpenDecision {
    OpenDecision {
        episode_id: Uuid::from_u128(1),
        company_id: Uuid::from_u128(2),
        task_id: None,
        goal_id: None,
        dri_ref: "person:inventory-dri".into(),
        opened_by: "person:supply-chain-vp".into(),
        question: "Which customer receives the constrained inventory?".into(),
        objective: "Maximize retained margin without breaching service commitments.".into(),
        expected_outcomes: vec![ExpectedOutcome {
            metric: "retained_margin".into(),
            direction: OutcomeDirection::Increase,
            target: None,
            evaluation_note: "Compare against the frozen allocation baseline.".into(),
        }],
        alternatives: vec![
            DecisionAlternative {
                key: "customer-a".into(),
                label: "Allocate to Customer A".into(),
            },
            DecisionAlternative {
                key: "customer-b".into(),
                label: "Allocate to Customer B".into(),
            },
        ],
        context_digest: format!("sha256:{}", "a".repeat(64)),
        policy_version: "inventory-allocation.v3".into(),
        policy_digest: format!("sha256:{}", "b".repeat(64)),
        outcome_horizon_at: "2026-10-01T00:00:00Z".parse().unwrap(),
        opened_at: "2026-09-13T12:00:00Z".parse().unwrap(),
    }
}

fn pending_request(open: &OpenDecision) -> DecisionOutcomeRequestRecord {
    DecisionOutcomeRequestRecord {
        company_id: open.company_id,
        episode_id: open.episode_id,
        request_key: format!("decision-outcome:{}", open.episode_id),
        decision_key: "inventory:allocation:884".into(),
        dri_ref: open.dri_ref.clone(),
        question: open.question.clone(),
        expected_outcomes: open.expected_outcomes.clone(),
        due_at: open.outcome_horizon_at,
        requested_by: "system:decision-outcome-observer".into(),
        requested_at: "2026-10-01T00:00:01Z".parse().unwrap(),
        latest_outcome: None,
    }
}

#[test]
fn decision_story_preserves_codex_provenance_with_an_undisclosed_checkpoint() {
    let provenance = serde_json::json!({
        "provider": "codex",
        "requested_model": "codex-model-alias",
        "reported_model": null,
        "checkpoint": null,
        "provider_thread_id": "fixture-thread",
        "inference_receipt_id": Uuid::from_u128(31),
        "input_digest": format!("sha256:{}", "c".repeat(64)),
        "output_digest": format!("sha256:{}", "d".repeat(64)),
    });
    let event: DecisionEvent = serde_json::from_value(serde_json::json!({
        "kind": "recommendation_recorded",
        "body": {
            "option_key": "customer-a",
            "rationale": "Customer A has the higher recorded service priority.",
            "confidence": 0.78,
            "evidence_refs": ["contract:customer-a:v4"],
            "recommended_at": "2026-09-13T12:01:00Z",
            "model_provenance": provenance,
        }
    }))
    .unwrap();
    let document = DecisionEpisodeDocumentV1::try_new(open_decision(), vec![event]).unwrap();
    let story =
        DecisionStoryV1::try_from_document("inventory:allocation:884".into(), document, None)
            .unwrap();
    let rendered = serde_json::to_value(story).unwrap();
    assert_eq!(
        rendered["recommendations"][0]["model_provenance"],
        provenance
    );
}

#[test]
fn decision_story_keeps_advice_resolution_execution_and_settlement_separate() {
    let open = open_decision();
    let document = DecisionEpisodeDocumentV1::try_new(
        open.clone(),
        vec![
            DecisionEvent::RecommendationRecorded(Recommendation {
                option_key: "customer-a".into(),
                rationale: "Customer A has the higher recorded service priority.".into(),
                confidence: 0.78,
                evidence_refs: vec!["contract:customer-a:v4".into()],
                recommended_at: "2026-09-13T12:01:00Z".parse().unwrap(),
                model_provenance: None,
            }),
            DecisionEvent::HumanInterventionRecorded(HumanIntervention {
                kind: InterventionKind::Override,
                selected_option_key: Some("customer-b".into()),
                actor_ref: "person:inventory-dri".into(),
                rationale: "Customer B has a verified renewal commitment at risk.".into(),
                reason_codes: vec![InterventionReasonCode::MissingContext],
                missing_context: vec![],
                evidence_refs: vec!["crm-renewal:customer-b".into()],
                intervened_at: "2026-09-13T12:02:00Z".parse().unwrap(),
            }),
            DecisionEvent::DecisionResolved(DecisionResolution {
                option_key: "customer-b".into(),
                mode: DecisionMode::Human,
                decided_by: "person:inventory-dri".into(),
                authority_ref: "approval:inventory:884".into(),
                decided_at: "2026-09-13T12:03:00Z".parse().unwrap(),
            }),
        ],
    )
    .unwrap();

    let story = DecisionStoryV1::try_from_document(
        "inventory:allocation:884".into(),
        document,
        Some(pending_request(&open).into()),
    )
    .unwrap();

    assert_eq!(story.recommendations[0].option_key, "customer-a");
    assert_eq!(story.resolution.unwrap().option_key, "customer-b");
    assert_eq!(story.interventions.len(), 1);
    assert_eq!(story.execution.state, DecisionExecutionLinkState::NotLinked);
    assert!(story.execution.bindings.is_empty());
    assert_eq!(
        story.settlement.state,
        DecisionSettlementLinkState::NotLinked
    );
    assert!(story.settlement.bindings.is_empty());
    assert!(!story.has_execution_authority);
    assert_eq!(
        story.outcome_evidence_request.unwrap().status,
        OutcomeEvidenceRequestStatus::AwaitingEvidence
    );
}

#[test]
fn decision_story_projects_verified_execution_and_settlement_without_granting_authority() {
    let open = open_decision();
    let document = DecisionEpisodeDocumentV1::try_new(
        open.clone(),
        vec![
            DecisionEvent::HumanInterventionRecorded(HumanIntervention {
                kind: InterventionKind::Override,
                selected_option_key: Some("customer-b".into()),
                actor_ref: "person:inventory-dri".into(),
                rationale: "A verified renewal commitment is at risk.".into(),
                reason_codes: vec![InterventionReasonCode::MissingContext],
                missing_context: vec![],
                evidence_refs: vec!["crm-renewal:customer-b".into()],
                intervened_at: "2026-09-13T12:02:00Z".parse().unwrap(),
            }),
            DecisionEvent::DecisionResolved(DecisionResolution {
                option_key: "customer-b".into(),
                mode: DecisionMode::Human,
                decided_by: "person:inventory-dri".into(),
                authority_ref: "approval:inventory:884".into(),
                decided_at: "2026-09-13T12:03:00Z".parse().unwrap(),
            }),
        ],
    )
    .unwrap();
    let execution_binding_id = Uuid::from_u128(40);
    let execution_id = Uuid::from_u128(41);
    let event_id = Uuid::from_u128(42);
    let execution = DecisionExecutionBindingRecord {
        binding_id: execution_binding_id,
        company_id: open.company_id,
        episode_id: open.episode_id,
        source_kind: DecisionExecutionSourceKind::ToolExecution,
        source_execution_id: execution_id,
        source_event_id: Some(event_id),
        source_version: Some(3),
        source_status: "success".into(),
        source_digest: format!("sha256:{}", "c".repeat(64)),
        bound_by: "person:inventory-dri".into(),
        bound_at: "2026-09-13T12:05:00Z".parse().unwrap(),
    };
    let uncertain_settlement = DecisionSettlementBindingRecord {
        binding_id: Uuid::from_u128(43),
        company_id: open.company_id,
        episode_id: open.episode_id,
        execution_binding_id,
        evidence_kind: "governed_tool_execution_event".into(),
        source_event_id: Uuid::from_u128(44),
        source_version: 2,
        disposition: DecisionSettlementDisposition::Unknown,
        evidence_digest: format!("sha256:{}", "e".repeat(64)),
        bound_by: "person:inventory-dri".into(),
        bound_at: "2026-09-13T12:05:30Z".parse().unwrap(),
    };
    let settlement = DecisionSettlementBindingRecord {
        binding_id: Uuid::from_u128(43),
        company_id: open.company_id,
        episode_id: open.episode_id,
        execution_binding_id,
        evidence_kind: "governed_tool_execution_event".into(),
        source_event_id: event_id,
        source_version: 3,
        disposition: DecisionSettlementDisposition::Committed,
        evidence_digest: format!("sha256:{}", "d".repeat(64)),
        bound_by: "person:inventory-dri".into(),
        bound_at: "2026-09-13T12:06:00Z".parse().unwrap(),
    };

    let story = DecisionStoryV1::try_from_evidence(
        "inventory:allocation:884".into(),
        document,
        None,
        vec![execution],
        vec![uncertain_settlement, settlement],
    )
    .unwrap();

    assert_eq!(story.execution.state, DecisionExecutionLinkState::Linked);
    assert_eq!(
        story.execution.bindings[0].source_execution_id,
        execution_id
    );
    assert_eq!(
        story.settlement.state,
        DecisionSettlementLinkState::Committed
    );
    assert_eq!(story.settlement.bindings[1].source_event_id, event_id);
    assert!(!story.has_execution_authority);
}

#[test]
fn outcome_request_reports_evidence_state_without_inventing_a_value() {
    let open = open_decision();
    let mut request = pending_request(&open);
    let pending = OutcomeEvidenceRequestV1::from(request.clone());
    assert_eq!(
        pending.status,
        OutcomeEvidenceRequestStatus::AwaitingEvidence
    );

    request.latest_outcome = Some(OutcomeObservation {
        observation_id: Uuid::from_u128(3),
        status: OutcomeStatus::Unknown,
        summary: "Settlement evidence has not arrived.".into(),
        measures: vec![OutcomeMeasure {
            metric: "retained_margin".into(),
            value: OutcomeValue::Unknown {
                reason: company_os_core::decision_episode::OutcomeUnknownReason::NotSettled,
            },
        }],
        comparison: OutcomeComparison::NotEstablished,
        evidence_refs: vec!["erp-query:2026-10-01".into()],
        observed_at: "2026-10-01T00:01:00Z".parse().unwrap(),
        as_of: "2026-10-01T00:01:00Z".parse().unwrap(),
    });
    let unknown = OutcomeEvidenceRequestV1::from(request.clone());
    assert_eq!(unknown.status, OutcomeEvidenceRequestStatus::Unknown);

    request.latest_outcome = Some(OutcomeObservation {
        status: OutcomeStatus::Mature,
        summary: "The order settled and retained margin is evidenced.".into(),
        measures: vec![OutcomeMeasure {
            metric: "retained_margin".into(),
            value: OutcomeValue::Known {
                canonical_value: "125000.00".into(),
                unit: "money".into(),
                currency: Some("USD".into()),
                provenance: ProvenanceClass::Observed,
            },
        }],
        evidence_refs: vec!["erp-order:991".into()],
        ..request.latest_outcome.unwrap()
    });
    let satisfied = OutcomeEvidenceRequestV1::from(request);
    assert_eq!(satisfied.status, OutcomeEvidenceRequestStatus::Satisfied);
}

#[test]
fn decision_story_rejects_an_outcome_request_from_another_episode() {
    let open = open_decision();
    let document = DecisionEpisodeDocumentV1::try_new(open.clone(), vec![]).unwrap();
    let mut request = pending_request(&open);
    request.episode_id = Uuid::from_u128(99);

    let error = DecisionStoryV1::try_from_document(
        "inventory:allocation:884".into(),
        document,
        Some(request.into()),
    )
    .expect_err("a story must not compose evidence requests across episodes");

    assert_eq!(error.code, "outcome_request_story_mismatch");
}

#[test]
fn future_observation_clock_cannot_claim_a_mature_outcome_now() {
    let now = "2026-10-01T00:00:00Z".parse().unwrap();
    let observation = OutcomeObservation {
        observation_id: Uuid::from_u128(3),
        status: OutcomeStatus::Mature,
        summary: "A future claim is not current evidence.".into(),
        measures: vec![OutcomeMeasure {
            metric: "retained_margin".into(),
            value: OutcomeValue::Unknown {
                reason: company_os_core::decision_episode::OutcomeUnknownReason::NotObserved,
            },
        }],
        comparison: OutcomeComparison::NotEstablished,
        evidence_refs: vec!["query:future".into()],
        observed_at: now,
        as_of: "2026-10-01T00:01:00Z".parse().unwrap(),
    };

    assert!(!outcome_observation_is_not_future(&observation, now));
}
