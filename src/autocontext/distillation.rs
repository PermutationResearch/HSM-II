//! AutoContext Frontier-to-Local Distillation
//!
//! Distills validated frontier-model behaviors into local models.
//! Enables cost-effective execution of stable tasks.

use anyhow::Result;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use tracing::{info, debug, warn};

use crate::autocontext::*;

/// Configuration for frontier-to-local distillation
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct FrontierToLocalConfig {
    /// Minimum validation count before considering distillation
    pub min_validations: u32,
    /// Minimum success rate for distillation
    pub min_success_rate: f64,
    /// Training time budget in seconds
    pub training_time_budget_secs: u64,
    /// Whether to use MLX for training (Apple Silicon)
    pub use_mlx: bool,
    /// Base model for distillation
    pub base_model: String,
    /// Output directory for distilled models
    pub output_dir: PathBuf,
}

impl Default for FrontierToLocalConfig {
    fn default() -> Self {
        Self {
            min_validations: 3,
            min_success_rate: 0.85,
            training_time_budget_secs: 300, // 5 minutes
            use_mlx: cfg!(target_os = "macos"),
            base_model: "llama3.2".to_string(),
            output_dir: PathBuf::from("./distilled_models"),
        }
    }
}

/// A training example for distillation
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct TrainingExample {
    /// Input scenario/task
    pub input: String,
    /// Expected output (from frontier model)
    pub output: String,
    /// Context and metadata
    pub context: HashMap<String, String>,
    /// Quality score (0.0 - 1.0)
    pub quality: f64,
}

/// Distilled model metadata
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct DistilledModel {
    pub id: String,
    pub name: String,
    /// Source playbook(s)
    pub source_playbooks: Vec<String>,
    /// Training examples used
    pub training_examples_count: usize,
    /// Validation accuracy achieved
    pub validation_accuracy: f64,
    /// Model file path
    pub model_path: PathBuf,
    /// When created
    pub created_at: u64,
    /// Training time in seconds
    pub training_time_secs: u64,
    /// Model size in MB
    pub model_size_mb: f64,
}

/// Distillation engine
pub struct DistillationEngine {
    config: FrontierToLocalConfig,
    /// Pending training examples
    training_data: Vec<TrainingExample>,
    /// Distilled models
    models: Vec<DistilledModel>,
}

impl DistillationEngine {
    pub fn new(config: FrontierToLocalConfig) -> Self {
        Self {
            config,
            training_data: Vec::new(),
            models: Vec::new(),
        }
    }

    /// Add training example from successful execution
    pub fn add_example(&mut self, example: TrainingExample) {
        if example.quality >= 0.7 {
            let quality = example.quality;
            self.training_data.push(example);
            debug!("Added training example (quality: {:.2})", quality);
        }
    }

    /// Export training data for external training
    pub fn export_training_data(&self, playbook_id: Option<&str>) -> Vec<TrainingExample> {
        match playbook_id {
            Some(id) => {
                self.training_data.iter()
                    .filter(|e| e.context.get("playbook_id") == Some(&id.to_string()))
                    .cloned()
                    .collect()
            }
            None => self.training_data.clone(),
        }
    }

    /// Check if playbook is eligible for distillation
    pub fn is_eligible_for_distillation(&self, playbook: &Playbook) -> bool {
        let meets_validations = playbook.validation_count >= self.config.min_validations;
        let meets_success_rate = playbook.success_rate >= self.config.min_success_rate;
        
        meets_validations && meets_success_rate
    }

    /// Prepare training data from playbook executions
    pub fn prepare_training_data(&self, playbook: &Playbook, runs: &[RunRecord]) -> Vec<TrainingExample> {
        let mut examples = Vec::new();

        for run in runs {
            for gen in &run.generations {
                if let Some(ref execution) = gen.execution {
                    if execution.success {
                        let example = TrainingExample {
                            input: format!("Task: {}\nContext: {:?}", 
                                run.scenario.description, 
                                run.scenario.context),
                            output: serde_json::to_string(&gen.proposal.strategy).unwrap_or_default(),
                            context: {
                                let mut ctx = HashMap::new();
                                ctx.insert("playbook_id".to_string(), playbook.id.clone());
                                ctx.insert("scenario".to_string(), run.scenario.name.clone());
                                ctx.insert("success_rate".to_string(), 
                                    format!("{:.2}", playbook.success_rate));
                                ctx
                            },
                            quality: playbook.success_rate * execution.metrics.coherence_delta.abs().max(0.5),
                        };
                        examples.push(example);
                    }
                }
            }
        }

        info!("Prepared {} training examples from playbook {}", examples.len(), playbook.id);
        examples
    }

    /// Distill a playbook into a local model
    pub async fn distill_playbook(
        &mut self,
        playbook: &Playbook,
        training_data: Vec<TrainingExample>,
    ) -> Result<Option<DistilledModel>> {
        if !self.is_eligible_for_distillation(playbook) {
            warn!("Playbook {} not eligible for distillation", playbook.id);
            return Ok(None);
        }

        if training_data.len() < 10 {
            warn!("Insufficient training data for {} (need 10+, have {})", 
                playbook.id, training_data.len());
            return Ok(None);
        }

        info!("Starting distillation for playbook: {} ({} examples)", 
            playbook.id, training_data.len());

        // Export training data
        let export_path = self.config.output_dir
            .join(format!("training_{}.jsonl", playbook.id.replace("pb_", "")));
        
        tokio::fs::create_dir_all(&self.config.output_dir).await?;
        
        let jsonl: Vec<String> = training_data.iter()
            .map(|e| serde_json::to_string(e).unwrap())
            .collect();
        
        tokio::fs::write(&export_path, jsonl.join("\n")).await?;
        debug!("Exported training data to {}", export_path.display());

        // Simulate training
        let model = if self.config.use_mlx {
            self.train_with_mlx(playbook, &training_data, &export_path).await?
        } else {
            self.train_with_ollama(playbook, &training_data, &export_path).await?
        };

        if let Some(ref m) = model {
            self.models.push(m.clone());
            info!("Distillation complete: {} (accuracy: {:.2}%)", 
                m.name, m.validation_accuracy * 100.0);
        }

        Ok(model)
    }

    /// Train using MLX (Apple Silicon)
    async fn train_with_mlx(
        &self,
        playbook: &Playbook,
        _training_data: &[TrainingExample],
        _data_path: &Path,
    ) -> Result<Option<DistilledModel>> {
        info!("Training with MLX for playbook: {}", playbook.id);

        // In production, this would:
        // 1. Load base model with MLX
        // 2. Fine-tune on training data
        // 3. Validate on holdout set
        // 4. Export quantized model

        // Simulate training time
        tokio::time::sleep(tokio::time::Duration::from_secs(2)).await;

        // Simulate validation accuracy
        let validation_accuracy = 0.85 + (playbook.success_rate * 0.1);

        if validation_accuracy < self.config.min_success_rate {
            warn!("Model validation accuracy too low: {:.2}", validation_accuracy);
            return Ok(None);
        }

        let model_id = format!("distilled_{}", playbook.id.replace("pb_", ""));
        let model_path = self.config.output_dir.join(format!("{}.gguf", model_id));

        Ok(Some(DistilledModel {
            id: model_id,
            name: format!("Distilled {}", playbook.name),
            source_playbooks: vec![playbook.id.clone()],
            training_examples_count: _training_data.len(),
            validation_accuracy,
            model_path,
            created_at: current_timestamp(),
            training_time_secs: self.config.training_time_budget_secs / 2, // Simulated
            model_size_mb: 4000.0, // Simulated 4GB
        }))
    }

    /// Train using Ollama
    async fn train_with_ollama(
        &self,
        playbook: &Playbook,
        _training_data: &[TrainingExample],
        _data_path: &Path,
    ) -> Result<Option<DistilledModel>> {
        info!("Training with Ollama for playbook: {}", playbook.id);

        // In production, this would:
        // 1. Create Modelfile with training data
        // 2. Run ollama create with embeddings
        // 3. Validate on test set

        tokio::time::sleep(tokio::time::Duration::from_secs(2)).await;

        let validation_accuracy = 0.80 + (playbook.success_rate * 0.1);

        if validation_accuracy < self.config.min_success_rate {
            warn!("Model validation accuracy too low: {:.2}", validation_accuracy);
            return Ok(None);
        }

        let model_id = format!("distilled_{}", playbook.id.replace("pb_", ""));
        let model_path = self.config.output_dir.join(format!("{}.bin", model_id));

        Ok(Some(DistilledModel {
            id: model_id,
            name: format!("Distilled {}", playbook.name),
            source_playbooks: vec![playbook.id.clone()],
            training_examples_count: _training_data.len(),
            validation_accuracy,
            model_path,
            created_at: current_timestamp(),
            training_time_secs: self.config.training_time_budget_secs / 2,
            model_size_mb: 2000.0, // Simulated 2GB
        }))
    }

    /// Get recommendation for runtime based on available models
    pub fn recommend_runtime(&self, playbook_id: &str, confidence_threshold: f64) -> RuntimeTarget {
        if let Some(model) = self.models.iter().find(|m| m.source_playbooks.contains(&playbook_id.to_string())) {
            if model.validation_accuracy >= confidence_threshold {
                debug!("Found distilled model for {} with accuracy {:.2}", 
                    playbook_id, model.validation_accuracy);
                return RuntimeTarget::Local;
            }
        }

        RuntimeTarget::Frontier
    }

    /// Get all distilled models
    pub fn get_models(&self) -> &[DistilledModel] {
        &self.models
    }

    /// Get models for a specific playbook
    pub fn get_models_for_playbook(&self, playbook_id: &str) -> Vec<&DistilledModel> {
        self.models.iter()
            .filter(|m| m.source_playbooks.contains(&playbook_id.to_string()))
            .collect()
    }

    /// Export training data to JSONL format
    pub async fn export_to_jsonl(&self, output_path: &Path) -> Result<()> {
        let jsonl: Vec<String> = self.training_data.iter()
            .map(|e| serde_json::to_string(e).unwrap())
            .collect();
        
        tokio::fs::write(output_path, jsonl.join("\n")).await?;
        info!("Exported {} training examples to {}", 
            self.training_data.len(), output_path.display());
        
        Ok(())
    }

    /// Load existing distilled models
    pub async fn load_models(&mut self, models_dir: &Path) -> Result<()> {
        if !models_dir.exists() {
            return Ok(());
        }

        let manifest_path = models_dir.join("manifest.json");
        if manifest_path.exists() {
            let content = tokio::fs::read_to_string(&manifest_path).await?;
            self.models = serde_json::from_str(&content)?;
            info!("Loaded {} distilled models", self.models.len());
        }

        Ok(())
    }

    /// Save distilled models manifest
    pub async fn save_models(&self, models_dir: &Path) -> Result<()> {
        tokio::fs::create_dir_all(models_dir).await?;
        
        let manifest_path = models_dir.join("manifest.json");
        let content = serde_json::to_string_pretty(&self.models)?;
        tokio::fs::write(&manifest_path, content).await?;
        
        Ok(())
    }
}

/// Runtime router for choosing between frontier and local models
pub struct RuntimeRouter {
    distillation: DistillationEngine,
    /// Confidence thresholds for routing
    thresholds: HashMap<String, f64>,
}

impl RuntimeRouter {
    pub fn new(distillation: DistillationEngine) -> Self {
        Self {
            distillation,
            thresholds: HashMap::new(),
        }
    }

    /// Set threshold for a specific playbook
    pub fn set_threshold(&mut self, playbook_id: &str, threshold: f64) {
        self.thresholds.insert(playbook_id.to_string(), threshold);
    }

    /// Route execution to appropriate runtime
    pub fn route(&self, playbook: &Playbook, task_complexity: f64) -> RuntimeTarget {
        // Get threshold for this playbook or use default
        let threshold = self.thresholds.get(&playbook.id)
            .copied()
            .unwrap_or(0.8);

        // Check if we have a distilled model
        let has_distilled = self.distillation.recommend_runtime(&playbook.id, threshold) == RuntimeTarget::Local;

        // Route based on task characteristics
        if has_distilled && task_complexity < 0.6 {
            RuntimeTarget::Local
        } else if playbook.success_rate >= threshold {
            RuntimeTarget::Auto { frontier_threshold: threshold }
        } else {
            RuntimeTarget::Frontier
        }
    }

    /// Estimate cost for a given runtime
    pub fn estimate_cost(&self, runtime: &RuntimeTarget, tokens_in: u32, tokens_out: u32) -> CostEstimate {
        match runtime {
            RuntimeTarget::Frontier => CostEstimate {
                tokens_in,
                tokens_out,
                compute_time_secs: 30,
                runtime: RuntimeTarget::Frontier,
            },
            RuntimeTarget::Local => CostEstimate {
                tokens_in,
                tokens_out,
                compute_time_secs: 60, // Local may be slower
                runtime: RuntimeTarget::Local,
            },
            RuntimeTarget::Auto { frontier_threshold } => CostEstimate {
                tokens_in,
                tokens_out,
                compute_time_secs: 30,
                runtime: RuntimeTarget::Auto { frontier_threshold: *frontier_threshold },
            },
        }
    }
}

fn current_timestamp() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_eligibility_check() {
        let config = FrontierToLocalConfig::default();
        let engine = DistillationEngine::new(config);

        let eligible_playbook = Playbook {
            id: "test".to_string(),
            name: "Test".to_string(),
            description: "Test".to_string(),
            strategy: Strategy {
                approach: "Test".to_string(),
                steps: vec![],
                expected_outcomes: vec![],
                failure_modes: vec![],
            },
            success_rate: 0.9,
            validation_count: 5,
            created_at: 0,
            last_success_at: None,
            hints: vec![],
            tools: vec![],
            target_runtime: RuntimeTarget::Local,
        };

        assert!(engine.is_eligible_for_distillation(&eligible_playbook));

        let ineligible = Playbook {
            success_rate: 0.5,
            validation_count: 1,
            ..eligible_playbook.clone()
        };

        assert!(!engine.is_eligible_for_distillation(&ineligible));
    }

    #[test]
    fn test_runtime_router() {
        let config = FrontierToLocalConfig::default();
        let distillation = DistillationEngine::new(config);
        let router = RuntimeRouter::new(distillation);

        let playbook = Playbook {
            id: "test".to_string(),
            name: "Test".to_string(),
            description: "Test".to_string(),
            strategy: Strategy {
                approach: "Test".to_string(),
                steps: vec![],
                expected_outcomes: vec![],
                failure_modes: vec![],
            },
            success_rate: 0.9,
            validation_count: 5,
            created_at: 0,
            last_success_at: None,
            hints: vec![],
            tools: vec![],
            target_runtime: RuntimeTarget::Frontier,
        };

        // High success rate should auto-route
        let runtime = router.route(&playbook, 0.5);
        assert!(matches!(runtime, RuntimeTarget::Auto { .. }));
    }
}
