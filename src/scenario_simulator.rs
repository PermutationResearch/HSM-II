//! Scenario Simulator — MiroFish-inspired prediction engine
//!
//! Seeds from hypergraph state (beliefs, experiences), runs parallel scenario branches
//! with LLM, produces structured prediction reports that can be injected as beliefs.

use serde::{Deserialize, Serialize};
use std::sync::Arc;
use tokio::sync::Mutex;

/// Configuration for the scenario simulator
#[derive(Clone, Debug)]
pub struct ScenarioSimulatorConfig {
    pub ollama_host: String,
    pub ollama_port: u16,
    pub model: String,
    pub num_scenarios: usize,
    pub temperature: f32,
    pub max_tokens: usize,
}

impl Default for ScenarioSimulatorConfig {
    fn default() -> Self {
        Self {
            ollama_host: "localhost".to_string(),
            ollama_port: 11434,
            model: "llama3.2".to_string(),
            num_scenarios: 3,
            temperature: 0.7,
            max_tokens: 800,
        }
    }
}

/// A single scenario branch output
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ScenarioBranch {
    pub variant: String,       // e.g. "optimistic", "pessimistic", "baseline"
    pub prediction: String,
    pub assumptions: Vec<String>,
    pub confidence: f64,
}

/// Structured prediction report (MiroFish-inspired)
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct PredictionReport {
    pub topic: String,
    pub seed_summary: String,
    pub branches: Vec<ScenarioBranch>,
    pub synthesis: String,
    pub timestamp: u64,
}

pub struct ScenarioSimulator {
    config: ScenarioSimulatorConfig,
    ollama: Arc<Mutex<ollama_rs::Ollama>>,
}

impl ScenarioSimulator {
    pub fn new(config: ScenarioSimulatorConfig) -> Self {
        let base_url = format!("http://{}", config.ollama_host);
        let ollama = ollama_rs::Ollama::new(base_url, config.ollama_port);
        Self {
            config,
            ollama: Arc::new(Mutex::new(ollama)),
        }
    }

    /// Run parallel scenario simulation from seeds
    pub async fn simulate(
        &self,
        topic: &str,
        seeds: &[String],
        variables: Option<&[String]>,
    ) -> Result<PredictionReport, String> {
        let seed_summary = seeds.join("\n");
        let vars_str = variables
            .map(|v| v.join(", "))
            .unwrap_or_else(|| "none".to_string());

        let variants = if self.config.num_scenarios >= 3 {
            vec![
                "optimistic".to_string(),
                "pessimistic".to_string(),
                "baseline".to_string(),
            ]
        } else {
            (0..self.config.num_scenarios)
                .map(|i| format!("scenario_{}", i + 1))
                .collect::<Vec<_>>()
        };

        let mut branches = Vec::with_capacity(variants.len());

        for variant in &variants {
            let prompt = format!(
                r#"You are a scenario analyst. Given the topic and seed context, produce a short prediction from the "{}" perspective.

TOPIC: {}
VARIABLES (if any): {}
SEED CONTEXT:
{}

Provide:
1. A 1-3 sentence prediction
2. Key assumptions (bullet points, 1-2)
3. Confidence 0-1 (as a number)

Format your response exactly like:
PREDICTION: <your prediction>
ASSUMPTIONS:
- <assumption 1>
- <assumption 2>
CONFIDENCE: <0.0 to 1.0>"#,
                variant,
                topic,
                vars_str,
                seed_summary.chars().take(1500).collect::<String>()
            );

            let result = self.call_ollama(&prompt).await;
            match result {
                Ok(text) => {
                    let branch = Self::parse_branch(variant, &text);
                    branches.push(branch);
                }
                Err(e) => {
                    branches.push(ScenarioBranch {
                        variant: variant.clone(),
                        prediction: format!("Error: {}", e),
                        assumptions: vec![],
                        confidence: 0.0,
                    });
                }
            }
        }

        let synthesis_prompt = format!(
            r#"Summarize these scenario predictions into a brief synthesis (2-4 sentences).

TOPIC: {}
SCENARIOS:
{}
Provide a balanced synthesis:"#,
            topic,
            branches
                .iter()
                .map(|b| format!("[{}] {} (conf: {:.2})", b.variant, b.prediction, b.confidence))
                .collect::<Vec<_>>()
                .join("\n\n")
        );

        let synthesis = self
            .call_ollama(&synthesis_prompt)
            .await
            .unwrap_or_else(|_| "Could not synthesize.".to_string());

        let timestamp = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_secs();

        Ok(PredictionReport {
            topic: topic.to_string(),
            seed_summary: seeds.join("\n").chars().take(500).collect::<String>(),
            branches,
            synthesis,
            timestamp,
        })
    }

    async fn call_ollama(&self, prompt: &str) -> Result<String, String> {
        let ollama = self.ollama.lock().await;
        let request = ollama_rs::generation::completion::request::GenerationRequest::new(
            self.config.model.clone(),
            prompt.to_string(),
        )
        .options(
            ollama_rs::generation::options::GenerationOptions::default()
                .temperature(self.config.temperature)
                .num_predict(self.config.max_tokens as i32),
        );

        ollama
            .generate(request)
            .await
            .map(|r| r.response)
            .map_err(|e| e.to_string())
    }

    fn parse_branch(variant: &str, text: &str) -> ScenarioBranch {
        let mut prediction = String::new();
        let mut assumptions = Vec::new();
        let mut confidence = 0.5;

        for line in text.lines() {
            let trimmed = line.trim();
            if trimmed.starts_with("PREDICTION:") {
                prediction = trimmed
                    .strip_prefix("PREDICTION:")
                    .unwrap_or(trimmed)
                    .trim()
                    .to_string();
            } else if trimmed.starts_with('-') {
                assumptions.push(trimmed.trim_start_matches('-').trim().to_string());
            } else if trimmed.starts_with("CONFIDENCE:") {
                if let Some(num) = trimmed
                    .strip_prefix("CONFIDENCE:")
                    .and_then(|s| s.trim().parse::<f64>().ok())
                {
                    confidence = num.clamp(0.0, 1.0);
                }
            }
        }

        if prediction.is_empty() {
            prediction = text.lines().next().unwrap_or("").trim().to_string();
            if prediction.is_empty() {
                prediction = "(No parseable prediction)".to_string();
            }
        }

        ScenarioBranch {
            variant: variant.to_string(),
            prediction,
            assumptions,
            confidence,
        }
    }
}
