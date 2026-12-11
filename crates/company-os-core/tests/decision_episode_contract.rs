use chrono::{TimeZone, Utc};
use company_os_core::decision_episode::{
    DecisionAlternative, DecisionCommand, DecisionEpisode, DecisionEpisodeDocumentV1,
    DecisionEvent, DecisionMode, DecisionResolution, ExpectedOutcome, HumanIntervention,
    InterventionKind, InterventionReasonCode, LearningActivationStatus, LearningProposal,
    MissingContext, OpenDecision, OutcomeComparison, OutcomeDirection, OutcomeMeasure,
    OutcomeObservation, OutcomeStatus, OutcomeValue, ProvenanceClass, Recommendation,
};
use uuid::Uuid;

fn open_decision_input() -> OpenDecision {
    OpenDecision {
        episode_id: Uuid::from_u128(1),
        company_id: Uuid::from_u128(2),
        task_id: Some(Uuid::from_u128(20)),
        goal_id: Some(Uuid::from_u128(21)),
        dri_ref: "person:inventory-dri".into(),
        opened_by: "person:supply-chain-vp".into(),
        question: "Which customer receives the constrained inventory?".into(),
        objective: "Maximize retained margin without breaching service commitments.".into(),
        expected_outcomes: vec![ExpectedOutcome {
            metric: "retained_margin".into(),
            direction: OutcomeDirection::Increase,
            target: None,
            evaluation_note: "Compare against the current allocation policy when evidence permits."
                .into(),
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
        context_digest: "sha256:aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa"
            .into(),
        policy_version: "inventory-allocation.v3".into(),
        policy_digest: "sha256:bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb"
            .into(),
        outcome_horizon_at: Utc.with_ymd_and_hms(2026, 10, 1, 0, 0, 0).unwrap(),
        opened_at: Utc.with_ymd_and_hms(2026, 9, 13, 12, 0, 0).unwrap(),
    }
}

fn open_decision() -> DecisionEpisode {
    DecisionEpisode::open(open_decision_input()).expect("valid decision episode")
}

#[test]
fn opening_requires_two_distinct_alternatives() {
    let mut one_alternative = open_decision_input();
    one_alternative.alternatives.pop();
    let error =
        DecisionEpisode::open(one_alternative).expect_err("a decision requires a real choice set");
    assert_eq!(error.code, "alternatives_required");

    let mut duplicate = open_decision_input();
    duplicate.alternatives[1].key = duplicate.alternatives[0].key.clone();
    let error = DecisionEpisode::open(duplicate)
        .expect_err("option keys are stable identities and must be unique");
    assert_eq!(error.code, "duplicate_option_key");
}

#[test]
fn opening_requires_a_predeclared_outcome_measure() {
    let mut input = open_decision_input();
    input.expected_outcomes.clear();

    let error = DecisionEpisode::open(input)
        .expect_err("outcome criteria cannot be invented after the decision");

    assert_eq!(error.code, "expected_outcome_required");
}

#[test]
fn recommendation_is_advice_not_resolution_or_authority() {
    let episode = open_decision();

    let (episode, event) = episode
        .handle(DecisionCommand::RecordRecommendation(Recommendation {
            option_key: "customer-a".into(),
            rationale: "Higher contractual service priority.".into(),
            confidence: 0.78,
            evidence_refs: vec!["contract:customer-a:v4".into()],
            recommended_at: Utc.with_ymd_and_hms(2026, 9, 13, 12, 1, 0).unwrap(),
            model_provenance: None,
        }))
        .expect("recommendation should be recordable");

    assert_eq!(event.kind(), "recommendation_recorded");
    assert_eq!(
        episode.snapshot().recommended_option_key.as_deref(),
        Some("customer-a")
    );
    assert!(
        episode.snapshot().resolution.is_none(),
        "advice must not resolve the decision"
    );
    assert!(
        !episode.snapshot().has_execution_authority,
        "decision evidence must never manufacture execution authority"
    );
}

#[test]
fn recommendation_must_select_a_declared_alternative() {
    let error = open_decision()
        .handle(DecisionCommand::RecordRecommendation(Recommendation {
            option_key: "customer-c".into(),
            rationale: "Invented alternative.".into(),
            confidence: 0.51,
            evidence_refs: vec!["note:unverified".into()],
            recommended_at: Utc.with_ymd_and_hms(2026, 9, 13, 12, 1, 0).unwrap(),
            model_provenance: None,
        }))
        .expect_err("recommendations cannot expand the sealed choice set");

    assert_eq!(error.code, "unknown_option");
}

#[test]
fn automated_resolution_cannot_silently_depart_from_the_recommendation() {
    let (episode, _) = open_decision()
        .handle(DecisionCommand::RecordRecommendation(Recommendation {
            option_key: "customer-a".into(),
            rationale: "Higher contractual service priority.".into(),
            confidence: 0.78,
            evidence_refs: vec!["contract:customer-a:v4".into()],
            recommended_at: Utc.with_ymd_and_hms(2026, 9, 13, 12, 1, 0).unwrap(),
            model_provenance: None,
        }))
        .unwrap();

    let error = episode
        .handle(DecisionCommand::Resolve(DecisionResolution {
            option_key: "customer-b".into(),
            mode: DecisionMode::Automated,
            decided_by: "policy:inventory-allocation.v3".into(),
            authority_ref: "policy-grant:inventory-low-risk:v3".into(),
            decided_at: Utc.with_ymd_and_hms(2026, 9, 13, 12, 2, 0).unwrap(),
        }))
        .expect_err("automation cannot hide a changed choice inside resolution");

    assert_eq!(error.code, "automated_resolution_must_match_recommendation");
}

#[test]
fn persisted_events_replay_to_the_same_decision_state() {
    let input = open_decision_input();
    let recommendation = Recommendation {
        option_key: "customer-a".into(),
        rationale: "Higher contractual service priority.".into(),
        confidence: 0.78,
        evidence_refs: vec!["contract:customer-a:v4".into()],
        recommended_at: Utc.with_ymd_and_hms(2026, 9, 13, 12, 1, 0).unwrap(),
        model_provenance: None,
    };
    let resolution = DecisionResolution {
        option_key: "customer-a".into(),
        mode: DecisionMode::Automated,
        decided_by: "policy:inventory-allocation.v3".into(),
        authority_ref: "policy-grant:inventory-low-risk:v3".into(),
        decided_at: Utc.with_ymd_and_hms(2026, 9, 13, 12, 2, 0).unwrap(),
    };

    let (episode, recommendation_event) = DecisionEpisode::open(input.clone())
        .unwrap()
        .handle(DecisionCommand::RecordRecommendation(recommendation))
        .unwrap();
    let (episode, resolution_event) = episode
        .handle(DecisionCommand::Resolve(resolution))
        .unwrap();

    let replayed = DecisionEpisode::replay(input, vec![recommendation_event, resolution_event])
        .expect("stored events should rebuild the public snapshot");

    assert_eq!(replayed.snapshot(), episode.snapshot());
}

#[test]
fn legacy_recommendation_event_preserves_its_hash_input_bytes() {
    let legacy = concat!(
        r#"{"kind":"recommendation_recorded","body":{"option_key":"customer-a","#,
        r#""rationale":"Higher contractual service priority.","confidence":0.78,"#,
        r#""evidence_refs":["contract:customer-a:v4"],"recommended_at":"2026-09-13T12:01:00Z"}}"#,
    );
    let event: DecisionEvent = serde_json::from_str(legacy).unwrap();
    assert_eq!(serde_json::to_string(&event).unwrap(), legacy);
}

#[test]
fn versioned_document_is_the_replayable_adapter_contract() {
    let input = open_decision_input();
    let (_, event) = DecisionEpisode::open(input.clone())
        .unwrap()
        .handle(DecisionCommand::RecordRecommendation(Recommendation {
            option_key: "customer-a".into(),
            rationale: "Higher contractual service priority.".into(),
            confidence: 0.78,
            evidence_refs: vec!["contract:customer-a:v4".into()],
            recommended_at: Utc.with_ymd_and_hms(2026, 9, 13, 12, 1, 0).unwrap(),
            model_provenance: None,
        }))
        .unwrap();

    let document = DecisionEpisodeDocumentV1::try_new(input, vec![event])
        .expect("only replayable event streams should become adapter documents");
    let json = serde_json::to_value(&document).unwrap();

    assert_eq!(json["schema"], "hsm.company_os.decision_episode.v1");
    assert_eq!(
        document
            .replay()
            .unwrap()
            .snapshot()
            .recommended_option_key
            .as_deref(),
        Some("customer-a")
    );
}

#[test]
fn human_override_records_the_judgment_before_resolution() {
    let episode = open_decision();
    let (episode, _) = episode
        .handle(DecisionCommand::RecordRecommendation(Recommendation {
            option_key: "customer-a".into(),
            rationale: "Higher contractual service priority.".into(),
            confidence: 0.78,
            evidence_refs: vec!["contract:customer-a:v4".into()],
            recommended_at: Utc.with_ymd_and_hms(2026, 9, 13, 12, 1, 0).unwrap(),
            model_provenance: None,
        }))
        .unwrap();

    let error = episode
        .clone()
        .handle(DecisionCommand::RecordHumanIntervention(
            HumanIntervention {
                kind: InterventionKind::Override,
                selected_option_key: Some("customer-b".into()),
                actor_ref: "person:inventory-dri".into(),
                rationale: "".into(),
                reason_codes: vec![],
                missing_context: vec![],
                evidence_refs: vec![],
                intervened_at: Utc.with_ymd_and_hms(2026, 9, 13, 12, 2, 0).unwrap(),
            },
        ))
        .expect_err("an unexplained override must be refused");
    assert_eq!(error.code, "intervention_reason_required");

    let (episode, event) = episode
        .handle(DecisionCommand::RecordHumanIntervention(
            HumanIntervention {
                kind: InterventionKind::Override,
                selected_option_key: Some("customer-b".into()),
                actor_ref: "person:inventory-dri".into(),
                rationale: "Customer B has an unrecorded renewal commitment at risk.".into(),
                reason_codes: vec![InterventionReasonCode::MissingContext],
                missing_context: vec![MissingContext {
                    key: "renewal_commitment".into(),
                    detail: "Executive renewal commitment was absent from the decision context."
                        .into(),
                    evidence_ref: Some("crm-note:customer-b:renewal".into()),
                }],
                evidence_refs: vec!["crm-note:customer-b:renewal".into()],
                intervened_at: Utc.with_ymd_and_hms(2026, 9, 13, 12, 2, 0).unwrap(),
            },
        ))
        .expect("explained override should be recorded");
    assert_eq!(event.kind(), "human_intervention_recorded");

    let (episode, event) = episode
        .handle(DecisionCommand::Resolve(DecisionResolution {
            option_key: "customer-b".into(),
            mode: DecisionMode::Human,
            decided_by: "person:inventory-dri".into(),
            authority_ref: "approval:inventory-allocation:884".into(),
            decided_at: Utc.with_ymd_and_hms(2026, 9, 13, 12, 3, 0).unwrap(),
        }))
        .expect("the recorded intervention should support a human resolution");

    assert_eq!(event.kind(), "decision_resolved");
    let snapshot = episode.snapshot();
    assert_eq!(
        snapshot
            .resolution
            .as_ref()
            .map(|value| value.option_key.as_str()),
        Some("customer-b")
    );
    assert_eq!(snapshot.intervention_count, 1);
    assert_eq!(
        snapshot.latest_intervention.unwrap().missing_context[0].key,
        "renewal_commitment"
    );
    assert!(
        !snapshot.has_execution_authority,
        "an authority reference is evidence, not an executable grant"
    );
}

fn human_resolved_decision() -> DecisionEpisode {
    let episode = open_decision();
    let (episode, _) = episode
        .handle(DecisionCommand::RecordHumanIntervention(
            HumanIntervention {
                kind: InterventionKind::Override,
                selected_option_key: Some("customer-b".into()),
                actor_ref: "person:inventory-dri".into(),
                rationale: "Protect the renewal commitment.".into(),
                reason_codes: vec![InterventionReasonCode::MissingContext],
                missing_context: vec![MissingContext {
                    key: "renewal_commitment".into(),
                    detail: "Commitment was absent from the original context.".into(),
                    evidence_ref: Some("crm-note:customer-b:renewal".into()),
                }],
                evidence_refs: vec!["crm-note:customer-b:renewal".into()],
                intervened_at: Utc.with_ymd_and_hms(2026, 9, 13, 12, 2, 0).unwrap(),
            },
        ))
        .unwrap();
    episode
        .handle(DecisionCommand::Resolve(DecisionResolution {
            option_key: "customer-b".into(),
            mode: DecisionMode::Human,
            decided_by: "person:inventory-dri".into(),
            authority_ref: "approval:inventory-allocation:884".into(),
            decided_at: Utc.with_ymd_and_hms(2026, 9, 13, 12, 3, 0).unwrap(),
        }))
        .unwrap()
        .0
}

fn mature_outcome() -> OutcomeObservation {
    OutcomeObservation {
        observation_id: Uuid::from_u128(3),
        status: OutcomeStatus::Mature,
        summary: "Customer B renewed and the constrained order retained its expected margin."
            .into(),
        measures: vec![OutcomeMeasure {
            metric: "retained_margin".into(),
            value: OutcomeValue::Known {
                canonical_value: "125000.00".into(),
                unit: "money".into(),
                currency: Some("USD".into()),
                provenance: ProvenanceClass::Observed,
            },
        }],
        comparison: OutcomeComparison::NotEstablished,
        evidence_refs: vec!["erp-order:991".into(), "crm-renewal:551".into()],
        observed_at: Utc.with_ymd_and_hms(2026, 10, 2, 9, 0, 0).unwrap(),
        as_of: Utc.with_ymd_and_hms(2026, 10, 2, 9, 5, 0).unwrap(),
    }
}

#[test]
fn mature_outcome_can_propose_learning_but_never_activate_it() {
    let error = open_decision()
        .handle(DecisionCommand::ObserveOutcome(mature_outcome()))
        .expect_err("an unresolved choice has no attributable decision outcome");
    assert_eq!(error.code, "resolution_required");

    let (episode, event) = human_resolved_decision()
        .handle(DecisionCommand::ObserveOutcome(mature_outcome()))
        .expect("mature evidence should attach to a resolved decision");
    assert_eq!(event.kind(), "outcome_observed");

    let (episode, event) = episode
        .handle(DecisionCommand::ProposeLearning(LearningProposal {
            proposal_id: Uuid::from_u128(4),
            target_policy_ref: "inventory-allocation.v3".into(),
            hypothesis: "Renewal commitments should be an explicit allocation feature.".into(),
            change_summary: "Add verified renewal-risk evidence to the allocation context.".into(),
            evidence_refs: vec!["decision-outcome:3".into()],
            proposed_at: Utc.with_ymd_and_hms(2026, 10, 2, 9, 6, 0).unwrap(),
        }))
        .expect("mature outcomes may generate reviewable learning proposals");

    assert_eq!(event.kind(), "learning_proposed");
    let snapshot = episode.snapshot();
    assert_eq!(snapshot.mature_outcome_count, 1);
    assert_eq!(snapshot.learning_proposals.len(), 1);
    assert_eq!(
        snapshot.learning_proposals[0].activation_status,
        LearningActivationStatus::Proposed
    );
    assert!(!snapshot.has_execution_authority);
}

#[test]
fn outcome_observation_cannot_substitute_a_post_hoc_metric() {
    let mut outcome = mature_outcome();
    outcome.measures[0].metric = "agent_task_count".into();

    let error = human_resolved_decision()
        .handle(DecisionCommand::ObserveOutcome(outcome))
        .expect_err("observed success must use the measure declared before the choice");

    assert_eq!(error.code, "outcome_metric_not_predeclared");
}
