//! Memory Scoping — global/personal/contextual memory hierarchy.
//!
//! Extends the existing memory systems with explicit scoping so that
//! corrections, learnings, and constraints can be shared globally,
//! per-user, or per-task-context.

use serde::{Deserialize, Serialize};
use std::collections::HashMap;

// ── Scope ──────────────────────────────────────────────────────────────

/// Memory scope determines who a memory entry applies to.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq, Hash)]
pub enum MemoryScope {
    /// Applies to all users and all queries. E.g., "experiment X uses gate field Y".
    Global,
    /// Applies to a specific user.
    Personal(String),
    /// Applies to a specific task, context, or conversation.
    Contextual(String),
    /// Applies to a specific table or dataset.
    Dataset(String),
}

impl std::fmt::Display for MemoryScope {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            MemoryScope::Global => write!(f, "global"),
            MemoryScope::Personal(user) => write!(f, "personal:{}", user),
            MemoryScope::Contextual(ctx) => write!(f, "contextual:{}", ctx),
            MemoryScope::Dataset(ds) => write!(f, "dataset:{}", ds),
        }
    }
}

// ── Scoped Memory Entry ────────────────────────────────────────────────

/// A memory entry with explicit scope, category, and retrieval metadata.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ScopedMemoryEntry {
    /// Unique ID.
    pub id: String,
    /// Memory scope.
    pub scope: MemoryScope,
    /// Category for retrieval routing.
    pub category: MemoryCategory,
    /// The actual content/constraint/learning.
    pub content: String,
    /// Tags for retrieval.
    pub tags: Vec<String>,
    /// Confidence score (0.0-1.0).
    pub confidence: f64,
    /// Creation timestamp (millis).
    pub created_at_ms: u64,
    /// Last access timestamp (millis).
    pub last_accessed_ms: u64,
    /// Access count for recency weighting.
    pub access_count: u32,
    /// Source of this memory (correction, observation, manual).
    pub source: MemorySource,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub enum MemoryCategory {
    /// Filter/correction rules (e.g., "use experiment_gate not experiment_name").
    FilterRule,
    /// Schema knowledge (e.g., "table X only contains first-party data").
    SchemaKnowledge,
    /// Query pattern (e.g., "always join users on user_id not id").
    QueryPattern,
    /// Data freshness (e.g., "table X refreshes daily at 6am UTC").
    FreshnessRule,
    /// Business context (e.g., "Q4 includes holiday traffic spike").
    BusinessContext,
    /// Tool usage (e.g., "use company_sql_query not direct psql").
    ToolUsage,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub enum MemorySource {
    /// Agent detected correction from user.
    UserCorrection,
    /// Agent observed pattern from data.
    AgentObservation,
    /// Manually created by user.
    Manual,
    /// Extracted from conversation history.
    ConversationExtraction,
}

// ── Scoped Memory Store ────────────────────────────────────────────────

/// In-memory scoped memory store. For persistence, integrate with
/// the existing company_memory_hybrid.rs or HybridMemory.
pub struct ScopedMemoryStore {
    /// Entries indexed by scope.
    entries: Vec<ScopedMemoryEntry>,
    /// Global cache for fast lookup.
    global_index: HashMap<String, Vec<usize>>,
    /// Personal index (user_id -> entry indices).
    personal_index: HashMap<String, Vec<usize>>,
}

impl Default for ScopedMemoryStore {
    fn default() -> Self {
        Self::new()
    }
}

impl ScopedMemoryStore {
    pub fn new() -> Self {
        Self {
            entries: Vec::new(),
            global_index: HashMap::new(),
            personal_index: HashMap::new(),
        }
    }

    /// Insert a memory entry.
    pub fn insert(&mut self, entry: ScopedMemoryEntry) {
        let idx = self.entries.len();
        match &entry.scope {
            MemoryScope::Global => {
                for tag in &entry.tags {
                    self.global_index.entry(tag.clone()).or_default().push(idx);
                }
            }
            MemoryScope::Personal(user_id) => {
                self.personal_index
                    .entry(user_id.clone())
                    .or_default()
                    .push(idx);
            }
            _ => {}
        }
        self.entries.push(entry);
    }

    /// Query memories for a given scope context.
    /// Returns entries matching scope, ordered by relevance (confidence * recency).
    pub fn query(
        &self,
        user_id: Option<&str>,
        context_id: Option<&str>,
        tags: &[String],
        limit: usize,
    ) -> Vec<&ScopedMemoryEntry> {
        let mut candidates: Vec<&ScopedMemoryEntry> = self
            .entries
            .iter()
            .filter(|e| match &e.scope {
                MemoryScope::Global => true,
                MemoryScope::Personal(uid) => user_id == Some(uid.as_str()),
                MemoryScope::Contextual(ctx) => context_id == Some(ctx.as_str()),
                MemoryScope::Dataset(ds) => tags.iter().any(|t| t == ds),
            })
            .collect();

        // Score by tag overlap + confidence + recency
        let now_ms = now_millis();
        candidates.sort_by(|a, b| {
            let score_a = compute_relevance_score(a, tags, now_ms);
            let score_b = compute_relevance_score(b, tags, now_ms);
            score_b
                .partial_cmp(&score_a)
                .unwrap_or(std::cmp::Ordering::Equal)
        });

        candidates.truncate(limit);
        candidates
    }

    /// Get all global memories (for injecting into system prompt).
    pub fn global_memories(&self) -> Vec<&ScopedMemoryEntry> {
        self.entries
            .iter()
            .filter(|e| e.scope == MemoryScope::Global)
            .collect()
    }

    /// Get memories for a specific user.
    pub fn personal_memories(&self, user_id: &str) -> Vec<&ScopedMemoryEntry> {
        self.entries
            .iter()
            .filter(|e| matches!(&e.scope, MemoryScope::Personal(uid) if uid == user_id))
            .collect()
    }

    /// Render memories as context for LLM prompt injection.
    pub fn render_for_prompt(
        &self,
        user_id: Option<&str>,
        context_id: Option<&str>,
        tags: &[String],
    ) -> String {
        let memories = self.query(user_id, context_id, tags, 20);
        if memories.is_empty() {
            return String::new();
        }

        let mut output = String::from("## Learned Constraints and Corrections\n");
        for m in &memories {
            output.push_str(&format!(
                "- [{}] {} (confidence: {:.0}%, source: {:?})\n",
                m.scope,
                m.content,
                m.confidence * 100.0,
                m.source
            ));
        }
        output
    }
}

fn compute_relevance_score(entry: &ScopedMemoryEntry, query_tags: &[String], now_ms: u64) -> f64 {
    // Tag overlap score (0.0-1.0)
    let tag_score = if entry.tags.is_empty() || query_tags.is_empty() {
        0.0
    } else {
        let overlap = entry.tags.iter().filter(|t| query_tags.contains(t)).count() as f64
            / entry.tags.len().max(query_tags.len()) as f64;
        overlap
    };

    // Recency score (decays over 7 days)
    let age_ms = now_ms.saturating_sub(entry.last_accessed_ms);
    let recency_score = (-(age_ms as f64) / (7.0 * 24.0 * 3600.0 * 1000.0)).exp();

    // Access frequency score (log-scaled)
    let freq_score = (entry.access_count as f64 + 1.0).ln() / 5.0;

    // Weighted combination
    (entry.confidence * 0.4) + (tag_score * 0.3) + (recency_score * 0.2) + (freq_score * 0.1)
}

fn now_millis() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as u64
}

// ── Convenience constructors ───────────────────────────────────────────

impl ScopedMemoryEntry {
    pub fn global_filter_rule(content: &str, tags: Vec<String>, confidence: f64) -> Self {
        Self {
            id: uuid::Uuid::new_v4().to_string(),
            scope: MemoryScope::Global,
            category: MemoryCategory::FilterRule,
            content: content.to_string(),
            tags,
            confidence,
            created_at_ms: now_millis(),
            last_accessed_ms: now_millis(),
            access_count: 0,
            source: MemorySource::UserCorrection,
        }
    }

    pub fn personal(
        user_id: &str,
        category: MemoryCategory,
        content: &str,
        tags: Vec<String>,
    ) -> Self {
        Self {
            id: uuid::Uuid::new_v4().to_string(),
            scope: MemoryScope::Personal(user_id.to_string()),
            category,
            content: content.to_string(),
            tags,
            confidence: 0.8,
            created_at_ms: now_millis(),
            last_accessed_ms: now_millis(),
            access_count: 0,
            source: MemorySource::UserCorrection,
        }
    }
}

// ── Tests ──────────────────────────────────────────────────────────────

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn global_memory_visible_to_all() {
        let mut store = ScopedMemoryStore::new();
        store.insert(ScopedMemoryEntry::global_filter_rule(
            "Use experiment_gate for filtering",
            vec!["experiment".into()],
            0.9,
        ));

        let results = store.query(None, None, &["experiment".into()], 10);
        assert_eq!(results.len(), 1);
        assert_eq!(results[0].scope, MemoryScope::Global);
    }

    #[test]
    fn personal_memory_scoped_to_user() {
        let mut store = ScopedMemoryStore::new();
        store.insert(ScopedMemoryEntry::personal(
            "alice",
            MemoryCategory::QueryPattern,
            "Always join on user_id",
            vec!["users".into()],
        ));

        // Alice can see it
        let results = store.query(Some("alice"), None, &[], 10);
        assert_eq!(results.len(), 1);

        // Bob cannot
        let results = store.query(Some("bob"), None, &[], 10);
        assert!(results.is_empty());
    }

    #[test]
    fn prompt_rendering_includes_global() {
        let mut store = ScopedMemoryStore::new();
        store.insert(ScopedMemoryEntry::global_filter_rule(
            "Filter by experiment_gate",
            vec![],
            0.9,
        ));

        let rendered = store.render_for_prompt(None, None, &[]);
        assert!(rendered.contains("Learned Constraints"));
        assert!(rendered.contains("experiment_gate"));
    }

    #[test]
    fn relevance_scoring_prefers_recent() {
        let mut store = ScopedMemoryStore::new();
        store.insert(ScopedMemoryEntry::global_filter_rule(
            "old rule",
            vec!["test".into()],
            0.5,
        ));
        // Mark as old
        store.entries[0].last_accessed_ms = now_millis() - 7 * 24 * 3600 * 1000;

        store.insert(ScopedMemoryEntry::global_filter_rule(
            "new rule",
            vec!["test".into()],
            0.5,
        ));

        let results = store.query(None, None, &["test".into()], 10);
        assert_eq!(results[0].content, "new rule");
    }
}
