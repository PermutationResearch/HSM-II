//! Executable Tool Programs — composable, effect-tracked tool chains.
//!
//! Based on ToolPro (2606.19992): represent tool intent as executable
//! programs with effect types. Programs compose multiple tool calls
//! with loops, conditionals, joins, and retries.

use serde::{Deserialize, Serialize};
use std::collections::HashMap;

// ── Tool Program Types ─────────────────────────────────────────────────

/// An executable tool program — a sequence of tool calls with effects.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ToolProgram {
    /// Program identifier.
    pub id: String,
    /// Human-readable name.
    pub name: String,
    /// Steps in the program.
    pub steps: Vec<ProgramStep>,
    /// Input parameters for the program.
    pub inputs: Vec<ProgramInput>,
    /// Expected output schema.
    pub output_schema: Option<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ProgramStep {
    /// Step identifier.
    pub id: String,
    /// Tool to call.
    pub tool: String,
    /// Arguments (may reference inputs or previous outputs).
    pub args: HashMap<String, String>,
    /// Effect of this step (what changes).
    pub effect: EffectType,
    /// Conditions for this step to execute.
    pub conditions: Vec<StepCondition>,
    /// Maximum retries for this step.
    pub max_retries: u32,
    /// Timeout in seconds.
    pub timeout_secs: u64,
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub enum EffectType {
    /// No side effects (read-only).
    ReadOnly,
    /// Modifies files in workspace.
    FileModification,
    /// Makes network requests.
    NetworkRequest,
    /// Executes code (bash, subprocess).
    CodeExecution,
    /// Database mutation.
    DatabaseMutation,
    /// User notification.
    Notification,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct StepCondition {
    /// Key to check in program state.
    pub key: String,
    /// Expected value.
    pub value: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ProgramInput {
    pub name: String,
    pub description: String,
    pub required: bool,
    pub default: Option<String>,
}

/// Result of executing a program step.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct StepResult {
    pub step_id: String,
    pub success: bool,
    pub output: String,
    pub effect: EffectType,
    pub rollback_available: bool,
}

/// Result of executing a complete program.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ProgramResult {
    pub program_id: String,
    pub success: bool,
    pub step_results: Vec<StepResult>,
    pub total_effect: EffectType,
    pub rollback_available: bool,
    pub total_time_ms: u64,
}

// ── Program Executor ───────────────────────────────────────────────────

/// Executes tool programs with effect tracking and rollback support.
pub struct ProgramExecutor {
    /// Maximum steps per program.
    max_steps: u32,
    /// Default timeout per step (seconds).
    default_timeout_secs: u64,
}

impl ProgramExecutor {
    pub fn new() -> Self {
        Self {
            max_steps: 20,
            default_timeout_secs: 30,
        }
    }

    pub fn default_timeout_secs(&self) -> u64 {
        self.default_timeout_secs
    }

    /// Execute a tool program.
    pub async fn execute(
        &self,
        program: &ToolProgram,
        inputs: &HashMap<String, String>,
        step_executor: impl Fn(&ProgramStep, &HashMap<String, String>) -> StepResult,
    ) -> ProgramResult {
        let start = std::time::Instant::now();
        let mut step_results = Vec::new();
        let state = inputs.clone();
        let mut total_effect = EffectType::ReadOnly;
        let mut rollback_available = true;

        for step in &program.steps {
            // Check conditions
            if !self.check_conditions(&step.conditions, &state) {
                step_results.push(StepResult {
                    step_id: step.id.clone(),
                    success: true, // Skipped, not failed
                    output: "Skipped: conditions not met".into(),
                    effect: EffectType::ReadOnly,
                    rollback_available: false,
                });
                continue;
            }

            // Check step limit
            if step_results.len() as u32 >= self.max_steps {
                step_results.push(StepResult {
                    step_id: step.id.clone(),
                    success: false,
                    output: "Program step limit reached".into(),
                    effect: EffectType::ReadOnly,
                    rollback_available: false,
                });
                rollback_available = false;
                break;
            }

            // Execute step with retries
            let mut last_result = None;
            for attempt in 0..=step.max_retries {
                let result = step_executor(step, &state);
                if result.success {
                    last_result = Some(result);
                    break;
                }
                last_result = Some(result);
                if attempt < step.max_retries {
                    // Wait before retry
                    tokio::time::sleep(std::time::Duration::from_millis(
                        500 * (attempt as u64 + 1),
                    ))
                    .await;
                }
            }

            let result = last_result.unwrap_or(StepResult {
                step_id: step.id.clone(),
                success: false,
                output: "Max retries exceeded".into(),
                effect: EffectType::ReadOnly,
                rollback_available: false,
            });

            // Track effects
            if result.effect != EffectType::ReadOnly {
                total_effect = match (&total_effect, &result.effect) {
                    (EffectType::ReadOnly, other) => other.clone(),
                    (_, EffectType::CodeExecution) => EffectType::CodeExecution,
                    (EffectType::FileModification, _) => EffectType::FileModification,
                    _ => total_effect,
                };
                if result.effect == EffectType::CodeExecution
                    || result.effect == EffectType::DatabaseMutation
                {
                    rollback_available = false;
                }
            }

            step_results.push(result);

            if !step_results.last().map(|r| r.success).unwrap_or(true) {
                break;
            }
        }

        let all_success = step_results.iter().all(|r| r.success);

        ProgramResult {
            program_id: program.id.clone(),
            success: all_success,
            step_results,
            total_effect,
            rollback_available,
            total_time_ms: start.elapsed().as_millis() as u64,
        }
    }

    fn check_conditions(
        &self,
        conditions: &[StepCondition],
        state: &HashMap<String, String>,
    ) -> bool {
        conditions
            .iter()
            .all(|c| state.get(&c.key).map(|v| v == &c.value).unwrap_or(false))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn program_execution_basic() {
        let program = ToolProgram {
            id: "p1".into(),
            name: "Test Program".into(),
            steps: vec![ProgramStep {
                id: "s1".into(),
                tool: "read".into(),
                args: HashMap::new(),
                effect: EffectType::ReadOnly,
                conditions: vec![],
                max_retries: 0,
                timeout_secs: 10,
            }],
            inputs: vec![],
            output_schema: None,
        };

        let executor = ProgramExecutor::new();
        let inputs = HashMap::new();
        let result = tokio::runtime::Runtime::new()
            .unwrap()
            .block_on(
                executor.execute(&program, &inputs, |_step, _state| StepResult {
                    step_id: "s1".into(),
                    success: true,
                    output: "read ok".into(),
                    effect: EffectType::ReadOnly,
                    rollback_available: false,
                }),
            );

        assert!(result.success);
        assert_eq!(result.step_results.len(), 1);
        assert_eq!(result.total_effect, EffectType::ReadOnly);
    }

    #[test]
    fn program_step_failure_stops() {
        let program = ToolProgram {
            id: "p1".into(),
            name: "Test".into(),
            steps: vec![
                ProgramStep {
                    id: "s1".into(),
                    tool: "write".into(),
                    args: HashMap::new(),
                    effect: EffectType::FileModification,
                    conditions: vec![],
                    max_retries: 0,
                    timeout_secs: 10,
                },
                ProgramStep {
                    id: "s2".into(),
                    tool: "read".into(),
                    args: HashMap::new(),
                    effect: EffectType::ReadOnly,
                    conditions: vec![],
                    max_retries: 0,
                    timeout_secs: 10,
                },
            ],
            inputs: vec![],
            output_schema: None,
        };

        let executor = ProgramExecutor::new();
        let inputs = HashMap::new();
        let result = tokio::runtime::Runtime::new()
            .unwrap()
            .block_on(executor.execute(&program, &inputs, |step, _state| {
                if step.id == "s1" {
                    StepResult {
                        step_id: "s1".into(),
                        success: false,
                        output: "write failed".into(),
                        effect: EffectType::FileModification,
                        rollback_available: true,
                    }
                } else {
                    StepResult {
                        step_id: "s2".into(),
                        success: true,
                        output: "read ok".into(),
                        effect: EffectType::ReadOnly,
                        rollback_available: false,
                    }
                }
            }));

        assert!(!result.success);
        assert_eq!(result.step_results.len(), 1); // s2 not executed
    }

    #[test]
    fn program_condition_skips_step() {
        let program = ToolProgram {
            id: "p1".into(),
            name: "Conditional".into(),
            steps: vec![ProgramStep {
                id: "s1".into(),
                tool: "read".into(),
                args: HashMap::new(),
                effect: EffectType::ReadOnly,
                conditions: vec![StepCondition {
                    key: "mode".into(),
                    value: "advanced".into(),
                }],
                max_retries: 0,
                timeout_secs: 10,
            }],
            inputs: vec![],
            output_schema: None,
        };

        let executor = ProgramExecutor::new();
        let mut inputs = HashMap::new();
        inputs.insert("mode".into(), "basic".into()); // Doesn't match

        let result = tokio::runtime::Runtime::new()
            .unwrap()
            .block_on(
                executor.execute(&program, &inputs, |_step, _state| StepResult {
                    step_id: "s1".into(),
                    success: true,
                    output: "should not run".into(),
                    effect: EffectType::ReadOnly,
                    rollback_available: false,
                }),
            );

        assert!(result.success);
        assert_eq!(result.step_results[0].output, "Skipped: conditions not met");
    }

    #[test]
    fn effect_tracking() {
        let program = ToolProgram {
            id: "p1".into(),
            name: "Effects".into(),
            steps: vec![
                ProgramStep {
                    id: "s1".into(),
                    tool: "read".into(),
                    args: HashMap::new(),
                    effect: EffectType::ReadOnly,
                    conditions: vec![],
                    max_retries: 0,
                    timeout_secs: 10,
                },
                ProgramStep {
                    id: "s2".into(),
                    tool: "write".into(),
                    args: HashMap::new(),
                    effect: EffectType::FileModification,
                    conditions: vec![],
                    max_retries: 0,
                    timeout_secs: 10,
                },
                ProgramStep {
                    id: "s3".into(),
                    tool: "bash".into(),
                    args: HashMap::new(),
                    effect: EffectType::CodeExecution,
                    conditions: vec![],
                    max_retries: 0,
                    timeout_secs: 10,
                },
            ],
            inputs: vec![],
            output_schema: None,
        };

        let executor = ProgramExecutor::new();
        let inputs = HashMap::new();
        let result = tokio::runtime::Runtime::new()
            .unwrap()
            .block_on(executor.execute(&program, &inputs, |step, _state| {
                let effect = match step.id.as_str() {
                    "s1" => EffectType::ReadOnly,
                    "s2" => EffectType::FileModification,
                    "s3" => EffectType::CodeExecution,
                    _ => EffectType::ReadOnly,
                };
                StepResult {
                    step_id: step.id.clone(),
                    success: true,
                    output: "ok".into(),
                    effect,
                    rollback_available: effect != EffectType::CodeExecution,
                }
            }));

        // Total effect should be CodeExecution (most impactful)
        assert_eq!(result.total_effect, EffectType::CodeExecution);
        // Rollback not available after code execution
        assert!(!result.rollback_available);
    }
}
