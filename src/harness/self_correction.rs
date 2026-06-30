//! Self-Correction Loop — agent evaluates its own progress and retries.
//!
//! When a query returns unexpected results (zero rows, high null ratio,
//! etc.), the agent investigates why, adjusts its approach, and tries
//! again. It retains full context and carries learnings between steps.

use super::ledger::TaskState;
use crate::harness::result_verifier::{
    Assessment, QueryResult, VerificationContext, VerificationResult,
};
use serde::{Deserialize, Serialize};

// ── Correction Loop ────────────────────────────────────────────────────

/// Configuration for the self-correction loop.
#[derive(Clone, Debug)]
pub struct CorrectionConfig {
    /// Maximum number of correction attempts before giving up.
    pub max_attempts: u32,
    /// Whether to record corrections as learnings.
    pub record_learnings: bool,
}

impl Default for CorrectionConfig {
    fn default() -> Self {
        Self {
            max_attempts: 3,
            record_learnings: true,
        }
    }
}

/// A single correction attempt.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct CorrectionAttempt {
    /// Attempt number (1-based).
    pub attempt: u32,
    /// The original query that failed.
    pub original_query: String,
    /// What the verification found wrong.
    pub verification: VerificationSummary,
    /// The adjusted query.
    pub adjusted_query: String,
    /// What was changed and why.
    pub adjustment_reason: String,
    /// Whether this attempt succeeded.
    pub succeeded: bool,
    /// Learning extracted from this correction (if any).
    pub learning: Option<CorrectionLearning>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct VerificationSummary {
    pub assessment: String,
    pub failed_checks: Vec<String>,
    pub suggested_action: Option<String>,
}

impl From<&VerificationResult> for VerificationSummary {
    fn from(v: &VerificationResult) -> Self {
        Self {
            assessment: format!("{:?}", v.assessment),
            failed_checks: v
                .checks
                .iter()
                .filter(|c| !c.passed)
                .map(|c| format!("{}: {}", c.check_name, c.detail))
                .collect(),
            suggested_action: v.suggested_action.clone(),
        }
    }
}

/// A learning extracted from a correction.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct CorrectionLearning {
    /// What was learned (e.g., "table X only contains first-party data").
    pub insight: String,
    /// The constraint or rule derived (e.g., "filter by experiment_gate, not experiment_name").
    pub constraint: String,
    /// Scope of the learning (global or personal).
    pub scope: LearningScope,
    /// Confidence in this learning (0.0-1.0).
    pub confidence: f64,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub enum LearningScope {
    /// Applies to all users and queries.
    Global,
    /// Applies to a specific user.
    Personal(String),
    /// Applies to a specific task or context.
    Contextual(String),
}

/// The full correction loop result.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct CorrectionLoopResult {
    /// All attempts made.
    pub attempts: Vec<CorrectionAttempt>,
    /// Final result (if any succeeded).
    pub final_result: Option<QueryResult>,
    /// Whether the loop converged.
    pub converged: bool,
    /// Total attempts made.
    pub total_attempts: u32,
    /// Learnings extracted.
    pub learnings: Vec<CorrectionLearning>,
}

/// Run the self-correction loop: verify → investigate → adjust → retry.
///
/// This is the core of the self-evaluating reasoning capability.
/// Returns the loop result; caller should update task_state separately.
pub async fn run_correction_loop<F, Fut>(
    initial_query: &str,
    context: &VerificationContext,
    config: &CorrectionConfig,
    execute_query: F,
) -> CorrectionLoopResult
where
    F: Fn(String) -> Fut,
    Fut: std::future::Future<Output = Result<QueryResult, String>>,
{
    let mut attempts = Vec::new();
    let mut current_query = initial_query.to_string();
    let mut learnings = Vec::new();

    for attempt_num in 1..=config.max_attempts {
        // Execute the query
        let result = match execute_query(current_query.clone()).await {
            Ok(r) => r,
            Err(e) => {
                attempts.push(CorrectionAttempt {
                    attempt: attempt_num,
                    original_query: initial_query.to_string(),
                    verification: VerificationSummary {
                        assessment: "Error".into(),
                        failed_checks: vec![format!("Execution error: {}", e)],
                        suggested_action: Some(
                            "Check query syntax and database connection.".into(),
                        ),
                    },
                    adjusted_query: current_query.clone(),
                    adjustment_reason: format!("Query execution failed: {}", e),
                    succeeded: false,
                    learning: None,
                });
                continue;
            }
        };

        // Verify the result
        let verification = crate::harness::result_verifier::verify_query_result(&result, context);

        if verification.passed || verification.assessment == Assessment::Accept {
            // Success!
            let learning = if config.record_learnings && attempt_num > 1 {
                Some(CorrectionLearning {
                    insight: format!(
                        "Query '{}' succeeded after {} adjustment(s)",
                        truncate_query_for_learning(&initial_query),
                        attempt_num - 1
                    ),
                    constraint: format!(
                        "Original query failed; adjusted version succeeded after {} attempts",
                        attempt_num
                    ),
                    scope: LearningScope::Contextual(context.purpose.clone().unwrap_or_default()),
                    confidence: 0.7,
                })
            } else {
                None
            };

            if let Some(l) = learning.clone() {
                learnings.push(l);
            }

            attempts.push(CorrectionAttempt {
                attempt: attempt_num,
                original_query: initial_query.to_string(),
                verification: VerificationSummary::from(&verification),
                adjusted_query: current_query.clone(),
                adjustment_reason: "Verified — result looks correct".into(),
                succeeded: true,
                learning,
            });

            return CorrectionLoopResult {
                attempts,
                final_result: Some(result),
                converged: true,
                total_attempts: attempt_num,
                learnings,
            };
        }

        // Result is suspicious — adjust the query
        let adjustment = suggest_adjustment(&current_query, &verification, None);
        let adjusted = adjustment.new_query.clone();

        // Record learning
        let learning = if config.record_learnings {
            Some(CorrectionLearning {
                insight: adjustment.insight.clone(),
                constraint: adjustment.constraint.clone(),
                scope: LearningScope::Contextual(context.purpose.clone().unwrap_or_default()),
                confidence: 0.6,
            })
        } else {
            None
        };

        if let Some(ref l) = learning {
            learnings.push(l.clone());
        }

        attempts.push(CorrectionAttempt {
            attempt: attempt_num,
            original_query: initial_query.to_string(),
            verification: VerificationSummary::from(&verification),
            adjusted_query: adjusted.clone(),
            adjustment_reason: adjustment.reason,
            succeeded: false,
            learning,
        });

        current_query = adjusted;
    }

    // All attempts exhausted
    CorrectionLoopResult {
        attempts,
        final_result: None,
        converged: false,
        total_attempts: config.max_attempts,
        learnings,
    }
}

// ── Adjustment Suggestions ─────────────────────────────────────────────

/// Suggested adjustment for a failed query.
pub struct QueryAdjustment {
    pub new_query: String,
    pub insight: String,
    pub constraint: String,
    pub reason: String,
}

/// Suggest an adjustment based on verification results.
pub fn suggest_adjustment(
    query: &str,
    verification: &VerificationResult,
    _task_state: Option<&TaskState>,
) -> QueryAdjustment {
    let failed_checks: Vec<&str> = verification
        .checks
        .iter()
        .filter(|c| !c.passed)
        .map(|c| c.check_name.as_str())
        .collect();

    // Strategy 1: Zero rows → add broadening hints
    if failed_checks.contains(&"zero_rows") {
        let suggestion = if query.to_uppercase().contains("WHERE") {
            "Try relaxing WHERE conditions or removing filters. The query may be too restrictive."
        } else {
            "Check if the table exists and has data. Try SELECT COUNT(*) first."
        };
        return QueryAdjustment {
            new_query: broaden_query(query),
            insight: "Query returned zero rows — may need relaxed filters".into(),
            constraint: "Apply broader filters when initial query returns zero rows".into(),
            reason: suggestion.into(),
        };
    }

    // Strategy 2: High null ratio → fix JOINs
    if failed_checks.contains(&"null_ratio") {
        return QueryAdjustment {
            new_query: fix_null_joins(query),
            insight: "High NULL ratio suggests incorrect JOIN or missing data".into(),
            constraint: "Verify JOIN conditions match actual foreign key relationships".into(),
            reason: "NULL ratio > 50% indicates JOIN may not be matching correctly".into(),
        };
    }

    // Strategy 3: Duplicate rows → add DISTINCT or fix grouping
    if failed_checks.contains(&"duplicates") {
        return QueryAdjustment {
            new_query: add_distinct_or_group(query),
            insight: "Duplicate rows detected — query needs DISTINCT or better GROUP BY".into(),
            constraint: "Always check for duplicates when querying without aggregation".into(),
            reason: "Duplicate rows suggest missing DISTINCT or incorrect GROUP BY".into(),
        };
    }

    // Strategy 4: Slow query → optimize
    if failed_checks.contains(&"execution_time") {
        return QueryAdjustment {
            new_query: optimize_slow_query(query),
            insight: "Query is slow — may need indexes or simpler JOINs".into(),
            constraint: "Avoid SELECT * on large tables; use specific columns".into(),
            reason: "Slow execution time suggests missing indexes or Cartesian join".into(),
        };
    }

    // Strategy 5: Use task state context for better suggestions
    if let Some(state) = _task_state {
        let recent_facts: Vec<&str> = state
            .facts
            .iter()
            .rev()
            .take(5)
            .map(|f| f.statement.as_str())
            .collect();
        if !recent_facts.is_empty() {
            return QueryAdjustment {
                new_query: query.to_string(), // Can't auto-fix without more context
                insight: format!(
                    "Recent context suggests: {}. Consider these when adjusting.",
                    recent_facts.join("; ")
                ),
                constraint: "Use recent task context to inform query adjustments".into(),
                reason: "Task state provides additional context for correction".into(),
            };
        }
    }

    // Default: generic suggestion
    QueryAdjustment {
        new_query: query.to_string(),
        insight: "Verification failed but no specific adjustment strategy matched".into(),
        constraint: "Review query manually based on verification feedback".into(),
        reason: verification.suggested_action.clone().unwrap_or_default(),
    }
}

// ── Query Transformation Helpers ───────────────────────────────────────

fn broaden_query(query: &str) -> String {
    let upper = query.to_uppercase();
    // Simple heuristic: remove the last WHERE condition
    if let Some(pos) = upper.rfind("AND") {
        let mut result = query.to_string();
        result.truncate(pos);
        result
    } else if let Some(pos) = upper.rfind("WHERE") {
        let mut result = query.to_string();
        result.truncate(pos);
        result
    } else {
        query.to_string()
    }
}

fn fix_null_joins(query: &str) -> String {
    // Suggest using INNER JOIN instead of LEFT JOIN
    query
        .replace("LEFT JOIN", "INNER JOIN")
        .replace("left join", "INNER JOIN")
}

fn add_distinct_or_group(query: &str) -> String {
    let upper = query.to_uppercase();
    if upper.contains("DISTINCT") {
        query.to_string()
    } else if upper.contains("GROUP BY") {
        query.to_string()
    } else {
        // Insert DISTINCT after SELECT
        query.replacen("SELECT", "SELECT DISTINCT", 1)
    }
}

fn optimize_slow_query(query: &str) -> String {
    let upper = query.to_uppercase();
    if upper.contains("SELECT *") {
        // Replace SELECT * with a note to use specific columns
        format!(
            "{} /* TODO: Replace SELECT * with specific columns */",
            query
        )
    } else {
        query.to_string()
    }
}

fn truncate_query_for_learning(query: &str) -> String {
    if query.len() > 100 {
        format!("{}...", &query[..100])
    } else {
        query.to_string()
    }
}

// ── Tests ──────────────────────────────────────────────────────────────

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn zero_rows_triggers_correction() {
        let result = QueryResult::empty("SELECT * FROM users WHERE 1=0");
        let ctx = VerificationContext {
            expect_results: true,
            ..Default::default()
        };
        let v = crate::harness::result_verifier::verify_query_result(&result, &ctx);
        assert!(!v.passed);
        let adj = suggest_adjustment("SELECT * FROM users WHERE id=999", &v, None);
        assert!(adj.insight.contains("zero rows"));
    }

    #[test]
    fn high_null_triggers_join_fix() {
        let mut rows = vec![];
        for _ in 0..10 {
            rows.push(vec!["NULL".into(); 3]);
        }
        let result = crate::harness::result_verifier::QueryResult {
            columns: vec!["a".into(), "b".into(), "c".into()],
            rows,
            row_count: 10,
            execution_time_ms: 100,
            query: "SELECT a,b,c FROM t LEFT JOIN u ON t.id=u.t_id".into(),
        };
        let v = crate::harness::result_verifier::verify_query_result(&result, &Default::default());
        let adj = suggest_adjustment("SELECT a,b,c FROM t LEFT JOIN u ON t.id=u.t_id", &v, None);
        assert!(adj.insight.contains("NULL ratio"));
    }

    #[test]
    fn broadening_removes_where() {
        let q = broaden_query("SELECT * FROM users WHERE active=1 AND age>18");
        assert!(q.contains("WHERE active=1"));
        assert!(!q.contains("AND age>18"));
    }

    #[test]
    fn add_distinct_works() {
        let q = add_distinct_or_group("SELECT category FROM products");
        assert!(q.contains("DISTINCT"));
    }
}
