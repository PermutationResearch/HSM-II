//! `company_decision_solve`: the governed seam for decision-intelligence
//! engines. It is compute-only. Caller values are operator assumptions, the
//! engine samples uncertainty deterministically, and the returned
//! `DecisionProof` carries every evaluated candidate, the chosen decision,
//! sensitivity, and *proposed* actions tagged with the approval action type
//! (`spend`, ...) that would authorize them. Nothing is executed or written
//! here; the run's tool-call receipt is the record, and an approver disposes
//! of the actions.

use super::{Tool, ToolOutput};
use company_os_decision_engine::inventory::{self, InventoryPolicyProblem};
use company_os_decision_engine::rolling::{self, RollingHorizonState};
use company_os_decision_engine::{DecisionProof, PROOF_SCHEMA, ROLLING_STATE_SCHEMA};
use serde_json::{json, Value};

pub const TOOL_DECISION_SOLVE: &str = "company_decision_solve";

pub struct CompanyDecisionSolveTool;

impl CompanyDecisionSolveTool {
    pub fn new() -> Self {
        Self
    }
}

impl Default for CompanyDecisionSolveTool {
    fn default() -> Self {
        Self::new()
    }
}

#[async_trait::async_trait]
impl Tool for CompanyDecisionSolveTool {
    fn name(&self) -> &str {
        TOOL_DECISION_SOLVE
    }

    fn description(&self) -> &str {
        "Solve a decision problem under uncertainty and return a reviewable DecisionProof. Supported: inventory_policy (order-up-to level, service level, working capital, and a proposed purchase order from a demand model with lead time and cost assumptions) and rolling_horizon (start a loop, then feed each realized demand to observe, update the demand model, re-solve, and get forecast calibration). Every input is an operator assumption; actions are proposed with their approval action type and never executed."
    }

    fn parameters_schema(&self) -> Value {
        json!({
            "type": "object",
            "properties": {
                "problem": {
                    "type": "string",
                    "enum": ["inventory_policy", "rolling_horizon"],
                    "description": "Which engine to run."
                },
                "inventory": {
                    "type": "object",
                    "description": "InventoryPolicyProblem. Required for inventory_policy and for rolling_horizon without a state.",
                    "properties": {
                        "item": {"type": "string"},
                        "demand": {
                            "type": "object",
                            "description": "Per-period demand model: {kind:'normal',mean,std_dev} | {kind:'log_normal',median,sigma} | {kind:'empirical',samples:[...]}",
                            "properties": {
                                "kind": {"type": "string", "enum": ["normal", "log_normal", "empirical"]},
                                "mean": {"type": "number"},
                                "std_dev": {"type": "number"},
                                "median": {"type": "number"},
                                "sigma": {"type": "number"},
                                "samples": {"type": "array", "items": {"type": "number"}}
                            },
                            "required": ["kind"]
                        },
                        "lead_time_periods": {"type": "integer", "minimum": 0},
                        "review_period_periods": {"type": "integer", "minimum": 1, "default": 1},
                        "unit_cost": {"type": "number", "minimum": 0},
                        "holding_cost_per_unit": {"type": "number", "minimum": 0},
                        "shortage_cost_per_unit": {"type": "number", "minimum": 0},
                        "target_service_level": {"type": "number", "minimum": 0, "exclusiveMaximum": 1},
                        "on_hand": {"type": "number", "minimum": 0, "default": 0},
                        "on_order": {"type": "number", "minimum": 0, "default": 0},
                        "capacity_max_units": {"type": "number", "minimum": 0},
                        "scenario_count": {"type": "integer", "minimum": 1, "maximum": 20000, "default": 2000},
                        "currency": {"type": "string", "default": "CAD"}
                    },
                    "required": ["item", "demand", "lead_time_periods", "unit_cost", "holding_cost_per_unit", "shortage_cost_per_unit"]
                },
                "state": {
                    "type": "object",
                    "description": "rolling_horizon only: the state returned by the previous call. Omit to start a new loop from `inventory`."
                },
                "realized_demand": {
                    "type": "number",
                    "minimum": 0,
                    "description": "rolling_horizon with state: the demand realized in the period just ended."
                }
            },
            "required": ["problem"]
        })
    }

    async fn execute(&self, params: Value) -> ToolOutput {
        match run(params) {
            Ok((proof, state)) => {
                let action_count = proof.proposed_actions.len();
                let mut payload = json!({
                    "schema": PROOF_SCHEMA,
                    "proof": proof,
                });
                if let Some(state) = state {
                    payload["state"] = serde_json::to_value(state).unwrap_or(Value::Null);
                    payload["state_schema"] = json!(ROLLING_STATE_SCHEMA);
                }
                let digest = payload["proof"]["input_digest"].clone();
                ToolOutput::success(payload.to_string()).with_metadata(json!({
                    "schema": "company_os.decision_solve_tool.v1",
                    "input_digest": digest,
                    "proposed_action_count": action_count,
                    "executed_actions": 0,
                }))
            }
            Err(error) => ToolOutput::error(format!("company_decision_solve: {error}")),
        }
    }
}

fn run(params: Value) -> Result<(DecisionProof, Option<RollingHorizonState>), String> {
    let problem = params
        .get("problem")
        .and_then(Value::as_str)
        .ok_or("problem is required (inventory_policy | rolling_horizon)")?;
    match problem {
        "inventory_policy" => {
            let problem = parse_inventory(&params)?;
            Ok((inventory::solve(&problem)?, None))
        }
        "rolling_horizon" => match params.get("state") {
            Some(state) if !state.is_null() => {
                let state: RollingHorizonState =
                    serde_json::from_value(state.clone()).map_err(|error| {
                        format!("state does not match {ROLLING_STATE_SCHEMA}: {error}")
                    })?;
                let realized = params
                    .get("realized_demand")
                    .and_then(Value::as_f64)
                    .ok_or("realized_demand is required when a rolling state is supplied")?;
                let (state, proof) = rolling::observe(state, realized)?;
                Ok((proof, Some(state)))
            }
            _ => {
                let problem = parse_inventory(&params)?;
                let (state, proof) = rolling::start(problem)?;
                Ok((proof, Some(state)))
            }
        },
        other => Err(format!(
            "unsupported problem `{other}`; use inventory_policy or rolling_horizon"
        )),
    }
}

fn parse_inventory(params: &Value) -> Result<InventoryPolicyProblem, String> {
    let inventory = params
        .get("inventory")
        .filter(|value| value.is_object())
        .ok_or("inventory is required for this problem")?;
    serde_json::from_value(inventory.clone()).map_err(|error| format!("inventory: {error}"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tools::ToolAnnotations;

    fn inventory_params() -> Value {
        json!({
            "item": "SKU-1",
            "demand": {"kind": "normal", "mean": 100.0, "std_dev": 20.0},
            "lead_time_periods": 3,
            "unit_cost": 12.0,
            "holding_cost_per_unit": 1.0,
            "shortage_cost_per_unit": 9.0,
            "on_hand": 150.0,
            "on_order": 50.0
        })
    }

    #[test]
    fn the_tool_is_classified_read_only_so_it_needs_no_mutation_scope() {
        let tool = CompanyDecisionSolveTool::new();
        let annotations = ToolAnnotations::for_tool(tool.name(), &tool.parameters_schema());
        assert_eq!(annotations.effect.as_deref(), Some("read_only"));
        assert_eq!(annotations.approval.as_deref(), Some("none"));
    }

    #[tokio::test]
    async fn inventory_policy_returns_a_proof_with_a_proposed_spend_action() {
        let output = CompanyDecisionSolveTool::new()
            .execute(json!({"problem": "inventory_policy", "inventory": inventory_params()}))
            .await;
        assert!(output.success, "{:?}", output.error);
        let payload: Value = serde_json::from_str(&output.result).expect("json payload");
        assert_eq!(payload["schema"], PROOF_SCHEMA);
        assert_eq!(
            payload["proof"]["proposed_actions"][0]["approval_action_type"],
            "spend"
        );
        assert_eq!(payload["proof"]["proposed_actions"][0]["executed"], false);
        assert!(payload.get("state").is_none());
    }

    #[tokio::test]
    async fn rolling_horizon_threads_state_between_calls() {
        let tool = CompanyDecisionSolveTool::new();
        let first = tool
            .execute(json!({"problem": "rolling_horizon", "inventory": inventory_params()}))
            .await;
        assert!(first.success, "{:?}", first.error);
        let payload: Value = serde_json::from_str(&first.result).expect("json payload");
        let state = payload["state"].clone();
        assert_eq!(payload["state_schema"], ROLLING_STATE_SCHEMA);
        let second = tool
            .execute(
                json!({"problem": "rolling_horizon", "state": state, "realized_demand": 140.0}),
            )
            .await;
        assert!(second.success, "{:?}", second.error);
        let payload: Value = serde_json::from_str(&second.result).expect("json payload");
        assert_eq!(payload["proof"]["calibration"]["observations"], 1);
        assert_eq!(payload["state"]["period"], 1);
    }

    #[tokio::test]
    async fn missing_realized_demand_with_a_state_is_an_error() {
        let tool = CompanyDecisionSolveTool::new();
        let first = tool
            .execute(json!({"problem": "rolling_horizon", "inventory": inventory_params()}))
            .await;
        let payload: Value = serde_json::from_str(&first.result).expect("json payload");
        let second = tool
            .execute(json!({"problem": "rolling_horizon", "state": payload["state"]}))
            .await;
        assert!(!second.success);
        assert!(second.error.unwrap_or_default().contains("realized_demand"));
    }
}
