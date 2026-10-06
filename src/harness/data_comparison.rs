//! Structured Data Comparison — compares SQL query results at column/row level.
//!
//! Used by the Data Platform agent to verify that generated SQL produces
//! the expected data, not just syntactically correct SQL.

use serde::{Deserialize, Serialize};
use std::collections::HashMap;

// ── Comparison Result ──────────────────────────────────────────────────

/// Result of comparing two query results or a result against expected data.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ComparisonResult {
    /// Whether the results match.
    pub matches: bool,
    /// Row-level comparison.
    pub row_comparison: RowComparison,
    /// Column-level comparison.
    pub column_comparison: ColumnComparison,
    /// Data-level comparison.
    pub data_comparison: DataComparison,
    /// Overall similarity score (0.0-1.0).
    pub similarity_score: f64,
    /// Human-readable summary.
    pub summary: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct RowComparison {
    pub expected_rows: usize,
    pub actual_rows: usize,
    pub row_match: bool,
    /// Count-based lower bound; exact missing row identities are unavailable.
    pub missing_rows: usize,
    /// Count-based lower bound; exact extra row identities are unavailable.
    pub extra_rows: usize,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ColumnComparison {
    pub expected_columns: Vec<String>,
    pub actual_columns: Vec<String>,
    pub columns_match: bool,
    pub missing_columns: Vec<String>,
    pub extra_columns: Vec<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct DataComparison {
    /// Cells that differ between expected and actual.
    pub differing_cells: Vec<CellDifference>,
    /// Total cells compared.
    pub total_cells: usize,
    /// Percentage of cells that match.
    pub match_percentage: f64,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct CellDifference {
    pub row: usize,
    pub column: String,
    pub expected: String,
    pub actual: String,
}

// ── Comparison Functions ───────────────────────────────────────────────

/// Compare two sets of query results (column + row + data level).
pub fn compare_query_results(
    expected: &super::result_verifier::QueryResult,
    actual: &super::result_verifier::QueryResult,
) -> ComparisonResult {
    let column_comparison = compare_columns(expected, actual);
    let row_comparison = compare_rows(expected, actual);
    let data_comparison = compare_data(expected, actual);

    let similarity_score =
        compute_similarity(&column_comparison, &row_comparison, &data_comparison);

    let matches = column_comparison.columns_match
        && row_comparison.row_match
        && data_comparison.differing_cells.is_empty();

    let summary = format!(
        "Columns: {} | Rows: {}/{} | Data: {:.0}% match | Overall: {:.0}%",
        if column_comparison.columns_match {
            "match"
        } else {
            "differ"
        },
        row_comparison.actual_rows,
        row_comparison.expected_rows,
        data_comparison.match_percentage,
        similarity_score * 100.0
    );

    ComparisonResult {
        matches,
        row_comparison,
        column_comparison,
        data_comparison,
        similarity_score,
        summary,
    }
}

fn compare_columns(
    expected: &super::result_verifier::QueryResult,
    actual: &super::result_verifier::QueryResult,
) -> ColumnComparison {
    let expected_set: std::collections::HashSet<&str> =
        expected.columns.iter().map(|s| s.as_str()).collect();
    let actual_set: std::collections::HashSet<&str> =
        actual.columns.iter().map(|s| s.as_str()).collect();

    let missing: Vec<String> = expected_set
        .difference(&actual_set)
        .map(|s| s.to_string())
        .collect();
    let extra: Vec<String> = actual_set
        .difference(&expected_set)
        .map(|s| s.to_string())
        .collect();

    ColumnComparison {
        expected_columns: expected.columns.clone(),
        actual_columns: actual.columns.clone(),
        columns_match: missing.is_empty() && extra.is_empty(),
        missing_columns: missing,
        extra_columns: extra,
    }
}

fn compare_rows(
    expected: &super::result_verifier::QueryResult,
    actual: &super::result_verifier::QueryResult,
) -> RowComparison {
    RowComparison {
        expected_rows: expected.row_count,
        actual_rows: actual.row_count,
        row_match: expected.row_count == actual.row_count,
        // Row-count-based approximation, not an exact set diff (QueryResult
        // carries no row identity to match specific rows against).
        missing_rows: expected.row_count.saturating_sub(actual.row_count),
        extra_rows: actual.row_count.saturating_sub(expected.row_count),
    }
}

fn compare_data(
    expected: &super::result_verifier::QueryResult,
    actual: &super::result_verifier::QueryResult,
) -> DataComparison {
    let mut differing = Vec::new();
    let mut total = 0;

    // Build column name map from expected
    let col_map: HashMap<usize, &str> = expected
        .columns
        .iter()
        .enumerate()
        .map(|(i, c)| (i, c.as_str()))
        .collect();

    // Compare row by row (up to min of both)
    let max_rows = expected.rows.len().min(actual.rows.len());
    for row_idx in 0..max_rows {
        let max_cols = expected.rows[row_idx].len().min(actual.rows[row_idx].len());
        for col_idx in 0..max_cols {
            total += 1;
            let expected_val = &expected.rows[row_idx][col_idx];
            let actual_val = &actual.rows[row_idx][col_idx];
            if expected_val != actual_val {
                let col_name = col_map.get(&col_idx).unwrap_or(&"unknown").to_string();
                differing.push(CellDifference {
                    row: row_idx,
                    column: col_name,
                    expected: expected_val.clone(),
                    actual: actual_val.clone(),
                });
            }
        }
    }

    let match_pct = if total > 0 {
        ((total - differing.len()) as f64 / total as f64) * 100.0
    } else {
        100.0
    };

    DataComparison {
        differing_cells: differing,
        total_cells: total,
        match_percentage: match_pct,
    }
}

fn compute_similarity(cols: &ColumnComparison, rows: &RowComparison, data: &DataComparison) -> f64 {
    let col_score = if cols.columns_match {
        1.0
    } else {
        1.0 - ((cols.missing_columns.len() + cols.extra_columns.len()) as f64
            / (cols.expected_columns.len().max(1)) as f64)
            .min(1.0)
    };

    let row_score = if rows.row_match {
        1.0
    } else {
        let diff = (rows.expected_rows as f64 - rows.actual_rows as f64).abs();
        1.0 - (diff / rows.expected_rows.max(1) as f64).min(1.0)
    };

    let data_score = data.match_percentage / 100.0;

    // Weighted average
    col_score * 0.2 + row_score * 0.3 + data_score * 0.5
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::harness::result_verifier::QueryResult;

    fn make_result(columns: Vec<&str>, rows: Vec<Vec<&str>>) -> QueryResult {
        let row_count = rows.len();
        QueryResult {
            columns: columns.into_iter().map(String::from).collect(),
            rows: rows
                .into_iter()
                .map(|r| r.into_iter().map(String::from).collect())
                .collect(),
            row_count,
            execution_time_ms: 10,
            query: "test".into(),
        }
    }

    #[test]
    fn identical_results_match() {
        let expected = make_result(
            vec!["id", "name"],
            vec![vec!["1", "Alice"], vec!["2", "Bob"]],
        );
        let actual = make_result(
            vec!["id", "name"],
            vec![vec!["1", "Alice"], vec!["2", "Bob"]],
        );
        let result = compare_query_results(&expected, &actual);
        assert!(result.matches);
        assert!(result.similarity_score > 0.99);
    }

    #[test]
    fn different_values_detected() {
        let expected = make_result(vec!["id", "name"], vec![vec!["1", "Alice"]]);
        let actual = make_result(vec!["id", "name"], vec![vec!["1", "Bob"]]);
        let result = compare_query_results(&expected, &actual);
        assert!(!result.matches);
        assert_eq!(result.data_comparison.differing_cells.len(), 1);
        assert_eq!(result.data_comparison.differing_cells[0].column, "name");
    }

    #[test]
    fn different_row_count_detected() {
        let expected = make_result(vec!["id"], vec![vec!["1"], vec!["2"], vec!["3"]]);
        let actual = make_result(vec!["id"], vec![vec!["1"]]);
        let result = compare_query_results(&expected, &actual);
        assert!(!result.matches);
        assert_eq!(result.row_comparison.expected_rows, 3);
        assert_eq!(result.row_comparison.actual_rows, 1);
    }

    #[test]
    fn different_columns_detected() {
        let expected = make_result(vec!["id", "name"], vec![vec!["1", "Alice"]]);
        let actual = make_result(vec!["id", "email"], vec![vec!["1", "alice@test.com"]]);
        let result = compare_query_results(&expected, &actual);
        assert!(!result.matches);
        assert!(result
            .column_comparison
            .missing_columns
            .contains(&"name".to_string()));
        assert!(result
            .column_comparison
            .extra_columns
            .contains(&"email".to_string()));
    }

    #[test]
    fn similarity_score_calculation() {
        let expected = make_result(vec!["a", "b"], vec![vec!["1", "x"], vec!["2", "y"]]);
        let actual = make_result(vec!["a", "b"], vec![vec!["1", "x"], vec!["2", "z"]]);
        let result = compare_query_results(&expected, &actual);
        // 1 cell differs out of 4 → 75% data match
        // Columns match, rows match → weighted score should be high
        assert!(result.similarity_score > 0.7);
        assert!(result.similarity_score < 1.0);
    }
}
