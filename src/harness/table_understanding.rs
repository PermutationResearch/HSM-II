//! Code-Level Table Understanding — crawls pipeline code to understand table meaning.
//!
//! "Meaning lives in code" — schemas describe shape, but pipeline logic
//! captures assumptions, freshness guarantees, and business intent that
//! never surface in SQL or metadata.

use serde::{Deserialize, Serialize};
use std::collections::HashMap;

// ── Pipeline Understanding ─────────────────────────────────────────────

/// A code-level understanding of how a table is produced.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct TableUnderstanding {
    /// Fully qualified table name.
    pub table_name: String,
    /// What produces this table (e.g., "Spark ETL", "dbt model", "Airflow DAG").
    pub producer: String,
    /// Business intent — what this table is for.
    pub business_intent: String,
    /// Freshness guarantees (e.g., "updated hourly", "daily at 2am UTC").
    pub freshness: String,
    /// Data scope — what's included/excluded.
    pub data_scope: String,
    /// Key assumptions in the pipeline.
    pub assumptions: Vec<String>,
    /// Data quality guarantees (e.g., "no NULLs in primary key").
    pub quality_guarantees: Vec<String>,
    /// Upstream dependencies (other tables this depends on).
    pub upstream_tables: Vec<String>,
    /// Downstream consumers (who uses this table).
    pub downstream_consumers: Vec<String>,
    /// Code references (file paths, line numbers).
    pub code_references: Vec<CodeReference>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct CodeReference {
    pub file_path: String,
    pub line_start: u32,
    pub line_end: u32,
    pub description: String,
}

// ── Understanding Extraction ───────────────────────────────────────────

/// Extract table understanding from a code snippet (e.g., SQL, Spark, Python).
pub fn extract_understanding_from_code(
    table_name: &str,
    code: &str,
    language: &str,
) -> TableUnderstanding {
    let mut understanding = TableUnderstanding {
        table_name: table_name.to_string(),
        producer: identify_producer(language, code),
        business_intent: extract_business_intent(code),
        freshness: extract_freshness(code),
        data_scope: extract_data_scope(code),
        assumptions: extract_assumptions(code),
        quality_guarantees: extract_quality_guarantees(code),
        upstream_tables: extract_upstream_tables(code),
        downstream_consumers: Vec::new(), // Filled by graph analysis
        code_references: Vec::new(),
    };

    understanding
}

/// Merge multiple understandings from different code sources.
pub fn merge_understandings(understandings: Vec<TableUnderstanding>) -> TableUnderstanding {
    if understandings.is_empty() {
        return TableUnderstanding {
            table_name: String::new(),
            producer: String::new(),
            business_intent: String::new(),
            freshness: String::new(),
            data_scope: String::new(),
            assumptions: Vec::new(),
            quality_guarantees: Vec::new(),
            upstream_tables: Vec::new(),
            downstream_consumers: Vec::new(),
            code_references: Vec::new(),
        };
    }

    let first = &understandings[0];
    let mut merged = TableUnderstanding {
        table_name: first.table_name.clone(),
        producer: first.producer.clone(),
        business_intent: first.business_intent.clone(),
        freshness: first.freshness.clone(),
        data_scope: first.data_scope.clone(),
        assumptions: Vec::new(),
        quality_guarantees: Vec::new(),
        upstream_tables: Vec::new(),
        downstream_consumers: Vec::new(),
        code_references: Vec::new(),
    };

    for u in &understandings {
        for a in &u.assumptions {
            if !merged.assumptions.contains(a) {
                merged.assumptions.push(a.clone());
            }
        }
        for q in &u.quality_guarantees {
            if !merged.quality_guarantees.contains(q) {
                merged.quality_guarantees.push(q.clone());
            }
        }
        for t in &u.upstream_tables {
            if !merged.upstream_tables.contains(t) {
                merged.upstream_tables.push(t.clone());
            }
        }
        merged.code_references.extend(u.code_references.clone());
    }

    merged
}

// ── Extraction Helpers ─────────────────────────────────────────────────

fn identify_producer(language: &str, code: &str) -> String {
    match language.to_lowercase().as_str() {
        "sql" | "postgresql" | "mysql" => {
            if code.to_uppercase().contains("CREATE TABLE") {
                "SQL DDL".into()
            } else if code.to_uppercase().contains("INSERT") {
                "SQL INSERT".into()
            } else {
                "SQL query".into()
            }
        }
        "python" => {
            if code.contains("spark") || code.contains("SparkSession") {
                "Spark ETL".into()
            } else if code.contains("dbt") || code.contains("ref(") {
                "dbt model".into()
            } else if code.contains("pandas") || code.contains("DataFrame") {
                "Python script".into()
            } else {
                "Python script".into()
            }
        }
        "scala" => "Spark/Scala".into(),
        "java" => "Java/Spark".into(),
        "yaml" | "yml" => {
            if code.contains("dag") || code.contains("schedule") {
                "Airflow DAG".into()
            } else {
                "Configuration".into()
            }
        }
        _ => "Unknown".into(),
    }
}

fn extract_business_intent(code: &str) -> String {
    // Look for comments that describe purpose
    let comments: Vec<&str> = code
        .lines()
        .filter(|l| l.trim().starts_with('#') || l.trim().starts_with("//"))
        .map(|l| {
            l.trim()
                .trim_start_matches('#')
                .trim_start_matches("//")
                .trim()
        })
        .filter(|l| l.len() > 10)
        .collect();

    if !comments.is_empty() {
        comments[0].to_string()
    } else {
        "No business intent found in code comments".into()
    }
}

fn extract_freshness(code: &str) -> String {
    let upper = code.to_uppercase();
    if upper.contains("HOURLY") || upper.contains("CRON 0 * * * *") {
        "Hourly".into()
    } else if upper.contains("DAILY") || upper.contains("CRON 0 0 * * *") {
        "Daily".into()
    } else if upper.contains("WEEKLY") || upper.contains("CRON 0 0 * * 0") {
        "Weekly".into()
    } else if upper.contains("MONTHLY") || upper.contains("CRON 0 0 1 * *") {
        "Monthly".into()
    } else if upper.contains("REALTIME") || upper.contains("STREAMING") {
        "Real-time / streaming".into()
    } else {
        "Unknown freshness".into()
    }
}

fn extract_data_scope(code: &str) -> String {
    let upper = code.to_uppercase();
    let mut scope_parts = Vec::new();

    if upper.contains("WHERE") {
        // Extract first WHERE clause as scope indicator
        if let Some(pos) = upper.find("WHERE") {
            let clause = code[pos + 5..].lines().next().unwrap_or("").trim();
            if clause.len() > 5 && clause.len() < 200 {
                scope_parts.push(format!("Filtered by: {}", clause));
            }
        }
    }

    if upper.contains("LIMIT") {
        scope_parts.push("Has row limit".into());
    }

    if upper.contains("DISTINCT") {
        scope_parts.push("Deduplicated".into());
    }

    if upper.contains("PARTITION") {
        scope_parts.push("Partitioned".into());
    }

    if scope_parts.is_empty() {
        "Full dataset (no explicit scope filters)".into()
    } else {
        scope_parts.join("; ")
    }
}

fn extract_assumptions(code: &str) -> Vec<String> {
    let mut assumptions = Vec::new();
    let upper = code.to_uppercase();

    if upper.contains("NOT NULL") {
        assumptions.push("Assumes NOT NULL constraints on key columns".into());
    }
    if upper.contains("UNIQUE") {
        assumptions.push("Assumes unique values in specified columns".into());
    }
    if upper.contains("LEFT JOIN") {
        assumptions.push("May produce NULL values from missing joins".into());
    }
    if upper.contains("COALESCE") {
        assumptions.push("Handles NULL values with defaults".into());
    }
    if upper.contains("CAST") || upper.contains("CONVERT") {
        assumptions.push("Performs type casting — may lose precision".into());
    }

    assumptions
}

fn extract_quality_guarantees(code: &str) -> Vec<String> {
    let mut guarantees = Vec::new();
    let upper = code.to_uppercase();

    if upper.contains("PRIMARY KEY") {
        guarantees.push("Primary key ensures no duplicate rows".into());
    }
    if upper.contains("NOT NULL") {
        guarantees.push("NOT NULL constraints on specified columns".into());
    }
    if upper.contains("CHECK") {
        guarantees.push("CHECK constraints enforce data rules".into());
    }
    if upper.contains("FOREIGN KEY") {
        guarantees.push("Referential integrity via foreign keys".into());
    }

    guarantees
}

fn extract_upstream_tables(code: &str) -> Vec<String> {
    let mut tables = Vec::new();
    let upper = code.to_uppercase();

    // Extract from FROM/JOIN clauses
    for keyword in &["FROM", "JOIN"] {
        let mut search_start = 0;
        while let Some(pos) = upper[search_start..].find(keyword) {
            let actual_pos = search_start + pos;
            let after = code[actual_pos + keyword.len()..].trim_start();
            let end = after
                .find(|c: char| c.is_whitespace() || c == '(' || c == '\n')
                .unwrap_or(after.len());
            let table = after[..end].trim().to_string();
            if !table.is_empty() {
                // Only filter SQL keywords that appear as standalone words
                let upper_table = table.to_uppercase();
                let is_keyword = upper_table == "ON"
                    || upper_table == "WHERE"
                    || upper_table == "GROUP"
                    || upper_table == "ORDER"
                    || upper_table == "LIMIT"
                    || upper_table == "HAVING"
                    || upper_table == "UNION"
                    || upper_table == "INTERSECT"
                    || upper_table == "EXCEPT";
                if !is_keyword {
                    tables.push(table);
                }
            }
            // Advance past the keyword and the found text
            search_start = actual_pos + keyword.len() + after[..end].len();
        }
    }

    // Extract from ref() calls (dbt)
    let mut search_start = 0;
    while let Some(pos) = code[search_start..].find("ref('") {
        let actual_pos = search_start + pos;
        let after = &code[actual_pos + 5..];
        if let Some(end) = after.find('\'') {
            let table = after[..end].to_string();
            if !table.is_empty() {
                tables.push(table);
            }
        }
        search_start = actual_pos + 5;
    }

    tables.sort();
    tables.dedup();
    tables
}

// ── Tests ──────────────────────────────────────────────────────────────

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn identifies_spark_producer() {
        let understanding = extract_understanding_from_code(
            "analytics.daily_metrics",
            "spark.read.parquet('s3://data/events')\nspark.sql('CREATE TABLE ...')",
            "python",
        );
        assert!(understanding.producer.contains("Spark"));
    }

    #[test]
    fn extracts_freshness() {
        let understanding = extract_understanding_from_code(
            "analytics.hourly_events",
            "-- This table is updated hourly\nSELECT * FROM raw_events WHERE date = CURRENT_DATE",
            "sql",
        );
        assert_eq!(understanding.freshness, "Hourly");
    }

    #[test]
    fn extracts_data_scope() {
        let understanding = extract_understanding_from_code(
            "analytics.filtered_users",
            "SELECT * FROM users WHERE status = 'active' AND region = 'US'",
            "sql",
        );
        assert!(understanding.data_scope.contains("Filtered by"));
    }

    #[test]
    fn extracts_upstream_tables() {
        let understanding = extract_understanding_from_code(
            "analytics.joined_data",
            "SELECT a.*, b.name FROM users a JOIN orders b ON a.id = b.user_id",
            "sql",
        );
        assert!(understanding.upstream_tables.contains(&"users".to_string()));
        assert!(understanding
            .upstream_tables
            .contains(&"orders".to_string()));
    }

    #[test]
    fn merge_understandings_combines() {
        let u1 = TableUnderstanding {
            table_name: "test".into(),
            producer: "Spark".into(),
            freshness: "Daily".into(),
            assumptions: vec!["NOT NULL".into()],
            ..Default::default()
        };
        let u2 = TableUnderstanding {
            table_name: "test".into(),
            producer: "Spark".into(),
            freshness: "Hourly".into(),
            assumptions: vec!["UNIQUE".into()],
            ..Default::default()
        };
        let merged = merge_understandings(vec![u1, u2]);
        assert_eq!(merged.freshness, "Daily");
        assert!(merged.assumptions.contains(&"NOT NULL".to_string()));
        assert!(merged.assumptions.contains(&"UNIQUE".to_string()));
    }
}
