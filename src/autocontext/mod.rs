//! AutoContext Integration for HSM-II
//!
//! Closed-loop learning system that validates and persists knowledge
//! across runs. Inspired by greyhaven-ai/autocontext.
//!
//! Core flow:
//! 1. Competitor proposes strategy
//! 2. Analyst evaluates outcome
//! 3. Coach turns analysis into playbook updates
//! 4. Curator gates what persists
//! 5. Successful strategies distill into CASS skills

use anyhow::Result;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};
use tracing::{info, warn, debug};

pub mod agent_loop;
pub mod distillation;
pub mod harness;
pub mod validation;

pub use agent_loop::{AutoContextLoop, AutoContextConfig};
pub use distillation::{DistillationEngine, FrontierToLocalConfig};
pub use harness::{ExecutionHarness, HarnessConfig, Scenario};
pub use validation::{ValidationGate, ValidationResult, StagedValidator};

/// Unique identifier for a run
pub type RunId = String;

/// A validated playbook - reusable strategy
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Playbook {
    pub id: String,
    pub name: String,
    pub description: String,
    /// The strategy/pattern that worked
    pub strategy: Strategy,
    /// Success rate (0.0 - 1.0)
    pub success_rate: f64,
    /// Number of times this was validated
    pub validation_count: u32,
    /// When created
    pub created_at: u64,
    /// Last successful execution
    pub last_success_at: Option<u64>,
    /// Associated hints
    pub hints: Vec<Hint>,
    /// Tools this playbook uses
    pub tools: Vec<String>,
    /// Target runtime (frontier or local)
    pub target_runtime: RuntimeTarget,
}

/// A strategy for accomplishing a task
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Strategy {
    /// The approach/method
    pub approach: String,
    /// Steps to execute
    pub steps: Vec<Step>,
    /// Expected outcomes
    pub expected_outcomes: Vec<String>,
    /// Failure modes to watch for
    pub failure_modes: Vec<String>,
}

/// Individual step in a strategy
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Step {
    pub description: String,
    pub tool: Option<String>,
    pub validation_criteria: Option<String>,
    pub timeout_secs: Option<u64>,
}

/// Contextual hint for future runs
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Hint {
    pub id: String,
    /// When this hint applies (trigger condition)
    pub trigger: String,
    /// The hint content
    pub content: String,
    /// How many times this hint helped
    pub helpful_count: u32,
    /// Confidence in this hint (0.0 - 1.0)
    pub confidence: f64,
    /// Source playbook
    pub source_playbook: Option<String>,
}

/// Target runtime for execution
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub enum RuntimeTarget {
    /// Frontier models (Claude, GPT-4)
    Frontier,
    /// Local models (Ollama, MLX)
    Local,
    /// Route based on confidence
    Auto { frontier_threshold: f64 },
}

/// A generation in the learning loop
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Generation {
    pub id: String,
    pub run_id: RunId,
    pub gen_number: u32,
    /// The scenario/task
    pub scenario: Scenario,
    /// Competitor's proposal
    pub proposal: Proposal,
    /// Analyst's evaluation
    pub analysis: Option<Analysis>,
    /// Coach's updates
    pub coaching: Option<Coaching>,
    /// Curator's decision
    pub curation: Option<Curation>,
    /// Execution result
    pub execution: Option<ExecutionResult>,
    /// Timestamp
    pub created_at: u64,
    pub completed_at: Option<u64>,
}

/// A proposal from the Competitor agent
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Proposal {
    pub strategy: Strategy,
    pub rationale: String,
    pub estimated_success_rate: f64,
    pub estimated_cost: CostEstimate,
}

/// Cost estimation
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct CostEstimate {
    pub tokens_in: u32,
    pub tokens_out: u32,
    pub compute_time_secs: u32,
    pub runtime: RuntimeTarget,
}

/// Analysis from the Analyst agent
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Analysis {
    pub success: bool,
    pub what_happened: String,
    pub why_it_happened: String,
    pub root_cause: Option<String>,
    pub key_observations: Vec<String>,
    pub metrics: HashMap<String, f64>,
}

/// Coaching from the Coach agent
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Coaching {
    pub playbook_updates: Vec<PlaybookUpdate>,
    pub new_hints: Vec<Hint>,
    pub strategy_adjustments: Vec<String>,
    pub lessons_learned: Vec<String>,
}

/// Update to an existing playbook
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct PlaybookUpdate {
    pub playbook_id: String,
    pub update_type: UpdateType,
    pub content: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub enum UpdateType {
    AddStep,
    RemoveStep,
    ModifyStep,
    AddTool,
    UpdateValidation,
    AdjustSuccessRate(f64),
}

/// Curation decision from the Curator agent
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Curation {
    pub approved: bool,
    pub approved_playbooks: Vec<String>,
    pub approved_hints: Vec<String>,
    pub rejected_items: Vec<Rejection>,
    pub reasoning: String,
}

/// Rejected item with reason
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Rejection {
    pub item_type: String,
    pub item_id: String,
    pub reason: String,
}

/// Result of executing a generation
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ExecutionResult {
    pub success: bool,
    pub output: String,
    pub error: Option<String>,
    pub metrics: ExecutionMetrics,
    pub artifacts: Vec<Artifact>,
}

/// Execution metrics
#[derive(Clone, Debug, Serialize, Deserialize, Default)]
pub struct ExecutionMetrics {
    pub duration_ms: u64,
    pub tokens_used: u32,
    pub api_calls: u32,
    pub tool_executions: u32,
    pub coherence_delta: f64,
}

/// Artifact produced during execution
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Artifact {
    pub id: String,
    pub name: String,
    pub content_type: String,
    pub content: String,
    pub metadata: HashMap<String, String>,
}

/// Persistent knowledge base for AutoContext
pub struct KnowledgeBase {
    base_path: PathBuf,
    pub playbooks: HashMap<String, Playbook>,
    pub hints: Vec<Hint>,
    pub runs: HashMap<RunId, RunRecord>,
}

/// Record of a complete run
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct RunRecord {
    pub id: RunId,
    pub scenario: Scenario,
    pub generations: Vec<Generation>,
    pub final_playbook: Option<Playbook>,
    pub start_time: u64,
    pub end_time: Option<u64>,
    pub success: bool,
}

impl KnowledgeBase {
    pub fn new(base_path: impl AsRef<Path>) -> Self {
        Self {
            base_path: base_path.as_ref().to_path_buf(),
            playbooks: HashMap::new(),
            hints: Vec::new(),
            runs: HashMap::new(),
        }
    }

    /// Load knowledge from disk
    pub async fn load(&mut self) -> Result<()> {
        let playbooks_path = self.base_path.join("playbooks.json");
        if playbooks_path.exists() {
            let content = tokio::fs::read_to_string(&playbooks_path).await?;
            let playbooks: Vec<Playbook> = serde_json::from_str(&content)?;
            self.playbooks = playbooks.into_iter()
                .map(|p| (p.id.clone(), p))
                .collect();
        }

        let hints_path = self.base_path.join("hints.json");
        if hints_path.exists() {
            let content = tokio::fs::read_to_string(&hints_path).await?;
            self.hints = serde_json::from_str(&content)?;
        }

        info!("Loaded {} playbooks, {} hints", self.playbooks.len(), self.hints.len());
        Ok(())
    }

    /// Save knowledge to disk
    pub async fn save(&self) -> Result<()> {
        tokio::fs::create_dir_all(&self.base_path).await?;

        let playbooks: Vec<&Playbook> = self.playbooks.values().collect();
        let playbooks_json = serde_json::to_string_pretty(&playbooks)?;
        tokio::fs::write(self.base_path.join("playbooks.json"), playbooks_json).await?;

        let hints_json = serde_json::to_string_pretty(&self.hints)?;
        tokio::fs::write(self.base_path.join("hints.json"), hints_json).await?;

        debug!("Saved knowledge base");
        Ok(())
    }

    /// Add or update a playbook
    pub fn upsert_playbook(&mut self, playbook: Playbook) {
        self.playbooks.insert(playbook.id.clone(), playbook);
    }

    /// Get playbook by ID
    pub fn get_playbook(&self, id: &str) -> Option<&Playbook> {
        self.playbooks.get(id)
    }

    /// Find playbooks matching a scenario
    pub fn find_playbooks(&self, scenario_type: &str) -> Vec<&Playbook> {
        self.playbooks.values()
            .filter(|p| p.description.contains(scenario_type) || 
                   p.strategy.approach.contains(scenario_type))
            .collect()
    }

    /// Get hints relevant to a task
    pub fn get_relevant_hints(&self, task: &str) -> Vec<&Hint> {
        self.hints.iter()
            .filter(|h| task.to_lowercase().contains(&h.trigger.to_lowercase()) ||
                   h.confidence > 0.8)
            .collect()
    }

    /// Add a hint
    pub fn add_hint(&mut self, hint: Hint) {
        self.hints.push(hint);
    }

    /// Record a run
    pub fn record_run(&mut self, run: RunRecord) {
        self.runs.insert(run.id.clone(), run);
    }
}

/// AutoContext manager - main entry point
pub struct AutoContext {
    pub knowledge: KnowledgeBase,
    pub config: AutoContextConfig,
    pub loop_engine: AutoContextLoop,
    pub distillation: DistillationEngine,
    pub validator: StagedValidator,
}

impl AutoContext {
    pub fn new(base_path: impl AsRef<Path>, config: AutoContextConfig) -> Self {
        let knowledge = KnowledgeBase::new(base_path);
        let loop_engine = AutoContextLoop::new(config.clone());
        let distillation = DistillationEngine::new(config.distillation.clone());
        let validator = StagedValidator::new(config.validation.clone());

        Self {
            knowledge,
            config,
            loop_engine,
            distillation,
            validator,
        }
    }

    /// Initialize and load existing knowledge
    pub async fn initialize(&mut self) -> Result<()> {
        self.knowledge.load().await?;
        info!("AutoContext initialized");
        Ok(())
    }

    /// Run the complete learning loop for a scenario
    pub async fn run_learning_loop(
        &mut self,
        scenario: Scenario,
        generations: u32,
    ) -> Result<RunRecord> {
        let run_id = format!("run_{}", current_timestamp());
        info!("Starting AutoContext learning loop: {} ({} gens)", run_id, generations);

        let mut run = RunRecord {
            id: run_id.clone(),
            scenario: scenario.clone(),
            generations: Vec::new(),
            final_playbook: None,
            start_time: current_timestamp(),
            end_time: None,
            success: false,
        };

        for gen_num in 0..generations {
            debug!("Generation {}/{} for {}", gen_num + 1, generations, run_id);
            
            let generation = self.run_generation(&run_id, gen_num, &scenario).await?;
            let success = generation.execution.as_ref().map(|e| e.success).unwrap_or(false);
            
            run.generations.push(generation);

            // Early exit if we have a successful validated playbook
            if success && gen_num >= 2 {
                info!("Early termination: successful strategy found at gen {}", gen_num);
                break;
            }
        }

        // Create final playbook from best generation
        if let Some(best) = self.select_best_generation(&run.generations) {
            if let Some(ref curation) = best.curation {
                if curation.approved {
                    let playbook = self.create_playbook_from_generation(best)?;
                    self.knowledge.upsert_playbook(playbook.clone());
                    run.final_playbook = Some(playbook);
                    run.success = true;
                }
            }
        }

        run.end_time = Some(current_timestamp());
        self.knowledge.record_run(run.clone());
        self.knowledge.save().await?;

        info!("Learning loop complete: {} (success={})", run_id, run.success);
        Ok(run)
    }

    /// Run a single generation through the multi-agent loop
    async fn run_generation(
        &mut self,
        run_id: &str,
        gen_num: u32,
        scenario: &Scenario,
    ) -> Result<Generation> {
        self.loop_engine.run_generation(run_id, gen_num, scenario, &mut self.knowledge).await
    }

    /// Select the best generation from a run
    fn select_best_generation<'a>(&self, generations: &'a [Generation]) -> Option<&'a Generation> {
        let mut best: Option<&Generation> = None;
        let mut best_score = 0;
        
        for g in generations {
            let approved = g.curation.as_ref().map(|c| c.approved).unwrap_or(false);
            let success = g.execution.as_ref().map(|e| e.success).unwrap_or(false);
            
            if approved && success {
                let score = g.analysis.as_ref().map(|an| an.success as i32).unwrap_or(0);
                if score > best_score {
                    best = Some(g);
                    best_score = score;
                }
            }
        }
        
        best
    }

    /// Create a playbook from a successful generation
    fn create_playbook_from_generation(&self, gen: &Generation) -> Result<Playbook> {
        let id = format!("pb_{}", current_timestamp());
        
        Ok(Playbook {
            id,
            name: gen.scenario.name.clone(),
            description: gen.scenario.description.clone(),
            strategy: gen.proposal.strategy.clone(),
            success_rate: gen.proposal.estimated_success_rate,
            validation_count: 1,
            created_at: current_timestamp(),
            last_success_at: Some(current_timestamp()),
            hints: gen.coaching.as_ref()
                .map(|c| c.new_hints.clone())
                .unwrap_or_default(),
            tools: gen.proposal.strategy.steps.iter()
                .filter_map(|s| s.tool.clone())
                .collect(),
            target_runtime: gen.proposal.estimated_cost.runtime.clone(),
        })
    }

    /// Execute using an existing playbook
    pub async fn execute_with_playbook(
        &self,
        playbook_id: &str,
        context: &HashMap<String, String>,
    ) -> Result<ExecutionResult> {
        let playbook = self.knowledge.get_playbook(playbook_id)
            .ok_or_else(|| anyhow::anyhow!("Playbook not found: {}", playbook_id))?;

        info!("Executing with playbook: {} ({})", playbook.name, playbook_id);

        let harness = ExecutionHarness::new(HarnessConfig::default());
        harness.execute_playbook(playbook, context).await
    }

    /// Check if we have a playbook for this scenario
    pub fn find_existing_playbook(&self, scenario: &Scenario) -> Option<&Playbook> {
        self.knowledge.find_playbooks(&scenario.name)
            .into_iter()
            .filter(|p| p.validation_count >= 2 && p.success_rate > 0.7)
            .max_by(|a, b| a.success_rate.partial_cmp(&b.success_rate).unwrap())
    }

    /// Get runtime recommendation for a task
    pub fn recommend_runtime(&self, task_complexity: f64, confidence: f64) -> RuntimeTarget {
        if confidence > 0.9 && task_complexity < 0.5 {
            RuntimeTarget::Local
        } else if confidence > 0.7 {
            RuntimeTarget::Auto { frontier_threshold: 0.8 }
        } else {
            RuntimeTarget::Frontier
        }
    }
}

fn current_timestamp() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}
