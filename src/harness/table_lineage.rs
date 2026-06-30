//! Table Lineage Graph — tracks upstream/downstream table relationships.
//!
//! A table's true meaning lives in how it's produced. Lineage captures
//! which tables feed into which, enabling the agent to understand
//! table relationships without reading pipeline code.

use serde::{Deserialize, Serialize};
use std::collections::HashMap;

// ── Lineage Types ──────────────────────────────────────────────────────

/// A table in the lineage graph.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct TableNode {
    /// Fully qualified table name (e.g., "analytics.events").
    pub name: String,
    /// Database/schema this table belongs to.
    pub database: String,
    /// Table description (from metadata or code).
    pub description: Option<String>,
    /// How fresh is the data (e.g., "hourly", "daily", "weekly").
    pub freshness: Option<String>,
    /// What produces this table (e.g., "Spark ETL", "dbt model", "Airflow DAG").
    pub producer: Option<String>,
    /// Key columns (column name → type).
    pub key_columns: Vec<ColumnInfo>,
    /// Tags for classification (e.g., ["first-party", "analytics", "production"]).
    pub tags: Vec<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ColumnInfo {
    pub name: String,
    pub data_type: String,
    pub description: Option<String>,
    pub is_nullable: bool,
    pub is_primary_key: bool,
}

/// An edge in the lineage graph (table A feeds into table B).
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct LineageEdge {
    /// Source table (upstream).
    pub from_table: String,
    /// Target table (downstream).
    pub to_table: String,
    /// Type of relationship.
    pub relationship: LineageRelationship,
    /// How the data is transformed (e.g., "aggregation", "filter", "join").
    pub transformation: Option<String>,
    /// Join keys if this is a join relationship.
    pub join_keys: Option<Vec<String>>,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub enum LineageRelationship {
    /// Source feeds into target (parent→child).
    FeedsInto,
    /// Source is joined with target.
    JoinedWith,
    /// Source is aggregated into target.
    AggregatedInto,
    /// Source is filtered into target.
    FilteredInto,
    /// Source is derived from target (inverse).
    DerivedFrom,
}

// ── Lineage Graph ──────────────────────────────────────────────────────

/// The complete table lineage graph.
#[derive(Clone, Debug, Serialize, Deserialize, Default)]
pub struct LineageGraph {
    /// All tables in the graph.
    pub tables: HashMap<String, TableNode>,
    /// All edges (relationships).
    pub edges: Vec<LineageEdge>,
    /// Adjacency list: table → downstream tables.
    downstream: HashMap<String, Vec<String>>,
    /// Adjacency list: table → upstream tables.
    upstream: HashMap<String, Vec<String>>,
}

impl LineageGraph {
    pub fn new() -> Self {
        Self::default()
    }

    /// Add a table to the graph.
    pub fn add_table(&mut self, table: TableNode) {
        self.downstream.entry(table.name.clone()).or_default();
        self.upstream.entry(table.name.clone()).or_default();
        self.tables.insert(table.name.clone(), table);
    }

    /// Add a lineage edge (A feeds into B).
    pub fn add_edge(&mut self, edge: LineageEdge) {
        self.downstream
            .entry(edge.from_table.clone())
            .or_default()
            .push(edge.to_table.clone());
        self.upstream
            .entry(edge.to_table.clone())
            .or_default()
            .push(edge.from_table.clone());
        self.edges.push(edge);
    }

    /// Get all upstream tables (what feeds into this table).
    pub fn upstream_of(&self, table: &str) -> Vec<&TableNode> {
        self.upstream
            .get(table)
            .map(|names| names.iter().filter_map(|n| self.tables.get(n)).collect())
            .unwrap_or_default()
    }

    /// Get all downstream tables (what this table feeds into).
    pub fn downstream_of(&self, table: &str) -> Vec<&TableNode> {
        self.downstream
            .get(table)
            .map(|names| names.iter().filter_map(|n| self.tables.get(n)).collect())
            .unwrap_or_default()
    }

    /// Get the full lineage path (all ancestors) of a table.
    pub fn full_lineage_up(&self, table: &str) -> Vec<&TableNode> {
        let mut visited = std::collections::HashSet::new();
        let mut result = Vec::new();
        let mut stack = vec![table.to_string()];
        while let Some(current) = stack.pop() {
            if visited.contains(current.as_str()) {
                continue;
            }
            visited.insert(current.clone());
            if let Some(node) = self.tables.get(&current) {
                result.push(node);
            }
            if let Some(upstream) = self.upstream.get(&current) {
                for name in upstream {
                    if !visited.contains(name.as_str()) {
                        stack.push(name.clone());
                    }
                }
            }
        }
        result
    }

    /// Get the full lineage path (all descendants) of a table.
    pub fn full_lineage_down(&self, table: &str) -> Vec<&TableNode> {
        let mut visited = std::collections::HashSet::new();
        let mut result = Vec::new();
        let mut stack = vec![table.to_string()];
        while let Some(current) = stack.pop() {
            if visited.contains(current.as_str()) {
                continue;
            }
            visited.insert(current.clone());
            if let Some(node) = self.tables.get(&current) {
                result.push(node);
            }
            if let Some(downstream) = self.downstream.get(&current) {
                for name in downstream {
                    if !visited.contains(name.as_str()) {
                        stack.push(name.clone());
                    }
                }
            }
        }
        result
    }

    /// Get edges for a specific table.
    pub fn edges_for(&self, table: &str) -> Vec<&LineageEdge> {
        self.edges
            .iter()
            .filter(|e| e.from_table == table || e.to_table == table)
            .collect()
    }

    /// Render lineage as a readable summary.
    pub fn render_lineage_summary(&self, table: &str) -> String {
        let mut parts = Vec::new();

        if let Some(node) = self.tables.get(table) {
            parts.push(format!("## Table: {}", node.name));
            if let Some(desc) = &node.description {
                parts.push(format!("Description: {}", desc));
            }
            if let Some(producer) = &node.producer {
                parts.push(format!("Produced by: {}", producer));
            }
            if let Some(freshness) = &node.freshness {
                parts.push(format!("Freshness: {}", freshness));
            }
            if !node.tags.is_empty() {
                parts.push(format!("Tags: {}", node.tags.join(", ")));
            }

            // Upstream
            let upstream = self.upstream_of(table);
            if !upstream.is_empty() {
                parts.push("\n### Upstream (feeds into this table)".into());
                for t in &upstream {
                    parts.push(format!(
                        "- {} ({})",
                        t.name,
                        t.producer.as_deref().unwrap_or("unknown")
                    ));
                }
            }

            // Downstream
            let downstream = self.downstream_of(table);
            if !downstream.is_empty() {
                parts.push("\n### Downstream (this table feeds into)".into());
                for t in &downstream {
                    parts.push(format!(
                        "- {} ({})",
                        t.name,
                        t.producer.as_deref().unwrap_or("unknown")
                    ));
                }
            }

            // Edges
            let edges = self.edges_for(table);
            if !edges.is_empty() {
                parts.push("\n### Relationships".into());
                for e in &edges {
                    parts.push(format!(
                        "- {} → {} ({:?})",
                        e.from_table, e.to_table, e.relationship
                    ));
                }
            }
        }

        parts.join("\n")
    }

    /// Render lineage as a Mermaid diagram.
    pub fn render_mermaid(&self) -> String {
        let mut lines = vec!["graph TD".into()];
        for edge in &self.edges {
            let from = edge.from_table.replace('.', "_");
            let to = edge.to_table.replace('.', "_");
            lines.push(format!("    {} --> {}", from, to));
        }
        lines.join("\n")
    }
}

// ── Tests ──────────────────────────────────────────────────────────────

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_graph() -> LineageGraph {
        let mut graph = LineageGraph::new();

        graph.add_table(TableNode {
            name: "raw.events".into(),
            database: "analytics".into(),
            description: Some("Raw clickstream events".into()),
            freshness: Some("hourly".into()),
            producer: Some("Kafka consumer".into()),
            key_columns: vec![],
            tags: vec!["raw".into(), "events".into()],
        });

        graph.add_table(TableNode {
            name: "staging.cleaned_events".into(),
            database: "analytics".into(),
            description: Some("Cleaned and deduplicated events".into()),
            freshness: Some("hourly".into()),
            producer: Some("Spark ETL".into()),
            key_columns: vec![],
            tags: vec!["staging".into()],
        });

        graph.add_table(TableNode {
            name: "analytics.daily_user_metrics".into(),
            database: "analytics".into(),
            description: Some("Daily aggregated user metrics".into()),
            freshness: Some("daily".into()),
            producer: Some("dbt model".into()),
            key_columns: vec![],
            tags: vec!["analytics".into(), "production".into()],
        });

        graph.add_edge(LineageEdge {
            from_table: "raw.events".into(),
            to_table: "staging.cleaned_events".into(),
            transformation: Some("clean + dedup".into()),
            relationship: LineageRelationship::FilteredInto,
            join_keys: None,
        });

        graph.add_edge(LineageEdge {
            from_table: "staging.cleaned_events".into(),
            to_table: "analytics.daily_user_metrics".into(),
            transformation: Some("daily aggregation".into()),
            relationship: LineageRelationship::AggregatedInto,
            join_keys: None,
        });

        graph
    }

    #[test]
    fn upstream_of_returns_correct_tables() {
        let graph = sample_graph();
        let upstream = graph.upstream_of("analytics.daily_user_metrics");
        assert_eq!(upstream.len(), 1);
        assert_eq!(upstream[0].name, "staging.cleaned_events");
    }

    #[test]
    fn downstream_of_returns_correct_tables() {
        let graph = sample_graph();
        let downstream = graph.downstream_of("raw.events");
        assert_eq!(downstream.len(), 1);
        assert_eq!(downstream[0].name, "staging.cleaned_events");
    }

    #[test]
    fn full_lineage_up_traverses_all_ancestors() {
        let graph = sample_graph();
        let ancestors = graph.full_lineage_up("analytics.daily_user_metrics");
        let names: Vec<&str> = ancestors.iter().map(|t| t.name.as_str()).collect();
        assert!(names.contains(&"raw.events"), "should contain raw.events");
        assert!(
            names.contains(&"staging.cleaned_events"),
            "should contain staging.cleaned_events"
        );
    }

    #[test]
    fn render_lineage_summary_includes_all_info() {
        let graph = sample_graph();
        let summary = graph.render_lineage_summary("analytics.daily_user_metrics");
        assert!(summary.contains("analytics.daily_user_metrics"));
        assert!(summary.contains("Daily aggregated"));
        assert!(summary.contains("Upstream"));
        assert!(summary.contains("staging.cleaned_events"));
    }

    #[test]
    fn render_mermaid_produces_valid_diagram() {
        let graph = sample_graph();
        let mermaid = graph.render_mermaid();
        assert!(mermaid.contains("graph TD"));
        assert!(mermaid.contains("-->"));
    }
}
