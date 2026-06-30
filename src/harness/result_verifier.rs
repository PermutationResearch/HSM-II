//! Result Verification — checks query/tool results for anomalies.
//!
//! When an agent runs a SQL query or tool call, this module verifies
//! the result is plausible before accepting it. If the result looks
//! wrong (zero rows, unexpected types, stale data), it triggers
//! investigation and self-correction.

use serde::{Deserialize, Serialize};
use std::collections::HashMap;

// ── Verification Result ────────────────────────────────────────────────

/// Outcome of a result verification check.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct VerificationResult {
    /// Whether the result passes all checks.
    pub passed: bool,
    /// Individual check results.
    pub checks: Vec<CheckResult>,
    /// Overall assessment.
    pub assessment: Assessment,
    /// Suggested next action if verification failed.
    pub suggested_action: Option<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct CheckResult {
    pub check_name: String,
    pub passed: bool,
    pub detail: String,
    pub severity: CheckSeverity,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub enum CheckSeverity {
    Info,
    Warning,
    Error,
    Critical,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub enum Assessment {
    /// Result looks correct.
    Accept,
    /// Result might be wrong — investigate.
    Investigate,
    /// Result is definitely wrong — retry with different approach.
    Reject,
}

// ── Query Result Verification ──────────────────────────────────────────

/// A parsed query result for verification.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct QueryResult {
    pub columns: Vec<String>,
    pub rows: Vec<Vec<String>>,
    pub row_count: usize,
    pub execution_time_ms: u64,
    pub query: String,
}

impl QueryResult {
    pub fn empty(query: &str) -> Self {
        Self {
            columns: vec![],
            rows: vec![],
            row_count: 0,
            execution_time_ms: 0,
            query: query.to_string(),
        }
    }
}

/// Verify a SQL query result for anomalies.
pub fn verify_query_result(
    result: &QueryResult,
    context: &VerificationContext,
) -> VerificationResult {
    let mut checks = Vec::new();

    // Check 1: Zero rows
    checks.push(check_zero_rows(result, context));

    // Check 2: Unexpected row count
    checks.push(check_row_count(result, context));

    // Check 3: NULL-heavy results
    checks.push(check_null_ratio(result));

    // Check 4: Execution time anomaly
    checks.push(check_execution_time(result, context));

    // Check 5: Column count mismatch
    checks.push(check_column_count(result, context));

    // Check 6: Duplicate rows
    checks.push(check_duplicates(result));

    // Check 7: Stale data (if timestamp available)
    if let Some(max_age) = context.max_data_age_hours {
        checks.push(check_data_freshness(result, max_age));
    }

    // Determine overall assessment
    let has_critical = checks
        .iter()
        .any(|c| c.severity == CheckSeverity::Critical && !c.passed);
    let has_error = checks
        .iter()
        .any(|c| c.severity == CheckSeverity::Error && !c.passed);
    let has_warning = checks
        .iter()
        .any(|c| c.severity == CheckSeverity::Warning && !c.passed);

    let assessment = if has_critical {
        Assessment::Reject
    } else if has_error {
        Assessment::Investigate
    } else if has_warning {
        Assessment::Investigate
    } else {
        Assessment::Accept
    };

    let suggested_action = match assessment {
        Assessment::Reject => Some("Query returned unexpected results. Check filters, joins, and table freshness. Consider alternative query approach.".into()),
        Assessment::Investigate => Some("Query results look suspicious. Verify table schemas, check for NULL handling, and confirm data freshness.".into()),
        Assessment::Accept => None,
    };

    VerificationResult {
        passed: assessment == Assessment::Accept,
        checks,
        assessment,
        suggested_action,
    }
}

// ── Individual Checks ──────────────────────────────────────────────────

fn check_zero_rows(result: &QueryResult, context: &VerificationContext) -> CheckResult {
    if result.row_count == 0 {
        let severity = if context.expect_results {
            CheckSeverity::Error
        } else {
            CheckSeverity::Info
        };
        let detail = if context.expect_results {
            format!(
                "Expected rows but got 0. Query: {}",
                truncate_query(&result.query)
            )
        } else {
            "0 rows returned (expected for this query type)".into()
        };
        CheckResult {
            check_name: "zero_rows".into(),
            passed: !context.expect_results,
            detail,
            severity,
        }
    } else {
        CheckResult {
            check_name: "zero_rows".into(),
            passed: true,
            detail: format!("{} rows returned", result.row_count),
            severity: CheckSeverity::Info,
        }
    }
}

fn check_row_count(result: &QueryResult, context: &VerificationContext) -> CheckResult {
    if let Some(expected) = context.expected_row_count {
        let diff = (result.row_count as i64 - expected as i64).abs();
        let threshold = (expected as f64 * 0.5).max(10.0) as i64;
        if diff > threshold {
            CheckResult {
                check_name: "row_count".into(),
                passed: false,
                detail: format!(
                    "Row count {} differs significantly from expected {} (diff: {}, threshold: {})",
                    result.row_count, expected, diff, threshold
                ),
                severity: CheckSeverity::Warning,
            }
        } else {
            CheckResult {
                check_name: "row_count".into(),
                passed: true,
                detail: format!(
                    "Row count {} within expected range of {}",
                    result.row_count, expected
                ),
                severity: CheckSeverity::Info,
            }
        }
    } else {
        CheckResult {
            check_name: "row_count".into(),
            passed: true,
            detail: format!("{} rows (no expected count to compare)", result.row_count),
            severity: CheckSeverity::Info,
        }
    }
}

fn check_null_ratio(result: &QueryResult) -> CheckResult {
    if result.rows.is_empty() || result.columns.is_empty() {
        return CheckResult {
            check_name: "null_ratio".into(),
            passed: true,
            detail: "No data to check".into(),
            severity: CheckSeverity::Info,
        };
    }

    let total_cells = result.row_count * result.columns.len();
    let null_cells: usize = result
        .rows
        .iter()
        .flat_map(|row| row.iter())
        .filter(|cell| cell.is_empty() || cell.as_str() == "NULL" || cell.as_str() == "null")
        .count();

    let null_ratio = null_cells as f64 / total_cells as f64;
    if null_ratio > 0.8 {
        CheckResult {
            check_name: "null_ratio".into(),
            passed: false,
            detail: format!(
                "{:.1}% of cells are NULL/empty ({}/{}). Query may have incorrect JOIN or WHERE clause.",
                null_ratio * 100.0, null_cells, total_cells
            ),
            severity: CheckSeverity::Error,
        }
    } else if null_ratio > 0.5 {
        CheckResult {
            check_name: "null_ratio".into(),
            passed: false,
            detail: format!(
                "{:.1}% of cells are NULL/empty ({}/{}). High null ratio may indicate data quality issues.",
                null_ratio * 100.0, null_cells, total_cells
            ),
            severity: CheckSeverity::Warning,
        }
    } else {
        CheckResult {
            check_name: "null_ratio".into(),
            passed: true,
            detail: format!("{:.1}% null ratio (acceptable)", null_ratio * 100.0),
            severity: CheckSeverity::Info,
        }
    }
}

fn check_execution_time(result: &QueryResult, context: &VerificationContext) -> CheckResult {
    let threshold_ms = context.slow_query_threshold_ms.unwrap_or(30_000);
    if result.execution_time_ms > threshold_ms {
        CheckResult {
            check_name: "execution_time".into(),
            passed: false,
            detail: format!(
                "Query took {}ms (threshold: {}ms). May indicate missing indexes or Cartesian join.",
                result.execution_time_ms, threshold_ms
            ),
            severity: CheckSeverity::Warning,
        }
    } else {
        CheckResult {
            check_name: "execution_time".into(),
            passed: true,
            detail: format!("{}ms (within threshold)", result.execution_time_ms),
            severity: CheckSeverity::Info,
        }
    }
}

fn check_column_count(result: &QueryResult, context: &VerificationContext) -> CheckResult {
    if let Some(expected) = context.expected_column_count {
        if result.columns.len() != expected {
            CheckResult {
                check_name: "column_count".into(),
                passed: false,
                detail: format!(
                    "Got {} columns, expected {}. Query may select wrong fields.",
                    result.columns.len(),
                    expected
                ),
                severity: CheckSeverity::Warning,
            }
        } else {
            CheckResult {
                check_name: "column_count".into(),
                passed: true,
                detail: format!("{} columns (expected)", result.columns.len()),
                severity: CheckSeverity::Info,
            }
        }
    } else {
        CheckResult {
            check_name: "column_count".into(),
            passed: true,
            detail: format!("{} columns", result.columns.len()),
            severity: CheckSeverity::Info,
        }
    }
}

fn check_duplicates(result: &QueryResult) -> CheckResult {
    if result.rows.len() < 2 {
        return CheckResult {
            check_name: "duplicates".into(),
            passed: true,
            detail: "Too few rows to check for duplicates".into(),
            severity: CheckSeverity::Info,
        };
    }

    let unique_rows: std::collections::HashSet<String> =
        result.rows.iter().map(|row| row.join("|||")).collect();

    let dup_count = result.rows.len() - unique_rows.len();
    if dup_count > 0 && dup_count as f64 / result.rows.len() as f64 > 0.1 {
        CheckResult {
            check_name: "duplicates".into(),
            passed: false,
            detail: format!(
                "{}/{} rows are duplicates. Query may need DISTINCT or better grouping.",
                dup_count,
                result.rows.len()
            ),
            severity: CheckSeverity::Warning,
        }
    } else {
        CheckResult {
            check_name: "duplicates".into(),
            passed: true,
            detail: format!(
                "{} unique rows out of {}",
                unique_rows.len(),
                result.rows.len()
            ),
            severity: CheckSeverity::Info,
        }
    }
}

fn check_data_freshness(result: &QueryResult, max_age_hours: u64) -> CheckResult {
    // Look for timestamp-like columns and check if data is too old
    // This is a heuristic — we check if any column contains dates older than max_age
    for row in &result.rows {
        for cell in row {
            if let Some(age_hours) = parse_age_hours(cell) {
                if age_hours > max_age_hours as f64 {
                    return CheckResult {
                        check_name: "data_freshness".into(),
                        passed: false,
                        detail: format!(
                            "Found data aged {:.0} hours (max allowed: {} hours). Data may be stale.",
                            age_hours, max_age_hours
                        ),
                        severity: CheckSeverity::Warning,
                    };
                }
            }
        }
    }
    CheckResult {
        check_name: "data_freshness".into(),
        passed: true,
        detail: "Data appears fresh".into(),
        severity: CheckSeverity::Info,
    }
}

// ── Context ────────────────────────────────────────────────────────────

/// Context for verification decisions.
#[derive(Clone, Debug, Default)]
pub struct VerificationContext {
    /// Whether the query should return results (false for count/distinct checks).
    pub expect_results: bool,
    /// Expected row count (for deviation checks).
    pub expected_row_count: Option<usize>,
    /// Expected column count.
    pub expected_column_count: Option<usize>,
    /// Slow query threshold in milliseconds.
    pub slow_query_threshold_ms: Option<u64>,
    /// Maximum data age in hours (for freshness checks).
    pub max_data_age_hours: Option<u64>,
    /// Query purpose (for better error messages).
    pub purpose: Option<String>,
}

// ── Helpers ────────────────────────────────────────────────────────────

fn truncate_query(query: &str) -> String {
    if query.len() > 200 {
        format!("{}...", &query[..200])
    } else {
        query.to_string()
    }
}

/// Try to parse a cell value as age in hours (from "2026-01-15" or "2026-01-15T10:30:00" etc).
fn parse_age_hours(cell: &str) -> Option<f64> {
    // Simple heuristic: check if it looks like a date
    if cell.len() >= 10 && cell.as_bytes()[4] == b'-' && cell.as_bytes()[7] == b'-' {
        if let Ok(naive) = chrono::NaiveDateTime::parse_from_str(
            &format!("{}T00:00:00", &cell[..10]),
            "%Y-%m-%dT%H:%M:%S",
        ) {
            let now = chrono::Utc::now().naive_utc();
            let diff = now - naive;
            Some(diff.num_hours() as f64)
        } else {
            None
        }
    } else {
        None
    }
}

// ── Tests ──────────────────────────────────────────────────────────────

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn zero_rows_with_expectation_fails() {
        let result = QueryResult::empty("SELECT * FROM users WHERE 1=0");
        let ctx = VerificationContext {
            expect_results: true,
            ..Default::default()
        };
        let v = verify_query_result(&result, &ctx);
        assert!(!v.passed);
        assert_eq!(v.assessment, Assessment::Investigate);
    }

    #[test]
    fn zero_rows_without_expectation_passes() {
        let result = QueryResult::empty("SELECT COUNT(*) FROM users WHERE deleted=1");
        let ctx = VerificationContext {
            expect_results: false,
            ..Default::default()
        };
        let v = verify_query_result(&result, &ctx);
        assert!(v.passed);
    }

    #[test]
    fn high_null_ratio_flags_warning() {
        let mut rows = vec![];
        for _ in 0..10 {
            rows.push(vec!["NULL".into(); 5]);
        }
        let result = QueryResult {
            columns: vec!["a".into(); 5],
            rows,
            row_count: 10,
            execution_time_ms: 100,
            query: "SELECT * FROM t".into(),
        };
        let v = verify_query_result(&result, &VerificationContext::default());
        assert!(!v.passed);
        assert!(v
            .checks
            .iter()
            .any(|c| c.check_name == "null_ratio" && !c.passed));
    }

    #[test]
    fn normal_result_passes() {
        let result = QueryResult {
            columns: vec!["id".into(), "name".into()],
            rows: vec![
                vec!["1".into(), "Alice".into()],
                vec!["2".into(), "Bob".into()],
                vec!["3".into(), "Charlie".into()],
            ],
            row_count: 3,
            execution_time_ms: 50,
            query: "SELECT id, name FROM users LIMIT 3".into(),
        };
        let v = verify_query_result(&result, &VerificationContext::default());
        assert!(v.passed);
        assert_eq!(v.assessment, Assessment::Accept);
    }

    #[test]
    fn duplicate_rows_flagged() {
        let result = QueryResult {
            columns: vec!["id".into()],
            rows: vec![
                vec!["1".into()],
                vec!["1".into()],
                vec!["1".into()],
                vec!["1".into()],
                vec!["1".into()],
            ],
            row_count: 5,
            execution_time_ms: 10,
            query: "SELECT id FROM t".into(),
        };
        let v = verify_query_result(&result, &VerificationContext::default());
        assert!(v
            .checks
            .iter()
            .any(|c| c.check_name == "duplicates" && !c.passed));
    }

    #[test]
    fn slow_query_flagged() {
        let result = QueryResult {
            columns: vec!["x".into()],
            rows: vec![vec!["1".into()]],
            row_count: 1,
            execution_time_ms: 60_000,
            query: "SELECT * FROM huge_table".into(),
        };
        let ctx = VerificationContext {
            slow_query_threshold_ms: Some(30_000),
            ..Default::default()
        };
        let v = verify_query_result(&result, &ctx);
        assert!(v
            .checks
            .iter()
            .any(|c| c.check_name == "execution_time" && !c.passed));
    }
}
