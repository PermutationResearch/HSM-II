//! Prediction tool — MiroFish-inspired scenario simulation

use serde_json::Value;

use crate::scenario_simulator::{PredictionReport, ScenarioSimulator, ScenarioSimulatorConfig};

use super::{Tool, ToolOutput};

pub struct PredictionTool {
    simulator: std::sync::Arc<tokio::sync::Mutex<ScenarioSimulator>>,
}

impl PredictionTool {
    pub fn new() -> Self {
        let config = ScenarioSimulatorConfig::default();
        Self {
            simulator: std::sync::Arc::new(tokio::sync::Mutex::new(
                ScenarioSimulator::new(config),
            )),
        }
    }
}

#[async_trait::async_trait]
impl Tool for PredictionTool {
    fn name(&self) -> &str {
        "predict"
    }
    fn description(&self) -> &str {
        "Run scenario-based prediction (MiroFish-inspired). Topic + optional seeds/variables."
    }
    fn parameters_schema(&self) -> Value {
        serde_json::json!({
            "type": "object",
            "properties": {
                "topic": {
                    "type": "string",
                    "description": "Prediction topic (e.g. market trend, policy impact)"
                },
                "seeds": {
                    "type": "array",
                    "items": { "type": "string" },
                    "description": "Optional array of seed context strings"
                },
                "variables": {
                    "type": "array",
                    "items": { "type": "string" },
                    "description": "Optional array of variables to inject"
                }
            },
            "required": ["topic"]
        })
    }
    async fn execute(&self, params: Value) -> ToolOutput {
        let topic = params.get("topic").and_then(|v| v.as_str()).unwrap_or("");
        if topic.is_empty() {
            return ToolOutput::error("topic is required");
        }
        let seeds: Vec<String> = params
            .get("seeds")
            .and_then(|v| v.as_array())
            .map(|a| {
                a.iter()
                    .filter_map(|v| v.as_str().map(String::from))
                    .collect()
            })
            .unwrap_or_default();
        let variables: Option<Vec<String>> = params.get("variables").and_then(|v| {
            v.as_array().map(|a| {
                a.iter()
                    .filter_map(|v| v.as_str().map(String::from))
                    .collect()
            })
        });
        let sim = self.simulator.lock().await;
        match sim.simulate(topic, &seeds, variables.as_deref()).await {
            Ok(report) => ToolOutput::success(format!(
                "## Prediction: {}\n\n**Synthesis:** {}\n\n**Branches:**\n{}",
                report.topic,
                report.synthesis,
                report
                    .branches
                    .iter()
                    .map(|b| format!(
                        "- [{}] {} (conf: {:.2})",
                        b.variant, b.prediction, b.confidence
                    ))
                    .collect::<Vec<_>>()
                    .join("\n")
            ))
            .with_metadata(serde_json::to_value(&report).unwrap_or(Value::Null)),
            Err(e) => ToolOutput::error(e),
        }
    }
}
