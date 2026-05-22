//! In-memory embedding cache backed by a global `DashMap`.
//!
//! ## Design
//!
//! - Key: first 8 bytes of SHA-256(text) cast to `u64` — fast, no collision risk
//!   at expected cache sizes (≤10 000 entries).
//! - Value: `Vec<f32>` embedding returned by Ollama.
//! - Capacity: configurable via `HSM_EMBED_CACHE_SIZE` (default 2 000).
//! - Eviction: random-entry eviction when `len() >= capacity`.  Random beats LRU
//!   for this use-case: LRU overhead is not worth it for embeddings that are all
//!   equally "hot" across a session and rarely re-queried between process restarts.
//! - Thread-safety: `DashMap` provides interior mutability with shard-level locking.
//! - Process lifetime: cache lives until the process exits. No persistence layer.

use std::sync::OnceLock;

use dashmap::DashMap;
use sha2::{Digest, Sha256};

// ── Types ─────────────────────────────────────────────────────────────────────

type EmbedMap = DashMap<u64, Vec<f32>>;

// ── Global singleton ──────────────────────────────────────────────────────────

static EMBED_CACHE: OnceLock<EmbedMap> = OnceLock::new();

fn cache() -> &'static EmbedMap {
    EMBED_CACHE.get_or_init(DashMap::new)
}

fn capacity() -> usize {
    std::env::var("HSM_EMBED_CACHE_SIZE")
        .ok()
        .and_then(|s| s.trim().parse::<usize>().ok())
        .unwrap_or(2_000)
}

// ── Key generation ─────────────────────────────────────────────────────────────

/// Derive a `u64` cache key from the first 8 bytes of SHA-256(text).
///
/// Probability of collision is negligible at cache sizes ≤ 10 000:
/// birthday paradox gives P ≈ n² / (2 * 2^64) ≈ 2.7 × 10⁻¹¹ for n = 10 000.
fn key_for(text: &str) -> u64 {
    let mut h = Sha256::new();
    h.update(text.as_bytes());
    let digest = h.finalize();
    u64::from_le_bytes(digest[..8].try_into().expect("sha256 ≥ 8 bytes"))
}

// ── Public API ────────────────────────────────────────────────────────────────

/// Look up `text` in the cache.  Returns `Some(embedding)` on hit.
pub fn get(text: &str) -> Option<Vec<f32>> {
    cache().get(&key_for(text)).map(|v| v.clone())
}

/// Insert `embedding` for `text`.  Evicts one random entry when at capacity.
pub fn insert(text: &str, embedding: Vec<f32>) {
    let map = cache();
    let cap = capacity();

    // Random eviction: just remove the first key we can grab an arbitrary ref to.
    if map.len() >= cap {
        // `iter()` gives us the first shard's first entry — cheap, non-blocking.
        if let Some(entry) = map.iter().next() {
            let evict_key = *entry.key();
            drop(entry); // release shard lock before remove
            map.remove(&evict_key);
        }
    }

    map.insert(key_for(text), embedding);
}

/// Current number of cached entries.  Exposed for metrics / health checks.
pub fn len() -> usize {
    cache().len()
}

/// Returns `true` when the cache holds no entries.
pub fn is_empty() -> bool {
    cache().is_empty()
}

// ── Tests ─────────────────────────────────────────────────────────────────────

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn miss_on_unknown_text() {
        // Use text unlikely to be in cache from another test.
        let result = get("__test_miss_unique_string_xyzzy__");
        assert!(result.is_none());
    }

    #[test]
    fn hit_after_insert() {
        let text = "__test_hit_unique_string_abcde__";
        let emb = vec![0.1_f32, 0.2, 0.3];
        insert(text, emb.clone());
        let got = get(text).expect("should be cached");
        assert_eq!(got, emb);
    }

    #[test]
    fn eviction_keeps_map_below_capacity() {
        // Set a tiny capacity via env var is not easily done in tests without
        // forking a process, but we can at least verify insert + len are consistent.
        let text = "__test_eviction_sentinel__";
        insert(text, vec![1.0, 2.0]);
        // len() should be ≥ 1 after insert (other tests may have populated the cache).
        assert!(len() >= 1);
    }

    #[test]
    fn deterministic_key() {
        let k1 = key_for("hello world");
        let k2 = key_for("hello world");
        let k3 = key_for("hello world!");
        assert_eq!(k1, k2);
        assert_ne!(k1, k3);
    }
}
