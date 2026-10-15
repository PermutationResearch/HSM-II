//! Eval Grader — our own scoring system for evaluating agent outputs.
//!
//! Not OpenAI Evals — our own framework that scores SQL correctness,
//! data accuracy, and explanation quality.

use serde::{Deserialize, Serialize};

// ── Grader Types ───────────────────────────────────────────────────────

/// Configuration for the eval grader.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct GraderConfig {
    /// Weight for SQL correctness (0.0-1.0).
    pub sql_weight: f64,
    /// Weight for data accuracy (0.0-1.0).
    pub data_weight: f64,
    /// Weight for explanation quality (0.0-1.0).
    pub explanation_weight: f64,
    /// Minimum passing score (0.0-1.0).
    pub passing_threshold: f64,
}

impl Default for GraderConfig {
    fn default() -> Self {
        Self {
            sql_weight: 0.4,
            data_weight: 0.4,
            explanation_weight: 0.2,
            passing_threshold: 0.7,
        }
    }
}

/// An eval task to grade.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct EvalTask {
    pub task_id: String,
    pub question: String,
    pub expected_sql: Option<String>,
    pub expected_data: Option<Vec<Vec<String>>>,
    pub expected_columns: Option<Vec<String>>,
    pub explanation_hints: Vec<String>,
}

/// The agent's output to grade.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct AgentOutput {
    pub sql: Option<String>,
    pub data: Option<Vec<Vec<String>>>,
    pub columns: Option<Vec<String>>,
    pub explanation: String,
    pub evidence: Vec<String>,
}

/// Grading result.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct GradeResult {
    pub task_id: String,
    pub overall_score: f64,
    pub passed: bool,
    pub sql_score: f64,
    pub data_score: f64,
    pub explanation_score: f64,
    pub feedback: Vec<String>,
    pub details: GradeDetails,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct GradeDetails {
    pub sql_correct: bool,
    pub data_matches: bool,
    pub columns_match: bool,
    pub explanation_quality: f64,
}

// ── Grader ─────────────────────────────────────────────────────────────

/// Grade an agent output against expected results.
pub fn grade(task: &EvalTask, output: &AgentOutput, config: &GraderConfig) -> GradeResult {
    let mut feedback = Vec::new();

    // Grade SQL
    let sql_score = grade_sql(task, output, &mut feedback);

    // Grade data
    let data_score = grade_data(task, output, &mut feedback);

    // Grade explanation
    let explanation_score = grade_explanation(task, output, &mut feedback);

    // Weighted overall score
    let overall_score = sql_score * config.sql_weight
        + data_score * config.data_weight
        + explanation_score * config.explanation_weight;

    let passed = overall_score >= config.passing_threshold;

    GradeResult {
        task_id: task.task_id.clone(),
        overall_score,
        passed,
        sql_score,
        data_score,
        explanation_score,
        feedback,
        details: GradeDetails {
            sql_correct: sql_score > 0.9,
            data_matches: data_score > 0.9,
            columns_match: output.columns == task.expected_columns,
            explanation_quality: explanation_score,
        },
    }
}

fn grade_sql(task: &EvalTask, output: &AgentOutput, feedback: &mut Vec<String>) -> f64 {
    match (&task.expected_sql, &output.sql) {
        (Some(expected), Some(actual)) => {
            // Compare SQL structure (not exact syntax)
            let expected_upper = expected.to_uppercase();
            let actual_upper = actual.to_uppercase();

            let mut score: f64 = 0.0;

            // Check table usage
            let expected_tables: Vec<&str> = extract_table_names(&expected_upper);
            let actual_tables: Vec<&str> = extract_table_names(&actual_upper);
            let table_overlap = expected_tables
                .iter()
                .filter(|t| actual_tables.contains(t))
                .count();
            if !expected_tables.is_empty() {
                score += (table_overlap as f64 / expected_tables.len() as f64) * 0.3;
            }

            // Check JOIN usage
            let expected_joins = expected_upper.matches("JOIN").count();
            let actual_joins = actual_upper.matches("JOIN").count();
            if expected_joins > 0 {
                if actual_joins >= expected_joins {
                    score += 0.3;
                } else {
                    score += (actual_joins as f64 / expected_joins as f64) * 0.3;
                }
            } else {
                score += 0.3; // No JOINs expected
            }

            // Check WHERE clause
            let has_expected_where = expected_upper.contains("WHERE");
            let has_actual_where = actual_upper.contains("WHERE");
            if has_expected_where == has_actual_where {
                score += 0.2;
            } else if has_expected_where {
                feedback.push("Missing WHERE clause".into());
            }

            // Check GROUP BY
            let has_expected_group = expected_upper.contains("GROUP BY");
            let has_actual_group = actual_upper.contains("GROUP BY");
            if has_expected_group == has_actual_group {
                score += 0.2;
            }

            score.min(1.0_f64)
        }
        (None, Some(_)) => 1.0, // No expected SQL, any SQL is fine
        (Some(_), None) => {
            feedback.push("No SQL provided".into());
            0.0
        }
        (None, None) => 0.5, // No SQL expected or provided
    }
}

fn grade_data(task: &EvalTask, output: &AgentOutput, feedback: &mut Vec<String>) -> f64 {
    match (&task.expected_data, &output.data) {
        (Some(expected), Some(actual)) => {
            // Compare row counts
            if expected.len() != actual.len() {
                feedback.push(format!(
                    "Row count mismatch: expected {}, got {}",
                    expected.len(),
                    actual.len()
                ));
                return 0.3;
            }

            // Compare cell values (up to min of both)
            let mut matches = 0;
            let mut total = 0;
            for (e_row, a_row) in expected.iter().zip(actual.iter()) {
                for (e_val, a_val) in e_row.iter().zip(a_row.iter()) {
                    total += 1;
                    if e_val == a_val || e_val.to_uppercase() == a_val.to_uppercase() {
                        matches += 1;
                    }
                }
            }

            if total > 0 {
                matches as f64 / total as f64
            } else {
                1.0
            }
        }
        (None, Some(_)) => 1.0,
        (Some(_), None) => {
            feedback.push("No data provided".into());
            0.0
        }
        (None, None) => 0.5,
    }
}

fn grade_explanation(task: &EvalTask, output: &AgentOutput, feedback: &mut Vec<String>) -> f64 {
    if output.explanation.is_empty() {
        feedback.push("No explanation provided".into());
        return 0.0;
    }

    let mut score: f64 = 0.5; // Base score for providing explanation

    // Check if explanation mentions key concepts from hints
    let explanation_lower = output.explanation.to_lowercase();
    for hint in &task.explanation_hints {
        if explanation_lower.contains(&hint.to_lowercase()) {
            score += 0.1;
        }
    }

    // Check explanation length (not too short, not too long)
    let len = output.explanation.len();
    if len > 50 && len < 2000 {
        score += 0.1;
    }

    // Check if explanation references evidence
    if !output.evidence.is_empty() {
        score += 0.1;
    }

    score.min(1.0_f64)
}

fn find_sql_keyword(sql_upper: &str, keyword: &str) -> Option<usize> {
    let mut search_from = 0;
    while let Some(relative) = sql_upper[search_from..].find(keyword) {
        let start = search_from + relative;
        let end = start + keyword.len();
        let is_identifier = |byte: u8| byte.is_ascii_alphanumeric() || byte == b'_' || byte == b'$';
        let left_boundary = start == 0 || !is_identifier(sql_upper.as_bytes()[start - 1]);
        let right_boundary = end == sql_upper.len() || !is_identifier(sql_upper.as_bytes()[end]);
        if left_boundary && right_boundary {
            return Some(start);
        }
        search_from = start + 1;
    }
    None
}

fn extract_table_names(sql: &str) -> Vec<&str> {
    let mut tables = Vec::new();
    // SQL keywords are ASCII; ASCII uppercasing preserves byte offsets so
    // offsets found here remain safe to apply to the original UTF-8 query.
    let upper = sql.to_ascii_uppercase();

    // FROM clause
    if let Some(pos) = find_sql_keyword(&upper, "FROM") {
        let after = &sql[pos + 4..];
        let after_upper = &upper[pos + 4..];
        // The table list ends at the next clause keyword, a newline, a
        // closing paren (subquery), a statement terminator, or — for a
        // single-line query with no trailing clause — the end of the string.
        // Only checking for '\n'/')' left ordinary single-line SQL with
        // nothing after the table list (e.g. "... FROM users GROUP BY status")
        // with no terminator at all, so zero tables were ever extracted.
        let mut end = after.len();
        for terminator in ["WHERE", "GROUP BY", "ORDER BY", "HAVING", "LIMIT", "JOIN"] {
            if let Some(idx) = find_sql_keyword(after_upper, terminator) {
                end = end.min(idx);
            }
        }
        if let Some(idx) = after.find(['\n', ')', ';']) {
            end = end.min(idx);
        }
        let table_str = &after[..end];
        for t in table_str.split(',') {
            let name = t.split_whitespace().next().unwrap_or("");
            if !name.is_empty() {
                tables.push(name);
            }
        }
    }

    // JOIN clauses
    let mut search = 0;
    while let Some(pos) = upper[search..].find("JOIN") {
        let actual = search + pos;
        let after = sql[actual + 4..].trim_start();
        if let Some(end) = after.find(|c: char| c.is_whitespace() || c == '(') {
            let name = after[..end].trim();
            if !name.is_empty() && !name.to_uppercase().starts_with("ON") {
                tables.push(name);
            }
        }
        search = actual + 4;
    }

    tables
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn grade_correct_sql() {
        let task = EvalTask {
            task_id: "t1".into(),
            question: "Count users by status".into(),
            expected_sql: Some("SELECT status, COUNT(*) FROM users GROUP BY status".into()),
            expected_data: None,
            expected_columns: None,
            explanation_hints: vec!["GROUP BY".into()],
        };
        let output = AgentOutput {
            sql: Some("SELECT status, COUNT(*) FROM users GROUP BY status".into()),
            data: None,
            columns: None,
            explanation: "Grouped users by status using GROUP BY".into(),
            evidence: vec![],
        };
        let result = grade(&task, &output, &GraderConfig::default());
        assert!(result.sql_score > 0.5);
    }

    #[test]
    fn grade_missing_sql() {
        let task = EvalTask {
            task_id: "t1".into(),
            question: "Count users".into(),
            expected_sql: Some("SELECT COUNT(*) FROM users".into()),
            expected_data: None,
            expected_columns: None,
            explanation_hints: vec![],
        };
        let output = AgentOutput {
            sql: None,
            data: None,
            columns: None,
            explanation: "I couldn't write the query".into(),
            evidence: vec![],
        };
        let result = grade(&task, &output, &GraderConfig::default());
        assert!(!result.passed);
    }

    #[test]
    fn grade_data_matches() {
        let task = EvalTask {
            task_id: "t1".into(),
            question: "Count users".into(),
            expected_sql: None,
            expected_data: Some(vec![vec!["5".into()]]),
            expected_columns: None,
            explanation_hints: vec![],
        };
        let output = AgentOutput {
            sql: None,
            data: Some(vec![vec!["5".into()]]),
            columns: None,
            explanation: "Found 5 users".into(),
            evidence: vec![],
        };
        let result = grade(&task, &output, &GraderConfig::default());
        assert!(result.passed);
        assert!(result.data_score > 0.9);
    }

    #[test]
    fn grade_explanation_quality() {
        let task = EvalTask {
            task_id: "t1".into(),
            question: "Analyze growth".into(),
            expected_sql: None,
            expected_data: None,
            expected_columns: None,
            explanation_hints: vec!["trend".into(), "percentage".into()],
        };
        let output = AgentOutput {
            sql: None,
            data: None,
            columns: None,
            explanation: "The trend shows 15% growth in user signups over the last quarter".into(),
            evidence: vec!["query_result".into()],
        };
        let result = grade(&task, &output, &GraderConfig::default());
        assert!(result.explanation_score > 0.7);
    }
}
