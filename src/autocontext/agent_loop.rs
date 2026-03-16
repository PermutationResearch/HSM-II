//! AutoContext Multi-Agent Loop
//!
//! Implements the 4-agent learning cycle:
//! - Competitor: Proposes strategies
//! - Analyst: Evaluates outcomes
//! - Coach: Creates playbook updates
//! - Curator: Gates what persists

use anyhow::Result;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use tracing::{info, debug, warn};

use crate::autocontext::*;
use crate::ollama_client::{OllamaClient, OllamaConfig};

/// Configuration for the AutoContext loop
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct AutoContextConfig {
    /// Maximum generations per run
    pub max_generations: u32,
    /// Minimum success rate to approve a playbook
    pub min_success_rate: f64,
    /// Whether to use frontier models for proposals
    pub use_frontier_for_competitor: bool,
    /// Whether to use frontier models for analysis
    pub use_frontier_for_analyst: bool,
    /// Validation configuration
    pub validation: ValidationConfig,
    /// Distillation configuration
    pub distillation: FrontierToLocalConfig,
}

impl Default for AutoContextConfig {
    fn default() -> Self {
        Self {
            max_generations: 5,
            min_success_rate: 0.7,
            use_frontier_for_competitor: true,
            use_frontier_for_analyst: true,
            validation: ValidationConfig::default(),
            distillation: FrontierToLocalConfig::default(),
        }
    }
}

/// Configuration for validation
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ValidationConfig {
    pub staged_validation_enabled: bool,
    pub rollback_on_failure: bool,
    pub min_generations_before_approval: u32,
}

impl Default for ValidationConfig {
    fn default() -> Self {
        Self {
            staged_validation_enabled: true,
            rollback_on_failure: true,
            min_generations_before_approval: 2,
        }
    }
}

/// The AutoContext learning loop engine
pub struct AutoContextLoop {
    config: AutoContextConfig,
    llm: OllamaClient,
}

impl AutoContextLoop {
    pub fn new(config: AutoContextConfig) -> Self {
        let llm_config = OllamaConfig::default();
        let llm = OllamaClient::new(llm_config);
        
        Self { config, llm }
    }

    /// Run a single generation through the multi-agent loop
    pub async fn run_generation(
        &self,
        run_id: &str,
        gen_num: u32,
        scenario: &Scenario,
        knowledge: &mut KnowledgeBase,
    ) -> Result<Generation> {
        let gen_id = format!("{}_gen_{}", run_id, gen_num);
        let created_at = current_timestamp();

        debug!("Starting generation {} for {}", gen_num, run_id);

        // Step 1: Competitor proposes a strategy
        let proposal = self.competitor_propose(scenario, knowledge, gen_num).await?;
        debug!("Competitor proposed strategy: {}", proposal.strategy.approach);

        // Step 2: Execute the strategy
        let execution = self.execute_proposal(&proposal, scenario).await?;
        debug!("Execution complete: success={}", execution.success);

        // Step 3: Analyst evaluates the outcome
        let analysis = self.analyst_evaluate(&proposal, &execution, scenario).await?;
        debug!("Analyst evaluation: success={}", analysis.success);

        // Step 4: Coach creates updates
        let coaching = if analysis.success {
            Some(self.coach_create_updates(&proposal, &analysis, knowledge).await?)
        } else {
            None
        };

        // Step 5: Curator gates what persists
        let curation = if let Some(ref coach) = coaching {
            Some(self.curator_gate(&proposal, &analysis, coach, knowledge).await?)
        } else {
            None
        };

        let generation = Generation {
            id: gen_id,
            run_id: run_id.to_string(),
            gen_number: gen_num,
            scenario: scenario.clone(),
            proposal,
            analysis: Some(analysis),
            coaching,
            curation,
            execution: Some(execution),
            created_at,
            completed_at: Some(current_timestamp()),
        };

        Ok(generation)
    }

    /// Competitor agent: Propose a strategy for the scenario
    async fn competitor_propose(
        &self,
        scenario: &Scenario,
        knowledge: &KnowledgeBase,
        gen_num: u32,
    ) -> Result<Proposal> {
        // Get relevant hints
        let hints = knowledge.get_relevant_hints(&scenario.description);
        let hints_context = if hints.is_empty() {
            "No relevant hints available.".to_string()
        } else {
            hints.iter()
                .map(|h| format!("- {} (confidence: {:.0}%)", h.content, h.confidence * 100.0))
                .collect::<Vec<_>>()
                .join("\n")
        };

        // Get existing playbooks for similar scenarios
        let existing: Vec<_> = knowledge.find_playbooks(&scenario.name);
        let existing_context = if existing.is_empty() || gen_num == 0 {
            "No existing playbooks. You are proposing the initial strategy.".to_string()
        } else {
            format!("Existing playbooks:\n{}", 
                existing.iter()
                    .map(|p| format!("- {} (success rate: {:.0}%)", p.name, p.success_rate * 100.0))
                    .collect::<Vec<_>>()
                    .join("\n")
            )
        };

        let prompt = format!(
            r#"You are the Competitor agent in an AutoContext learning loop.
Your job is to propose the best strategy for accomplishing a task.

## Scenario
Name: {}
Description: {}

## Relevant Hints
{}

## {}

Propose a strategy in JSON format:
{{
  "approach": "High-level approach description",
  "steps": [
    {{"description": "Step 1", "tool": "tool_name", "validation_criteria": "How to validate"}},
    {{"description": "Step 2", "tool": null, "validation_criteria": null}}
  ],
  "expected_outcomes": ["Outcome 1", "Outcome 2"],
  "failure_modes": ["What could go wrong 1", "What could go wrong 2"]
}}

Also provide:
- "rationale": Why this strategy should work
- "estimated_success_rate": 0.0 to 1.0
- "estimated_cost": {{"tokens_in": 1000, "tokens_out": 500, "compute_time_secs": 30, "runtime": "Frontier" or "Local"}}"#,
            scenario.name,
            scenario.description,
            hints_context,
            existing_context
        );

        // Generate proposal using LLM
        let response = if self.config.use_frontier_for_competitor {
            // Would use frontier model here
            self.llm.generate(&prompt).await
        } else {
            self.llm.generate(&prompt).await
        };

        // Parse the response into a Proposal
        let strategy = self.parse_strategy_from_response(&response.text)?;
        
        // Estimate cost based on scenario complexity
        let estimated_cost = CostEstimate {
            tokens_in: 2000 + (scenario.description.len() as u32 / 4),
            tokens_out: 1500,
            compute_time_secs: 60,
            runtime: if self.config.use_frontier_for_competitor {
                RuntimeTarget::Frontier
            } else {
                RuntimeTarget::Local
            },
        };

        // Extract estimated success rate from response (default to 0.7)
        let estimated_success_rate = response.text
            .lines()
            .find(|l| l.contains("estimated_success_rate"))
            .and_then(|l| l.split(':').nth(1))
            .and_then(|v| v.trim().trim_matches(',').parse::<f64>().ok())
            .unwrap_or(0.7);

        Ok(Proposal {
            strategy,
            rationale: response.text.lines().take(3).collect::<Vec<_>>().join(" "),
            estimated_success_rate: estimated_success_rate.clamp(0.0, 1.0),
            estimated_cost,
        })
    }

    /// Execute the proposed strategy
    async fn execute_proposal(
        &self,
        proposal: &Proposal,
        scenario: &Scenario,
    ) -> Result<ExecutionResult> {
        debug!("Executing proposal with {} steps", proposal.strategy.steps.len());

        let start_time = std::time::Instant::now();
        let mut artifacts = Vec::new();
        let mut tool_executions = 0;

        // Execute each step
        for (i, step) in proposal.strategy.steps.iter().enumerate() {
            debug!("Executing step {}: {}", i + 1, step.description);
            
            if step.tool.is_some() {
                tool_executions += 1;
            }

            // In a real implementation, this would execute actual tools
            // For now, we simulate execution
            tokio::time::sleep(tokio::time::Duration::from_millis(100)).await;
        }

        // Simulate success/failure based on estimated success rate
        // In production, this would be actual execution results
        let success = rand::random::<f64>() < proposal.estimated_success_rate;

        let output = if success {
            format!("Successfully executed {} steps for scenario '{}'", 
                proposal.strategy.steps.len(), 
                scenario.name)
        } else {
            format!("Execution failed at step {}. See error log.", 
                (rand::random::<f64>() * proposal.strategy.steps.len() as f64) as usize + 1)
        };

        let duration_ms = start_time.elapsed().as_millis() as u64;

        Ok(ExecutionResult {
            success,
            output,
            error: if success { None } else { Some("Simulated failure".to_string()) },
            metrics: ExecutionMetrics {
                duration_ms,
                tokens_used: proposal.estimated_cost.tokens_in + proposal.estimated_cost.tokens_out,
                api_calls: 1,
                tool_executions,
                coherence_delta: if success { 0.1 } else { -0.05 },
            },
            artifacts,
        })
    }

    /// Analyst agent: Evaluate what happened and why
    async fn analyst_evaluate(
        &self,
        proposal: &Proposal,
        execution: &ExecutionResult,
        scenario: &Scenario,
    ) -> Result<Analysis> {
        let prompt = format!(
            r#"You are the Analyst agent. Analyze the execution outcome and explain what happened.

## Scenario
{}

## Proposed Strategy
{}

## Execution Result
Success: {}
Output: {}
Error: {:?}

## Metrics
Duration: {}ms
Tokens: {}
Tool executions: {}

Provide your analysis:
1. What happened (summary)
2. Why it happened (root cause analysis)
3. Key observations
4. Metrics assessment (as JSON: {{"metric_name": value}})"#,
            scenario.description,
            proposal.strategy.approach,
            execution.success,
            execution.output,
            execution.error,
            execution.metrics.duration_ms,
            execution.metrics.tokens_used,
            execution.metrics.tool_executions
        );

        let response = if self.config.use_frontier_for_analyst {
            self.llm.generate(&prompt).await
        } else {
            self.llm.generate(&prompt).await
        };

        // Parse metrics from response
        let mut metrics = HashMap::new();
        metrics.insert("duration_ms".to_string(), execution.metrics.duration_ms as f64);
        metrics.insert("tokens_used".to_string(), execution.metrics.tokens_used as f64);
        metrics.insert("tool_executions".to_string(), execution.metrics.tool_executions as f64);

        // Extract key observations from response
        let observations: Vec<String> = response.text
            .lines()
            .filter(|l| l.starts_with("-") || l.starts_with("*"))
            .map(|l| l.trim_start_matches("-").trim_start_matches("*").trim().to_string())
            .collect();

        Ok(Analysis {
            success: execution.success,
            what_happened: execution.output.clone(),
            why_it_happened: response.text.lines().take(2).collect::<Vec<_>>().join(" "),
            root_cause: if execution.success { None } else { Some("Execution failed".to_string()) },
            key_observations: if observations.is_empty() {
                vec!["No specific observations".to_string()]
            } else {
                observations
            },
            metrics,
        })
    }

    /// Coach agent: Create playbook updates from successful executions
    async fn coach_create_updates(
        &self,
        proposal: &Proposal,
        analysis: &Analysis,
        knowledge: &KnowledgeBase,
    ) -> Result<Coaching> {
        let prompt = format!(
            r#"You are the Coach agent. Based on the successful execution, create updates for the knowledge base.

## Strategy
{}

## Analysis
What happened: {}
Why: {}
Observations: {:?}

Create:
1. New hints that would help future runs
2. Playbook updates (if any existing playbooks should be modified)
3. Lessons learned

Format as JSON:
{{
  "new_hints": [{{"trigger": "when to use", "content": "the hint"}}],
  "playbook_updates": [{{"playbook_id": "id", "update_type": "AddStep", "content": "details"}}],
  "lessons_learned": ["lesson 1", "lesson 2"]
}}"#,
            proposal.strategy.approach,
            analysis.what_happened,
            analysis.why_it_happened,
            analysis.key_observations
        );

        let response = self.llm.generate(&prompt).await;

        // Parse hints from response
        let hints = if response.text.contains("new_hints") {
            vec![Hint {
                id: format!("hint_{}", current_timestamp()),
                trigger: proposal.strategy.approach.clone(),
                content: format!("Strategy succeeded: {}", analysis.what_happened),
                helpful_count: 1,
                confidence: proposal.estimated_success_rate,
                source_playbook: None,
            }]
        } else {
            vec![]
        };

        Ok(Coaching {
            playbook_updates: vec![],
            new_hints: hints,
            strategy_adjustments: analysis.key_observations.clone(),
            lessons_learned: vec![
                format!("Success rate: {:.0}%", proposal.estimated_success_rate * 100.0)
            ],
        })
    }

    /// Curator agent: Gate what knowledge is allowed to persist
    async fn curator_gate(
        &self,
        proposal: &Proposal,
        analysis: &Analysis,
        coaching: &Coaching,
        knowledge: &KnowledgeBase,
    ) -> Result<Curation> {
        // Check if meets minimum success rate
        let meets_threshold = proposal.estimated_success_rate >= self.config.min_success_rate;
        
        // Check if analysis confirms success
        let analysis_confirms = analysis.success;

        let approved = meets_threshold && analysis_confirms;

        let reasoning = if approved {
            format!(
                "Approved: Success rate {:.0}% meets threshold {:.0}% and analysis confirms success",
                proposal.estimated_success_rate * 100.0,
                self.config.min_success_rate * 100.0
            )
        } else {
            format!(
                "Rejected: Success rate {:.0}% below threshold {:.0}% or analysis indicates failure",
                proposal.estimated_success_rate * 100.0,
                self.config.min_success_rate * 100.0
            )
        };

        let approved_hints = if approved {
            coaching.new_hints.iter().map(|h| h.id.clone()).collect()
        } else {
            vec![]
        };

        let rejected = if approved {
            vec![]
        } else {
            vec![Rejection {
                item_type: "playbook".to_string(),
                item_id: "proposed".to_string(),
                reason: format!("Success rate too low: {:.0}%", proposal.estimated_success_rate * 100.0),
            }]
        };

        Ok(Curation {
            approved,
            approved_playbooks: if approved { vec!["proposed".to_string()] } else { vec![] },
            approved_hints,
            rejected_items: rejected,
            reasoning,
        })
    }

    /// Parse strategy from LLM response
    fn parse_strategy_from_response(&self, text: &str) -> Result<Strategy> {
        // Try to extract JSON from response
        let json_start = text.find('{').unwrap_or(0);
        let json_end = text.rfind('}').map(|i| i + 1).unwrap_or(text.len());
        let json_str = &text[json_start..json_end];

        // Parse the JSON into a Strategy
        let parsed: serde_json::Value = serde_json::from_str(json_str)?;

        let approach = parsed
            .get("approach")
            .and_then(|v| v.as_str())
            .unwrap_or("Default approach")
            .to_string();

        let steps: Vec<Step> = parsed
            .get("steps")
            .and_then(|v| v.as_array())
            .map(|arr| {
                arr.iter()
                    .filter_map(|step| {
                        Some(Step {
                            description: step.get("description")?.as_str()?.to_string(),
                            tool: step.get("tool").and_then(|v| v.as_str()).map(|s| s.to_string()),
                            validation_criteria: step.get("validation_criteria").and_then(|v| v.as_str()).map(|s| s.to_string()),
                            timeout_secs: Some(60),
                        })
                    })
                    .collect()
            })
            .unwrap_or_default();

        let expected_outcomes: Vec<String> = parsed
            .get("expected_outcomes")
            .and_then(|v| v.as_array())
            .map(|arr| arr.iter().filter_map(|v| v.as_str().map(|s| s.to_string())).collect())
            .unwrap_or_default();

        let failure_modes: Vec<String> = parsed
            .get("failure_modes")
            .and_then(|v| v.as_array())
            .map(|arr| arr.iter().filter_map(|v| v.as_str().map(|s| s.to_string())).collect())
            .unwrap_or_default();

        Ok(Strategy {
            approach,
            steps: if steps.is_empty() {
                vec![Step {
                    description: "Execute the task".to_string(),
                    tool: None,
                    validation_criteria: Some("Task completes successfully".to_string()),
                    timeout_secs: Some(60),
                }]
            } else {
                steps
            },
            expected_outcomes,
            failure_modes,
        })
    }
}

fn current_timestamp() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}
