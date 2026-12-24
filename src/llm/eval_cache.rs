//! Content-addressed LLM response cache for the meta-harness and eval pipeline.
//!
//! Wraps `LlmClient::chat` with a deterministic file-backed cache keyed by
//! `(provider_label, model, canonical_request_hash)`. Lets repeated eval runs
//! and refiner iterations share cached responses for unchanged prefixes —
//! turning the meta-harness from "burns real LLM tokens every run" into
//! "fast, deterministic, cheap on the second pass".
//!
//! # Opt-in
//!
//! The cache is **off by default**. Enable it by setting:
//!
//! ```bash
//! export HSM_EVAL_CACHE_DIR=/path/to/cache
//! # optional:
//! export HSM_EVAL_CACHE_READ_ONLY=1   # only serve cache hits, never write
//! ```
//!
//! When `HSM_EVAL_CACHE_DIR` is unset or empty, [`EvalCache::from_env`] returns
//! `None` and `LlmClient::chat` runs unchanged.
//!
//! # On-disk layout
//!
//! ```text
//! $HSM_EVAL_CACHE_DIR/
//!   ab/                            # first 2 hex chars of SHA-256 (256-way shard)
//!     abc123…fe.json               # full hash; one file per cached response
//! ```
//!
//! Each file is a small JSON record with the request fingerprint, the recorded
//! response (content + usage + model + provider label), and a timestamp.
//! Files are written atomically via tempfile + rename so a crashed mid-write
//! never leaves a half-baked entry.
//!
//! # Distinct from `llm::cache`
//!
//! The neighbouring [`crate::llm::cache`] module is a **transformer KV cache**
//! used during local generation. This module is a **disk-backed response cache**
//! used by the eval and meta-harness loops. Different concept; same word.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};

use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use tracing::{debug, warn};

use crate::llm::client::{LlmProvider, LlmRequest, LlmResponse, Message, Usage};

/// Stored cache record (v1 schema).
#[derive(Serialize, Deserialize, Debug, Clone)]
pub struct CacheRecord {
    /// Schema version — bump if the on-disk format changes incompatibly.
    pub version: u32,
    /// SHA-256 of the canonicalized request, hex-encoded. Same as the filename minus `.json`.
    pub key: String,
    pub request: RequestFingerprint,
    pub response: StoredResponse,
    /// Wall-clock time the entry was first written (RFC3339).
    pub recorded_at: String,
}

#[derive(Serialize, Deserialize, Debug, Clone)]
pub struct RequestFingerprint {
    pub provider_label: String,
    pub model: String,
    pub temperature: f64,
    pub max_tokens: Option<usize>,
    pub top_p: Option<f64>,
    pub messages_hash: String,
    pub message_count: usize,
}

#[derive(Serialize, Deserialize, Debug, Clone)]
pub struct StoredResponse {
    pub content: String,
    pub model: String,
    pub provider_label: String,
    pub usage: StoredUsage,
}

#[derive(Serialize, Deserialize, Debug, Default, Clone)]
pub struct StoredUsage {
    pub prompt_tokens: usize,
    pub completion_tokens: usize,
    pub total_tokens: usize,
}

impl From<&Usage> for StoredUsage {
    fn from(u: &Usage) -> Self {
        Self {
            prompt_tokens: u.prompt_tokens,
            completion_tokens: u.completion_tokens,
            total_tokens: u.total_tokens,
        }
    }
}

impl From<&StoredUsage> for Usage {
    fn from(u: &StoredUsage) -> Self {
        Self {
            prompt_tokens: u.prompt_tokens,
            completion_tokens: u.completion_tokens,
            total_tokens: u.total_tokens,
            ..Default::default()
        }
    }
}

/// Provider-label mapping kept in one place so the cache key stays stable even
/// if a future `LlmProvider` variant lands. Mirrors `api::llm_stream::provider_label`.
pub fn provider_label(p: &LlmProvider) -> &'static str {
    match p {
        LlmProvider::OpenAi => "openai_compat",
        LlmProvider::Gemini => "gemini_openai_compat",
        LlmProvider::Anthropic => "anthropic",
        LlmProvider::Ollama => "ollama",
        LlmProvider::OpenCode => "opencode",
    }
}

fn provider_from_label(label: &str) -> LlmProvider {
    match label {
        "anthropic" => LlmProvider::Anthropic,
        "ollama" => LlmProvider::Ollama,
        "opencode" => LlmProvider::OpenCode,
        "gemini_openai_compat" => LlmProvider::Gemini,
        // Default — covers "openai_compat", "openai", "openrouter", "xai" (all OpenAI-shaped).
        _ => LlmProvider::OpenAi,
    }
}

// ── Hashing ──────────────────────────────────────────────────────────────────

fn hex_encode(bytes: &[u8]) -> String {
    let mut s = String::with_capacity(bytes.len() * 2);
    for b in bytes {
        s.push_str(&format!("{:02x}", b));
    }
    s
}

/// Hash messages alone so the fingerprint can store a compact reference and
/// debugging tools can quickly compare two requests' message bodies.
fn hash_messages(msgs: &[Message]) -> String {
    let mut h = Sha256::new();
    for m in msgs {
        h.update(m.role.as_bytes());
        h.update(b"\x01");
        h.update(m.content.as_bytes());
        h.update(b"\x02");
    }
    hex_encode(&h.finalize())
}

/// Compute the cache key. **Must be deterministic across runs.**
///
/// Inputs:
///   - provider label (matches what we'd record as `response.provider`)
///   - model id (post-resolution — the actual model the request will hit)
///   - canonical request parameters: messages (role+content concatenated),
///     temperature (rounded to 6 decimals), max_tokens, top_p
///
/// Anything that doesn't influence the response (latency caps, retry counts,
/// circuit-breaker state) is excluded.
pub fn compute_key(provider_label: &str, model: &str, req: &LlmRequest) -> String {
    let mut h = Sha256::new();
    h.update(b"hsm-eval-cache/v1");
    h.update(b"\x00");
    h.update(provider_label.as_bytes());
    h.update(b"\x00");
    h.update(model.as_bytes());
    h.update(b"\x00");
    // Temperature rounded to 6 decimals so trivially-equal floats hash identically.
    h.update(format!("t={:.6}", req.temperature).as_bytes());
    h.update(b"\x00");
    h.update(format!("mt={:?}", req.max_tokens).as_bytes());
    h.update(b"\x00");
    h.update(
        format!(
            "tp={}",
            req.top_p
                .map(|x| format!("{:.6}", x))
                .unwrap_or_else(|| "none".into())
        )
        .as_bytes(),
    );
    h.update(b"\x00");
    for m in &req.messages {
        h.update(m.role.as_bytes());
        h.update(b"\x01");
        h.update(m.content.as_bytes());
        h.update(b"\x02");
    }
    hex_encode(&h.finalize())
}

// ── Cache handle ─────────────────────────────────────────────────────────────

#[derive(Default)]
struct CacheStats {
    hits: AtomicU64,
    misses: AtomicU64,
    stores: AtomicU64,
    errors: AtomicU64,
}

/// File-backed eval response cache.
///
/// Cheap to clone: internally an `Arc` so multiple `LlmClient`s share one cache
/// without re-walking the filesystem.
#[derive(Clone)]
pub struct EvalCache {
    inner: Arc<EvalCacheInner>,
}

struct EvalCacheInner {
    root: PathBuf,
    read_only: bool,
    stats: CacheStats,
}

impl EvalCache {
    /// Build a cache rooted at `HSM_EVAL_CACHE_DIR` if it is set and writable
    /// (or readable, when `HSM_EVAL_CACHE_READ_ONLY=1`). Returns `None` to
    /// signal "cache disabled — run without".
    pub fn from_env() -> Option<Self> {
        let raw = std::env::var("HSM_EVAL_CACHE_DIR").ok()?;
        let raw = raw.trim();
        if raw.is_empty() {
            return None;
        }
        let root = PathBuf::from(raw);
        let read_only = std::env::var("HSM_EVAL_CACHE_READ_ONLY")
            .map(|v| v == "1" || v.eq_ignore_ascii_case("true"))
            .unwrap_or(false);
        if let Err(e) = std::fs::create_dir_all(&root) {
            warn!(?root, error = %e, "HSM_EVAL_CACHE_DIR not creatable — cache disabled");
            return None;
        }
        Some(Self {
            inner: Arc::new(EvalCacheInner {
                root,
                read_only,
                stats: CacheStats::default(),
            }),
        })
    }

    /// Construct an explicit cache (used by tests and fixture preload).
    pub fn at(root: impl Into<PathBuf>, read_only: bool) -> Result<Self> {
        let root = root.into();
        std::fs::create_dir_all(&root).context("create eval cache root")?;
        Ok(Self {
            inner: Arc::new(EvalCacheInner {
                root,
                read_only,
                stats: CacheStats::default(),
            }),
        })
    }

    pub fn root(&self) -> &Path {
        &self.inner.root
    }

    pub fn read_only(&self) -> bool {
        self.inner.read_only
    }

    fn path_for(&self, key: &str) -> PathBuf {
        // Shard by first 2 hex chars (256 dirs) — keeps any single directory's
        // entry count bounded even with millions of records.
        let shard = key.get(..2).unwrap_or("xx");
        self.inner.root.join(shard).join(format!("{key}.json"))
    }

    /// Look up a previously cached response. Returns `None` on miss.
    /// Errors are counted but never propagated — a broken cache should never
    /// break a real run.
    pub async fn get(&self, key: &str) -> Option<CacheRecord> {
        let path = self.path_for(key);
        match tokio::fs::read(&path).await {
            Ok(bytes) => match serde_json::from_slice::<CacheRecord>(&bytes) {
                Ok(rec) if rec.version == 1 && rec.key == key => {
                    self.inner.stats.hits.fetch_add(1, Ordering::Relaxed);
                    debug!(key, "eval cache hit");
                    Some(rec)
                }
                Ok(_) => {
                    self.inner.stats.errors.fetch_add(1, Ordering::Relaxed);
                    self.inner.stats.misses.fetch_add(1, Ordering::Relaxed);
                    warn!(
                        ?path,
                        "eval cache record version/key mismatch — treating as miss"
                    );
                    None
                }
                Err(e) => {
                    self.inner.stats.errors.fetch_add(1, Ordering::Relaxed);
                    self.inner.stats.misses.fetch_add(1, Ordering::Relaxed);
                    warn!(?path, error = %e, "eval cache record unparseable — treating as miss");
                    None
                }
            },
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                self.inner.stats.misses.fetch_add(1, Ordering::Relaxed);
                None
            }
            Err(e) => {
                self.inner.stats.errors.fetch_add(1, Ordering::Relaxed);
                warn!(?path, error = %e, "eval cache read error — treating as miss");
                None
            }
        }
    }

    /// Persist a new cache record. No-op in read-only mode.
    /// Atomic via tempfile + rename so a partial write never appears as a hit.
    pub async fn store(&self, record: &CacheRecord) -> Result<()> {
        if self.inner.read_only {
            return Ok(());
        }
        let path = self.path_for(&record.key);
        if let Some(parent) = path.parent() {
            tokio::fs::create_dir_all(parent)
                .await
                .context("mkdir shard")?;
        }
        let tmp = path.with_extension("json.tmp");
        let bytes = serde_json::to_vec_pretty(record).context("serialize cache record")?;
        tokio::fs::write(&tmp, &bytes)
            .await
            .context("write tempfile")?;
        tokio::fs::rename(&tmp, &path)
            .await
            .context("rename into place")?;
        self.inner.stats.stores.fetch_add(1, Ordering::Relaxed);
        debug!(key = %record.key, bytes = bytes.len(), "eval cache stored");
        Ok(())
    }

    /// Lookup with a known provider label — preferred when the caller is wrapping
    /// a specific provider call.
    pub async fn lookup_with_provider(
        &self,
        provider_label: &str,
        model: &str,
        req: &LlmRequest,
    ) -> Option<LlmResponse> {
        let key = compute_key(provider_label, model, req);
        self.get(&key).await.map(|rec| record_to_response(&rec))
    }

    /// Best-effort lookup when the caller doesn't know which provider previously
    /// served this request. Tries each known label; returns the first hit.
    pub async fn lookup_any(&self, model: &str, req: &LlmRequest) -> Option<LlmResponse> {
        for label in [
            "openai_compat",
            "anthropic",
            "ollama",
            "gemini_openai_compat",
        ] {
            if let Some(resp) = self.lookup_with_provider(label, model, req).await {
                return Some(resp);
            }
        }
        None
    }

    /// Persist a freshly observed (request, response) pair.
    pub async fn record(
        &self,
        provider_label: &str,
        model: &str,
        req: &LlmRequest,
        resp: &LlmResponse,
    ) {
        let key = compute_key(provider_label, model, req);
        let rec = CacheRecord {
            version: 1,
            key: key.clone(),
            request: RequestFingerprint {
                provider_label: provider_label.to_string(),
                model: model.to_string(),
                temperature: req.temperature,
                max_tokens: req.max_tokens,
                top_p: req.top_p,
                messages_hash: hash_messages(&req.messages),
                message_count: req.messages.len(),
            },
            response: StoredResponse {
                content: resp.content.clone(),
                model: resp.model.clone(),
                provider_label: provider_label.to_string(),
                usage: (&resp.usage).into(),
            },
            recorded_at: rfc3339_now(),
        };
        if let Err(e) = self.store(&rec).await {
            warn!(error = %e, "eval cache store failed (non-fatal)");
        }
    }

    /// Pre-populate the cache from a JSON array of `CacheRecord`s (used by
    /// the eval-pack `recorded_fixtures` field). Idempotent — existing entries
    /// are left alone.
    pub async fn preload(&self, records: &[CacheRecord]) -> Result<usize> {
        if self.inner.read_only {
            return Ok(0);
        }
        let mut loaded = 0;
        for rec in records {
            if rec.version != 1 {
                continue;
            }
            if self.path_for(&rec.key).exists() {
                continue;
            }
            self.store(rec).await?;
            loaded += 1;
        }
        Ok(loaded)
    }

    /// Snapshot of cache stats (cheap; just atomic loads).
    pub fn stats(&self) -> EvalCacheStats {
        EvalCacheStats {
            hits: self.inner.stats.hits.load(Ordering::Relaxed),
            misses: self.inner.stats.misses.load(Ordering::Relaxed),
            stores: self.inner.stats.stores.load(Ordering::Relaxed),
            errors: self.inner.stats.errors.load(Ordering::Relaxed),
        }
    }
}

#[derive(Serialize, Debug, Clone, Copy)]
pub struct EvalCacheStats {
    pub hits: u64,
    pub misses: u64,
    pub stores: u64,
    pub errors: u64,
}

fn record_to_response(rec: &CacheRecord) -> LlmResponse {
    LlmResponse {
        content: rec.response.content.clone(),
        model: rec.response.model.clone(),
        usage: (&rec.response.usage).into(),
        provider: provider_from_label(&rec.response.provider_label),
        // Cached responses have no real latency — flag this in metrics by reporting 0.
        latency_ms: 0,
    }
}

fn rfc3339_now() -> String {
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs() as i64;
    chrono::DateTime::<chrono::Utc>::from_timestamp(now, 0)
        .map(|d| d.to_rfc3339())
        .unwrap_or_default()
}

// ── Tests ────────────────────────────────────────────────────────────────────

#[cfg(test)]
mod tests {
    use super::*;
    use crate::llm::client::Message;

    fn sample_request() -> LlmRequest {
        LlmRequest {
            model: "qwen2.5:1.5b".into(),
            messages: vec![
                Message::system("you are a helpful agent"),
                Message::user("ping?"),
            ],
            temperature: 0.7,
            max_tokens: Some(256),
            top_p: Some(0.9),
            stream: false,
        }
    }

    #[test]
    fn key_is_deterministic_across_clones() {
        let req = sample_request();
        let k1 = compute_key("openai_compat", "qwen2.5:1.5b", &req);
        let k2 = compute_key("openai_compat", "qwen2.5:1.5b", &req.clone());
        assert_eq!(k1, k2);
        assert_eq!(k1.len(), 64);
    }

    #[test]
    fn key_differs_by_provider_and_model() {
        let req = sample_request();
        let k_openai = compute_key("openai_compat", "qwen2.5:1.5b", &req);
        let k_ollama = compute_key("ollama", "qwen2.5:1.5b", &req);
        let k_diff_model = compute_key("openai_compat", "qwen2.5:7b", &req);
        assert_ne!(k_openai, k_ollama);
        assert_ne!(k_openai, k_diff_model);
    }

    #[test]
    fn key_differs_by_message_content() {
        let req_a = sample_request();
        let mut req_b = sample_request();
        req_b.messages[1] = Message::user("pong?");
        assert_ne!(
            compute_key("openai_compat", "qwen2.5:1.5b", &req_a),
            compute_key("openai_compat", "qwen2.5:1.5b", &req_b),
        );
    }

    #[tokio::test]
    async fn store_and_get_roundtrip() {
        let tmp = tempfile::tempdir().unwrap();
        let cache = EvalCache::at(tmp.path(), false).unwrap();
        let req = sample_request();
        let resp = LlmResponse {
            content: "pong".into(),
            model: "qwen2.5:1.5b".into(),
            usage: Usage {
                prompt_tokens: 10,
                completion_tokens: 1,
                total_tokens: 11,
                ..Default::default()
            },
            provider: LlmProvider::Ollama,
            latency_ms: 42,
        };
        cache.record("ollama", "qwen2.5:1.5b", &req, &resp).await;

        let hit = cache
            .lookup_with_provider("ollama", "qwen2.5:1.5b", &req)
            .await
            .expect("cache hit");
        assert_eq!(hit.content, "pong");
        assert_eq!(hit.usage.total_tokens, 11);
        assert_eq!(hit.latency_ms, 0);
        assert_eq!(cache.stats().hits, 1);
        assert_eq!(cache.stats().stores, 1);
    }

    #[tokio::test]
    async fn read_only_blocks_writes_but_serves_reads() {
        let tmp = tempfile::tempdir().unwrap();
        let writer = EvalCache::at(tmp.path(), false).unwrap();
        let req = sample_request();
        let resp = LlmResponse {
            content: "seeded".into(),
            model: "qwen2.5:1.5b".into(),
            usage: Default::default(),
            provider: LlmProvider::Ollama,
            latency_ms: 1,
        };
        writer.record("ollama", "qwen2.5:1.5b", &req, &resp).await;

        let reader = EvalCache::at(tmp.path(), true).unwrap();
        let hit = reader
            .lookup_with_provider("ollama", "qwen2.5:1.5b", &req)
            .await
            .expect("cache hit");
        assert_eq!(hit.content, "seeded");

        let mut req2 = sample_request();
        req2.messages[1] = Message::user("new question");
        let resp2 = LlmResponse {
            content: "should-not-persist".into(),
            model: "qwen2.5:1.5b".into(),
            usage: Default::default(),
            provider: LlmProvider::Ollama,
            latency_ms: 1,
        };
        reader.record("ollama", "qwen2.5:1.5b", &req2, &resp2).await;
        assert!(reader
            .lookup_with_provider("ollama", "qwen2.5:1.5b", &req2)
            .await
            .is_none());
        assert_eq!(reader.stats().stores, 0);
    }
}
