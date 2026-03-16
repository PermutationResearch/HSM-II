//! AutoContext Execution Harness
//!
//! Executes strategies and playbooks with monitoring,
//! validation, and artifact collection.

use anyhow::Result;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::time::{Instant, SystemTime, UNIX_EPOCH};
use tracing::{info, debug, warn};

use crate::autocontext::*;

/// A scenario/task to be learned
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Scenario {
    pub id: String,
    pub name: String,
    pub description: String,
    /// Input parameters for the scenario
    pub inputs: HashMap<String, String>,
    /// Expected outputs
    pub expected_outputs: Vec<String>,
    /// Success criteria
    pub success_criteria: Vec<String>,
    /// Context for execution
    pub context: HashMap<String, String>,
    /// Category/type of scenario
    pub category: String,
}

impl Scenario {
    pub fn new(name: impl Into<String>, description: impl Into<String>) -> Self {
        Self {
            id: format!("scenario_{}", current_timestamp()),
            name: name.into(),
            description: description.into(),
            inputs: HashMap::new(),
            expected_outputs: Vec::new(),
            success_criteria: Vec::new(),
            context: HashMap::new(),
            category: "general".to_string(),
        }
    }

    pub fn with_input(mut self, key: impl Into<String>, value: impl Into<String>) -> Self {
        self.inputs.insert(key.into(), value.into());
        self
    }

    pub fn with_expected_output(mut self, output: impl Into<String>) -> Self {
        self.expected_outputs.push(output.into());
        self
    }

    pub fn with_success_criterion(mut self, criterion: impl Into<String>) -> Self {
        self.success_criteria.push(criterion.into());
        self
    }
}

/// Configuration for execution harness
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct HarnessConfig {
    /// Timeout for each step in seconds
    pub step_timeout_secs: u64,
    /// Maximum retries for failed steps
    pub max_retries: u32,
    /// Whether to continue on step failure
    pub continue_on_failure: bool,
    /// Whether to collect detailed metrics
    pub collect_detailed_metrics: bool,
    /// Sandbox mode (restricted permissions)
    pub sandbox_mode: bool,
}

impl Default for HarnessConfig {
    fn default() -> Self {
        Self {
            step_timeout_secs: 60,
            max_retries: 2,
            continue_on_failure: false,
            collect_detailed_metrics: true,
            sandbox_mode: true,
        }
    }
}

/// Execution harness for running strategies
pub struct ExecutionHarness {
    config: HarnessConfig,
    /// Step execution history
    step_history: Vec<StepExecution>,
    /// Collected artifacts
    artifacts: Vec<Artifact>,
}

/// Record of a single step execution
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct StepExecution {
    pub step_number: usize,
    pub description: String,
    pub started_at: u64,
    pub completed_at: Option<u64>,
    pub success: bool,
    pub output: Option<String>,
    pub error: Option<String>,
    pub retries: u32,
    pub metrics: StepMetrics,
}

/// Metrics for a step execution
#[derive(Clone, Debug, Serialize, Deserialize, Default)]
pub struct StepMetrics {
    pub duration_ms: u64,
    pub tokens_used: u32,
    pub memory_mb: f64,
    pub cpu_percent: f64,
}

impl ExecutionHarness {
    pub fn new(config: HarnessConfig) -> Self {
        Self {
            config,
            step_history: Vec::new(),
            artifacts: Vec::new(),
        }
    }

    /// Execute a complete playbook
    pub async fn execute_playbook(
        &self,
        playbook: &Playbook,
        context: &HashMap<String, String>,
    ) -> Result<ExecutionResult> {
        info!("Executing playbook: {} ({} steps)", 
            playbook.name, playbook.strategy.steps.len());

        let start_time = Instant::now();
        let mut all_success = true;
        let mut output_parts = Vec::new();

        for (i, step) in playbook.strategy.steps.iter().enumerate() {
            debug!("Executing step {}: {}", i + 1, step.description);

            let step_result = self.execute_step(step, context, i + 1).await;

            match step_result {
                Ok(execution) => {
                    if execution.success {
                        if let Some(ref out) = execution.output {
                            output_parts.push(out.clone());
                        }
                    } else {
                        all_success = false;
                        if !self.config.continue_on_failure {
                            break;
                        }
                    }
                }
                Err(e) => {
                    warn!("Step {} failed: {}", i + 1, e);
                    all_success = false;
                    if !self.config.continue_on_failure {
                        break;
                    }
                }
            }
        }

        let duration_ms = start_time.elapsed().as_millis() as u64;

        Ok(ExecutionResult {
            success: all_success,
            output: output_parts.join("\n"),
            error: if all_success { None } else { Some("Some steps failed".to_string()) },
            metrics: ExecutionMetrics {
                duration_ms,
                tokens_used: output_parts.iter().map(|s| s.len() as u32).sum::<u32>() / 4, // Rough estimate
                api_calls: self.step_history.len() as u32,
                tool_executions: playbook.tools.len() as u32,
                coherence_delta: if all_success { 0.1 } else { -0.05 },
            },
            artifacts: self.artifacts.clone(),
        })
    }

    /// Execute a single strategy (without full playbook)
    pub async fn execute_strategy(
        &self,
        strategy: &Strategy,
        context: &HashMap<String, String>,
    ) -> Result<ExecutionResult> {
        info!("Executing strategy: {} ({} steps)", 
            strategy.approach, strategy.steps.len());

        let start_time = Instant::now();
        let mut all_success = true;
        let mut output_parts = Vec::new();
        let mut tool_executions = 0;

        for (i, step) in strategy.steps.iter().enumerate() {
            if step.tool.is_some() {
                tool_executions += 1;
            }

            let step_result = self.execute_step(step, context, i + 1).await;

            match step_result {
                Ok(execution) => {
                    if execution.success {
                        if let Some(ref out) = execution.output {
                            output_parts.push(out.clone());
                        }
                    } else {
                        all_success = false;
                        if !self.config.continue_on_failure {
                            break;
                        }
                    }
                }
                Err(e) => {
                    warn!("Step {} failed: {}", i + 1, e);
                    all_success = false;
                    if !self.config.continue_on_failure {
                        break;
                    }
                }
            }
        }

        let duration_ms = start_time.elapsed().as_millis() as u64;

        Ok(ExecutionResult {
            success: all_success,
            output: output_parts.join("\n"),
            error: if all_success { None } else { Some("Some steps failed".to_string()) },
            metrics: ExecutionMetrics {
                duration_ms,
                tokens_used: output_parts.iter().map(|s| s.len() as u32).sum::<u32>() / 4,
                api_calls: strategy.steps.len() as u32,
                tool_executions,
                coherence_delta: if all_success { 0.1 } else { -0.05 },
            },
            artifacts: self.artifacts.clone(),
        })
    }

    /// Execute a single step with retry logic
    async fn execute_step(
        &self,
        step: &Step,
        context: &HashMap<String, String>,
        step_number: usize,
    ) -> Result<StepExecution> {
        let started_at = current_timestamp();
        let mut retries = 0;
        let mut last_error = None;

        loop {
            let result = self.try_execute_step(step, context).await;

            match result {
                Ok(output) => {
                    return Ok(StepExecution {
                        step_number,
                        description: step.description.clone(),
                        started_at,
                        completed_at: Some(current_timestamp()),
                        success: true,
                        output: Some(output),
                        error: None,
                        retries,
                        metrics: StepMetrics {
                            duration_ms: 100, // Would measure actual time
                            tokens_used: step.description.len() as u32 / 4,
                            memory_mb: 10.0,
                            cpu_percent: 5.0,
                        },
                    });
                }
                Err(e) => {
                    last_error = Some(e.to_string());
                    retries += 1;

                    if retries > self.config.max_retries {
                        return Ok(StepExecution {
                            step_number,
                            description: step.description.clone(),
                            started_at,
                            completed_at: Some(current_timestamp()),
                            success: false,
                            output: None,
                            error: last_error,
                            retries: retries - 1,
                            metrics: StepMetrics::default(),
                        });
                    }

                    debug!("Retrying step {} (attempt {})", step_number, retries + 1);
                    tokio::time::sleep(tokio::time::Duration::from_millis(500)).await;
                }
            }
        }
    }

    /// Try to execute a step once
    async fn try_execute_step(
        &self,
        step: &Step,
        context: &HashMap<String, String>,
    ) -> Result<String> {
        // In production, this would:
        // 1. Parse the tool to use
        // 2. Execute the tool with parameters
        // 3. Validate output against criteria
        // 4. Return result or error

        debug!("Executing step: {} (tool: {:?})", step.description, step.tool);

        // Simulate step execution
        tokio::time::sleep(tokio::time::Duration::from_millis(100)).await;

        // If there's a tool, simulate tool execution
        if let Some(ref tool) = step.tool {
            let tool_output = format!("Executed {}: {}", tool, step.description);
            
            // Validate if criteria specified
            if let Some(ref criteria) = step.validation_criteria {
                debug!("Validating against criteria: {}", criteria);
                // Would actually validate here
            }

            Ok(tool_output)
        } else {
            // No tool, just return description
            Ok(format!("Completed: {}", step.description))
        }
    }

    /// Validate execution against success criteria
    pub fn validate_execution(
        &self,
        result: &ExecutionResult,
        criteria: &[String],
    ) -> ValidationOutcome {
        let mut passed = Vec::new();
        let mut failed = Vec::new();

        for criterion in criteria {
            // Check if criterion is met
            let met = result.success && result.output.to_lowercase().contains(&criterion.to_lowercase());
            
            if met {
                passed.push(criterion.clone());
            } else {
                failed.push(criterion.clone());
            }
        }

        let score = if criteria.is_empty() {
            1.0
        } else {
            passed.len() as f64 / criteria.len() as f64
        };

        ValidationOutcome {
            all_passed: failed.is_empty(),
            passed,
            failed,
            score,
        }
    }

    /// Collect an artifact
    pub fn collect_artifact(&mut self, artifact: Artifact) {
        debug!("Collected artifact: {} ({})", artifact.name, artifact.content_type);
        self.artifacts.push(artifact);
    }

    /// Get step history
    pub fn get_history(&self) -> &[StepExecution] {
        &self.step_history
    }

    /// Get collected artifacts
    pub fn get_artifacts(&self) -> &[Artifact] {
        &self.artifacts
    }
}

/// Outcome of validation
#[derive(Clone, Debug)]
pub struct ValidationOutcome {
    pub all_passed: bool,
    pub passed: Vec<String>,
    pub failed: Vec<String>,
    pub score: f64,
}

/// Scenario builder for easy scenario creation
pub struct ScenarioBuilder {
    scenario: Scenario,
}

impl ScenarioBuilder {
    pub fn new(name: impl Into<String>) -> Self {
        Self {
            scenario: Scenario::new(name, ""),
        }
    }

    pub fn description(mut self, desc: impl Into<String>) -> Self {
        self.scenario.description = desc.into();
        self
    }

    pub fn input(mut self, key: impl Into<String>, value: impl Into<String>) -> Self {
        self.scenario.inputs.insert(key.into(), value.into());
        self
    }

    pub fn expected_output(mut self, output: impl Into<String>) -> Self {
        self.scenario.expected_outputs.push(output.into());
        self
    }

    pub fn success_criterion(mut self, criterion: impl Into<String>) -> Self {
        self.scenario.success_criteria.push(criterion.into());
        self
    }

    pub fn category(mut self, category: impl Into<String>) -> Self {
        self.scenario.category = category.into();
        self
    }

    pub fn context(mut self, key: impl Into<String>, value: impl Into<String>) -> Self {
        self.scenario.context.insert(key.into(), value.into());
        self
    }

    pub fn build(self) -> Scenario {
        self.scenario
    }
}

fn current_timestamp() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_scenario_creation() {
        let scenario = ScenarioBuilder::new("test_scenario")
            .description("A test scenario")
            .input("query", "test")
            .expected_output("result")
            .success_criterion("result contains 'success'")
            .category("test")
            .build();

        assert_eq!(scenario.name, "test_scenario");
        assert_eq!(scenario.inputs.get("query"), Some(&"test".to_string()));
        assert_eq!(scenario.success_criteria.len(), 1);
    }

    #[test]
    fn test_validation_outcome() {
        let harness = ExecutionHarness::new(HarnessConfig::default());
        
        let result = ExecutionResult {
            success: true,
            output: "The operation was successful".to_string(),
            error: None,
            metrics: ExecutionMetrics::default(),
            artifacts: vec![],
        };

        let criteria = vec![
            "successful".to_string(),
            "operation".to_string(),
            "missing".to_string(),
        ];

        let outcome = harness.validate_execution(&result, &criteria);
        
        assert!(!outcome.all_passed); // "missing" not in output
        assert_eq!(outcome.passed.len(), 2);
        assert_eq!(outcome.failed.len(), 1);
        assert!(outcome.score > 0.6);
    }
}
