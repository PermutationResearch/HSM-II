//! Inventory decision pilot: the Decide → Act → Measure → Learn → Re-solve
//! loop, exercised through its public API.

use company_os_decision_engine::inventory::{DemandModel, InventoryPolicyProblem};
use company_os_decision_engine::pilot::{
    self, ActionInput, BaselinePolicy, ComparisonStatus, MetricResult, PilotSetup, PilotState,
    SourceSnapshot, DEFINITIONS_VERSION,
};
use company_os_decision_engine::rolling::PipelineOrder;

const DEMAND: [f64; 6] = [104.0, 91.0, 118.0, 97.0, 110.0, 88.0];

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

fn setup(baseline_order_up_to: f64, min_periods: u32) -> PilotSetup {
    PilotSetup {
        pilot_ref: "pilot:sku-pilot:2026q4".into(),
        source_snapshot: SourceSnapshot {
            source_ref: "erp:sales_lines:export-2026-09-28".into(),
            content_digest: format!("sha256:{}", "ab".repeat(32)),
            as_of: "2026-09-28T00:00:00Z".into(),
            demand_definition: "units shipped per period, returns excluded".into(),
            period_definition: "ISO week, Monday 00:00 America/Toronto".into(),
        },
        baseline: BaselinePolicy::FixedOrderUpTo {
            order_up_to: baseline_order_up_to,
            description: "current reorder rule: top up to a fixed level".into(),
        },
        holding_cost_per_unit_period: 0.25,
        min_periods_for_comparison: min_periods,
        initial_pipeline: Vec::new(),
    }
}

/// Execute exactly what the engine recommended, with approval evidence.
fn follow(state: PilotState, period: usize) -> PilotState {
    let quantity = state.open_record.recommended_order_quantity();
    pilot::record_action(
        state,
        ActionInput {
            executed_order_quantity: quantity,
            actor_ref: "user:buyer".into(),
            approval_ref: (quantity > 0.0).then(|| format!("approval:{period}")),
            action_ref: (quantity > 0.0).then(|| format!("po:{period}")),
            override_reason: None,
        },
    )
    .expect("following the recommendation is always recordable")
}

fn run(baseline_order_up_to: f64, min_periods: u32) -> PilotState {
    let mut state = pilot::start(problem(), setup(baseline_order_up_to, min_periods)).unwrap();
    for (period, demand) in DEMAND.iter().enumerate() {
        state = follow(state, period);
        state = pilot::observe(state, *demand).unwrap();
    }
    state
}

#[test]
fn each_closed_record_carries_snapshot_definitions_assumptions_action_and_outcome() {
    let state = run(80.0, 3);
    assert_eq!(state.closed_records.len(), DEMAND.len());
    for (index, record) in state.closed_records.iter().enumerate() {
        assert_eq!(record.period, index as u32);
        assert_eq!(
            record.source_snapshot.source_ref,
            "erp:sales_lines:export-2026-09-28"
        );
        assert_eq!(record.definitions_version, DEFINITIONS_VERSION);
        assert!(!record.proof.assumptions.is_empty(), "assumptions recorded");
        assert!(record.proof.candidates.len() > 1, "alternatives recorded");
        assert!(
            record
                .proof
                .candidates
                .iter()
                .any(|candidate| candidate.label == record.proof.decision.candidate_label),
            "the adopted candidate is one of the recorded alternatives"
        );
        assert!(record.decision_digest.starts_with("sha256:"));
        let action = record.action.as_ref().expect("action evidence recorded");
        assert!(!action.overridden);
        let outcome = record.outcome.as_ref().expect("outcome recorded");
        assert_eq!(outcome.realized_demand, DEMAND[index]);
    }
    // Learning: every re-solve after the first rests on an updated model and
    // reports forecast calibration.
    let last = &state.closed_records[DEMAND.len() - 1].proof;
    assert_eq!(
        last.calibration.as_ref().unwrap().observations,
        DEMAND.len() - 1
    );
    assert!(last
        .assumptions
        .iter()
        .any(|assumption| assumption.source == "caller_assumption_updated_by_observations"));
}

#[test]
fn an_outcome_cannot_be_measured_before_the_action_is_recorded() {
    let state = pilot::start(problem(), setup(80.0, 1)).unwrap();
    let error = pilot::observe(state, 100.0).unwrap_err();
    assert!(error.contains("record_action"), "{error}");
}

#[test]
fn an_executed_order_needs_approval_and_action_references() {
    let state = pilot::start(problem(), setup(80.0, 1)).unwrap();
    let error = pilot::record_action(
        state,
        ActionInput {
            executed_order_quantity: 40.0,
            actor_ref: "user:buyer".into(),
            approval_ref: None,
            action_ref: Some("po:1".into()),
            override_reason: Some("supplier minimum".into()),
        },
    )
    .unwrap_err();
    assert!(error.contains("approval_ref"), "{error}");
}

#[test]
fn a_departure_from_the_recommendation_needs_a_reason_and_counts_as_an_override() {
    let state = pilot::start(problem(), setup(80.0, 1)).unwrap();
    let recommended = state.open_record.recommended_order_quantity();
    let changed = recommended + 25.0;
    let without_reason = ActionInput {
        executed_order_quantity: changed,
        actor_ref: "user:buyer".into(),
        approval_ref: Some("approval:0".into()),
        action_ref: Some("po:0".into()),
        override_reason: None,
    };
    let error = pilot::record_action(state.clone(), without_reason.clone()).unwrap_err();
    assert!(error.contains("override_reason"), "{error}");

    let state = pilot::record_action(
        state,
        ActionInput {
            override_reason: Some("supplier minimum order".into()),
            ..without_reason
        },
    )
    .unwrap();
    let state = pilot::observe(state, 100.0).unwrap();
    let action = state.closed_records[0].action.as_ref().unwrap();
    assert!(action.overridden);
    assert_eq!(action.executed_order_quantity, changed);
    let card = pilot::scorecard(&state).unwrap();
    assert_eq!(card.overrides, 1);
    assert_eq!(card.override_rate, Some(1.0));
}

#[test]
fn the_executed_quantity_not_the_recommendation_reaches_stock() {
    // Start empty so the first order matters: declining it leaves nothing to
    // sell in period 2, following it does not.
    let mut empty = problem();
    empty.on_hand = 0.0;
    let decline = |state: PilotState| {
        pilot::record_action(
            state,
            ActionInput {
                executed_order_quantity: 0.0,
                actor_ref: "user:buyer".into(),
                approval_ref: None,
                action_ref: None,
                override_reason: Some("budget freeze".into()),
            },
        )
        .unwrap()
    };
    let declined = pilot::start(empty.clone(), setup(0.0, 1)).unwrap();
    assert!(declined.open_record.recommended_order_quantity() > 0.0);
    let declined = pilot::observe(decline(declined), 100.0).unwrap();
    let declined = pilot::observe(decline(declined), 100.0).unwrap();

    let followed = pilot::start(empty, setup(0.0, 1)).unwrap();
    let followed = pilot::observe(follow(followed, 0), 100.0).unwrap();
    let followed = pilot::observe(follow(followed, 1), 100.0).unwrap();

    let second = |state: &PilotState| state.closed_records[1].outcome.clone().unwrap().engine;
    assert_eq!(second(&declined).served_units, 0.0);
    assert!(second(&followed).served_units > 0.0);
}

#[test]
fn a_setup_changed_mid_pilot_is_rejected() {
    let mut state = pilot::start(problem(), setup(80.0, 1)).unwrap();
    state.setup.baseline = BaselinePolicy::FixedOrderUpTo {
        order_up_to: 500.0,
        description: "a more generous baseline chosen after the fact".into(),
    };
    let error = pilot::record_action(
        state,
        ActionInput {
            executed_order_quantity: 0.0,
            actor_ref: "user:buyer".into(),
            approval_ref: None,
            action_ref: None,
            override_reason: Some("n/a".into()),
        },
    )
    .unwrap_err();
    assert!(error.contains("setup_digest"), "{error}");
}

#[test]
fn the_scorecard_compares_nothing_before_the_predeclared_period_count() {
    let state = run(80.0, 50);
    let card = pilot::scorecard(&state).unwrap();
    assert_eq!(card.status, ComparisonStatus::InsufficientPeriods);
    assert!(card.comparisons.is_empty());
}

#[test]
fn an_understocked_baseline_loses_on_service_and_shortage_but_not_on_working_capital() {
    let card = pilot::scorecard(&run(60.0, 3)).unwrap();
    let result = |metric: &str| {
        card.comparisons
            .iter()
            .find(|comparison| comparison.metric == metric)
            .unwrap_or_else(|| panic!("{metric} compared"))
            .result
    };
    assert_eq!(result("fill_rate"), MetricResult::EngineBetter);
    assert_eq!(result("shortage_cost"), MetricResult::EngineBetter);
    assert_eq!(
        result("average_working_capital"),
        MetricResult::BaselineBetter
    );
    assert_eq!(card.status, ComparisonStatus::Mixed);
}

#[test]
fn the_scorecard_never_awards_itself_a_claim_level() {
    let card = pilot::scorecard(&run(60.0, 1)).unwrap();
    assert_eq!(card.claim.earned_claim_level, "none");
    assert_eq!(card.claim.status, "capability_under_evaluation");
    assert!(card
        .claim
        .prohibited_claims
        .iter()
        .any(|claim| claim == "Company OS improves later decisions"));
}

#[test]
fn the_pilot_replays_identically_from_the_same_inputs() {
    let first = run(80.0, 3);
    let second = run(80.0, 3);
    assert_eq!(first, second);
    assert_eq!(
        pilot::scorecard(&first).unwrap(),
        pilot::scorecard(&second).unwrap()
    );
    let json = serde_json::to_value(&first).unwrap();
    let back: PilotState = serde_json::from_value(json).unwrap();
    assert_eq!(back, first);
}

#[test]
fn outstanding_orders_at_start_must_match_on_order_and_arrive_in_time() {
    let mut with_pipeline = problem();
    with_pipeline.lead_time_periods = 3;
    with_pipeline.on_order = 50.0;
    let mut bad = setup(80.0, 1);
    bad.initial_pipeline = vec![PipelineOrder {
        arrives_at_period: 1,
        quantity: 20.0,
    }];
    assert!(pilot::start(with_pipeline.clone(), bad)
        .unwrap_err()
        .contains("sum to the problem's on_order"));

    let mut good = setup(80.0, 1);
    good.initial_pipeline = vec![PipelineOrder {
        arrives_at_period: 2,
        quantity: 50.0,
    }];
    let state = pilot::start(with_pipeline, good).unwrap();
    assert!(state
        .rolling
        .pipeline
        .iter()
        .any(|order| order.arrives_at_period == 2 && order.quantity == 50.0));
}

mod json_entry_point {
    use super::*;
    use serde_json::{json, Value};

    fn call(params: Value) -> Value {
        pilot::handle(&params).unwrap_or_else(|error| panic!("{error}"))
    }

    fn started() -> Value {
        call(json!({
            "pilot_action": "start",
            "inventory": serde_json::to_value(problem()).unwrap(),
            "pilot_setup": serde_json::to_value(setup(80.0, 1)).unwrap(),
        }))
    }

    #[test]
    fn a_full_period_round_trips_through_json_state() {
        let started = started();
        assert_eq!(started["schema"], pilot::RESPONSE_SCHEMA);
        assert_eq!(started["scorecard"]["status"], "insufficient_periods");
        let recommended = started["open_record"]["proof"]["decision"]["order_quantity_now"]
            .as_f64()
            .unwrap();

        let acted = call(json!({
            "pilot_action": "record_action",
            "state": started["state"],
            "action": {
                "executed_order_quantity": recommended,
                "actor_ref": "user:buyer",
                "approval_ref": "approval:0",
                "action_ref": "po:0",
            },
        }));
        assert_eq!(acted["open_record"]["action"]["overridden"], false);

        let observed = call(json!({
            "pilot_action": "observe",
            "state": acted["state"],
            "realized_demand": 104.0,
        }));
        assert_eq!(
            observed["closed_record"]["outcome"]["realized_demand"],
            104.0
        );
        assert_eq!(observed["open_record"]["period"], 1);
        assert_eq!(observed["scorecard"]["periods"], 1);
        assert_eq!(observed["scorecard"]["claim"]["earned_claim_level"], "none");

        let card = call(json!({"pilot_action": "scorecard", "state": observed["state"]}));
        assert_eq!(card["scorecard"], observed["scorecard"]);
        assert!(card.get("closed_record").is_none());
    }

    #[test]
    fn a_missing_input_or_unknown_action_is_an_error() {
        let missing =
            pilot::handle(&json!({"pilot_action": "observe", "realized_demand": 1.0})).unwrap_err();
        assert!(missing.contains("state is required"), "{missing}");
        let unknown = pilot::handle(&json!({"pilot_action": "execute"})).unwrap_err();
        assert!(unknown.contains("unsupported pilot_action"), "{unknown}");
    }

    #[test]
    fn a_tampered_state_is_refused_even_for_a_read_only_scorecard() {
        let mut state = started()["state"].clone();
        state["setup"]["baseline"]["order_up_to"] = json!(500.0);
        let error =
            pilot::handle(&json!({"pilot_action": "scorecard", "state": state})).unwrap_err();
        assert!(error.contains("setup_digest"), "{error}");
    }
}
