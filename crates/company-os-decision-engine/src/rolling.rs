//! Rolling-horizon re-optimization.
//!
//! `start` makes the first decision; each `observe` records the realized
//! demand against the forecast the decision rested on, advances inventory
//! dynamics (arrivals, consumption, shortage), updates the demand model from
//! the observation, and re-solves. The state is a serializable value the
//! caller carries between calls, so a governed run can persist it as a
//! receipt and a reviewer can replay any step. Calibration in each proof
//! says how well the forecasts have been doing, which is the evidence that
//! decides whether the loop should keep being trusted.

use crate::inventory::{self, DemandModel, InventoryPolicyProblem};
use crate::stats::{mean, round};
use crate::{Calibration, DecisionProof, ROLLING_STATE_SCHEMA};
use serde::{Deserialize, Serialize};

const MAX_EMPIRICAL_WINDOW: usize = 500;
const MIN_STD_DEV_RATIO: f64 = 0.02;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PipelineOrder {
    pub arrives_at_period: u32,
    pub quantity: f64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Observation {
    pub period: u32,
    pub forecast_mean: f64,
    pub forecast_p10: f64,
    pub forecast_p90: f64,
    pub realized: f64,
    pub shortage_units: f64,
    pub on_hand_after: f64,
}

fn default_alpha() -> f64 {
    0.3
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RollingHorizonState {
    pub schema: String,
    pub problem: InventoryPolicyProblem,
    pub period: u32,
    #[serde(default)]
    pub pipeline: Vec<PipelineOrder>,
    #[serde(default)]
    pub observations: Vec<Observation>,
    /// Exponential-smoothing weight for parametric demand models.
    #[serde(default = "default_alpha")]
    pub smoothing_alpha: f64,
    #[serde(default)]
    pub cumulative_shortage_units: f64,
    #[serde(default)]
    pub cumulative_holding_units: f64,
}

impl RollingHorizonState {
    fn validate(&self) -> Result<(), String> {
        if self.schema != ROLLING_STATE_SCHEMA {
            return Err(format!(
                "expected rolling state schema {ROLLING_STATE_SCHEMA}"
            ));
        }
        if !(0.0..=1.0).contains(&self.smoothing_alpha) {
            return Err("smoothing_alpha must be in [0, 1]".into());
        }
        self.problem.validate()
    }

    fn place_order(&mut self, quantity: f64) {
        if quantity > 0.0 {
            self.pipeline.push(PipelineOrder {
                arrives_at_period: self.period + self.problem.lead_time_periods,
                quantity,
            });
            self.problem.on_order += quantity;
        }
    }
}

pub fn start(
    problem: InventoryPolicyProblem,
) -> Result<(RollingHorizonState, DecisionProof), String> {
    let mut state = RollingHorizonState {
        schema: ROLLING_STATE_SCHEMA.into(),
        problem,
        period: 0,
        pipeline: Vec::new(),
        observations: Vec::new(),
        smoothing_alpha: default_alpha(),
        cumulative_shortage_units: 0.0,
        cumulative_holding_units: 0.0,
    };
    state.validate()?;
    let mut proof = inventory::solve(&state.problem)?;
    state.place_order(proof.decision.order_quantity_now);
    proof.calibration = Some(calibration(&state.observations));
    Ok((state, proof))
}

/// Replace the order the loop placed at the current period with the quantity
/// that was actually executed. `start` and `observe` place the *recommended*
/// order; when an approver changes or declines it, the pipeline must carry
/// what really happened or every later period simulates a fiction.
pub fn amend_current_order(
    state: &mut RollingHorizonState,
    executed_quantity: f64,
) -> Result<(), String> {
    if !executed_quantity.is_finite() || executed_quantity < 0.0 {
        return Err("executed_quantity must be finite and non-negative".into());
    }
    let placed_now = state.period + state.problem.lead_time_periods;
    let mut removed = 0.0;
    state.pipeline.retain(|order| {
        if order.arrives_at_period == placed_now {
            removed += order.quantity;
            false
        } else {
            true
        }
    });
    state.problem.on_order = (state.problem.on_order - removed).max(0.0);
    state.place_order(executed_quantity);
    Ok(())
}

pub fn observe(
    mut state: RollingHorizonState,
    realized_demand: f64,
) -> Result<(RollingHorizonState, DecisionProof), String> {
    state.validate()?;
    if !realized_demand.is_finite() || realized_demand < 0.0 {
        return Err("realized_demand must be finite and non-negative".into());
    }

    // The forecast the last decision rested on, scored before it is updated.
    let forecast_mean = state.problem.demand.per_period_mean();
    let forecast_p10 = state.problem.demand.per_period_quantile(0.10);
    let forecast_p90 = state.problem.demand.per_period_quantile(0.90);

    state.period += 1;
    let period = state.period;
    let (arrived, pending): (Vec<PipelineOrder>, Vec<PipelineOrder>) = state
        .pipeline
        .drain(..)
        .partition(|order| order.arrives_at_period <= period);
    state.pipeline = pending;
    for order in arrived {
        state.problem.on_hand += order.quantity;
        state.problem.on_order = (state.problem.on_order - order.quantity).max(0.0);
    }

    let shortage = (realized_demand - state.problem.on_hand).max(0.0);
    state.problem.on_hand = (state.problem.on_hand - realized_demand).max(0.0);
    state.cumulative_shortage_units += shortage;
    state.cumulative_holding_units += state.problem.on_hand;
    state.observations.push(Observation {
        period,
        forecast_mean: round(forecast_mean, 3),
        forecast_p10: round(forecast_p10, 3),
        forecast_p90: round(forecast_p90, 3),
        realized: realized_demand,
        shortage_units: round(shortage, 3),
        on_hand_after: round(state.problem.on_hand, 3),
    });

    update_demand_model(
        &mut state.problem.demand,
        realized_demand,
        state.smoothing_alpha,
    );

    let mut proof = inventory::solve(&state.problem)?;
    state.place_order(proof.decision.order_quantity_now);
    for assumption in proof.assumptions.iter_mut() {
        if assumption.key == "demand" || assumption.key == "on_hand" || assumption.key == "on_order"
        {
            assumption.source = "caller_assumption_updated_by_observations".into();
        }
    }
    proof.calibration = Some(calibration(&state.observations));
    Ok((state, proof))
}

fn update_demand_model(model: &mut DemandModel, realized: f64, alpha: f64) {
    match model {
        DemandModel::Empirical { samples } => {
            samples.push(realized);
            if samples.len() > MAX_EMPIRICAL_WINDOW {
                let excess = samples.len() - MAX_EMPIRICAL_WINDOW;
                samples.drain(..excess);
            }
        }
        DemandModel::Normal { mean, std_dev } => {
            let error = realized - *mean;
            *mean = (*mean + alpha * error).max(0.0);
            let variance = (1.0 - alpha) * *std_dev * *std_dev + alpha * error * error;
            *std_dev = variance.sqrt().max(*mean * MIN_STD_DEV_RATIO);
        }
        DemandModel::LogNormal { median, sigma } => {
            let log_realized = realized.max(1e-9).ln();
            let mut log_median = median.ln();
            let error = log_realized - log_median;
            log_median += alpha * error;
            let variance = (1.0 - alpha) * *sigma * *sigma + alpha * error * error;
            *median = log_median.exp();
            *sigma = variance.sqrt().max(MIN_STD_DEV_RATIO);
        }
    }
}

fn calibration(observations: &[Observation]) -> Calibration {
    if observations.is_empty() {
        return Calibration {
            observations: 0,
            mean_abs_pct_error: None,
            bias: None,
            coverage_80: None,
        };
    }
    let pct_errors: Vec<f64> = observations
        .iter()
        .filter(|o| o.realized > 0.0)
        .map(|o| ((o.realized - o.forecast_mean) / o.realized).abs())
        .collect();
    let bias = mean(
        &observations
            .iter()
            .map(|o| o.realized - o.forecast_mean)
            .collect::<Vec<_>>(),
    );
    let covered = observations
        .iter()
        .filter(|o| o.realized >= o.forecast_p10 && o.realized <= o.forecast_p90)
        .count();
    Calibration {
        observations: observations.len(),
        mean_abs_pct_error: (!pct_errors.is_empty()).then(|| round(mean(&pct_errors), 4)),
        bias: Some(round(bias, 3)),
        coverage_80: Some(round(covered as f64 / observations.len() as f64, 4)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn problem() -> InventoryPolicyProblem {
        InventoryPolicyProblem {
            item: "SKU-200".into(),
            demand: DemandModel::Normal {
                mean: 100.0,
                std_dev: 15.0,
            },
            lead_time_periods: 2,
            review_period_periods: 1,
            unit_cost: 5.0,
            holding_cost_per_unit: 1.0,
            shortage_cost_per_unit: 4.0,
            target_service_level: None,
            on_hand: 120.0,
            on_order: 0.0,
            capacity_max_units: None,
            scenario_count: 1_000,
            currency: "CAD".into(),
        }
    }

    #[test]
    fn start_places_the_first_order_into_the_pipeline() {
        let (state, proof) = start(problem()).expect("starts");
        assert_eq!(state.period, 0);
        assert_eq!(state.pipeline.len(), 1);
        assert_eq!(state.pipeline[0].arrives_at_period, 2);
        assert_eq!(
            state.pipeline[0].quantity,
            proof.decision.order_quantity_now
        );
        assert_eq!(state.problem.on_order, proof.decision.order_quantity_now);
        assert_eq!(proof.calibration.as_ref().map(|c| c.observations), Some(0));
    }

    #[test]
    fn orders_arrive_after_the_lead_time_and_demand_is_consumed() {
        let (state, first) = start(problem()).expect("starts");
        let ordered = first.decision.order_quantity_now;
        let (state, _) = observe(state, 100.0).expect("period 1");
        assert_eq!(
            state.problem.on_hand, 20.0,
            "120 on hand minus 100 realized"
        );
        assert_eq!(state.observations[0].shortage_units, 0.0);
        let (state, _) = observe(state, 100.0).expect("period 2");
        // The first order arrived at period 2 before consumption: 20 + ordered - 100.
        let expected_on_hand = (20.0 + ordered - 100.0).max(0.0);
        assert!((state.problem.on_hand - expected_on_hand).abs() < 1e-6);
        assert!(state.pipeline.iter().all(|o| o.arrives_at_period > 2));
    }

    #[test]
    fn persistently_higher_demand_raises_the_policy_and_shows_positive_bias() {
        let (mut state, first) = start(problem()).expect("starts");
        let mut last = first.clone();
        for _ in 0..6 {
            let (next, proof) = observe(state, 160.0).expect("observe");
            state = next;
            last = proof;
        }
        assert!(
            last.decision.order_up_to > first.decision.order_up_to + 50.0,
            "order-up-to {} should rise well above the initial {}",
            last.decision.order_up_to,
            first.decision.order_up_to
        );
        let calibration = last.calibration.expect("calibration present");
        assert_eq!(calibration.observations, 6);
        assert!(
            calibration.bias.unwrap() > 0.0,
            "forecasts under-shot, bias must be positive"
        );
        assert!(calibration.mean_abs_pct_error.unwrap() > 0.0);
        assert!(last
            .assumptions
            .iter()
            .any(|a| a.key == "demand" && a.source == "caller_assumption_updated_by_observations"));
    }

    #[test]
    fn well_calibrated_forecasts_report_full_interval_coverage() {
        let (mut state, _) = start(problem()).expect("starts");
        for realized in [100.0, 102.0, 98.0, 101.0] {
            let (next, _) = observe(state, realized).expect("observe");
            state = next;
        }
        let (_, proof) = observe(state, 99.0).expect("observe");
        assert_eq!(proof.calibration.unwrap().coverage_80, Some(1.0));
    }

    #[test]
    fn state_round_trips_through_json_and_replays_identically() {
        let (state, _) = start(problem()).expect("starts");
        let json = serde_json::to_string(&state).expect("serializes");
        let restored: RollingHorizonState = serde_json::from_str(&json).expect("deserializes");
        let (_, a) = observe(state, 110.0).expect("observe");
        let (_, b) = observe(restored, 110.0).expect("observe");
        assert_eq!(a, b);
    }

    #[test]
    fn empirical_models_grow_their_window_from_observations() {
        let mut p = problem();
        p.demand = DemandModel::Empirical {
            samples: vec![90.0, 110.0],
        };
        let (state, _) = start(p).expect("starts");
        let (state, _) = observe(state, 130.0).expect("observe");
        match &state.problem.demand {
            DemandModel::Empirical { samples } => assert_eq!(samples, &vec![90.0, 110.0, 130.0]),
            other => panic!("model changed shape: {other:?}"),
        }
    }

    #[test]
    fn negative_or_wrong_schema_input_is_refused() {
        let (state, _) = start(problem()).expect("starts");
        assert!(observe(state.clone(), -1.0)
            .unwrap_err()
            .contains("realized_demand"));
        let mut wrong = state;
        wrong.schema = "other".into();
        assert!(observe(wrong, 1.0).unwrap_err().contains("schema"));
    }
}
