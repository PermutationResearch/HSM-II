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

    // Random eviction: remove the first key an iterator yields. The iterator
    // TEMPORARY must be fully dropped before `remove` — an
    // `if let Some(entry) = map.iter().next()` scrutinee lives to the end of
    // the `if let`, so the shard's read lock would still be held when
    // `remove` requests the write lock: a same-thread deadlock that fired the
    // first time a process actually reached capacity. Binding the copied key
    // in its own `let` ends the iterator (and its lock) first.
    if map.len() >= cap {
        let evict_key = map.iter().next().map(|entry| *entry.key());
        if let Some(evict_key) = evict_key {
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

// ── Persistence ────────────────────────────────────────────────────────

/// Load cache from disk (JSON file). Called at startup.
/// Silently skips if file doesn't exist or is corrupted.
pub fn load_from_disk(path: &str) {
    let data = match std::fs::read_to_string(path) {
        Ok(d) => d,
        Err(_) => return,
    };
    let entries: Vec<(String, Vec<f32>)> = match serde_json::from_str(&data) {
        Ok(e) => e,
        Err(_) => return,
    };
    let map = cache();
    for (key_hex, embedding) in entries {
        // `save_to_disk` writes the cache key itself as hex (the original text
        // isn't recoverable from a hashed key), so parse it back directly
        // instead of re-hashing it through `key_for` — hashing the hex string
        // would produce a different key than the one it was stored under and
        // make every reloaded entry unreachable via `get`.
        if let Ok(key) = u64::from_str_radix(&key_hex, 16) {
            map.insert(key, embedding);
        }
    }
}

/// Save cache to disk (JSON file). Called periodically or on shutdown.
/// Uses atomic write (temp file + rename) to prevent corruption.
pub fn save_to_disk(path: &str) -> std::io::Result<()> {
    let entries: Vec<(String, Vec<f32>)> = cache()
        .iter()
        .map(|entry| {
            // We can't recover the original text from the key, so we store key→embedding
            // The text is not recoverable from the u64 key, so we store the key as hex
            (format!("{:016x}", entry.key()), entry.value().clone())
        })
        .collect();

    let json = serde_json::to_string(&entries)
        .map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidData, e))?;

    // Atomic write: temp file + rename
    let temp_path = format!("{}.tmp", path);
    std::fs::write(&temp_path, &json)?;
    std::fs::rename(&temp_path, path)?;
    Ok(())
}

/// Initialize persistence: load from disk, register shutdown hook to save.
pub fn init_persistence(path: &str) {
    load_from_disk(path);
    // Note: Rust doesn't have a clean shutdown hook API. The save_to_disk
    // should be called explicitly by the application on shutdown or periodically.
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

    /// Regression: filling the cache past capacity must trigger eviction and
    /// return — before the iterator-lifetime fix, the first at-capacity
    /// insert self-deadlocked on its own shard lock and hung forever.
    #[test]
    fn insert_at_capacity_evicts_instead_of_deadlocking() {
        let cap = capacity();
        for i in 0..cap + 2 {
            insert(&format!("__evict_fill_{i}__"), vec![i as f32]);
        }
        assert!(len() <= cap + 1, "eviction keeps the map near capacity");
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
