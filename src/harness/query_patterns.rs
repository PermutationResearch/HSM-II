//! Query Pattern Extraction — analyzes historical queries to learn patterns.
//!
//! Extracts common joins, filters, aggregations, and table co-occurrence
//! from query history to inform future SQL generation.

use serde::{Deserialize, Serialize};
use std::collections::HashMap;

// ── Pattern Types ──────────────────────────────────────────────────────

/// A pattern extracted from query history.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct QueryPattern {
    /// Pattern type.
    pub pattern_type: PatternType,
    /// The pattern (e.g., "users JOIN orders ON users.id = orders.user_id").
    pub pattern: String,
    /// How many times this pattern was observed.
    pub frequency: usize,
    /// Tables involved in this pattern.
    pub tables: Vec<String>,
    /// Confidence in this pattern (0.0-1.0).
    pub confidence: f64,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub enum PatternType {
    /// Tables that are commonly joined together.
    JoinPattern,
    /// Common WHERE filter patterns.
    FilterPattern,
    /// Common GROUP BY aggregations.
    AggregationPattern,
    /// Tables that are commonly queried together.
    CoOccurrencePattern,
    /// Common column name patterns across tables.
    ColumnPattern,
}

/// Table co-occurrence information.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct TableCoOccurrence {
    pub table_a: String,
    pub table_b: String,
    pub co_occurrence_count: usize,
    pub common_join_keys: Vec<String>,
}

// ── Pattern Extraction ─────────────────────────────────────────────────

/// Extract query patterns from a history of SQL queries.
pub fn extract_patterns(queries: &[String]) -> Vec<QueryPattern> {
    let mut patterns = Vec::new();

    // Extract join patterns
    patterns.extend(extract_join_patterns(queries));

    // Extract filter patterns
    patterns.extend(extract_filter_patterns(queries));

    // Extract aggregation patterns
    patterns.extend(extract_aggregation_patterns(queries));

    // Extract co-occurrence patterns
    patterns.extend(extract_co_occurrence_patterns(queries));

    // Sort by frequency
    patterns.sort_by_key(|pattern| std::cmp::Reverse(pattern.frequency));

    patterns
}

fn extract_join_patterns(queries: &[String]) -> Vec<QueryPattern> {
    let mut join_counts: HashMap<String, (usize, Vec<String>)> = HashMap::new();

    for query in queries {
        let upper = query.to_uppercase();
        // Simple regex-like extraction of JOIN clauses
        if let Some(pos) = upper.find("JOIN") {
            let after_join = query[pos + 4..].trim_start();
            if let Some(table_end) =
                after_join.find(|c: char| c.is_whitespace() || c == '(' || c == '\n')
            {
                let table = after_join[..table_end].trim().to_string();
                if !table.is_empty() && !table.to_uppercase().starts_with("ON") {
                    let entry = join_counts.entry(table).or_insert((0, vec![]));
                    entry.0 += 1;
                    // Extract ON clause for join keys
                    if let Some(on_pos) = upper[pos + 4..].find("ON") {
                        let on_clause = &query[pos + 4 + on_pos + 2..];
                        let on_end = on_clause.find(['\n', ')', ';']).unwrap_or(on_clause.len());
                        let join_key = on_clause[..on_end].trim().to_string();
                        if !entry.1.contains(&join_key) {
                            entry.1.push(join_key);
                        }
                    }
                }
            }
        }
    }

    join_counts
        .into_iter()
        .filter(|(_, (count, _))| *count >= 2)
        .map(|(table, (count, join_keys))| QueryPattern {
            pattern_type: PatternType::JoinPattern,
            pattern: format!(
                "Commonly joined with: {} on {}",
                table,
                join_keys.join(", ")
            ),
            frequency: count,
            tables: vec![table],
            confidence: (count as f64 / queries.len() as f64).min(1.0),
        })
        .collect()
}

fn extract_filter_patterns(queries: &[String]) -> Vec<QueryPattern> {
    let mut filter_counts: HashMap<String, usize> = HashMap::new();

    for query in queries {
        let upper = query.to_uppercase();
        // Extract WHERE conditions
        if let Some(where_pos) = upper.find("WHERE") {
            let where_clause = &query[where_pos + 5..];
            // Simple extraction: find column = 'value' patterns
            for part in where_clause.split(['A', 'O', '\n']) {
                let trimmed = part.trim();
                if trimmed.contains('=') && !trimmed.to_uppercase().starts_with("GROUP") {
                    let filter_key = trimmed.split('=').next().unwrap_or("").trim().to_string();
                    if !filter_key.is_empty() && filter_key.len() > 2 {
                        *filter_counts.entry(filter_key).or_insert(0) += 1;
                    }
                }
            }
        }
    }

    filter_counts
        .into_iter()
        .filter(|(_, count)| *count >= 2)
        .map(|(column, count)| QueryPattern {
            pattern_type: PatternType::FilterPattern,
            pattern: format!("Commonly filtered on: {}", column),
            frequency: count,
            tables: vec![],
            confidence: (count as f64 / queries.len() as f64).min(1.0),
        })
        .collect()
}

fn extract_aggregation_patterns(queries: &[String]) -> Vec<QueryPattern> {
    let mut agg_counts: HashMap<String, usize> = HashMap::new();

    for query in queries {
        let upper = query.to_uppercase();
        // Extract GROUP BY columns
        if let Some(group_pos) = upper.find("GROUP BY") {
            let group_clause = &query[group_pos + 8..];
            let group_end = group_clause
                .find(['\n', ')', ';'])
                .unwrap_or(group_clause.len());
            let group_cols = group_clause[..group_end].trim().to_string();
            if !group_cols.is_empty() {
                *agg_counts.entry(group_cols).or_insert(0) += 1;
            }
        }
    }

    agg_counts
        .into_iter()
        .filter(|(_, count)| *count >= 2)
        .map(|(columns, count)| QueryPattern {
            pattern_type: PatternType::AggregationPattern,
            pattern: format!("Common GROUP BY: {}", columns),
            frequency: count,
            tables: vec![],
            confidence: (count as f64 / queries.len() as f64).min(1.0),
        })
        .collect()
}

fn extract_co_occurrence_patterns(queries: &[String]) -> Vec<QueryPattern> {
    let mut co_occurrence: HashMap<(String, String), usize> = HashMap::new();

    for query in queries {
        // Simple table extraction: find words after FROM/JOIN
        let tables = extract_tables_from_query(query);
        for i in 0..tables.len() {
            for j in (i + 1)..tables.len() {
                let key = if tables[i] < tables[j] {
                    (tables[i].clone(), tables[j].clone())
                } else {
                    (tables[j].clone(), tables[i].clone())
                };
                *co_occurrence.entry(key).or_insert(0) += 1;
            }
        }
    }

    co_occurrence
        .into_iter()
        .filter(|(_, count)| *count >= 2)
        .map(|((a, b), count)| QueryPattern {
            pattern_type: PatternType::CoOccurrencePattern,
            pattern: format!("{} and {} queried together", a, b),
            frequency: count,
            tables: vec![a, b],
            confidence: (count as f64 / queries.len() as f64).min(1.0),
        })
        .collect()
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

/// Extract table names from a SQL query (simple heuristic).
fn extract_tables_from_query(query: &str) -> Vec<String> {
    let upper = query.to_ascii_uppercase();
    let mut tables = Vec::new();

    // Extract from FROM clause
    if let Some(from_pos) = find_sql_keyword(&upper, "FROM") {
        let after_from = query[from_pos + 4..].trim();
        let end = after_from
            .find(['\n', ')', ';'])
            .unwrap_or(after_from.len());
        let table_str = after_from[..end].trim();
        // Split by comma for multiple tables
        for table in table_str.split(',') {
            let table = table.split_whitespace().next().unwrap_or("").to_string();
            if !table.is_empty()
                && !table.to_uppercase().starts_with("WHERE")
                && !table.to_uppercase().starts_with("GROUP")
                && !table.to_uppercase().starts_with("ORDER")
                && !table.to_uppercase().starts_with("LIMIT")
            {
                tables.push(table);
            }
        }
    }

    // Extract from JOIN clauses
    let mut search_start = 0;
    while let Some(join_pos) = find_sql_keyword(&upper[search_start..], "JOIN") {
        let actual_pos = search_start + join_pos;
        let after_join_untrimmed = &query[actual_pos + 4..];
        let after_join = after_join_untrimmed.trim_start();
        let leading_ws = after_join_untrimmed.len() - after_join.len();
        let end = after_join
            .find(|c: char| c.is_whitespace() || c == '(' || c == '\n')
            .unwrap_or(after_join.len());
        let table = after_join[..end].trim().to_string();
        if !table.is_empty() && !table.to_uppercase().starts_with("ON") {
            tables.push(table);
        }
        // Advance just past the table name we extracted (not to end-of-string),
        // so later JOIN clauses in the same query are still found.
        search_start = actual_pos + 4 + leading_ws + end;
    }

    tables
}

// ── Rendering ──────────────────────────────────────────────────────────

/// Render patterns as a summary for LLM context.
pub fn render_patterns_for_prompt(patterns: &[QueryPattern]) -> String {
    if patterns.is_empty() {
        return "No query patterns extracted yet.".into();
    }

    let mut parts = vec!["## Query Patterns (from history)".into()];

    // Group by type
    let join_patterns: Vec<_> = patterns
        .iter()
        .filter(|p| p.pattern_type == PatternType::JoinPattern)
        .collect();
    let filter_patterns: Vec<_> = patterns
        .iter()
        .filter(|p| p.pattern_type == PatternType::FilterPattern)
        .collect();
    let agg_patterns: Vec<_> = patterns
        .iter()
        .filter(|p| p.pattern_type == PatternType::AggregationPattern)
        .collect();

    if !join_patterns.is_empty() {
        parts.push("### Common Joins".into());
        for p in &join_patterns {
            parts.push(format!(
                "- {} (seen {}x, confidence: {:.0}%)",
                p.pattern,
                p.frequency,
                p.confidence * 100.0
            ));
        }
    }

    if !filter_patterns.is_empty() {
        parts.push("### Common Filters".into());
        for p in &filter_patterns {
            parts.push(format!(
                "- {} (seen {}x, confidence: {:.0}%)",
                p.pattern,
                p.frequency,
                p.confidence * 100.0
            ));
        }
    }

    if !agg_patterns.is_empty() {
        parts.push("### Common Aggregations".into());
        for p in &agg_patterns {
            parts.push(format!(
                "- {} (seen {}x, confidence: {:.0}%)",
                p.pattern,
                p.frequency,
                p.confidence * 100.0
            ));
        }
    }

    parts.join("\n")
}

// ── Tests ──────────────────────────────────────────────────────────────

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn extracts_join_patterns() {
        let queries = vec![
            "SELECT u.name FROM users u JOIN orders o ON u.id = o.user_id".into(),
            "SELECT u.email FROM users u JOIN orders o ON u.id = o.user_id".into(),
        ];
        let patterns = extract_patterns(&queries);
        assert!(patterns
            .iter()
            .any(|p| p.pattern_type == PatternType::JoinPattern));
    }

    #[test]
    fn extracts_filter_patterns() {
        let queries = vec![
            "SELECT * FROM users WHERE status = 'active'".into(),
            "SELECT * FROM users WHERE status = 'inactive'".into(),
        ];
        let patterns = extract_patterns(&queries);
        assert!(patterns
            .iter()
            .any(|p| p.pattern_type == PatternType::FilterPattern));
    }

    #[test]
    fn extracts_aggregation_patterns() {
        let queries = vec![
            "SELECT category, COUNT(*) FROM products GROUP BY category".into(),
            "SELECT category, SUM(amount) FROM sales GROUP BY category".into(),
        ];
        let patterns = extract_patterns(&queries);
        assert!(patterns
            .iter()
            .any(|p| p.pattern_type == PatternType::AggregationPattern));
    }

    #[test]
    fn extracts_co_occurrence() {
        let queries = vec![
            "SELECT * FROM users u JOIN orders o ON u.id = o.user_id".into(),
            "SELECT * FROM users u JOIN orders o ON u.id = o.user_id".into(),
        ];
        let patterns = extract_patterns(&queries);
        assert!(patterns
            .iter()
            .any(|p| p.pattern_type == PatternType::CoOccurrencePattern));
    }

    #[test]
    fn render_patterns_for_prompt_format() {
        let patterns = vec![QueryPattern {
            pattern_type: PatternType::JoinPattern,
            pattern: "Commonly joined with: orders".into(),
            frequency: 5,
            tables: vec!["orders".into()],
            confidence: 0.8,
        }];
        let prompt = render_patterns_for_prompt(&patterns);
        assert!(prompt.contains("Query Patterns"));
        assert!(prompt.contains("Common Joins"));
        assert!(prompt.contains("orders"));
    }

    #[test]
    fn extract_tables_from_query_basic() {
        let tables = extract_tables_from_query(
            "SELECT * FROM users JOIN orders ON users.id = orders.user_id",
        );
        assert!(tables.contains(&"users".to_string()));
        assert!(tables.contains(&"orders".to_string()));
    }
}
