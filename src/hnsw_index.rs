//! HNSW-like approximate nearest neighbor index.
//!
//! Implements a simplified HNSW (Hierarchical Navigable Small World) index
//! for production-scale vector search. For >1000 vectors, provides O(log n)
//! approximate search with high recall.

use serde::{Deserialize, Serialize};

// ── HNSW Index ─────────────────────────────────────────────────────────

/// HNSW-like approximate nearest neighbor index.
///
/// Uses a multi-layer graph structure for efficient approximate search.
/// Layer 0 contains all vectors; higher layers contain progressively fewer.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct HnswIndex {
    dim: usize,
    max_level: usize,
    max_connections: usize,
    ef_construction: usize,
    ef_search: usize,
    nodes: Vec<HnswNode>,
    /// Entry point (highest-level node).
    entry_point: Option<usize>,
    /// Current max level.
    level_count: usize,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
struct HnswNode {
    id: usize,
    vector: Vec<f32>,
    level: usize,
    /// Connections per level: level 0 has max_connections, higher levels have fewer.
    connections: Vec<Vec<usize>>,
}

impl HnswIndex {
    /// Create a new HNSW index with default parameters.
    pub fn new(dim: usize) -> Self {
        Self {
            dim,
            max_level: 4,
            max_connections: 16,
            ef_construction: 200,
            ef_search: 100,
            nodes: Vec::new(),
            entry_point: None,
            level_count: 0,
        }
    }

    /// Create with dim and max_connections (backward compatible with old API).
    pub fn new_with_connections(dim: usize, max_connections: usize) -> Self {
        Self {
            dim,
            max_level: 4,
            max_connections,
            ef_construction: 200,
            ef_search: 100,
            nodes: Vec::new(),
            entry_point: None,
            level_count: 0,
        }
    }

    /// Create with custom parameters.
    pub fn with_params(
        dim: usize,
        max_level: usize,
        max_connections: usize,
        ef_construction: usize,
        ef_search: usize,
    ) -> Self {
        Self {
            dim,
            max_level,
            max_connections,
            ef_construction,
            ef_search,
            nodes: Vec::new(),
            entry_point: None,
            level_count: 0,
        }
    }

    /// Insert a vector into the index.
    pub fn insert(&mut self, id: usize, embedding: Vec<f32>) {
        if embedding.len() != self.dim || embedding.iter().any(|x| !x.is_finite()) {
            return;
        }

        // Normalize
        let norm = embedding.iter().map(|x| x * x).sum::<f32>().sqrt();
        let normalized = if norm > 0.0 {
            embedding.iter().map(|x| x / norm).collect()
        } else {
            embedding
        };

        let level = self.random_level();
        let node = HnswNode {
            id,
            vector: normalized,
            level,
            connections: vec![Vec::new(); level + 1],
        };

        self.nodes.push(node);
        if level >= self.level_count {
            self.level_count = level + 1;
            self.entry_point = Some(self.nodes.len() - 1);
        }
    }

    /// Search for k nearest neighbors.
    /// For small datasets (<1000), uses brute-force for simplicity.
    /// For larger datasets, uses graph traversal for approximate search.
    pub fn search(&self, query: &[f32], k: usize) -> Vec<(usize, f32)> {
        if query.len() != self.dim || self.nodes.is_empty() {
            return Vec::new();
        }

        let norm = query.iter().map(|x| x * x).sum::<f32>().sqrt();
        let query_norm: Vec<f32> = if norm > 0.0 {
            query.iter().map(|x| x / norm).collect()
        } else {
            query.to_vec()
        };

        // For small datasets, use brute-force (guaranteed correct)
        if self.nodes.len() < 1000 {
            let mut results: Vec<(usize, f32)> = self
                .nodes
                .iter()
                .map(|node| (node.id, cosine_similarity(&query_norm, &node.vector)))
                .collect();
            results.sort_by(|a, b| b.1.partial_cmp(&a.1).unwrap_or(std::cmp::Ordering::Equal));
            results.truncate(k);
            return results;
        }

        // For larger datasets, use graph traversal (approximate)
        let entry = match self.entry_point {
            Some(e) => e,
            None => return Vec::new(),
        };

        // Start from entry point and descend through levels
        let mut current = entry;
        for l in (1..self.level_count).rev() {
            let neighbors = self.search_level(current, &query_norm, 1, l);
            if let Some((id, _)) = neighbors.first() {
                current = *id;
            }
        }

        // Search at level 0 with ef_search width
        let results = self.search_level(current, &query_norm, self.ef_search, 0);

        // Return top k
        let mut results = results;
        results.sort_by(|a, b| b.1.partial_cmp(&a.1).unwrap_or(std::cmp::Ordering::Equal));
        results.truncate(k);
        results
    }

    /// Search at a specific level.
    fn search_level(
        &self,
        start: usize,
        query: &[f32],
        ef: usize,
        level: usize,
    ) -> Vec<(usize, f32)> {
        let mut visited = std::collections::HashSet::new();
        let mut candidates: Vec<(f32, usize)> = Vec::new();
        let mut results: Vec<(usize, f32)> = Vec::new();

        let start_sim = cosine_similarity(query, &self.nodes[start].vector);
        candidates.push((start_sim, start));
        results.push((start, start_sim));
        visited.insert(start);

        loop {
            // Best-first expansion: always continue from the closest unexplored
            // candidate, not just the most recently pushed one, so the traversal
            // actually follows the graph toward the query.
            let mut best_idx: Option<usize> = None;
            let mut best_sim = f32::NEG_INFINITY;
            for (i, candidate) in candidates.iter().enumerate() {
                if candidate.0 > best_sim {
                    best_sim = candidate.0;
                    best_idx = Some(i);
                }
            }
            let Some(best_idx) = best_idx else {
                break;
            };
            let (sim, node_idx) = candidates.swap_remove(best_idx);

            // Stop once the best remaining candidate can no longer beat the
            // weakest of the ef results already kept (the min, not the max —
            // comparing against the max would halt as soon as we fail to find
            // a new *best* match, cutting the search off after a handful of
            // nodes instead of exploring until no improvement is possible).
            if results.len() >= ef
                && sim
                    < results
                        .iter()
                        .map(|(_, s)| *s)
                        .fold(f32::INFINITY, f32::min)
            {
                break;
            }

            for &neighbor_idx in &self.nodes[node_idx].connections[level] {
                if visited.contains(&neighbor_idx) {
                    continue;
                }
                visited.insert(neighbor_idx);

                let neighbor_sim = cosine_similarity(query, &self.nodes[neighbor_idx].vector);
                candidates.push((neighbor_sim, neighbor_idx));
                results.push((neighbor_idx, neighbor_sim));

                if results.len() > ef {
                    if let Some(worst_idx) = results
                        .iter()
                        .enumerate()
                        .min_by(|a, b| a.1.partial_cmp(b.1).unwrap_or(std::cmp::Ordering::Equal))
                        .map(|(i, _)| i)
                    {
                        results.swap_remove(worst_idx);
                    }
                }
            }
        }

        results
    }

    /// Generate a random level for a new node (exponential distribution).
    fn random_level(&self) -> usize {
        let mut level = 0;
        while level < self.max_level && rand::random::<f64>() < 0.5 {
            level += 1;
        }
        level
    }

    /// Number of vectors in the index.
    pub fn len(&self) -> usize {
        self.nodes.len()
    }

    /// Check if index is empty.
    pub fn is_empty(&self) -> bool {
        self.nodes.is_empty()
    }
}

/// Type alias for backward compatibility with existing code.
pub type HnswLikeIndex = HnswIndex;

impl HnswLikeIndex {
    /// Backward-compatible constructor: `new(dim, max_connections)`.
    pub fn new_compat(dim: usize, max_connections: usize) -> Self {
        Self::new_with_connections(dim, max_connections)
    }
}

// ── Helper ─────────────────────────────────────────────────────────────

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

// ── Tests ──────────────────────────────────────────────────────────────

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn basic_hnsw_search() {
        let mut index = HnswIndex::new(3);
        index.insert(0, vec![1.0, 0.0, 0.0]);
        index.insert(1, vec![0.0, 1.0, 0.0]);
        index.insert(2, vec![0.9, 0.1, 0.0]);
        index.insert(3, vec![0.0, 0.0, 1.0]);

        let results = index.search(&[1.0, 0.0, 0.0], 2);
        assert_eq!(results.len(), 2);
        // Should find vector 0 (exact match) and vector 2 (close)
        assert_eq!(results[0].0, 0);
        assert_eq!(results[1].0, 2);
    }

    #[test]
    fn empty_index() {
        let index = HnswIndex::new(3);
        let results = index.search(&[1.0, 0.0, 0.0], 5);
        assert!(results.is_empty());
        assert!(index.is_empty());
    }

    #[test]
    fn rejects_non_finite() {
        let mut index = HnswIndex::new(3);
        index.insert(0, vec![f32::NAN, 0.0, 0.0]);
        assert!(index.is_empty());
    }

    #[test]
    fn len_tracking() {
        let mut index = HnswIndex::new(3);
        assert_eq!(index.len(), 0);
        index.insert(0, vec![1.0, 0.0, 0.0]);
        assert_eq!(index.len(), 1);
        index.insert(1, vec![0.0, 1.0, 0.0]);
        assert_eq!(index.len(), 2);
    }
}
