//! Inventory decision pilot: one item, one predeclared baseline, and the
//! Decide → Act → Measure → Learn → Re-solve loop recorded end to end.
//!
//! Each period produces a [`DecisionRecord`] that carries the source snapshot
//! and definitions the inputs came from, the full [`DecisionProof`]
//! (assumptions, uncertainty, every candidate, constraint flags), the action
//! that was actually executed with its approval and action references, and
//! the realized outcome. Alongside the engine arm, the pilot replays a
//! baseline policy that was fixed at `start` against the same realized
//! demand, so every period compares like with like.
//!
//! The comparison is evidence under evaluation, not a result. The scorecard
//! always reports `earned_claim_level: none`: code that produces a result may
//! not raise its own claim level (see
//! `docs/company-os/DECISION_LEARNING_CLAIM_CONTRACT.md`).
//!
//! Inventory dynamics match [`crate::rolling`]: orders arrive after the lead
//! time, demand beyond on-hand stock is lost (not backordered), and one order
//! is placed per period.

use crate::inventory::InventoryPolicyProblem;
use crate::rolling::{self, PipelineOrder, RollingHorizonState};
use crate::stats::round;
use crate::{input_digest, DecisionProof};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

pub const PILOT_STATE_SCHEMA: &str = "company_os.inventory_pilot_state.v1";
pub const DECISION_RECORD_SCHEMA: &str = "company_os.inventory_pilot_decision_record.v1";
pub const SCORECARD_SCHEMA: &str = "company_os.inventory_pilot_scorecard.v1";
pub const DEFINITIONS_VERSION: &str = "company_os.inventory_pilot_definitions.v1";
pub const CLAIM_CONTRACT: &str = "hsm.company_os.decision_learning_claim_contract.v1";
pub const RESPONSE_SCHEMA: &str = "company_os.inventory_pilot_response.v1";

const QUANTITY_TOLERANCE: f64 = 1e-6;
const METRIC_TOLERANCE: f64 = 1e-6;

/// Where the pilot's inputs came from. The engine never reads company data,
/// so the caller states which export the demand history and positions were
/// taken from and how demand and periods are defined in it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SourceSnapshot {
    /// System and export or query identity, e.g. `erp:sales_lines:export-2026-09-28`.
    pub source_ref: String,
    /// `sha256:<64 hex>` over the exported rows.
    pub content_digest: String,
    /// RFC 3339 instant the snapshot represents.
    pub as_of: String,
    /// What one unit of demand is, e.g. "units shipped, returns excluded".
    pub demand_definition: String,
    /// What one period is, e.g. "ISO week, Monday 00:00 America/Toronto".
    pub period_definition: String,
}

/// The comparison arm, fixed before the first decision.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum BaselinePolicy {
    /// Order up to a fixed level every period, e.g. the current reorder rule.
    FixedOrderUpTo {
        order_up_to: f64,
        description: String,
    },
}

impl BaselinePolicy {
    fn order_quantity(&self, inventory_position: f64) -> f64 {
        match self {
            BaselinePolicy::FixedOrderUpTo { order_up_to, .. } => {
                round((order_up_to - inventory_position).max(0.0), 3)
            }
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PilotSetup {
    pub pilot_ref: String,
    pub source_snapshot: SourceSnapshot,
    pub baseline: BaselinePolicy,
    /// Realized holding cost of one unit on hand at the end of one period.
    /// Both arms are charged at this rate.
    pub holding_cost_per_unit_period: f64,
    /// Periods required before the scorecard compares the arms at all.
    pub min_periods_for_comparison: u32,
    /// Orders already outstanding at start, placed before the pilot. Their
    /// quantities must sum to the problem's `on_order`, and each must arrive
    /// between period 1 and the period before `lead_time_periods`.
    #[serde(default)]
    pub initial_pipeline: Vec<PipelineOrder>,
}

impl PilotSetup {
    fn validate(&self, problem: &InventoryPolicyProblem) -> Result<(), String> {
        if self.pilot_ref.trim().is_empty() {
            return Err("pilot_ref must be non-empty".into());
        }
        let snapshot = &self.source_snapshot;
        for (field, value) in [
            ("source_snapshot.source_ref", &snapshot.source_ref),
            ("source_snapshot.as_of", &snapshot.as_of),
            (
                "source_snapshot.demand_definition",
                &snapshot.demand_definition,
            ),
            (
                "source_snapshot.period_definition",
                &snapshot.period_definition,
            ),
        ] {
            if value.trim().is_empty() {
                return Err(format!("{field} must be non-empty"));
            }
        }
        if !valid_digest(&snapshot.content_digest) {
            return Err("source_snapshot.content_digest must be sha256:<64 hex>".into());
        }
        match &self.baseline {
            BaselinePolicy::FixedOrderUpTo {
                order_up_to,
                description,
            } => {
                if !order_up_to.is_finite() || *order_up_to < 0.0 {
                    return Err("baseline.order_up_to must be finite and non-negative".into());
                }
                if description.trim().is_empty() {
                    return Err("baseline.description must be non-empty".into());
                }
            }
        }
        if !self.holding_cost_per_unit_period.is_finite() || self.holding_cost_per_unit_period < 0.0
        {
            return Err("holding_cost_per_unit_period must be finite and non-negative".into());
        }
        if self.min_periods_for_comparison == 0 {
            return Err("min_periods_for_comparison must be at least 1".into());
        }
        let mut outstanding = 0.0;
        for order in &self.initial_pipeline {
            if !order.quantity.is_finite() || order.quantity <= 0.0 {
                return Err("initial_pipeline quantities must be finite and positive".into());
            }
            if order.arrives_at_period == 0 || order.arrives_at_period >= problem.lead_time_periods
            {
                return Err(
                    "initial_pipeline orders must arrive after period 0 and before lead_time_periods"
                        .into(),
                );
            }
            outstanding += order.quantity;
        }
        if (outstanding - problem.on_order).abs() > QUANTITY_TOLERANCE {
            return Err("initial_pipeline quantities must sum to the problem's on_order".into());
        }
        Ok(())
    }
}

/// What the approver and executor actually did with the open decision.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ActionInput {
    pub executed_order_quantity: f64,
    pub actor_ref: String,
    /// Approval request that authorized the spend. Required for any order.
    #[serde(default)]
    pub approval_ref: Option<String>,
    /// Receipt of the executed action (purchase order, action binding).
    /// Required for any order.
    #[serde(default)]
    pub action_ref: Option<String>,
    /// Required when the executed quantity differs from the recommendation.
    #[serde(default)]
    pub override_reason: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ActionEvidence {
    pub recommended_order_quantity: f64,
    pub executed_order_quantity: f64,
    pub overridden: bool,
    pub actor_ref: String,
    pub approval_ref: Option<String>,
    pub action_ref: Option<String>,
    pub override_reason: Option<String>,
}

/// One arm's realized period.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ArmPeriod {
    pub order_quantity: f64,
    pub shortage_units: f64,
    pub served_units: f64,
    pub on_hand_end: f64,
    pub holding_cost: f64,
    pub shortage_cost: f64,
    /// On-hand stock at unit cost at the end of the period.
    pub working_capital: f64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PeriodOutcome {
    pub realized_demand: f64,
    /// The engine arm as operated: executed orders, including overrides.
    pub engine: ArmPeriod,
    /// The predeclared baseline replayed on the same realized demand.
    pub baseline: ArmPeriod,
}

/// The pilot's decision record: everything a reviewer needs to replay and
/// judge one decision. `decision_digest` covers what was known at decision
/// time, so an episode can bind to it before the action or outcome exists.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DecisionRecord {
    pub schema: String,
    pub pilot_ref: String,
    pub period: u32,
    pub setup_digest: String,
    pub definitions_version: String,
    pub source_snapshot: SourceSnapshot,
    pub baseline: BaselinePolicy,
    pub proof: DecisionProof,
    pub baseline_order_quantity: f64,
    pub decision_digest: String,
    pub action: Option<ActionEvidence>,
    pub outcome: Option<PeriodOutcome>,
}

#[derive(Serialize)]
struct DecisionContent<'a> {
    schema: &'a str,
    pilot_ref: &'a str,
    period: u32,
    setup_digest: &'a str,
    definitions_version: &'a str,
    source_snapshot: &'a SourceSnapshot,
    baseline: &'a BaselinePolicy,
    proof: &'a DecisionProof,
    baseline_order_quantity: f64,
}

impl DecisionRecord {
    fn new(
        setup: &PilotSetup,
        setup_digest: &str,
        period: u32,
        proof: DecisionProof,
        baseline_order_quantity: f64,
    ) -> Result<Self, String> {
        let decision_digest = input_digest(&DecisionContent {
            schema: DECISION_RECORD_SCHEMA,
            pilot_ref: &setup.pilot_ref,
            period,
            setup_digest,
            definitions_version: DEFINITIONS_VERSION,
            source_snapshot: &setup.source_snapshot,
            baseline: &setup.baseline,
            proof: &proof,
            baseline_order_quantity,
        })?;
        Ok(Self {
            schema: DECISION_RECORD_SCHEMA.into(),
            pilot_ref: setup.pilot_ref.clone(),
            period,
            setup_digest: setup_digest.into(),
            definitions_version: DEFINITIONS_VERSION.into(),
            source_snapshot: setup.source_snapshot.clone(),
            baseline: setup.baseline.clone(),
            proof,
            baseline_order_quantity,
            decision_digest,
            action: None,
            outcome: None,
        })
    }

    pub fn recommended_order_quantity(&self) -> f64 {
        self.proof.decision.order_quantity_now
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PilotState {
    pub schema: String,
    pub setup: PilotSetup,
    pub setup_digest: String,
    pub rolling: RollingHorizonState,
    pub baseline_on_hand: f64,
    #[serde(default)]
    pub baseline_pipeline: Vec<PipelineOrder>,
    /// The current decision: open until its action and outcome are recorded.
    pub open_record: DecisionRecord,
    #[serde(default)]
    pub closed_records: Vec<DecisionRecord>,
}

impl PilotState {
    /// The baseline, costs and source snapshot are fixed at `start`. A state
    /// whose setup no longer matches its digest has been edited mid-pilot and
    /// can no longer be compared against what was predeclared.
    fn verify(&self) -> Result<(), String> {
        if self.schema != PILOT_STATE_SCHEMA {
            return Err(format!("expected pilot state schema {PILOT_STATE_SCHEMA}"));
        }
        if input_digest(&self.setup)? != self.setup_digest {
            return Err("pilot setup does not match its predeclared setup_digest".into());
        }
        if self.open_record.setup_digest != self.setup_digest
            || self
                .closed_records
                .iter()
                .any(|record| record.setup_digest != self.setup_digest)
        {
            return Err("decision records do not belong to this pilot setup".into());
        }
        Ok(())
    }

    fn baseline_position(&self) -> f64 {
        self.baseline_on_hand
            + self
                .baseline_pipeline
                .iter()
                .map(|order| order.quantity)
                .sum::<f64>()
    }

    fn place_baseline_order(&mut self) -> f64 {
        let quantity = self.setup.baseline.order_quantity(self.baseline_position());
        if quantity > 0.0 {
            self.baseline_pipeline.push(PipelineOrder {
                arrives_at_period: self.rolling.period + self.rolling.problem.lead_time_periods,
                quantity,
            });
        }
        quantity
    }
}

/// Make the first decision. The baseline places its own order at the same
/// decision point; the engine's order stays provisional until
/// [`record_action`] states what was actually executed.
pub fn start(problem: InventoryPolicyProblem, setup: PilotSetup) -> Result<PilotState, String> {
    problem.validate()?;
    setup.validate(&problem)?;
    let setup_digest = input_digest(&setup)?;
    let baseline_on_hand = problem.on_hand;
    let (mut rolling, proof) = rolling::start(problem)?;
    rolling
        .pipeline
        .extend(setup.initial_pipeline.iter().cloned());
    let placeholder = DecisionRecord::new(&setup, &setup_digest, 0, proof.clone(), 0.0)?;
    let mut state = PilotState {
        schema: PILOT_STATE_SCHEMA.into(),
        baseline_pipeline: setup.initial_pipeline.clone(),
        setup,
        setup_digest,
        rolling,
        baseline_on_hand,
        open_record: placeholder,
        closed_records: Vec::new(),
    };
    let baseline_order = state.place_baseline_order();
    state.open_record =
        DecisionRecord::new(&state.setup, &state.setup_digest, 0, proof, baseline_order)?;
    Ok(state)
}

/// Record what was executed for the open decision. Any order needs an
/// approval reference and an action receipt; any departure from the
/// recommendation needs a reason and is counted as an override.
pub fn record_action(mut state: PilotState, input: ActionInput) -> Result<PilotState, String> {
    state.verify()?;
    if state.open_record.action.is_some() {
        return Err("the open decision already has action evidence".into());
    }
    let executed = input.executed_order_quantity;
    if !executed.is_finite() || executed < 0.0 {
        return Err("executed_order_quantity must be finite and non-negative".into());
    }
    if input.actor_ref.trim().is_empty() {
        return Err("actor_ref must be non-empty".into());
    }
    let present = |value: &Option<String>| value.as_deref().is_some_and(|v| !v.trim().is_empty());
    if executed > 0.0 && !(present(&input.approval_ref) && present(&input.action_ref)) {
        return Err("an executed order requires approval_ref and action_ref".into());
    }
    let recommended = state.open_record.recommended_order_quantity();
    let overridden = (executed - recommended).abs() > QUANTITY_TOLERANCE;
    if overridden && !present(&input.override_reason) {
        return Err(
            "an executed quantity that differs from the recommendation requires override_reason"
                .into(),
        );
    }
    rolling::amend_current_order(&mut state.rolling, executed)?;
    state.open_record.action = Some(ActionEvidence {
        recommended_order_quantity: recommended,
        executed_order_quantity: executed,
        overridden,
        actor_ref: input.actor_ref,
        approval_ref: input.approval_ref,
        action_ref: input.action_ref,
        override_reason: input.override_reason,
    });
    Ok(state)
}

/// Close the open decision with the realized demand, advance both arms,
/// update the demand model, re-solve, and open the next decision.
pub fn observe(mut state: PilotState, realized_demand: f64) -> Result<PilotState, String> {
    state.verify()?;
    if state.open_record.action.is_none() {
        return Err(
            "record_action must state what was executed before the outcome is measured".into(),
        );
    }
    if !realized_demand.is_finite() || realized_demand < 0.0 {
        return Err("realized_demand must be finite and non-negative".into());
    }
    let unit_cost = state.rolling.problem.unit_cost;
    let shortage_rate = state.rolling.problem.shortage_cost_per_unit;
    let holding_rate = state.setup.holding_cost_per_unit_period;
    let engine_order = state
        .open_record
        .action
        .as_ref()
        .map(|action| action.executed_order_quantity)
        .unwrap_or(0.0);

    // Baseline arm: same dynamics as the rolling loop, on the same demand.
    let period = state.rolling.period + 1;
    let (arrived, pending): (Vec<PipelineOrder>, Vec<PipelineOrder>) = state
        .baseline_pipeline
        .drain(..)
        .partition(|order| order.arrives_at_period <= period);
    state.baseline_pipeline = pending;
    state.baseline_on_hand += arrived.iter().map(|order| order.quantity).sum::<f64>();
    let baseline_shortage = (realized_demand - state.baseline_on_hand).max(0.0);
    state.baseline_on_hand = (state.baseline_on_hand - realized_demand).max(0.0);
    let baseline = arm_period(
        state.open_record.baseline_order_quantity,
        realized_demand,
        baseline_shortage,
        state.baseline_on_hand,
        unit_cost,
        holding_rate,
        shortage_rate,
    );

    // Engine arm: the rolling loop advances, learns from the observation,
    // and re-solves.
    let (rolling, proof) = rolling::observe(state.rolling, realized_demand)?;
    state.rolling = rolling;
    let observed = state
        .rolling
        .observations
        .last()
        .ok_or("rolling loop recorded no observation")?;
    let engine = arm_period(
        engine_order,
        realized_demand,
        observed.shortage_units,
        observed.on_hand_after,
        unit_cost,
        holding_rate,
        shortage_rate,
    );

    let mut closed = state.open_record.clone();
    closed.outcome = Some(PeriodOutcome {
        realized_demand,
        engine,
        baseline,
    });
    state.closed_records.push(closed);

    let baseline_order = state.place_baseline_order();
    state.open_record = DecisionRecord::new(
        &state.setup,
        &state.setup_digest,
        state.rolling.period,
        proof,
        baseline_order,
    )?;
    Ok(state)
}

fn arm_period(
    order_quantity: f64,
    demand: f64,
    shortage: f64,
    on_hand_end: f64,
    unit_cost: f64,
    holding_rate: f64,
    shortage_rate: f64,
) -> ArmPeriod {
    ArmPeriod {
        order_quantity: round(order_quantity, 3),
        shortage_units: round(shortage, 3),
        served_units: round(demand - shortage, 3),
        on_hand_end: round(on_hand_end, 3),
        holding_cost: round(on_hand_end * holding_rate, 2),
        shortage_cost: round(shortage * shortage_rate, 2),
        working_capital: round(on_hand_end * unit_cost, 2),
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Better {
    Higher,
    Lower,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct MetricDefinition {
    pub metric: String,
    pub unit: String,
    pub better: Better,
    pub definition: String,
    /// False when the metric has no baseline counterpart (overrides).
    pub compared: bool,
}

/// The predeclared measures, versioned as [`DEFINITIONS_VERSION`].
pub fn metric_definitions() -> Vec<MetricDefinition> {
    let entry = |metric: &str, unit: &str, better, definition: &str, compared| MetricDefinition {
        metric: metric.into(),
        unit: unit.into(),
        better,
        definition: definition.into(),
        compared,
    };
    vec![
        entry("fill_rate", "ratio", Better::Higher, "Served units divided by demanded units over the compared periods.", true),
        entry("cycle_service_level", "ratio", Better::Higher, "Share of compared periods with no shortage.", true),
        entry("shortage_cost", "currency", Better::Lower, "Unmet units times shortage_cost_per_unit, summed over periods.", true),
        entry("holding_cost", "currency", Better::Lower, "End-of-period on-hand units times holding_cost_per_unit_period, summed over periods.", true),
        entry("total_cost", "currency", Better::Lower, "shortage_cost plus holding_cost.", true),
        entry("average_working_capital", "currency", Better::Lower, "Mean end-of-period on-hand stock valued at unit_cost.", true),
        entry("override_rate", "ratio", Better::Lower, "Decisions whose executed quantity differed from the recommendation, divided by decisions with action evidence. Engine arm only.", false),
    ]
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ArmTotals {
    pub demand_units: f64,
    pub served_units: f64,
    pub shortage_units: f64,
    pub fill_rate: f64,
    pub cycle_service_level: f64,
    pub shortage_cost: f64,
    pub holding_cost: f64,
    pub total_cost: f64,
    pub average_working_capital: f64,
}

impl ArmTotals {
    fn metric(&self, metric: &str) -> Option<f64> {
        match metric {
            "fill_rate" => Some(self.fill_rate),
            "cycle_service_level" => Some(self.cycle_service_level),
            "shortage_cost" => Some(self.shortage_cost),
            "holding_cost" => Some(self.holding_cost),
            "total_cost" => Some(self.total_cost),
            "average_working_capital" => Some(self.average_working_capital),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MetricResult {
    EngineBetter,
    Equal,
    BaselineBetter,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct MetricComparison {
    pub metric: String,
    pub engine: f64,
    pub baseline: f64,
    pub engine_minus_baseline: f64,
    pub result: MetricResult,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ComparisonStatus {
    InsufficientPeriods,
    EngineBetterOnAllComparedMetrics,
    Mixed,
    EngineNotBetterOnAnyComparedMetric,
}

/// The claim this scorecard is allowed to support. Always `none`: the
/// producing code may not award itself a level, one pilot on one item has no
/// uncertainty interval, and there is no independent review here.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ClaimBoundary {
    pub claim_contract: String,
    pub earned_claim_level: String,
    pub status: String,
    pub evidence_class: String,
    pub scope: String,
    pub lineage_completeness: String,
    pub prohibited_claims: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PilotScorecard {
    pub schema: String,
    pub pilot_ref: String,
    pub setup_digest: String,
    pub definitions_version: String,
    pub baseline: BaselinePolicy,
    pub periods: usize,
    pub min_periods_for_comparison: u32,
    pub engine: ArmTotals,
    pub baseline_totals: ArmTotals,
    pub decisions_with_action: usize,
    pub overrides: usize,
    pub override_rate: Option<f64>,
    pub comparisons: Vec<MetricComparison>,
    pub status: ComparisonStatus,
    pub claim: ClaimBoundary,
}

pub fn scorecard(state: &PilotState) -> Result<PilotScorecard, String> {
    state.verify()?;
    let outcomes: Vec<&PeriodOutcome> = state
        .closed_records
        .iter()
        .filter_map(|record| record.outcome.as_ref())
        .collect();
    let engine = totals(outcomes.iter().map(|outcome| &outcome.engine), &outcomes);
    let baseline_totals = totals(outcomes.iter().map(|outcome| &outcome.baseline), &outcomes);

    let actions: Vec<&ActionEvidence> = state
        .closed_records
        .iter()
        .chain(std::iter::once(&state.open_record))
        .filter_map(|record| record.action.as_ref())
        .collect();
    let overrides = actions.iter().filter(|action| action.overridden).count();
    let override_rate =
        (!actions.is_empty()).then(|| round(overrides as f64 / actions.len() as f64, 4));

    let periods = outcomes.len();
    let enough = periods >= state.setup.min_periods_for_comparison as usize;
    let comparisons: Vec<MetricComparison> = if enough {
        metric_definitions()
            .into_iter()
            .filter(|definition| definition.compared)
            .filter_map(|definition| {
                let engine_value = engine.metric(&definition.metric)?;
                let baseline_value = baseline_totals.metric(&definition.metric)?;
                let difference = engine_value - baseline_value;
                let result = if difference.abs() <= METRIC_TOLERANCE {
                    MetricResult::Equal
                } else if (difference > 0.0) == (definition.better == Better::Higher) {
                    MetricResult::EngineBetter
                } else {
                    MetricResult::BaselineBetter
                };
                Some(MetricComparison {
                    metric: definition.metric,
                    engine: engine_value,
                    baseline: baseline_value,
                    engine_minus_baseline: round(difference, 4),
                    result,
                })
            })
            .collect()
    } else {
        Vec::new()
    };
    let status = if !enough {
        ComparisonStatus::InsufficientPeriods
    } else if comparisons
        .iter()
        .all(|comparison| comparison.result == MetricResult::EngineBetter)
    {
        ComparisonStatus::EngineBetterOnAllComparedMetrics
    } else if comparisons
        .iter()
        .any(|comparison| comparison.result == MetricResult::EngineBetter)
    {
        ComparisonStatus::Mixed
    } else {
        ComparisonStatus::EngineNotBetterOnAnyComparedMetric
    };

    Ok(PilotScorecard {
        schema: SCORECARD_SCHEMA.into(),
        pilot_ref: state.setup.pilot_ref.clone(),
        setup_digest: state.setup_digest.clone(),
        definitions_version: DEFINITIONS_VERSION.into(),
        baseline: state.setup.baseline.clone(),
        periods,
        min_periods_for_comparison: state.setup.min_periods_for_comparison,
        engine,
        baseline_totals,
        decisions_with_action: actions.len(),
        overrides,
        override_rate,
        comparisons,
        status,
        claim: ClaimBoundary {
            claim_contract: CLAIM_CONTRACT.into(),
            earned_claim_level: "none".into(),
            status: "capability_under_evaluation".into(),
            evidence_class:
                "single_item_pilot_with_counterfactual_baseline_pending_independent_review".into(),
            scope: format!(
                "item {} over {periods} periods from {} against the predeclared baseline",
                state.rolling.problem.item, state.setup.source_snapshot.source_ref
            ),
            lineage_completeness: "unavailable".into(),
            prohibited_claims: vec![
                "Company OS improves later decisions".into(),
                "Company OS created customer value / ROI / savings".into(),
                "the decision loop compounds".into(),
                "results generalize beyond this item and period range".into(),
            ],
        },
    })
}

fn totals<'a>(arms: impl Iterator<Item = &'a ArmPeriod>, outcomes: &[&PeriodOutcome]) -> ArmTotals {
    let arms: Vec<&ArmPeriod> = arms.collect();
    let periods = arms.len();
    let demand: f64 = outcomes.iter().map(|outcome| outcome.realized_demand).sum();
    let served: f64 = arms.iter().map(|arm| arm.served_units).sum();
    let shortage: f64 = arms.iter().map(|arm| arm.shortage_units).sum();
    let shortage_cost: f64 = arms.iter().map(|arm| arm.shortage_cost).sum();
    let holding_cost: f64 = arms.iter().map(|arm| arm.holding_cost).sum();
    let clean_periods = arms.iter().filter(|arm| arm.shortage_units <= 0.0).count();
    let working_capital: f64 = arms.iter().map(|arm| arm.working_capital).sum();
    ArmTotals {
        demand_units: round(demand, 3),
        served_units: round(served, 3),
        shortage_units: round(shortage, 3),
        fill_rate: if demand > 0.0 {
            round(served / demand, 4)
        } else {
            1.0
        },
        cycle_service_level: if periods > 0 {
            round(clean_periods as f64 / periods as f64, 4)
        } else {
            1.0
        },
        shortage_cost: round(shortage_cost, 2),
        holding_cost: round(holding_cost, 2),
        total_cost: round(shortage_cost + holding_cost, 2),
        average_working_capital: if periods > 0 {
            round(working_capital / periods as f64, 2)
        } else {
            0.0
        },
    }
}

/// JSON entry point for the `company_decision_solve` tool (`problem:
/// inventory_pilot`). `pilot_action` selects the step:
///
/// - `start`: `inventory` and `pilot_setup`;
/// - `record_action`: `state` and `action`;
/// - `observe`: `state` and `realized_demand`;
/// - `scorecard`: `state`.
///
/// Every response carries the next `state` to pass back, the `open_record`,
/// and the `scorecard`; `observe` also returns the `closed_record` it
/// measured. Nothing is executed: `record_action` records what the caller
/// says was executed elsewhere under its approval.
pub fn handle(params: &Value) -> Result<Value, String> {
    let action = params
        .get("pilot_action")
        .and_then(Value::as_str)
        .ok_or("pilot_action is required (start | record_action | observe | scorecard)")?;
    let mut closed_record = None;
    let state = match action {
        "start" => start(field(params, "inventory")?, field(params, "pilot_setup")?)?,
        "record_action" => record_action(field(params, "state")?, field(params, "action")?)?,
        "observe" => {
            let realized = params
                .get("realized_demand")
                .and_then(Value::as_f64)
                .ok_or("realized_demand is required for observe")?;
            let state = observe(field(params, "state")?, realized)?;
            closed_record = state.closed_records.last().cloned();
            state
        }
        "scorecard" => field::<PilotState>(params, "state")?,
        other => {
            return Err(format!(
            "unsupported pilot_action `{other}`; use start, record_action, observe, or scorecard"
        ))
        }
    };
    let scorecard = scorecard(&state)?;
    let mut response = json!({
        "schema": RESPONSE_SCHEMA,
        "pilot_action": action,
        "state_schema": PILOT_STATE_SCHEMA,
        "open_record": state.open_record,
        "scorecard": scorecard,
        "state": state,
    });
    if let Some(record) = closed_record {
        response["closed_record"] = serde_json::to_value(record).map_err(|e| e.to_string())?;
    }
    Ok(response)
}

fn field<T: serde::de::DeserializeOwned>(params: &Value, name: &str) -> Result<T, String> {
    let value = params
        .get(name)
        .filter(|value| !value.is_null())
        .ok_or_else(|| format!("{name} is required for this pilot_action"))?;
    serde_json::from_value(value.clone()).map_err(|error| format!("{name}: {error}"))
}

fn valid_digest(value: &str) -> bool {
    value.strip_prefix("sha256:").is_some_and(|digest| {
        digest.len() == 64 && digest.bytes().all(|byte| byte.is_ascii_hexdigit())
    })
}
