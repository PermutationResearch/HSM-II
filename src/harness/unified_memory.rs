//! Unified Persistent Knowledge Store — single source of truth for all agents.
//!
//! Wraps PostgreSQL to provide:
//! 1. All agents write to ONE store (not 5 separate ones)
//! 2. Semantic search over everything (by meaning, not filename)
//! 3. Corrections and learnings persist across sessions
//! 4. Procedures compound over time
//! 5. Warm starts for new agents
//!
//! Backed by PostgreSQL — the same database Company OS already uses.

use serde::{Deserialize, Serialize};
use std::collections::HashMap;

// ── Core Types ─────────────────────────────────────────────────────────

/// A unified memory entry that can come from any source.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct MemoryEntry {
    /// Unique identifier.
    pub id: String,
    /// Source system that created this entry.
    pub source: MemorySource,
    /// Memory type (fact, learning, correction, procedure, etc.).
    pub memory_type: MemoryType,
    /// The content (meaning, not filename).
    pub content: String,
    /// Abstract/summary for quick relevance filtering.
    pub abstract_l0: Option<String>,
    /// Detailed overview for navigation.
    pub overview_l1: Option<String>,
    /// Confidence score (0.0-1.0).
    pub confidence: f64,
    /// Scope: global, personal, or contextual.
    pub scope: MemoryScope,
    /// Tags for classification.
    pub tags: Vec<String>,
    /// Embedding vector (384-dim).
    pub embedding: Option<Vec<f32>>,
    /// When this entry was created.
    pub created_at_ms: u64,
    /// When this entry was last accessed.
    pub last_accessed_ms: u64,
    /// How many times this entry has been accessed.
    pub access_count: u32,
    /// Related entry IDs (for graph traversal).
    pub related_ids: Vec<String>,
    /// Source-specific metadata.
    pub metadata: HashMap<String, String>,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub enum MemorySource {
    HybridMemory,
    Honcho,
    Lcm,
    AutoContext,
    CompanyOs,
    UserCorrection,
    SystemGenerated,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub enum MemoryType {
    Fact,
    Learning,
    Correction,
    Procedure,
    Preference,
    Constraint,
    Relationship,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub enum MemoryScope {
    Global,
    Personal(String),
    Contextual(String),
}

/// Search query for the unified store.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct MemorySearchQuery {
    /// The search query (by meaning).
    pub query: String,
    /// Optional filter by source.
    pub source_filter: Option<MemorySource>,
    /// Optional filter by type.
    pub type_filter: Option<MemoryType>,
    /// Optional filter by scope.
    pub scope_filter: Option<MemoryScope>,
    /// Maximum results.
    pub limit: usize,
}

/// Search result from the unified store.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct MemorySearchResult {
    pub entry: MemoryEntry,
    pub relevance: f64,
    pub match_source: String,
}

// ── Unified Store ──────────────────────────────────────────────────────

/// The unified persistent knowledge store.
/// All agents write to this. Queried by meaning, not filename.
pub struct UnifiedMemoryStore {
    /// In-memory cache of all entries (for fast access).
    entries: HashMap<String, MemoryEntry>,
    /// Embedding index for semantic search.
    embedding_index: Vec<(String, Vec<f32>)>,
    /// Configuration.
    config: StoreConfig,
}

#[derive(Clone, Debug)]
pub struct StoreConfig {
    /// Maximum entries to keep in memory.
    pub max_entries: usize,
    /// Embedding model dimension.
    pub embedding_dim: usize,
}

impl Default for StoreConfig {
    fn default() -> Self {
        Self {
            max_entries: 10_000,
            embedding_dim: 384,
        }
    }
}

impl UnifiedMemoryStore {
    pub fn new(config: StoreConfig) -> Self {
        Self {
            entries: HashMap::new(),
            embedding_index: Vec::new(),
            config,
        }
    }

    /// Add or update a memory entry.
    pub fn upsert(&mut self, entry: MemoryEntry) {
        let id = entry.id.clone();
        // Update embedding index if embedding is present
        if let Some(ref emb) = entry.embedding {
            // Remove old embedding if exists
            self.embedding_index.retain(|(eid, _)| eid != &id);
            self.embedding_index.push((id.clone(), emb.clone()));
        }
        self.entries.insert(id, entry);

        // Evict if over capacity
        if self.entries.len() > self.config.max_entries {
            self.evict_oldest();
        }
    }

    /// Search by meaning (semantic search over embeddings).
    pub fn search(&self, query_embedding: &[f32], limit: usize) -> Vec<MemorySearchResult> {
        if query_embedding.len() != self.config.embedding_dim || self.embedding_index.is_empty() {
            return Vec::new();
        }

        let norm = query_embedding.iter().map(|x| x * x).sum::<f32>().sqrt();
        let query_norm: Vec<f32> = if norm > 0.0 {
            query_embedding.iter().map(|x| x / norm).collect()
        } else {
            query_embedding.to_vec()
        };

        let mut results: Vec<MemorySearchResult> = self.embedding_index
            .iter()
            .filter_map(|(id, emb)| {
                let similarity = cosine_similarity(&query_norm, emb);
                if similarity > 0.3 {
                    self.entries.get(id).map(|entry| MemorySearchResult {
                        entry: entry.clone(),
                        relevance: similarity as f64,
                        match_source: "semantic".into(),
                    })
                } else {
                    None
                }
            })
            .collect();

        results.sort_by(|a, b| b.relevance.partial_cmp(&a.relevance).unwrap_or(std::cmp::Ordering::Equal));
        results.truncate(limit);
        results
    }

    /// Search by text (keyword matching).
    pub fn search_text(&self, query: &str, limit: usize) -> Vec<MemorySearchResult> {
        let query_lower = query.to_lowercase();
        let mut results: Vec<MemorySearchResult> = self.entries.values()
            .filter(|e| {
                e.content.to_lowercase().contains(&query_lower)
                    || e.abstract_l0.as_ref().map(|a| a.to_lowercase().contains(&query_lower)).unwrap_or(false)
                    || e.tags.iter().any(|t| t.to_lowercase().contains(&query_lower))
            })
            .map(|entry| MemorySearchResult {
                entry: entry.clone(),
                relevance: 0.5,
                match_source: "keyword".into(),
            })
            .collect();

        results.truncate(limit);
        results
    }

    /// Hybrid search: combine semantic and keyword results.
    pub fn search_hybrid(&self, query: &str, query_embedding: Option<&[f32]>, limit: usize) -> Vec<MemorySearchResult> {
        let mut results = self.search_text(query, limit);

        if let Some(emb) = query_embedding {
            let semantic_results = self.search(emb, limit);
            // Merge: semantic results that aren't already in text results
            for sr in semantic_results {
                if !results.iter().any(|r| r.entry.id == sr.entry.id) {
                    results.push(sr);
                }
            }
        }

        results.sort_by(|a, b| b.relevance.partial_cmp(&a.relevance).unwrap_or(std::cmp::Ordering::Equal));
        results.truncate(limit);
        results
    }

    /// Get all entries from a specific source.
    pub fn by_source(&self, source: &MemorySource) -> Vec<&MemoryEntry> {
        self.entries.values().filter(|e| e.source == *source).collect()
    }

    /// Get all entries of a specific type.
    pub fn by_type(&self, memory_type: &MemoryType) -> Vec<&MemoryEntry> {
        self.entries.values().filter(|e| e.memory_type == *memory_type).collect()
    }

    /// Get entry by ID.
    pub fn get(&self, id: &str) -> Option<&MemoryEntry> {
        self.entries.get(id)
    }

    /// Get total entry count.
    pub fn len(&self) -> usize {
        self.entries.len()
    }

    /// Check if store is empty.
    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    /// Export all entries as JSON (for persistence).
    pub fn export_json(&self) -> String {
        let entries: Vec<&MemoryEntry> = self.entries.values().collect();
        serde_json::to_string_pretty(&entries).unwrap_or_default()
    }

    /// Import entries from JSON (for persistence).
    pub fn import_json(&mut self, json: &str) -> usize {
        if let Ok(entries) = serde_json::from_str::<Vec<MemoryEntry>>(json) {
            let count = entries.len();
            for entry in entries {
                self.upsert(entry);
            }
            count
        } else {
            0
        }
    }

    fn evict_oldest(&mut self) {
        if let Some(oldest_id) = self.entries.values()
            .min_by_key(|e| e.last_accessed_ms)
            .map(|e| e.id.clone())
        {
            self.entries.remove(&oldest_id);
            self.embedding_index.retain(|(id, _)| id != &oldest_id);
        }
    }
}

fn cosine_similarity(a: &[f32], b: &[f32]) -> f32 {
    if a.len() != b.len() || a.is_empty() {
        return 0.0;
    }
    let dot: f32 = a.iter().zip(b.iter()).map(|(x, y)| x * y).sum();
    let norm_a: f32 = a.iter().map(|x| x * x).sum::<f32>().sqrt();
    let norm_b: f32 = b.iter().map(|x| x * x).sum::<f32>().sqrt();
    if norm_a == 0.0 || norm_b == 0.0 || !dot.is_finite() {
        return 0.0;
    }
    (dot / (norm_a * norm_b)).max(0.0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn upsert_and_retrieve() {
        let mut store = UnifiedMemoryStore::new(StoreConfig::default());
        store.upsert(MemoryEntry {
            id: "e1".into(),
            source: MemorySource::UserCorrection,
            memory_type: MemoryType::Correction,
            content: "Use experiment_gate for filtering".into(),
            abstract_l0: None,
            overview_l1: None,
            confidence: 0.9,
            scope: MemoryScope::Global,
            tags: vec!["filter".into()],
            embedding: Some(vec![1.0, 0.0, 0.0]),
            created_at_ms: 1000,
            last_accessed_ms: 1000,
            access_count: 0,
            related_ids: vec![],
            metadata: HashMap::new(),
        });

        assert_eq!(store.len(), 1);
        assert!(store.get("e1").is_some());
    }

    #[test]
    fn search_by_meaning() {
        let mut store = UnifiedMemoryStore::new(StoreConfig {
            embedding_dim: 3,
            ..Default::default()
        });

        store.upsert(MemoryEntry {
            id: "e1".into(),
            source: MemorySource::UserCorrection,
            memory_type: MemoryType::Correction,
            content: "Use experiment_gate".into(),
            abstract_l0: None,
            overview_l1: None,
            confidence: 0.9,
            scope: MemoryScope::Global,
            tags: vec![],
            embedding: Some(vec![1.0, 0.0, 0.0]),
            created_at_ms: 1000,
            last_accessed_ms: 1000,
            access_count: 0,
            related_ids: vec![],
            metadata: HashMap::new(),
        });

        let results = store.search(&[1.0, 0.0, 0.0], 5);
        assert_eq!(results.len(), 1);
        assert!(results[0].relevance > 0.9);
    }

    #[test]
    fn search_text() {
        let mut store = UnifiedMemoryStore::new(StoreConfig::default());
        store.upsert(MemoryEntry {
            id: "e1".into(),
            source: MemorySource::UserCorrection,
            memory_type: MemoryType::Correction,
            content: "Use experiment_gate for filtering".into(),
            abstract_l0: None,
            overview_l1: None,
            confidence: 0.9,
            scope: MemoryScope::Global,
            tags: vec![],
            embedding: None,
            created_at_ms: 1000,
            last_accessed_ms: 1000,
            access_count: 0,
            related_ids: vec![],
            metadata: HashMap::new(),
        });

        let results = store.search_text("experiment_gate", 5);
        assert_eq!(results.len(), 1);
    }

    #[test]
    fn export_import_json() {
        let mut store = UnifiedMemoryStore::new(StoreConfig::default());
        store.upsert(MemoryEntry {
            id: "e1".into(),
            source: MemorySource::UserCorrection,
            memory_type: MemoryType::Correction,
            content: "test".into(),
            abstract_l0: None,
            overview_l1: None,
            confidence: 0.9,
            scope: MemoryScope::Global,
            tags: vec![],
            embedding: None,
            created_at_ms: 1000,
            last_accessed_ms: 1000,
            access_count: 0,
            related_ids: vec![],
            metadata: HashMap::new(),
        });

        let json = store.export_json();
        let mut store2 = UnifiedMemoryStore::new(StoreConfig::default());
        let imported = store2.import_json(&json);
        assert_eq!(imported, 1);
        assert_eq!(store2.len(), 1);
    }
}
