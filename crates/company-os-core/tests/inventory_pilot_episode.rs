//! An inventory pilot decision record becomes a replay-valid Decision Episode.

use chrono::{DateTime, Duration, TimeZone, Utc};
use company_os_core::decision_episode::{
    DecisionEvent, DecisionMode, OutcomeComparison, OutcomeStatus, OutcomeValue, ProvenanceClass,
};
use company_os_core::inventory_pilot_episode::{
    decision_key, episode_document, open_decision, resolution_commands, EpisodeBinding,
    EpisodeTimeline, BASELINE_OPTION, OPERATOR_OVERRIDE_OPTION,
};
use company_os_decision_engine::inventory::{DemandModel, InventoryPolicyProblem};
use company_os_decision_engine::pilot::{
    self, ActionInput, BaselinePolicy, DecisionRecord, PilotSetup, PilotState, SourceSnapshot,
};
use uuid::Uuid;

fn problem() -> InventoryPolicyProblem {
    InventoryPolicyProblem {
        item: "SKU-PILOT".into(),
        demand: DemandModel::Normal {
            mean: 100.0,
            std_dev: 12.0,
        },
        lead_time_periods: 1,
        review_period_periods: 1,
        unit_cost: 8.0,
        holding_cost_per_unit: 0.5,
        shortage_cost_per_unit: 6.0,
        target_service_level: None,
        on_hand: 150.0,
        on_order: 0.0,
        capacity_max_units: None,
        scenario_count: 2_000,
        currency: "CAD".into(),
    }
}

fn setup() -> PilotSetup {
    PilotSetup {
        pilot_ref: "pilot:sku-pilot:2026q4".into(),
        source_snapshot: SourceSnapshot {
            source_ref: "erp:sales_lines:export-2026-09-28".into(),
            content_digest: format!("sha256:{}", "cd".repeat(32)),
            as_of: "2026-09-28T00:00:00Z".into(),
            demand_definition: "units shipped per period, returns excluded".into(),
            period_definition: "ISO week".into(),
        },
        baseline: BaselinePolicy::FixedOrderUpTo {
            order_up_to: 80.0,
            description: "current reorder rule".into(),
        },
        holding_cost_per_unit_period: 0.25,
        min_periods_for_comparison: 1,
        initial_pipeline: Vec::new(),
    }
}

fn closed_record(extra_units: f64) -> DecisionRecord {
    let state = pilot::start(problem(), setup()).unwrap();
    let recommended = state.open_record.recommended_order_quantity();
    let executed = recommended + extra_units;
    let state: PilotState = pilot::record_action(
        state,
        ActionInput {
            executed_order_quantity: executed,
            actor_ref: "user:buyer".into(),
            approval_ref: (executed > 0.0).then(|| "approval:0".into()),
            action_ref: (executed > 0.0).then(|| "po:0".into()),
            override_reason: (extra_units != 0.0).then(|| "supplier minimum order".into()),
        },
    )
    .unwrap();
    pilot::observe(state, 104.0)
        .unwrap()
        .closed_records
        .remove(0)
}

fn at(hour: i64) -> DateTime<Utc> {
    Utc.with_ymd_and_hms(2026, 10, 5, 0, 0, 0).unwrap() + Duration::hours(hour)
}

fn binding() -> EpisodeBinding {
    EpisodeBinding {
        episode_id: Uuid::from_u128(1),
        company_id: Uuid::from_u128(2),
        task_id: None,
        goal_id: None,
        dri_ref: "user:buyer".into(),
        opened_by: "agent:inventory".into(),
        opened_at: at(0),
        outcome_horizon_at: at(24 * 7),
    }
}

fn timeline() -> EpisodeTimeline {
    EpisodeTimeline {
        recommended_at: at(1),
        decided_at: at(2),
        observation_id: Uuid::from_u128(3),
        observed_at: at(24 * 7),
        as_of: at(24 * 7),
        status: OutcomeStatus::Mature,
    }
}

#[test]
fn the_episode_binds_the_record_digest_and_seals_candidates_and_baseline() {
    let record = closed_record(0.0);
    let open = open_decision(&record, &binding()).unwrap();
    assert_eq!(open.context_digest, record.decision_digest);
    for candidate in &record.proof.candidates {
        assert!(open
            .alternatives
            .iter()
            .any(|option| option.key == candidate.label));
    }
    assert!(open
        .alternatives
        .iter()
        .any(|option| option.key == BASELINE_OPTION));
    assert!(open
        .expected_outcomes
        .iter()
        .any(|outcome| outcome.metric == "baseline_total_cost"));
    assert_eq!(
        decision_key(&record),
        "inventory_pilot:pilot:sku-pilot:2026q4:period:0"
    );
}

#[test]
fn a_followed_recommendation_replays_as_an_automated_decision_with_a_baseline_outcome() {
    let record = closed_record(0.0);
    let document = episode_document(&record, &binding(), &timeline()).unwrap();
    let snapshot = document.replay().unwrap().snapshot();
    assert_eq!(
        snapshot.recommended_option_key.as_deref(),
        Some(record.proof.decision.candidate_label.as_str())
    );
    let resolution = snapshot.resolution.unwrap();
    assert_eq!(resolution.mode, DecisionMode::Automated);
    assert_eq!(resolution.authority_ref, "approval:0");
    assert_eq!(snapshot.intervention_count, 0);
    assert_eq!(snapshot.mature_outcome_count, 1);
    assert!(!snapshot.has_execution_authority);

    let observation = document
        .events
        .iter()
        .find_map(|event| match event {
            DecisionEvent::OutcomeObserved(observation) => Some(observation),
            _ => None,
        })
        .unwrap();
    assert!(matches!(
        observation.comparison,
        OutcomeComparison::Baseline { .. }
    ));
    let provenance = |metric: &str| {
        observation
            .measures
            .iter()
            .find(|measure| measure.metric == metric)
            .and_then(|measure| match &measure.value {
                OutcomeValue::Known { provenance, .. } => Some(*provenance),
                OutcomeValue::Unknown { .. } => None,
            })
            .unwrap_or_else(|| panic!("{metric} measured"))
    };
    assert_eq!(provenance("shortage_cost"), ProvenanceClass::Derived);
    assert_eq!(
        provenance("baseline_shortage_cost"),
        ProvenanceClass::Estimated
    );
    assert_eq!(provenance("override_rate"), ProvenanceClass::Observed);
}

#[test]
fn an_override_replays_as_a_human_decision_with_its_intervention() {
    let record = closed_record(25.0);
    let document = episode_document(&record, &binding(), &timeline()).unwrap();
    let snapshot = document.replay().unwrap().snapshot();
    assert_eq!(snapshot.intervention_count, 1);
    let intervention = snapshot.latest_intervention.unwrap();
    assert_eq!(intervention.actor_ref, "user:buyer");
    assert!(intervention.rationale.contains("supplier minimum order"));
    let resolution = snapshot.resolution.unwrap();
    assert_eq!(resolution.mode, DecisionMode::Human);
    assert_eq!(resolution.option_key, OPERATOR_OVERRIDE_OPTION);
}

#[test]
fn a_record_without_action_evidence_cannot_be_resolved() {
    let state = pilot::start(problem(), setup()).unwrap();
    let error = resolution_commands(&state.open_record, at(2)).unwrap_err();
    assert!(error.contains("action evidence"), "{error}");
}

#[test]
fn a_mature_outcome_before_the_horizon_is_rejected_by_the_episode_rules() {
    let record = closed_record(0.0);
    let early = EpisodeTimeline {
        observed_at: at(3),
        as_of: at(3),
        ..timeline()
    };
    let error = episode_document(&record, &binding(), &early).unwrap_err();
    assert!(error.contains("outcome_horizon_not_reached"), "{error}");
}
