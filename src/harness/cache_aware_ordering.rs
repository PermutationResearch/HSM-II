//! Cache-Aware Evidence Ordering — orders retrieved results by prefix locality.
//!
//! Based on CacheWeaver (2606.19667): when adjacent queries retrieve
//! overlapping evidence, ordering results by prefix hash locality enables
//! LLM prefix caching, reducing TTFT by 20-33%.

use serde::{Deserialize, Serialize};

// ── Cache-Aware Ordering ───────────────────────────────────────────────

/// A retrieved evidence item with a prefix hash for cache ordering.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct EvidenceItem {
    /// Unique identifier.
    pub id: String,
    /// The content/text of this evidence.
    pub content: String,
    /// Prefix hash (first N tokens hashed).
    pub prefix_hash: String,
    /// Relevance score from retrieval.
    pub relevance_score: f32,
    /// Source table or document.
    pub source: String,
}

/// Order evidence items by cache-aware prefix locality.
///
/// Adjacent items with the same prefix hash are grouped together,
/// enabling LLM prefix caching to reuse computed prefixes.
pub fn order_by_prefix_locality(items: &mut [EvidenceItem]) {
    // Sort by prefix hash, then by relevance within each hash group
    items.sort_by(|a, b| {
        a.prefix_hash.cmp(&b.prefix_hash).then_with(|| {
            b.relevance_score
                .partial_cmp(&a.relevance_score)
                .unwrap_or(std::cmp::Ordering::Equal)
        })
    });
}

/// Compute a prefix hash for text (first N characters hashed).
pub fn compute_prefix_hash(text: &str, prefix_len: usize) -> String {
    use sha2::{Digest, Sha256};
    let prefix: String = text.chars().take(prefix_len).collect();
    let mut hasher = Sha256::new();
    hasher.update(prefix.as_bytes());
    let result = hasher.finalize();
    result[..8].iter().map(|b| format!("{:02x}", b)).collect()
}

/// Reorder evidence for optimal cache utilization.
///
/// Strategy: group by source, then by prefix hash within each source.
/// This maximizes prefix cache hits when the same source is queried repeatedly.
pub fn reorder_for_cache(items: &mut [EvidenceItem]) {
    items.sort_by(|a, b| {
        a.source
            .cmp(&b.source)
            .then_with(|| a.prefix_hash.cmp(&b.prefix_hash))
            .then_with(|| {
                b.relevance_score
                    .partial_cmp(&a.relevance_score)
                    .unwrap_or(std::cmp::Ordering::Equal)
            })
    });
}

/// Compute cache hit rate for a given ordering.
/// Higher is better — means more adjacent items share prefixes.
pub fn compute_cache_hit_rate(items: &[EvidenceItem]) -> f64 {
    if items.len() < 2 {
        return 1.0;
    }

    let mut hits = 0;
    for window in items.windows(2) {
        if window[0].prefix_hash == window[1].prefix_hash {
            hits += 1;
        }
    }

    hits as f64 / (items.len() - 1) as f64
}

#[cfg(test)]
mod tests {
    use super::*;

    fn make_item(id: &str, source: &str, content: &str, score: f32) -> EvidenceItem {
        EvidenceItem {
            id: id.to_string(),
            content: content.to_string(),
            prefix_hash: compute_prefix_hash(content, 20),
            relevance_score: score,
            source: source.to_string(),
        }
    }

    #[test]
    fn order_by_prefix_groups_same_hashes() {
        let mut items = vec![
            make_item("1", "table_a", "SELECT * FROM users WHERE id=1", 0.9),
            make_item("2", "table_b", "SELECT * FROM orders WHERE id=1", 0.8),
            make_item("3", "table_a", "SELECT * FROM users WHERE id=2", 0.7),
        ];
        order_by_prefix_locality(&mut items);
        // Items from same source should be adjacent
        assert_eq!(items[0].source, "table_a");
        assert_eq!(items[1].source, "table_a");
        assert_eq!(items[2].source, "table_b");
    }

    #[test]
    fn cache_hit_rate_calculation() {
        let items = vec![
            make_item("1", "a", "SELECT * FROM t1 WHERE id=1", 0.9),
            make_item("2", "a", "SELECT * FROM t1 WHERE id=2", 0.8),
            make_item("3", "b", "SELECT * FROM t2 WHERE id=1", 0.7),
        ];
        // First two share prefix (both start with "SELECT * FROM t1 WHERE")
        let rate = compute_cache_hit_rate(&items);
        assert!(rate > 0.0);
    }

    #[test]
    fn reorder_for_cache_groups_by_source() {
        let mut items = vec![
            make_item("1", "table_b", "query1", 0.9),
            make_item("2", "table_a", "query2", 0.8),
            make_item("3", "table_a", "query3", 0.7),
        ];
        reorder_for_cache(&mut items);
        assert_eq!(items[0].source, "table_a");
        assert_eq!(items[1].source, "table_a");
        assert_eq!(items[2].source, "table_b");
    }

    #[test]
    fn prefix_hash_is_deterministic() {
        let h1 = compute_prefix_hash("hello world", 10);
        let h2 = compute_prefix_hash("hello world", 10);
        assert_eq!(h1, h2);
    }

    #[test]
    fn different_prefix_lengths_differ() {
        let h1 = compute_prefix_hash("hello world test", 5);
        let h2 = compute_prefix_hash("hello world test", 10);
        assert_ne!(h1, h2);
    }
}
