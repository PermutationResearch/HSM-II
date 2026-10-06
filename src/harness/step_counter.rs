//! Step Counter — explicit step tracking with hard limits.
//!
//! Prevents runaway execution by counting steps and enforcing limits.
//! Each worker call increments the counter. When the limit is reached,
//! the orchestrator stops and returns what it has.

use serde::{Deserialize, Serialize};

// ── Step Counter ───────────────────────────────────────────────────────

/// Configuration for step limits.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct StepConfig {
    /// Maximum steps before forced stop.
    pub max_steps: u32,
    /// Warning threshold (emit warning at this step).
    pub warning_threshold: u32,
    /// Whether to allow override via context.
    pub allow_override: bool,
}

impl Default for StepConfig {
    fn default() -> Self {
        Self {
            max_steps: 12,
            warning_threshold: 8,
            allow_override: false,
        }
    }
}

/// Tracks execution steps and enforces limits.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct StepCounter {
    /// Current step number.
    current: u32,
    /// Configuration.
    config: StepConfig,
    /// History of steps taken.
    history: Vec<StepRecord>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct StepRecord {
    pub step: u32,
    pub action: String,
    pub worker_role: String,
    pub timestamp_ms: u64,
    /// Currently unmeasured; `record_step` stores zero to mean unavailable.
    pub duration_ms: u64,
}

impl StepCounter {
    pub fn new(config: StepConfig) -> Self {
        Self {
            current: 0,
            config,
            history: Vec::new(),
        }
    }

    /// Record a step and check if limit is reached. Duration is not measured by
    /// this API; the recorded `duration_ms` remains zero until an elapsed-time
    /// input is added.
    pub fn record_step(&mut self, action: &str, worker_role: &str) -> StepResult {
        self.current += 1;

        self.history.push(StepRecord {
            step: self.current,
            action: action.to_string(),
            worker_role: worker_role.to_string(),
            timestamp_ms: now_millis(),
            duration_ms: 0,
        });

        if self.current >= self.config.max_steps {
            StepResult::Stop(format!(
                "Step limit reached ({}/{}). Stopping to prevent runaway execution.",
                self.current, self.config.max_steps
            ))
        } else if self.current >= self.config.warning_threshold {
            StepResult::Warning(format!(
                "Approaching step limit ({}/{}). Consider wrapping up.",
                self.current, self.config.max_steps
            ))
        } else {
            StepResult::Continue
        }
    }

    /// Check if limit is reached without incrementing.
    pub fn is_at_limit(&self) -> bool {
        self.current >= self.config.max_steps
    }

    /// Get current step count.
    pub fn current_step(&self) -> u32 {
        self.current
    }

    /// Get remaining steps.
    pub fn remaining(&self) -> u32 {
        self.config.max_steps.saturating_sub(self.current)
    }

    /// Get step history.
    pub fn history(&self) -> &[StepRecord] {
        &self.history
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub enum StepResult {
    Continue,
    Warning(String),
    Stop(String),
}

fn now_millis() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as u64
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn counts_steps() {
        let mut counter = StepCounter::new(StepConfig {
            max_steps: 5,
            ..Default::default()
        });
        for i in 0..4 {
            let result = counter.record_step(&format!("step {}", i), "worker");
            assert!(matches!(result, StepResult::Continue));
        }
        assert_eq!(counter.current_step(), 4);
        assert_eq!(counter.remaining(), 1);
    }

    #[test]
    fn stops_at_limit() {
        let mut counter = StepCounter::new(StepConfig {
            max_steps: 3,
            ..Default::default()
        });
        counter.record_step("step 1", "worker");
        counter.record_step("step 2", "worker");
        let result = counter.record_step("step 3", "worker");
        assert!(matches!(result, StepResult::Stop(_)));
    }

    #[test]
    fn warning_at_threshold() {
        let mut counter = StepCounter::new(StepConfig {
            max_steps: 10,
            warning_threshold: 8,
            ..Default::default()
        });
        for _ in 0..7 {
            counter.record_step("step", "worker");
        }
        let result = counter.record_step("step 8", "worker");
        assert!(matches!(result, StepResult::Warning(_)));
    }

    #[test]
    fn history_tracked() {
        let mut counter = StepCounter::new(StepConfig {
            max_steps: 5,
            ..Default::default()
        });
        counter.record_step("plan", "planner");
        counter.record_step("execute", "implementer");
        assert_eq!(counter.history().len(), 2);
        assert_eq!(counter.history()[0].worker_role, "planner");
    }
}
