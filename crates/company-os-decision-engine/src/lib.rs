//! Deterministic decision engines for Company OS.
//!
//! Every engine takes a fully explicit problem (caller values are operator
//! assumptions, never observed evidence), samples uncertainty
//! deterministically, evaluates candidate policies, and returns a
//! [`DecisionProof`]: assumptions, scenario summary, every candidate
//! evaluated, the chosen decision with flags, sensitivity, and *proposed*
//! actions tagged with the Company OS approval action type they would need.
//! Nothing here executes an action or touches a database; the proof is the
//! receipt a governed run attaches, and an approver disposes of the actions.
//!
//! Two engines ship: [`inventory::solve`] (demand, inventory and
//! service-level policy under uncertainty) and [`rolling`] (rolling-horizon
//! re-optimization: decide, observe the realized outcome, update the demand
//! model, re-solve, and report forecast calibration). Further decision
//! problems add a module and a `ProblemKind`; the proof shape stays fixed.

use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest, Sha256};

pub mod inventory;
pub mod pilot;
pub mod rolling;
mod stats;

pub const PROOF_SCHEMA: &str = "company_os.decision_proof.v1";
pub const ROLLING_STATE_SCHEMA: &str = "company_os.decision_rolling_state.v1";
pub const ENGINE_VERSION: &str = concat!("company-os-decision-engine/", env!("CARGO_PKG_VERSION"));

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ProblemKind {
    InventoryPolicy,
}

/// One caller-supplied input, recorded verbatim so a reviewer can see what
/// the decision rested on. `source` is always `caller_assumption`: the engine
/// never resolves company evidence itself.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Assumption {
    pub key: String,
    pub value: Value,
    pub source: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ScenarioSummary {
    pub count: usize,
    pub sampling: String,
    pub protection_interval_periods: u32,
    pub demand_mean: f64,
    pub demand_p50: f64,
    pub demand_p90: f64,
    pub demand_p99: f64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CandidateEvaluation {
    pub label: String,
    pub order_up_to: f64,
    pub cycle_service_level: f64,
    pub fill_rate: f64,
    pub expected_holding_units: f64,
    pub expected_shortage_units: f64,
    pub expected_cost: f64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Decision {
    /// Label of the evaluated candidate this decision adopted (one of
    /// `DecisionProof::candidates`, or `capacity_bound` when the cap applied).
    #[serde(default)]
    pub candidate_label: String,
    pub order_up_to: f64,
    pub order_quantity_now: f64,
    pub cycle_service_level: f64,
    pub fill_rate: f64,
    pub expected_cost: f64,
    pub expected_on_hand_value: f64,
    pub working_capital_at_policy: f64,
    pub flags: Vec<String>,
    pub rationale: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Sensitivity {
    pub demand_scale: f64,
    pub expected_cost: f64,
    pub cycle_service_level: f64,
}

/// An action the engine recommends. `executed` is always `false`; the
/// `approval_action_type` names the Company OS approval request that would
/// authorize it (`spend` for purchase orders).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ProposedAction {
    pub kind: String,
    pub description: String,
    pub quantity: f64,
    pub estimated_spend: f64,
    pub currency: String,
    pub approval_action_type: String,
    pub executed: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Calibration {
    pub observations: usize,
    pub mean_abs_pct_error: Option<f64>,
    pub bias: Option<f64>,
    pub coverage_80: Option<f64>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DecisionProof {
    pub schema: String,
    pub engine: String,
    pub problem_kind: ProblemKind,
    pub input_digest: String,
    pub assumptions: Vec<Assumption>,
    pub scenarios: ScenarioSummary,
    pub candidates: Vec<CandidateEvaluation>,
    pub decision: Decision,
    pub sensitivity: Vec<Sensitivity>,
    pub proposed_actions: Vec<ProposedAction>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub calibration: Option<Calibration>,
}

/// SHA-256 over the canonical JSON of a problem; identical inputs replay to
/// an identical proof, which is what makes a proof reviewable later.
pub fn input_digest<T: Serialize>(problem: &T) -> Result<String, String> {
    let canonical = serde_json::to_value(problem).map_err(|error| error.to_string())?;
    let bytes = serde_json::to_vec(&sort_keys(canonical)).map_err(|error| error.to_string())?;
    Ok(format!("sha256:{:x}", Sha256::digest(bytes)))
}

fn sort_keys(value: Value) -> Value {
    match value {
        Value::Object(map) => {
            let mut entries: Vec<(String, Value)> = map.into_iter().collect();
            entries.sort_by(|a, b| a.0.cmp(&b.0));
            Value::Object(
                entries
                    .into_iter()
                    .map(|(k, v)| (k, sort_keys(v)))
                    .collect(),
            )
        }
        Value::Array(items) => Value::Array(items.into_iter().map(sort_keys).collect()),
        other => other,
    }
}

pub(crate) fn assumptions_from<T: Serialize>(problem: &T) -> Vec<Assumption> {
    match serde_json::to_value(problem) {
        Ok(Value::Object(map)) => map
            .into_iter()
            .map(|(key, value)| Assumption {
                key,
                value,
                source: "caller_assumption".into(),
            })
            .collect(),
        _ => Vec::new(),
    }
}
