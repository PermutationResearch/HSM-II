//! Demand, inventory and service-level policy under uncertainty.
//!
//! The policy is an order-up-to (base-stock) level `S` over the protection
//! interval (lead time + review period). Demand over that interval is
//! sampled deterministically from the caller's demand model, every candidate
//! `S` on a service-level grid is evaluated by sample average, and the
//! engine picks the lowest expected holding-plus-shortage cost (or the
//! cheapest candidate that meets a stated service target). The only action
//! it proposes is a purchase order for `S - inventory position`.

use crate::stats::{mean, normal_quantile, quantile_sorted, round, SplitMix64};
use crate::{
    assumptions_from, input_digest, CandidateEvaluation, Decision, DecisionProof, ProblemKind,
    ProposedAction, ScenarioSummary, Sensitivity, ENGINE_VERSION, PROOF_SCHEMA,
};
use serde::{Deserialize, Serialize};

const SERVICE_LEVEL_GRID: &[f64] = &[
    0.50, 0.60, 0.70, 0.80, 0.85, 0.90, 0.925, 0.95, 0.975, 0.99, 0.995,
];
const MAX_SCENARIOS: u32 = 20_000;
const MAX_EMPIRICAL_SAMPLES: usize = 10_000;

/// Per-period demand. Caller values are assumptions; the engine does not
/// look at company data.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum DemandModel {
    /// Historical per-period observations, resampled with replacement.
    Empirical { samples: Vec<f64> },
    /// Normal per-period demand, truncated at zero when sampled.
    Normal { mean: f64, std_dev: f64 },
    /// Log-normal per-period demand: `median` and log-space `sigma`.
    LogNormal { median: f64, sigma: f64 },
}

impl DemandModel {
    pub fn per_period_mean(&self) -> f64 {
        match self {
            DemandModel::Empirical { samples } => mean(samples),
            DemandModel::Normal { mean, .. } => *mean,
            DemandModel::LogNormal { median, sigma } => median * (sigma * sigma / 2.0).exp(),
        }
    }

    /// Per-period quantile, used by the rolling loop to score its forecasts.
    pub fn per_period_quantile(&self, p: f64) -> f64 {
        match self {
            DemandModel::Empirical { samples } => {
                let mut sorted = samples.clone();
                sorted.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
                if sorted.is_empty() {
                    0.0
                } else {
                    quantile_sorted(&sorted, p)
                }
            }
            DemandModel::Normal { mean, std_dev } => (mean + std_dev * normal_quantile(p)).max(0.0),
            DemandModel::LogNormal { median, sigma } => {
                (median.ln() + sigma * normal_quantile(p)).exp()
            }
        }
    }

    fn validate(&self) -> Result<(), String> {
        match self {
            DemandModel::Empirical { samples } => {
                if samples.is_empty() {
                    return Err("demand.samples must contain at least one observation".into());
                }
                if samples.len() > MAX_EMPIRICAL_SAMPLES {
                    return Err(format!(
                        "demand.samples is capped at {MAX_EMPIRICAL_SAMPLES} observations"
                    ));
                }
                if samples
                    .iter()
                    .any(|value| !value.is_finite() || *value < 0.0)
                {
                    return Err("demand.samples must be finite and non-negative".into());
                }
            }
            DemandModel::Normal { mean, std_dev } => {
                if !mean.is_finite() || *mean < 0.0 || !std_dev.is_finite() || *std_dev < 0.0 {
                    return Err(
                        "demand.mean and demand.std_dev must be finite and non-negative".into(),
                    );
                }
            }
            DemandModel::LogNormal { median, sigma } => {
                if !median.is_finite() || *median <= 0.0 || !sigma.is_finite() || *sigma < 0.0 {
                    return Err(
                        "demand.median must be positive and demand.sigma non-negative".into(),
                    );
                }
            }
        }
        Ok(())
    }
}

fn default_review_period() -> u32 {
    1
}
fn default_scenario_count() -> u32 {
    2_000
}
fn default_currency() -> String {
    "CAD".into()
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct InventoryPolicyProblem {
    pub item: String,
    pub demand: DemandModel,
    pub lead_time_periods: u32,
    #[serde(default = "default_review_period")]
    pub review_period_periods: u32,
    pub unit_cost: f64,
    /// Cost of carrying one unit through one protection interval.
    pub holding_cost_per_unit: f64,
    /// Cost of one unit of unmet demand (lost margin, expediting, penalty).
    pub shortage_cost_per_unit: f64,
    /// Optional cycle-service-level floor; when set it overrides the pure
    /// cost trade-off and the engine picks the cheapest candidate meeting it.
    #[serde(default)]
    pub target_service_level: Option<f64>,
    #[serde(default)]
    pub on_hand: f64,
    #[serde(default)]
    pub on_order: f64,
    /// Ceiling on the order-up-to level (storage, budget, shelf life).
    #[serde(default)]
    pub capacity_max_units: Option<f64>,
    #[serde(default = "default_scenario_count")]
    pub scenario_count: u32,
    #[serde(default = "default_currency")]
    pub currency: String,
}

impl InventoryPolicyProblem {
    pub fn validate(&self) -> Result<(), String> {
        if self.item.trim().is_empty() {
            return Err("item is required".into());
        }
        self.demand.validate()?;
        if self.review_period_periods == 0 {
            return Err("review_period_periods must be at least 1".into());
        }
        for (name, value) in [
            ("unit_cost", self.unit_cost),
            ("holding_cost_per_unit", self.holding_cost_per_unit),
            ("shortage_cost_per_unit", self.shortage_cost_per_unit),
            ("on_hand", self.on_hand),
            ("on_order", self.on_order),
        ] {
            if !value.is_finite() || value < 0.0 {
                return Err(format!("{name} must be finite and non-negative"));
            }
        }
        if self.holding_cost_per_unit == 0.0
            && self.shortage_cost_per_unit == 0.0
            && self.target_service_level.is_none()
        {
            return Err(
                "set holding_cost_per_unit or shortage_cost_per_unit, or a target_service_level"
                    .into(),
            );
        }
        if let Some(target) = self.target_service_level {
            if !(0.0..1.0).contains(&target) {
                return Err("target_service_level must be in [0, 1)".into());
            }
        }
        if let Some(capacity) = self.capacity_max_units {
            if !capacity.is_finite() || capacity < 0.0 {
                return Err("capacity_max_units must be finite and non-negative".into());
            }
        }
        if self.scenario_count == 0 || self.scenario_count > MAX_SCENARIOS {
            return Err(format!(
                "scenario_count must be between 1 and {MAX_SCENARIOS}"
            ));
        }
        Ok(())
    }

    pub fn protection_interval(&self) -> u32 {
        self.lead_time_periods + self.review_period_periods
    }

    pub fn inventory_position(&self) -> f64 {
        self.on_hand + self.on_order
    }
}

/// Sorted demand-over-protection-interval scenarios plus how they were drawn.
pub(crate) struct ScenarioSet {
    pub sorted: Vec<f64>,
    pub sampling: &'static str,
}

pub(crate) fn sample_protection_demand(
    problem: &InventoryPolicyProblem,
    digest: &str,
) -> ScenarioSet {
    let periods = problem.protection_interval() as f64;
    let n = problem.scenario_count as usize;
    let mut rng = SplitMix64::from_digest(digest);
    let (mut samples, sampling): (Vec<f64>, &'static str) = match &problem.demand {
        DemandModel::Normal { mean, std_dev } => {
            let interval_mean = mean * periods;
            let interval_sd = std_dev * periods.sqrt();
            (
                (0..n)
                    .map(|i| {
                        let p = (i as f64 + 0.5) / n as f64;
                        (interval_mean + interval_sd * normal_quantile(p)).max(0.0)
                    })
                    .collect(),
                "stratified_inverse_cdf",
            )
        }
        DemandModel::LogNormal { median, sigma } => (
            (0..n)
                .map(|_| {
                    (0..problem.protection_interval())
                        .map(|_| (median.ln() + sigma * normal_quantile(rng.uniform_open())).exp())
                        .sum()
                })
                .collect(),
            "splitmix64_lognormal_sum",
        ),
        DemandModel::Empirical { samples: history } => (
            (0..n)
                .map(|_| {
                    (0..problem.protection_interval())
                        .map(|_| history[rng.index(history.len())])
                        .sum()
                })
                .collect(),
            "splitmix64_bootstrap_sum",
        ),
    };
    samples.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
    ScenarioSet {
        sorted: samples,
        sampling,
    }
}

fn evaluate(
    problem: &InventoryPolicyProblem,
    sorted: &[f64],
    order_up_to: f64,
    label: &str,
) -> CandidateEvaluation {
    let n = sorted.len() as f64;
    let mut holding = 0.0;
    let mut shortage = 0.0;
    let mut covered = 0usize;
    for demand in sorted {
        holding += (order_up_to - demand).max(0.0);
        shortage += (demand - order_up_to).max(0.0);
        if *demand <= order_up_to {
            covered += 1;
        }
    }
    let expected_holding = holding / n;
    let expected_shortage = shortage / n;
    let demand_mean = mean(sorted);
    let fill_rate = if demand_mean > 0.0 {
        (1.0 - expected_shortage / demand_mean).clamp(0.0, 1.0)
    } else {
        1.0
    };
    CandidateEvaluation {
        label: label.into(),
        order_up_to: round(order_up_to, 3),
        cycle_service_level: round(covered as f64 / n, 4),
        fill_rate: round(fill_rate, 4),
        expected_holding_units: round(expected_holding, 3),
        expected_shortage_units: round(expected_shortage, 3),
        expected_cost: round(
            expected_holding * problem.holding_cost_per_unit
                + expected_shortage * problem.shortage_cost_per_unit,
            2,
        ),
    }
}

pub fn solve(problem: &InventoryPolicyProblem) -> Result<DecisionProof, String> {
    problem.validate()?;
    let digest = input_digest(problem)?;
    let scenarios = sample_protection_demand(problem, &digest);
    Ok(solve_with_scenarios(problem, &digest, &scenarios))
}

pub(crate) fn solve_with_scenarios(
    problem: &InventoryPolicyProblem,
    digest: &str,
    scenarios: &ScenarioSet,
) -> DecisionProof {
    let sorted = &scenarios.sorted;
    let cost_total = problem.holding_cost_per_unit + problem.shortage_cost_per_unit;
    let critical_fractile = if cost_total > 0.0 {
        Some(problem.shortage_cost_per_unit / cost_total)
    } else {
        None
    };

    let mut grid: Vec<(f64, String)> = SERVICE_LEVEL_GRID
        .iter()
        .map(|sl| (*sl, format!("service_level_{sl}")))
        .collect();
    if let Some(cf) = critical_fractile {
        grid.push((cf, format!("critical_fractile_{}", round(cf, 4))));
    }
    if let Some(target) = problem.target_service_level {
        grid.push((target, format!("target_service_level_{target}")));
    }
    grid.sort_by(|a, b| a.0.partial_cmp(&b.0).unwrap_or(std::cmp::Ordering::Equal));
    grid.dedup_by(|a, b| (a.0 - b.0).abs() < 1e-9);

    let mut candidates: Vec<CandidateEvaluation> = grid
        .iter()
        .map(|(sl, label)| evaluate(problem, sorted, quantile_sorted(sorted, *sl), label))
        .collect();
    candidates.dedup_by(|a, b| (a.order_up_to - b.order_up_to).abs() < 1e-9);

    let mut flags = Vec::new();
    let chosen_index = match problem.target_service_level {
        Some(target) => {
            let meeting: Vec<usize> = candidates
                .iter()
                .enumerate()
                .filter(|(_, c)| c.cycle_service_level + 1e-9 >= target)
                .map(|(i, _)| i)
                .collect();
            if meeting.is_empty() {
                flags.push("target_service_level_unmet".into());
                candidates.len() - 1
            } else {
                meeting
                    .into_iter()
                    .min_by(|a, b| {
                        candidates[*a]
                            .expected_cost
                            .partial_cmp(&candidates[*b].expected_cost)
                            .unwrap_or(std::cmp::Ordering::Equal)
                    })
                    .unwrap_or(0)
            }
        }
        None => (0..candidates.len())
            .min_by(|a, b| {
                candidates[*a]
                    .expected_cost
                    .partial_cmp(&candidates[*b].expected_cost)
                    .unwrap_or(std::cmp::Ordering::Equal)
            })
            .unwrap_or(0),
    };

    let mut chosen = candidates[chosen_index].clone();
    if let Some(capacity) = problem.capacity_max_units {
        if chosen.order_up_to > capacity {
            flags.push("capacity_bound".into());
            chosen = evaluate(problem, sorted, capacity, "capacity_bound");
        }
    }

    let order_quantity_now = (chosen.order_up_to - problem.inventory_position()).max(0.0);
    let rationale = match problem.target_service_level {
        Some(target) if flags.iter().any(|f| f == "target_service_level_unmet") => format!(
            "No evaluated order-up-to level reaches the {target} cycle service level; the highest candidate is proposed and the gap is flagged."
        ),
        Some(target) => format!(
            "Cheapest order-up-to level whose cycle service level meets the {target} target across {} demand scenarios.",
            sorted.len()
        ),
        None => format!(
            "Order-up-to level minimizing expected holding plus shortage cost across {} demand scenarios (critical fractile {}).",
            sorted.len(),
            critical_fractile.map(|cf| round(cf, 4).to_string()).unwrap_or_else(|| "n/a".into())
        ),
    };

    let decision = Decision {
        candidate_label: chosen.label.clone(),
        order_up_to: chosen.order_up_to,
        order_quantity_now: round(order_quantity_now, 3),
        cycle_service_level: chosen.cycle_service_level,
        fill_rate: chosen.fill_rate,
        expected_cost: chosen.expected_cost,
        expected_on_hand_value: round(chosen.expected_holding_units * problem.unit_cost, 2),
        working_capital_at_policy: round(chosen.order_up_to * problem.unit_cost, 2),
        flags,
        rationale,
    };

    let sensitivity = [0.9, 1.1]
        .iter()
        .map(|scale| {
            let scaled: Vec<f64> = sorted.iter().map(|d| d * scale).collect();
            let at_policy = evaluate(problem, &scaled, chosen.order_up_to, "sensitivity");
            Sensitivity {
                demand_scale: *scale,
                expected_cost: at_policy.expected_cost,
                cycle_service_level: at_policy.cycle_service_level,
            }
        })
        .collect();

    let proposed_actions = if order_quantity_now > 0.0 {
        vec![ProposedAction {
            kind: "purchase_order".into(),
            description: format!(
                "Replenish {} by {} units to reach the order-up-to level of {}",
                problem.item,
                round(order_quantity_now, 3),
                chosen.order_up_to
            ),
            quantity: round(order_quantity_now, 3),
            estimated_spend: round(order_quantity_now * problem.unit_cost, 2),
            currency: problem.currency.clone(),
            approval_action_type: "spend".into(),
            executed: false,
        }]
    } else {
        Vec::new()
    };

    let summary = ScenarioSummary {
        count: sorted.len(),
        sampling: scenarios.sampling.into(),
        protection_interval_periods: problem.protection_interval(),
        demand_mean: round(mean(sorted), 3),
        demand_p50: round(quantile_sorted(sorted, 0.5), 3),
        demand_p90: round(quantile_sorted(sorted, 0.9), 3),
        demand_p99: round(quantile_sorted(sorted, 0.99), 3),
    };

    DecisionProof {
        schema: PROOF_SCHEMA.into(),
        engine: ENGINE_VERSION.into(),
        problem_kind: ProblemKind::InventoryPolicy,
        input_digest: digest.into(),
        assumptions: assumptions_from(problem),
        scenarios: summary,
        candidates,
        decision,
        sensitivity,
        proposed_actions,
        calibration: None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn normal_problem() -> InventoryPolicyProblem {
        InventoryPolicyProblem {
            item: "SKU-100".into(),
            demand: DemandModel::Normal {
                mean: 100.0,
                std_dev: 20.0,
            },
            lead_time_periods: 3,
            review_period_periods: 1,
            unit_cost: 12.0,
            holding_cost_per_unit: 1.0,
            shortage_cost_per_unit: 9.0,
            target_service_level: None,
            on_hand: 150.0,
            on_order: 50.0,
            capacity_max_units: None,
            scenario_count: 4_000,
            currency: "CAD".into(),
        }
    }

    #[test]
    fn newsvendor_choice_matches_the_critical_fractile_analytically() {
        let proof = solve(&normal_problem()).expect("solves");
        // Protection interval 4 periods: mean 400, sd 40. Critical fractile
        // 9/(9+1) = 0.9 -> S = 400 + 1.2816 * 40 = 451.26.
        let expected = 400.0 + 1.2815515655 * 40.0;
        assert!(
            (proof.decision.order_up_to - expected).abs() < 2.0,
            "order_up_to {} should sit near the analytic newsvendor level {expected}",
            proof.decision.order_up_to
        );
        assert!((proof.decision.cycle_service_level - 0.9).abs() < 0.02);
        assert!((proof.decision.order_quantity_now - (expected - 200.0)).abs() < 2.0);
        assert_eq!(proof.proposed_actions.len(), 1);
        assert_eq!(proof.proposed_actions[0].approval_action_type, "spend");
        assert!(!proof.proposed_actions[0].executed);
    }

    #[test]
    fn target_service_level_overrides_the_cost_trade_off() {
        let mut problem = normal_problem();
        problem.target_service_level = Some(0.99);
        let proof = solve(&problem).expect("solves");
        assert!(
            proof.decision.cycle_service_level >= 0.99 - 1e-9,
            "target must be met"
        );
        let expected = 400.0 + 2.3263478740 * 40.0;
        assert!((proof.decision.order_up_to - expected).abs() < 3.0);
        assert!(proof.decision.flags.is_empty());
    }

    #[test]
    fn capacity_caps_the_policy_and_is_flagged() {
        let mut problem = normal_problem();
        problem.capacity_max_units = Some(420.0);
        let proof = solve(&problem).expect("solves");
        assert_eq!(proof.decision.order_up_to, 420.0);
        assert!(proof.decision.flags.iter().any(|f| f == "capacity_bound"));
        assert_eq!(proof.decision.order_quantity_now, 220.0);
    }

    #[test]
    fn identical_inputs_replay_to_an_identical_proof() {
        let problem = InventoryPolicyProblem {
            demand: DemandModel::Empirical {
                samples: vec![80.0, 95.0, 110.0, 120.0, 90.0, 105.0],
            },
            ..normal_problem()
        };
        let first = solve(&problem).expect("solves");
        let second = solve(&problem).expect("solves");
        assert_eq!(first, second);
        assert!(first.input_digest.starts_with("sha256:"));
        assert_eq!(first.scenarios.sampling, "splitmix64_bootstrap_sum");
    }

    #[test]
    fn no_order_is_proposed_when_the_position_already_covers_the_policy() {
        let mut problem = normal_problem();
        problem.on_hand = 600.0;
        let proof = solve(&problem).expect("solves");
        assert_eq!(proof.decision.order_quantity_now, 0.0);
        assert!(proof.proposed_actions.is_empty());
    }

    #[test]
    fn invalid_inputs_are_refused_with_the_field_named() {
        let mut problem = normal_problem();
        problem.shortage_cost_per_unit = -1.0;
        assert!(solve(&problem)
            .unwrap_err()
            .contains("shortage_cost_per_unit"));
        let mut problem = normal_problem();
        problem.demand = DemandModel::Empirical { samples: vec![] };
        assert!(solve(&problem).unwrap_err().contains("demand.samples"));
        let mut problem = normal_problem();
        problem.target_service_level = Some(1.0);
        assert!(solve(&problem)
            .unwrap_err()
            .contains("target_service_level"));
    }

    #[test]
    fn lognormal_demand_solves_and_reports_its_sampler() {
        let problem = InventoryPolicyProblem {
            demand: DemandModel::LogNormal {
                median: 100.0,
                sigma: 0.25,
            },
            ..normal_problem()
        };
        let proof = solve(&problem).expect("solves");
        assert_eq!(proof.scenarios.sampling, "splitmix64_lognormal_sum");
        assert!(proof.decision.order_up_to > 400.0);
    }
}
