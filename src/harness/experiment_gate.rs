//! Experiment Gate Memory — stores experiment-to-field mappings and filter rules.
//!
//! When a user corrects the agent on how to filter for a specific experiment,
//! this module stores the mapping so future queries use the correct field
//! without string-matching.

use super::memory_scoping::{MemoryScope, MemorySource};
use serde::{Deserialize, Serialize};

// ── Experiment Gate Entry ──────────────────────────────────────────────

/// A mapping from experiment name/ID to the correct filter field and value.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ExperimentGateEntry {
    /// Unique ID.
    pub id: String,
    /// Human-readable experiment name (e.g., "new_checkout_flow").
    pub experiment_name: String,
    /// The correct filter field (e.g., "experiment_gate" not "experiment_name").
    pub filter_field: String,
    /// The correct filter value (e.g., "exp_12345").
    pub filter_value: String,
    /// Filter operator (=, IN, !=, etc.).
    pub filter_operator: String,
    /// Additional WHERE conditions specific to this experiment.
    pub extra_conditions: Vec<String>,
    /// Scope.
    pub scope: MemoryScope,
    /// Confidence (0.0-1.0).
    pub confidence: f64,
    /// Source of this mapping.
    pub source: MemorySource,
    /// Creation timestamp.
    pub created_at_ms: u64,
    /// Last time this mapping was successfully used.
    pub last_used_ms: Option<u64>,
    /// How many times this mapping has been used.
    pub use_count: u32,
    /// Notes about this experiment.
    pub notes: Option<String>,
}

impl ExperimentGateEntry {
    pub fn new(experiment_name: &str, filter_field: &str, filter_value: &str) -> Self {
        Self {
            id: uuid::Uuid::new_v4().to_string(),
            experiment_name: experiment_name.to_string(),
            filter_field: filter_field.to_string(),
            filter_value: filter_value.to_string(),
            filter_operator: "=".to_string(),
            extra_conditions: Vec::new(),
            scope: MemoryScope::Global,
            confidence: 0.9,
            source: MemorySource::UserCorrection,
            created_at_ms: now_millis(),
            last_used_ms: None,
            use_count: 0,
            notes: None,
        }
    }

    /// Build a WHERE clause fragment for this experiment.
    pub fn to_where_clause(&self) -> String {
        match self.filter_operator.as_str() {
            "IN" => format!("{} IN ({})", self.filter_field, self.filter_value),
            "!=" | "<>" => format!("{} != {}", self.filter_field, self.filter_value),
            "LIKE" => format!("{} LIKE '{}'", self.filter_field, self.filter_value),
            _ => format!("{} = '{}'", self.filter_field, self.filter_value),
        }
    }

    /// Build the full filter with extra conditions.
    pub fn to_full_filter(&self) -> String {
        let mut parts = vec![self.to_where_clause()];
        parts.extend(self.extra_conditions.iter().cloned());
        parts.join(" AND ")
    }
}

// ── Experiment Gate Store ──────────────────────────────────────────────

/// Store for experiment gate mappings. Indexed by experiment name
/// for fast lookup during query generation.
pub struct ExperimentGateStore {
    entries: Vec<ExperimentGateEntry>,
    /// Index: experiment_name (lowercase) -> entry indices.
    name_index: std::collections::HashMap<String, Vec<usize>>,
    /// Index: filter_value -> entry indices.
    value_index: std::collections::HashMap<String, Vec<usize>>,
}

impl Default for ExperimentGateStore {
    fn default() -> Self {
        Self::new()
    }
}

impl ExperimentGateStore {
    pub fn new() -> Self {
        Self {
            entries: Vec::new(),
            name_index: std::collections::HashMap::new(),
            value_index: std::collections::HashMap::new(),
        }
    }

    /// Add or update an experiment gate entry.
    pub fn upsert(&mut self, entry: ExperimentGateEntry) {
        let name_key = entry.experiment_name.to_lowercase();
        let value_key = entry.filter_value.clone();

        // Check if this experiment already exists
        if let Some(indices) = self.name_index.get(&name_key) {
            if let Some(&idx) = indices.first() {
                // Update existing entry
                let old_value_key = self.entries[idx].filter_value.clone();
                let existing = &mut self.entries[idx];
                existing.filter_field = entry.filter_field;
                existing.filter_value = entry.filter_value;
                existing.filter_operator = entry.filter_operator;
                existing.extra_conditions = entry.extra_conditions;
                existing.confidence = entry.confidence;
                existing.source = entry.source;
                existing.notes = entry.notes;

                // value_index is only populated at insert time, so an update
                // that changes filter_value must move this entry's index from
                // the old value's bucket to the new one. Otherwise
                // lookup_by_value(new_value) would miss this entry while
                // lookup_by_value(old_value) would still (incorrectly)
                // return it.
                if old_value_key != value_key {
                    let bucket_now_empty = if let Some(bucket) =
                        self.value_index.get_mut(&old_value_key)
                    {
                        bucket.retain(|&i| i != idx);
                        bucket.is_empty()
                    } else {
                        false
                    };
                    if bucket_now_empty {
                        self.value_index.remove(&old_value_key);
                    }
                    self.value_index.entry(value_key).or_default().push(idx);
                }
                return;
            }
        }

        // Insert new
        let idx = self.entries.len();
        self.name_index.entry(name_key).or_default().push(idx);
        self.value_index.entry(value_key).or_default().push(idx);
        self.entries.push(entry);
    }

    /// Look up an experiment by name (case-insensitive).
    pub fn lookup_by_name(&self, experiment_name: &str) -> Option<&ExperimentGateEntry> {
        let key = experiment_name.to_lowercase();
        self.name_index
            .get(&key)?
            .first()
            .map(|&idx| &self.entries[idx])
    }

    /// Look up experiments that use a specific filter value.
    pub fn lookup_by_value(&self, filter_value: &str) -> Vec<&ExperimentGateEntry> {
        self.value_index
            .get(filter_value)
            .map(|indices| indices.iter().map(|&idx| &self.entries[idx]).collect())
            .unwrap_or_default()
    }

    /// Generate a SQL WHERE clause for an experiment.
    pub fn generate_where_clause(&self, experiment_name: &str) -> Option<String> {
        let entry = self.lookup_by_name(experiment_name)?;
        Some(entry.to_full_filter())
    }

    /// Mark an entry as used (for recency tracking).
    pub fn record_usage(&mut self, experiment_name: &str) {
        let key = experiment_name.to_lowercase();
        if let Some(indices) = self.name_index.get(&key) {
            if let Some(&idx) = indices.first() {
                self.entries[idx].last_used_ms = Some(now_millis());
                self.entries[idx].use_count += 1;
            }
        }
    }

    /// Get all entries as context for LLM prompt injection.
    pub fn render_for_prompt(&self) -> String {
        if self.entries.is_empty() {
            return String::new();
        }

        let mut output = String::from("## Known Experiment Gate Mappings\n");
        output.push_str("When querying experiments, use these correct filter mappings:\n");
        for entry in &self.entries {
            output.push_str(&format!(
                "- {}: {} {} {} (used {} times)\n",
                entry.experiment_name,
                entry.filter_field,
                entry.filter_operator,
                entry.filter_value,
                entry.use_count,
            ));
            if let Some(ref notes) = entry.notes {
                output.push_str(&format!("  Notes: {}\n", notes));
            }
        }
        output
    }

    /// Export all entries for persistence.
    pub fn export_all(&self) -> Vec<ExperimentGateEntry> {
        self.entries.clone()
    }

    /// Import entries from persistence.
    pub fn import_all(&mut self, entries: Vec<ExperimentGateEntry>) {
        for entry in entries {
            self.upsert(entry);
        }
    }
}

fn now_millis() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as u64
}

// ── Tests ──────────────────────────────────────────────────────────────

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn basic_experiment_lookup() {
        let mut store = ExperimentGateStore::new();
        store.upsert(ExperimentGateEntry::new(
            "new_checkout_flow",
            "experiment_gate",
            "exp_12345",
        ));

        let entry = store.lookup_by_name("new_checkout_flow").unwrap();
        assert_eq!(entry.filter_field, "experiment_gate");
        assert_eq!(entry.filter_value, "exp_12345");
    }

    #[test]
    fn case_insensitive_lookup() {
        let mut store = ExperimentGateStore::new();
        store.upsert(ExperimentGateEntry::new(
            "MyExperiment",
            "experiment_gate",
            "exp_99",
        ));

        assert!(store.lookup_by_name("myexperiment").is_some());
        assert!(store.lookup_by_name("MYEXPERIMENT").is_some());
    }

    #[test]
    fn where_clause_generation() {
        let mut store = ExperimentGateStore::new();
        let mut entry = ExperimentGateEntry::new("test_exp", "exp_gate", "exp_1");
        entry.extra_conditions = vec!["active = true".into()];
        store.upsert(entry);

        let clause = store.generate_where_clause("test_exp").unwrap();
        assert!(clause.contains("exp_gate = 'exp_1'"));
        assert!(clause.contains("active = true"));
    }

    #[test]
    fn upsert_updates_existing() {
        let mut store = ExperimentGateStore::new();
        store.upsert(ExperimentGateEntry::new("exp1", "old_field", "old_val"));
        store.upsert(ExperimentGateEntry::new("exp1", "new_field", "new_val"));

        let entry = store.lookup_by_name("exp1").unwrap();
        assert_eq!(entry.filter_field, "new_field");
        assert_eq!(entry.filter_value, "new_val");
    }

    #[test]
    fn prompt_rendering() {
        let mut store = ExperimentGateStore::new();
        store.upsert(ExperimentGateEntry::new("exp1", "gate", "v1"));
        store.upsert(ExperimentGateEntry::new("exp2", "gate", "v2"));

        let rendered = store.render_for_prompt();
        assert!(rendered.contains("Known Experiment Gate Mappings"));
        assert!(rendered.contains("exp1"));
        assert!(rendered.contains("exp2"));
    }

    #[test]
    fn usage_tracking() {
        let mut store = ExperimentGateStore::new();
        store.upsert(ExperimentGateEntry::new("exp1", "gate", "v1"));

        store.record_usage("exp1");
        store.record_usage("exp1");
        store.record_usage("exp1");

        let entry = store.lookup_by_name("exp1").unwrap();
        assert_eq!(entry.use_count, 3);
        assert!(entry.last_used_ms.is_some());
    }
}
