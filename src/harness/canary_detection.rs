//! Canary Detection — detects eval regressions over time.
//!
//! Runs evals continuously and flags when scores drop below baseline.
//! Like unit tests that catch regressions as canaries in production.

use serde::{Deserialize, Serialize};
use std::collections::HashMap;

// ── Types ──────────────────────────────────────────────────────────────

/// A single eval run result.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct EvalRun {
    pub run_id: String,
    pub timestamp_ms: u64,
    pub task_id: String,
    pub score: f64,
    pub details: String,
    pub metadata: HashMap<String, String>,
}

/// Baseline metrics for comparison.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Baseline {
    pub mean_score: f64,
    pub std_dev: f64,
    pub min_score: f64,
    pub max_score: f64,
    pub sample_count: usize,
}

/// A detected regression.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Regression {
    pub run_id: String,
    pub task_id: String,
    pub expected_score: f64,
    pub actual_score: f64,
    pub deviation: f64,
    pub severity: RegressionSeverity,
    pub details: String,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub enum RegressionSeverity {
    /// Score dropped but within normal variance.
    Warning,
    /// Score dropped significantly (>1 std dev).
    Critical,
    /// Score dropped catastrophically (>2 std dev or below min).
    Catastrophic,
}

// ── Canary Detector ────────────────────────────────────────────────────

/// Detects regressions by comparing eval runs against a baseline.
pub struct CanaryDetector {
    /// Baselines per task.
    baselines: HashMap<String, Baseline>,
    /// Recent eval runs (ring buffer).
    recent_runs: Vec<EvalRun>,
    /// Maximum recent runs to keep.
    max_recent: usize,
    /// Regression thresholds.
    warning_threshold: f64,
    critical_threshold: f64,
}

impl Default for CanaryDetector {
    fn default() -> Self {
        Self::new()
    }
}

impl CanaryDetector {
    pub fn new() -> Self {
        Self {
            baselines: HashMap::new(),
            recent_runs: Vec::new(),
            max_recent: 100,
            warning_threshold: 1.0,  // 1 std dev
            critical_threshold: 2.0, // 2 std dev
        }
    }

    /// Record an eval run and check for regressions.
    pub fn record_and_check(&mut self, run: EvalRun) -> Option<Regression> {
        self.recent_runs.push(run.clone());
        if self.recent_runs.len() > self.max_recent {
            self.recent_runs.remove(0);
        }

        // Check for regression against the *existing* baseline first — it
        // must not include this run's own score, or the value under test
        // would contaminate the mean/std_dev it's compared against (most
        // damaging with a small sample_count, exactly when a canary should
        // be most sensitive).
        let regression = self.baselines.get(&run.task_id).and_then(|baseline| {
            let deviation = (run.score - baseline.mean_score) / baseline.std_dev.max(0.01);

            let severity = if deviation < -self.critical_threshold {
                RegressionSeverity::Catastrophic
            } else if deviation < -self.warning_threshold {
                RegressionSeverity::Critical
            } else if deviation < -0.5 {
                RegressionSeverity::Warning
            } else {
                return None; // No regression
            };

            Some(Regression {
                run_id: run.run_id.clone(),
                task_id: run.task_id.clone(),
                expected_score: baseline.mean_score,
                actual_score: run.score,
                deviation,
                severity,
                details: format!(
                    "Score {:.3} deviates {:.1} std devs from baseline {:.3} (std: {:.3})",
                    run.score, deviation, baseline.mean_score, baseline.std_dev
                ),
            })
        });

        // Update baseline incrementally with this run, for future checks.
        self.update_baseline(&run);

        regression
    }

    /// Update baseline with new run (incremental mean/variance).
    fn update_baseline(&mut self, run: &EvalRun) {
        // Seed a brand-new task's baseline at zero samples, not one seeded
        // with this run's own score — the incremental formula below folds
        // the run in exactly once either way. Seeding with sample_count: 1
        // and then re-applying the formula double-counted every task's
        // first observation and permanently inflated sample_count by one.
        let entry = self
            .baselines
            .entry(run.task_id.clone())
            .or_insert(Baseline {
                mean_score: 0.0,
                std_dev: 0.0,
                min_score: f64::INFINITY,
                max_score: f64::NEG_INFINITY,
                sample_count: 0,
            });

        let n = entry.sample_count as f64;
        let old_mean = entry.mean_score;
        let new_mean = (old_mean * n + run.score) / (n + 1.0);
        let variance = if n > 0.0 {
            ((entry.std_dev.powi(2) * n) + (run.score - old_mean) * (run.score - new_mean))
                / (n + 1.0)
        } else {
            0.0
        };

        entry.mean_score = new_mean;
        entry.std_dev = variance.max(0.0).sqrt();
        entry.min_score = entry.min_score.min(run.score);
        entry.max_score = entry.max_score.max(run.score);
        entry.sample_count += 1;
    }

    /// Get baseline for a task.
    pub fn baseline(&self, task_id: &str) -> Option<&Baseline> {
        self.baselines.get(task_id)
    }

    /// Get all baselines.
    pub fn all_baselines(&self) -> &HashMap<String, Baseline> {
        &self.baselines
    }
}

// ── Tests ──────────────────────────────────────────────────────────────

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn no_regression_on_normal_score() {
        let mut detector = CanaryDetector::new();
        // Establish baseline with variance
        let scores = [0.80, 0.82, 0.84, 0.86, 0.88, 0.80, 0.82, 0.84, 0.86, 0.88];
        for (i, score) in scores.iter().enumerate() {
            detector.record_and_check(EvalRun {
                run_id: format!("run-{}", i),
                timestamp_ms: i as u64,
                task_id: "task-1".into(),
                score: *score,
                details: String::new(),
                metadata: HashMap::new(),
            });
        }
        // Score within normal range should not trigger regression
        let result = detector.record_and_check(EvalRun {
            run_id: "run-10".into(),
            timestamp_ms: 10,
            task_id: "task-1".into(),
            score: 0.85,
            details: String::new(),
            metadata: HashMap::new(),
        });
        assert!(result.is_none());
    }

    #[test]
    fn critical_regression_detected() {
        let mut detector = CanaryDetector::new();
        // Establish baseline with consistent scores
        for i in 0..20 {
            detector.record_and_check(EvalRun {
                run_id: format!("run-{}", i),
                timestamp_ms: i,
                task_id: "task-1".into(),
                score: 0.85,
                details: String::new(),
                metadata: HashMap::new(),
            });
        }
        // Score drops significantly
        let result = detector.record_and_check(EvalRun {
            run_id: "run-20".into(),
            timestamp_ms: 20,
            task_id: "task-1".into(),
            score: 0.50,
            details: String::new(),
            metadata: HashMap::new(),
        });
        assert!(result.is_some());
        let reg = result.unwrap();
        assert!(reg.severity == RegressionSeverity::Catastrophic);
    }

    #[test]
    fn baseline_updates_incrementally() {
        let mut detector = CanaryDetector::new();
        detector.record_and_check(EvalRun {
            run_id: "run-1".into(),
            timestamp_ms: 0,
            task_id: "task-1".into(),
            score: 0.80,
            details: String::new(),
            metadata: HashMap::new(),
        });
        detector.record_and_check(EvalRun {
            run_id: "run-2".into(),
            timestamp_ms: 1,
            task_id: "task-1".into(),
            score: 0.90,
            details: String::new(),
            metadata: HashMap::new(),
        });
        let baseline = detector.baseline("task-1").unwrap();
        assert!(baseline.mean_score > 0.80 && baseline.mean_score < 0.90);
        assert!(baseline.sample_count >= 2);
    }
}
