//! Hybrid company memory search: chunk-level FTS + pgvector + graph + temporal + recency.

use std::collections::{BTreeMap, HashMap};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;

use chrono::{DateTime, Utc};
use reqwest::Client;
use rusqlite::{params, Connection};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use sqlx::PgPool;
use uuid::Uuid;

use super::adaptive_retrieval::{
    build_adaptive_retrieval_plan, AdaptiveRetrievalPlan, AdaptiveRetrievalRequest, LexicalMode,
    RetrievalChannel, RetrievalIntent,
};
use super::memory_communities::{
    synthesize_memory_communities, validate_community_summary, CommunityBudgets,
    CommunityEdgeInput, CommunityNodeInput, CommunitySummaryArtifact, CommunitySummaryCitation,
    COMMUNITY_POLICY_VERSION, COMMUNITY_SUMMARY_SCHEMA_VERSION,
};
use super::memory_ppr::{
    personalized_pagerank, PprConfig, PprEdge, PprNode, PprSeed, RelationType, TenantGraph,
};
use super::memory_retrieval::{text_for_embedding_l0_l1, RetrievalPath, RetrievalSurface};
use super::work_package_governance::redact_secret_text;

const RRF_K: f64 = 60.0;
fn env_bool(key: &str, default: bool) -> bool {
    match std::env::var(key) {
        Ok(s) => {
            let t = s.trim().to_ascii_lowercase();
            matches!(t.as_str(), "1" | "true" | "yes" | "on")
        }
        Err(_) => default,
    }
}

fn ollama_base_url() -> String {
    std::env::var("HSM_OLLAMA_EMBED_URL")
        .ok()
        .filter(|s| !s.trim().is_empty())
        .unwrap_or_else(|| {
            let raw = std::env::var("OLLAMA_HOST")
                .unwrap_or_else(|_| "http://127.0.0.1:11434".to_string());
            let mut h = raw.trim().trim_end_matches('/').to_string();
            if h.ends_with("/v1") {
                h.truncate(h.len().saturating_sub(3));
                h = h.trim_end_matches('/').to_string();
            }
            h
        })
}

fn embed_model() -> String {
    std::env::var("HSM_EMBED_MODEL").unwrap_or_else(|_| "qwen3-embedding:0.6b".to_string())
}

/// Stable identity for vectors that may be compared with one another.
pub fn current_embedding_space() -> String {
    let endpoint = if embed_backend() == "openai" {
        openai_embed_base_url()
    } else {
        ollama_base_url()
    };
    let endpoint_digest = format!("{:x}", Sha256::digest(endpoint.as_bytes()));
    let revision = std::env::var("HSM_EMBED_MODEL_REVISION")
        .ok()
        .filter(|value| !value.trim().is_empty())
        .unwrap_or_else(|| "unspecified".to_string());
    format!(
        "{}:{}:{}:{}:{}",
        embed_backend(),
        embed_model(),
        embed_dim_target(),
        revision,
        endpoint_digest,
    )
}

/// Target pgvector width (`memory_chunks.embedding_vec` is `vector(768)`).
fn embed_dim_target() -> usize {
    std::env::var("HSM_EMBED_DIM")
        .ok()
        .and_then(|s| s.parse().ok())
        .filter(|&n| n > 0)
        .unwrap_or(768)
}

/// `ollama` (default) or `openai` for LM Studio / OpenAI-compatible `/v1/embeddings`.
fn embed_backend() -> &'static str {
    match std::env::var("HSM_EMBED_BACKEND")
        .ok()
        .map(|s| s.trim().to_ascii_lowercase())
        .as_deref()
    {
        Some("openai") | Some("lmstudio") | Some("lm_studio") => "openai",
        _ => "ollama",
    }
}

fn openai_embed_base_url() -> String {
    std::env::var("HSM_OLLAMA_EMBED_URL")
        .ok()
        .filter(|s| !s.trim().is_empty())
        .or_else(|| std::env::var("OPENAI_BASE_URL").ok())
        .map(|h| {
            let mut h = h.trim().trim_end_matches('/').to_string();
            if !h.ends_with("/v1") {
                h.push_str("/v1");
            }
            h
        })
        .unwrap_or_else(|| "http://127.0.0.1:1234/v1".to_string())
}

/// Truncate or zero-pad embeddings to the configured pgvector width (Qwen3 MRL → 768).
pub fn normalize_embed_dims(mut emb: Vec<f32>) -> Vec<f32> {
    let target = embed_dim_target();
    if emb.len() == target {
        return emb;
    }
    if emb.len() > target {
        emb.truncate(target);
        return emb;
    }
    emb.resize(target, 0.0);
    emb
}

/// Embed text via Ollama `/api/embeddings`, or, when `HSM_EMBED_BACKEND` is
/// `openai`/`lmstudio`/`lm_studio`, via an OpenAI-compatible `/v1/embeddings`
/// endpoint instead (see `embed_backend`/`openai_compatible_embed_text`).
pub async fn ollama_embed_text(client: &Client, text: &str) -> anyhow::Result<Vec<f32>> {
    if embed_backend() == "openai" {
        return openai_compatible_embed_text(client, text).await;
    }
    let base = ollama_base_url();
    let url = format!("{}/api/embeddings", base.trim_end_matches('/'));
    let payload = json!({ "model": embed_model(), "prompt": text });
    let timeout_ms: u64 = std::env::var("HSM_MEMORY_EMBED_TIMEOUT_MS")
        .ok()
        .and_then(|s| s.parse().ok())
        .unwrap_or(15_000);
    let resp = client
        .post(&url)
        .json(&payload)
        .timeout(Duration::from_millis(timeout_ms))
        .send()
        .await?;
    let status = resp.status();
    if !status.is_success() {
        let t = resp.text().await.unwrap_or_default();
        anyhow::bail!(
            "embeddings HTTP {}: {}",
            status,
            t.chars().take(200).collect::<String>()
        );
    }
    let value: Value = resp.json().await?;
    let arr = value
        .get("embedding")
        .and_then(|v| v.as_array())
        .ok_or_else(|| anyhow::anyhow!("no embedding in response"))?;
    let mut out = Vec::with_capacity(arr.len());
    for v in arr {
        if let Some(f) = v.as_f64() {
            out.push(f as f32);
        }
    }
    if out.is_empty() {
        anyhow::bail!("empty embedding");
    }
    Ok(normalize_embed_dims(out))
}

/// OpenAI-compatible `/v1/embeddings` (LM Studio local server on :1234).
async fn openai_compatible_embed_text(client: &Client, text: &str) -> anyhow::Result<Vec<f32>> {
    let base = openai_embed_base_url();
    let url = format!("{}/embeddings", base.trim_end_matches('/'));
    let payload = json!({
        "model": embed_model(),
        "input": text
    });
    let timeout_ms: u64 = std::env::var("HSM_MEMORY_EMBED_TIMEOUT_MS")
        .ok()
        .and_then(|s| s.parse().ok())
        .unwrap_or(15_000);
    let resp = client
        .post(&url)
        .json(&payload)
        .timeout(Duration::from_millis(timeout_ms))
        .send()
        .await?;
    let status = resp.status();
    if !status.is_success() {
        let t = resp.text().await.unwrap_or_default();
        anyhow::bail!(
            "openai embeddings HTTP {}: {}",
            status,
            t.chars().take(200).collect::<String>()
        );
    }
    let value: Value = resp.json().await?;
    let arr = value
        .get("data")
        .and_then(|d| d.as_array())
        .and_then(|a| a.first())
        .and_then(|row| row.get("embedding"))
        .and_then(|v| v.as_array())
        .ok_or_else(|| anyhow::anyhow!("no embedding in openai-compatible response"))?;
    let mut out = Vec::with_capacity(arr.len());
    for v in arr {
        if let Some(f) = v.as_f64() {
            out.push(f as f32);
        }
    }
    if out.is_empty() {
        anyhow::bail!("empty embedding");
    }
    Ok(normalize_embed_dims(out))
}

/// Wrapper around [`ollama_embed_text`] that checks the in-process embedding
/// cache first.  On a miss the embedding is computed and stored in the cache
/// before being returned.
///
/// The cache is shared across all async tasks in the process.  Repeated calls
/// with the same `text` (e.g. duplicate chunk content, frequent query strings)
/// skip the Ollama round-trip entirely.
pub async fn cached_embed_text(client: &Client, text: &str) -> anyhow::Result<Vec<f32>> {
    use crate::embed_cache;
    let cache_key = embedding_cache_key(&current_embedding_space(), text);
    if let Some(cached) = embed_cache::get(&cache_key) {
        return Ok(cached);
    }
    let emb = ollama_embed_text(client, text).await?;
    embed_cache::insert(&cache_key, emb.clone());
    Ok(emb)
}

fn embedding_cache_key(space: &str, text: &str) -> String {
    format!("{space}\0{text}")
}

fn vector_literal(emb: &[f32]) -> String {
    let values = emb
        .iter()
        .map(|v| {
            if v.is_finite() {
                format!("{v}")
            } else {
                "0".to_string()
            }
        })
        .collect::<Vec<_>>()
        .join(",");
    format!("[{values}]")
}

pub fn pgvector_literal(embedding: &[f32]) -> String {
    vector_literal(embedding)
}

#[derive(Debug, Clone, sqlx::FromRow)]
pub struct EntryEmbeddingSource {
    pub company_id: Uuid,
    pub title: String,
    pub body: String,
    pub summary_l0: Option<String>,
    pub summary_l1: Option<String>,
}

pub async fn load_entry_embedding_source(
    pool: &PgPool,
    memory_id: Uuid,
) -> Result<Option<EntryEmbeddingSource>, sqlx::Error> {
    sqlx::query_as(
        "SELECT company_id,title,body,summary_l0,summary_l1 FROM company_memory_entries WHERE id=$1",
    )
    .bind(memory_id)
    .fetch_optional(pool)
    .await
}

/// An embedding completion may race a content edit. Write only when the exact
/// source snapshot and tenant still match, and publish bytes and identity in
/// one UPDATE. `false` means the result was discarded as stale.
pub async fn store_entry_embedding_if_current(
    pool: &PgPool,
    memory_id: Uuid,
    source: &EntryEmbeddingSource,
    surface: RetrievalSurface,
    emb: &[f32],
) -> Result<bool, sqlx::Error> {
    let result = sqlx::query(
        r#"UPDATE company_memory_entries
           SET embedding_json=$7::jsonb, embedding_vec=$8::vector,
               embedding_space=$9, embedding_surface=$10,
               embedding_source_digest=company_memory_entry_embedding_digest(title,body,summary_l0,summary_l1),
               updated_at=NOW()
           WHERE id=$1 AND company_id=$2 AND title=$3 AND body=$4
             AND summary_l0 IS NOT DISTINCT FROM $5
             AND summary_l1 IS NOT DISTINCT FROM $6"#,
    )
    .bind(memory_id)
    .bind(source.company_id)
    .bind(&source.title)
    .bind(&source.body)
    .bind(&source.summary_l0)
    .bind(&source.summary_l1)
    .bind(serde_json::to_value(emb).unwrap_or(json!([])))
    .bind(vector_literal(&normalize_embed_dims(emb.to_vec())))
    .bind(current_embedding_space())
    .bind(surface.as_str())
    .execute(pool)
    .await?;
    Ok(result.rows_affected() == 1)
}

#[derive(Debug, Clone, sqlx::FromRow)]
pub struct ChunkEmbeddingSource {
    pub company_id: Uuid,
    pub text: String,
    pub summary_l0: Option<String>,
    pub summary_l1: Option<String>,
}

pub async fn load_chunk_embedding_source(
    pool: &PgPool,
    chunk_id: Uuid,
) -> Result<Option<ChunkEmbeddingSource>, sqlx::Error> {
    sqlx::query_as("SELECT company_id,text,summary_l0,summary_l1 FROM memory_chunks WHERE id=$1")
        .bind(chunk_id)
        .fetch_optional(pool)
        .await
}

pub async fn store_chunk_embedding_if_current(
    pool: &PgPool,
    chunk_id: Uuid,
    source: &ChunkEmbeddingSource,
    emb: &[f32],
) -> Result<bool, sqlx::Error> {
    let result = sqlx::query(
        r#"UPDATE memory_chunks
           SET embedding_json=$6::jsonb, embedding_vec=$7::vector,
               embedding_space=$8, embedding_surface='full',
               embedding_source_digest=company_memory_chunk_embedding_digest(text,summary_l0,summary_l1)
           WHERE id=$1 AND company_id=$2 AND text=$3
             AND summary_l0 IS NOT DISTINCT FROM $4
             AND summary_l1 IS NOT DISTINCT FROM $5"#,
    )
    .bind(chunk_id)
    .bind(source.company_id)
    .bind(&source.text)
    .bind(&source.summary_l0)
    .bind(&source.summary_l1)
    .bind(serde_json::to_value(emb).unwrap_or(json!([])))
    .bind(vector_literal(&normalize_embed_dims(emb.to_vec())))
    .bind(current_embedding_space())
    .execute(pool)
    .await?;
    Ok(result.rows_affected() == 1)
}

pub fn text_for_embedding(title: &str, body: &str) -> String {
    let t = title.trim();
    let b = body.trim();
    if b.is_empty() {
        t.to_string()
    } else {
        format!("{}\n{}", t, b.chars().take(12_000).collect::<String>())
    }
}

fn embedding_surface() -> RetrievalSurface {
    RetrievalSurface::from_param_and_env(None)
}

pub async fn embed_row_after_write(pool: PgPool, memory_id: Uuid, _title: String, _body: String) {
    if !env_bool("HSM_MEMORY_EMBED_ENABLED", true) {
        return;
    }
    let client = Client::new();
    let source = match load_entry_embedding_source(&pool, memory_id).await {
        Ok(Some(source)) => source,
        _ => return,
    };
    let surface = embedding_surface();
    let (summary_l0, summary_l1) =
        super::memory_summaries::derive_summary_l0_l1(&source.title, &source.body);
    let text = match surface {
        RetrievalSurface::L0L1 => {
            text_for_embedding_l0_l1(&source.title, summary_l0.as_deref(), summary_l1.as_deref())
        }
        RetrievalSurface::Full => text_for_embedding(&source.title, &source.body),
    };
    if text.is_empty() {
        return;
    }
    match cached_embed_text(&client, &text).await {
        Ok(emb) => {
            if let Err(e) =
                store_entry_embedding_if_current(&pool, memory_id, &source, surface, &emb).await
            {
                tracing::warn!(target: "hsm.company_memory", %memory_id, ?e, "store embedding failed");
            }
        }
        Err(e) => {
            tracing::debug!(target: "hsm.company_memory", %memory_id, ?e, "ollama embed skipped or failed");
        }
    }
}

pub async fn embed_chunks_after_write(pool: PgPool, chunks: Vec<(Uuid, String)>) {
    if !env_bool("HSM_MEMORY_EMBED_ENABLED", true) || chunks.is_empty() {
        return;
    }
    let client = Client::new();
    for (chunk_id, _text) in chunks {
        let source = match load_chunk_embedding_source(&pool, chunk_id).await {
            Ok(Some(source)) => source,
            _ => continue,
        };
        let t = source.text.trim();
        if t.is_empty() {
            continue;
        }
        match cached_embed_text(&client, t).await {
            Ok(emb) => {
                if let Err(e) =
                    store_chunk_embedding_if_current(&pool, chunk_id, &source, &emb).await
                {
                    tracing::warn!(target: "hsm.company_memory", %chunk_id, ?e, "store chunk embedding failed");
                }
            }
            Err(e) => {
                tracing::debug!(target: "hsm.company_memory", %chunk_id, ?e, "chunk embed skipped or failed");
            }
        }
    }
}

pub fn reciprocal_rank_fusion_weighted(
    channels: &[Vec<Uuid>],
    weights: &[f64],
    out: usize,
) -> Vec<Uuid> {
    let mut fused: HashMap<Uuid, f64> = HashMap::new();
    for (ci, ids) in channels.iter().enumerate() {
        let w = weights.get(ci).copied().unwrap_or(1.0);
        for (rank, id) in ids.iter().enumerate() {
            *fused.entry(*id).or_insert(0.0) += w / (RRF_K + rank as f64 + 1.0);
        }
    }
    let mut v: Vec<(Uuid, f64)> = fused.into_iter().collect();
    v.sort_by(|a, b| b.1.partial_cmp(&a.1).unwrap_or(std::cmp::Ordering::Equal));
    v.into_iter().take(out).map(|x| x.0).collect()
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize)]
pub struct ScoredCandidate {
    pub id: Uuid,
    pub score: f64,
}

#[cfg(feature = "dylan-eval")]
fn restrict_dylan_candidates(
    scored: Vec<ScoredCandidate>,
    ids: &[Uuid],
) -> Result<Vec<ScoredCandidate>, sqlx::Error> {
    let requested: std::collections::HashSet<_> = ids.iter().copied().collect();
    let filtered: Vec<_> = scored
        .into_iter()
        .filter(|item| requested.contains(&item.id))
        .collect();
    if requested.len() != ids.len() || filtered.len() != ids.len() {
        return Err(sqlx::Error::Protocol(
            "DYLAN candidate IDs must be unique and eligible for this search".into(),
        ));
    }
    Ok(filtered)
}

/// Keyword-dominant min-max fusion used for the semantic route.
///
/// Raw scores remain on `HybridMatch::channel_scores`; this function only
/// calibrates channels onto a common [0, 1] range for ordering. A flat-score
/// channel assigns every present hit 1.0, matching the measured reference;
/// absent documents still contribute zero on that side.
pub fn min_max_fusion_scored(
    lexical_channels: &[Vec<ScoredCandidate>],
    dense: &[ScoredCandidate],
    lexical_weight: f64,
    dense_weight: f64,
    out: usize,
) -> Vec<ScoredCandidate> {
    fn normalized(channel: &[ScoredCandidate]) -> Vec<ScoredCandidate> {
        if channel.is_empty() {
            return vec![];
        }
        let min = channel
            .iter()
            .map(|candidate| candidate.score)
            .fold(f64::INFINITY, f64::min);
        let max = channel
            .iter()
            .map(|candidate| candidate.score)
            .fold(f64::NEG_INFINITY, f64::max);
        let span = max - min;
        channel
            .iter()
            .map(|candidate| ScoredCandidate {
                id: candidate.id,
                score: if span.is_finite() && span > f64::EPSILON {
                    ((candidate.score - min) / span).clamp(0.0, 1.0)
                } else {
                    1.0
                },
            })
            .collect()
    }

    let mut lexical: HashMap<Uuid, f64> = HashMap::new();
    for channel in lexical_channels {
        for candidate in normalized(channel) {
            lexical
                .entry(candidate.id)
                .and_modify(|score| *score = score.max(candidate.score))
                .or_insert(candidate.score);
        }
    }
    let dense: HashMap<Uuid, f64> = normalized(dense)
        .into_iter()
        .map(|candidate| (candidate.id, candidate.score))
        .collect();
    let mut fused: HashMap<Uuid, f64> = HashMap::new();
    for (id, score) in lexical {
        *fused.entry(id).or_default() += lexical_weight.max(0.0) * score;
    }
    for (id, score) in dense {
        *fused.entry(id).or_default() += dense_weight.max(0.0) * score;
    }
    let mut fused: Vec<ScoredCandidate> = fused
        .into_iter()
        .map(|(id, score)| ScoredCandidate { id, score })
        .collect();
    fused.sort_by(|left, right| {
        right
            .score
            .partial_cmp(&left.score)
            .unwrap_or(std::cmp::Ordering::Equal)
            .then_with(|| left.id.cmp(&right.id))
    });
    fused.truncate(out);
    fused
}

#[derive(Debug, Clone)]
pub struct HybridSearchOptions {
    pub mode_key: String,
    /// What the selected scope points at: a company agent in `agent` mode, a project
    /// in `project` mode (where matching expands to that project's ancestry, so a child
    /// inherits its parents' knowledge), unused in `shared` and `all`. One bind rather
    /// than one per scope, because the scope CASE only ever consults the branch it
    /// selected — which is also why this is no longer called `agent_bind`.
    pub scope_target: Uuid,
    pub latest_only: bool,
    pub entity_type: Option<String>,
    pub entity_id: Option<String>,
    pub context_key: Option<String>,
    pub artifact_type: Option<String>,
    pub surface: RetrievalSurface,
    pub path: RetrievalPath,
    pub intent_override: Option<RetrievalIntent>,
    pub valid_at: Option<DateTime<Utc>>,
    pub document_date_from: Option<DateTime<Utc>>,
    pub document_date_to: Option<DateTime<Utc>>,
    pub event_date_from: Option<DateTime<Utc>>,
    pub event_date_to: Option<DateTime<Utc>>,
    /// Optional caller-supplied embedding for deterministic/evaluation paths.
    /// Runtime callers normally leave this unset and use the configured embedder.
    pub query_embedding: Option<Vec<f32>>,
    /// Experimental benchmark-only candidate IDs; never populated by HTTP callers.
    #[cfg(feature = "dylan-eval")]
    pub dylan_candidates: Option<Vec<Uuid>>,
    pub hydrate_evidence: bool,
    pub limit: usize,
}

impl HybridSearchOptions {
    pub fn for_scope(mode_key: &str, scope_target: Uuid) -> Self {
        Self {
            mode_key: mode_key.to_string(),
            scope_target,
            latest_only: true,
            entity_type: None,
            entity_id: None,
            context_key: None,
            artifact_type: None,
            surface: RetrievalSurface::from_param_and_env(None),
            path: RetrievalPath::from_param_and_env(None),
            intent_override: None,
            valid_at: None,
            document_date_from: None,
            document_date_to: None,
            event_date_from: None,
            event_date_to: None,
            query_embedding: None,
            #[cfg(feature = "dylan-eval")]
            dylan_candidates: None,
            hydrate_evidence: true,
            limit: 200,
        }
    }

    /// Filter current claims by default without treating that implicit safety
    /// boundary as a caller's request for temporal retrieval. An explicit
    /// historical timestamp remains both a validity anchor and a routing cue.
    pub fn effective_valid_at(&self) -> DateTime<Utc> {
        self.valid_at.unwrap_or_else(Utc::now)
    }

    pub fn adaptive_plan(&self, query: &str) -> AdaptiveRetrievalPlan {
        let compatibility_override = match (self.intent_override, self.path) {
            (Some(intent), _) => Some(intent),
            (None, RetrievalPath::Fast) => Some(RetrievalIntent::ExactFactual),
            (None, RetrievalPath::Deep) => Some(RetrievalIntent::Semantic),
            (None, RetrievalPath::Auto) => None,
        };
        build_adaptive_retrieval_plan(AdaptiveRetrievalRequest {
            query,
            intent_override: compatibility_override,
            has_temporal_filters: self.valid_at.is_some()
                || self.document_date_from.is_some()
                || self.document_date_to.is_some()
                || self.event_date_from.is_some()
                || self.event_date_to.is_some(),
            output_limit: self.limit,
        })
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct SupportingChunk {
    pub chunk_id: Uuid,
    pub chunk_index: i32,
    pub text: String,
    pub modality: String,
    pub source_label: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct HybridMatch {
    pub id: Uuid,
    pub fused_score: f64,
    pub channel_scores: HashMap<String, f64>,
    pub matched_via: Vec<String>,
    pub supporting_chunks: Vec<SupportingChunk>,
    pub lineage_summary: Option<String>,
    pub latest_version_only: bool,
}

pub(crate) fn cache_weave_matches_for_prompt(matches: &mut Vec<HybridMatch>) {
    if matches.len() < 2 {
        return;
    }

    let mut evidence: Vec<crate::harness::cache_aware_ordering::EvidenceItem> = matches
        .iter()
        .enumerate()
        .map(|(idx, matched)| {
            let source = matched
                .supporting_chunks
                .first()
                .and_then(|chunk| chunk.source_label.clone())
                .or_else(|| matched.matched_via.first().cloned())
                .unwrap_or_else(|| "memory".into());
            let content = matched
                .supporting_chunks
                .first()
                .map(|chunk| chunk.text.clone())
                .unwrap_or_else(|| matched.id.to_string());
            crate::harness::cache_aware_ordering::EvidenceItem {
                id: idx.to_string(),
                prefix_hash: crate::harness::cache_aware_ordering::compute_prefix_hash(&content, 8),
                content,
                relevance_score: (matches.len() - idx) as f32,
                source,
            }
        })
        .collect();

    crate::harness::cache_aware_ordering::reorder_for_cache(&mut evidence);

    let mut old: Vec<Option<HybridMatch>> = std::mem::take(matches).into_iter().map(Some).collect();
    for item in evidence {
        if let Ok(idx) = item.id.parse::<usize>() {
            if let Some(matched) = old.get_mut(idx).and_then(Option::take) {
                matches.push(matched);
            }
        }
    }
    matches.extend(old.into_iter().flatten());
}

async fn query_expansion_terms(client: &Client, query: &str) -> Vec<String> {
    if !env_bool("HSM_MEMORY_QUERY_EXPANSION", false) {
        return vec![query.to_string()];
    }
    let base = ollama_base_url();
    let url = format!("{}/api/chat", base.trim_end_matches('/'));
    let model = std::env::var("HSM_MEMORY_EXPANSION_MODEL")
        .ok()
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| {
            std::env::var("OLLAMA_MODEL").unwrap_or_else(|_| "llama3.2".to_string())
        });
    let payload = json!({
        "model": model,
        "messages": [{
            "role": "user",
            "content": format!(
                "Given this search query for a company knowledge base, reply with ONLY a JSON array of 1 to 3 short English keyword phrases (no sentences) that help recall related rows. Query: {:?}\nExample: [\"billing\", \"refund policy\"]",
                query.chars().take(400).collect::<String>()
            )
        }],
        "stream": false,
        "options": { "temperature": 0.2 }
    });
    let Ok(resp) = client
        .post(&url)
        .json(&payload)
        .timeout(Duration::from_secs(20))
        .send()
        .await
    else {
        return vec![query.to_string()];
    };
    let Ok(val) = resp.json::<Value>().await else {
        return vec![query.to_string()];
    };
    let text = val
        .get("message")
        .and_then(|m| m.get("content"))
        .and_then(|c| c.as_str())
        .unwrap_or("");
    let cleaned = text
        .trim()
        .trim_start_matches("```json")
        .trim_start_matches("```")
        .trim_end_matches("```")
        .trim();
    let parsed: Option<Vec<String>> = serde_json::from_str(cleaned).ok();
    let mut terms = vec![query.to_string()];
    if let Some(arr) = parsed {
        for s in arr.into_iter().take(3) {
            let t = s.trim().to_string();
            if t.len() > 2 && !terms.iter().any(|x| x.eq_ignore_ascii_case(&t)) {
                terms.push(t);
            }
        }
    }
    terms
}

fn lexical_query_for(query: &str, mode: LexicalMode) -> String {
    match mode {
        LexicalMode::ExactPhrase => query
            .trim_matches(|character| matches!(character, '"' | '\''))
            .to_string(),
        LexicalMode::WebsearchOr => query
            .split(|character: char| !character.is_alphanumeric())
            .filter(|token| !token.is_empty())
            .map(|token| format!("\"{}\"", token.replace('"', "")))
            .collect::<Vec<_>>()
            .join(" OR "),
        LexicalMode::Plain => query.to_string(),
    }
}

fn bm25_rerank_candidates(
    candidates: Vec<(Uuid, f64, String)>,
    query: &str,
    limit: usize,
) -> rusqlite::Result<Vec<ScoredCandidate>> {
    if candidates.is_empty() {
        return Ok(vec![]);
    }
    let mut connection = build_bm25_index(
        candidates
            .iter()
            .map(|(memory_id, _, body)| (*memory_id, body.clone())),
    )?;
    let reranked = bm25_query_index(&mut connection, query, limit)?;
    if reranked.is_empty() {
        return Ok(candidates
            .into_iter()
            .map(|(id, score, _)| ScoredCandidate { id, score })
            .collect());
    }
    Ok(reranked)
}

fn build_bm25_index(
    documents: impl IntoIterator<Item = (Uuid, String)>,
) -> rusqlite::Result<Connection> {
    let mut connection = Connection::open_in_memory()?;
    connection.execute_batch(
        r#"CREATE VIRTUAL TABLE candidate_fts USING fts5(
               memory_id UNINDEXED,
               body,
               tokenize = 'porter unicode61'
           );"#,
    )?;
    let transaction = connection.transaction()?;
    {
        let mut insert =
            transaction.prepare("INSERT INTO candidate_fts(memory_id, body) VALUES (?1, ?2)")?;
        for (memory_id, body) in documents {
            insert.execute(params![memory_id.to_string(), body])?;
        }
    }
    transaction.commit()?;
    Ok(connection)
}

fn sanitize_bm25_query(query: &str) -> String {
    query
        .split_whitespace()
        .filter(|token| token.chars().any(char::is_alphanumeric))
        .map(|token| format!("\"{}\"", token.replace('"', "")))
        .collect::<Vec<_>>()
        .join(" OR ")
}

fn bm25_query_index(
    connection: &mut Connection,
    query: &str,
    limit: usize,
) -> rusqlite::Result<Vec<ScoredCandidate>> {
    let sanitized = sanitize_bm25_query(query);
    if sanitized.is_empty() {
        return Ok(vec![]);
    }
    let mut statement = connection.prepare(
        "SELECT memory_id, -bm25(candidate_fts) AS score
         FROM candidate_fts
         WHERE candidate_fts MATCH ?1
         ORDER BY bm25(candidate_fts), memory_id
         LIMIT ?2",
    )?;
    let rows = statement.query_map(params![sanitized, limit as i64], |row| {
        let id = row.get::<_, String>(0)?;
        let id = Uuid::parse_str(&id).map_err(|error| {
            rusqlite::Error::FromSqlConversionFailure(
                0,
                rusqlite::types::Type::Text,
                Box::new(error),
            )
        })?;
        Ok(ScoredCandidate {
            id,
            score: row.get(1)?,
        })
    })?;
    rows.collect()
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct Bm25CorpusFingerprint {
    document_count: i64,
    latest_update: Option<DateTime<Utc>>,
    /// Digest of the ordered eligible member IDs. `document_count` and
    /// `latest_update` alone cannot distinguish a validity-window turnover
    /// (entry A expires, entry B activates) that happens without a write
    /// touching `updated_at`: count stays equal and `max(updated_at)` stays
    /// identical, so the stale corpus index would be reused and the newly
    /// valid entry omitted. Hashing the eligible membership closes that hole.
    membership_digest: Option<String>,
}

struct Bm25CorpusCacheEntry {
    fingerprint: Bm25CorpusFingerprint,
    index: Arc<Mutex<Connection>>,
    /// Updated on every hit/insert so eviction can drop the truly least-recently-used
    /// entry instead of the lexicographically-smallest cache key.
    last_used: std::time::Instant,
}

static BM25_CORPUS_CACHE: OnceLock<tokio::sync::Mutex<BTreeMap<String, Bm25CorpusCacheEntry>>> =
    OnceLock::new();

fn bm25_corpus_cache() -> &'static tokio::sync::Mutex<BTreeMap<String, Bm25CorpusCacheEntry>> {
    BM25_CORPUS_CACHE.get_or_init(|| tokio::sync::Mutex::new(BTreeMap::new()))
}

fn max_cached_documents() -> usize {
    std::env::var("HSM_MEMORY_BM25_CACHE_MAX_DOCUMENTS")
        .ok()
        .and_then(|value| value.parse::<usize>().ok())
        .unwrap_or(5_000)
        .clamp(1, 50_000)
}

fn bm25_cache_key(company_id: Uuid, options: &HybridSearchOptions) -> String {
    format!(
        "{company_id}|{}|{:?}|{}|{:?}|{:?}|{:?}|{:?}|{:?}|{:?}|{:?}|{:?}|{:?}",
        options.mode_key,
        options.scope_target,
        options.latest_only,
        options.entity_type,
        options.entity_id,
        options.context_key,
        options.artifact_type,
        options.valid_at,
        options.document_date_from,
        options.document_date_to,
        options.event_date_from,
        options.event_date_to,
    )
}

async fn bm25_corpus_fingerprint(
    pool: &PgPool,
    company_id: Uuid,
    options: &HybridSearchOptions,
) -> Result<Bm25CorpusFingerprint, sqlx::Error> {
    let (document_count, latest_update, membership_digest): (
        i64,
        Option<DateTime<Utc>>,
        Option<String>,
    ) = sqlx::query_as(
        r#"SELECT count(*)::bigint,
                  max(GREATEST(e.updated_at, COALESCE(a.updated_at, e.updated_at))),
                  md5(string_agg(e.id::text, ',' ORDER BY e.id))
           FROM company_memory_entries e
           LEFT JOIN memory_artifacts a
                  ON a.id = e.primary_artifact_id AND a.company_id = e.company_id
           WHERE e.company_id = $1
             AND CASE $2::text
               WHEN 'all' THEN true
               WHEN 'shared' THEN e.scope = 'shared'
               WHEN 'agent' THEN e.scope = 'agent' AND e.company_agent_id = $3
               WHEN 'project' THEN e.scope = 'project'
                    AND e.project_id = ANY(company_project_ancestry($1, $3))
               ELSE false
             END
             AND ($4::bool = false OR e.is_latest = true)
             AND ($5::text IS NULL OR e.entity_type = $5)
             AND ($6::text IS NULL OR e.entity_id = $6)
             AND ($7::text IS NULL OR e.context_key = $7)
             AND ($8::text IS NULL OR e.artifact_type = $8)
             AND ($9::timestamptz IS NULL OR e.valid_from IS NULL OR e.valid_from <= $9)
             AND ($9::timestamptz IS NULL OR e.valid_to IS NULL OR e.valid_to >= $9)
             AND ($10::timestamptz IS NULL OR e.document_date >= $10)
             AND ($11::timestamptz IS NULL OR e.document_date <= $11)
             AND ($12::timestamptz IS NULL OR e.event_date >= $12)
             AND ($13::timestamptz IS NULL OR e.event_date <= $13)"#,
    )
    .bind(company_id)
    .bind(&options.mode_key)
    .bind(options.scope_target)
    .bind(options.latest_only)
    .bind(options.entity_type.as_deref())
    .bind(options.entity_id.as_deref())
    .bind(options.context_key.as_deref())
    .bind(options.artifact_type.as_deref())
    .bind(options.effective_valid_at())
    .bind(options.document_date_from)
    .bind(options.document_date_to)
    .bind(options.event_date_from)
    .bind(options.event_date_to)
    .fetch_one(pool)
    .await?;
    Ok(Bm25CorpusFingerprint {
        document_count,
        latest_update,
        membership_digest,
    })
}

async fn load_bm25_corpus(
    pool: &PgPool,
    company_id: Uuid,
    options: &HybridSearchOptions,
    limit: i64,
) -> Result<Vec<(Uuid, String)>, sqlx::Error> {
    let rows: Vec<(
        Uuid,
        String,
        String,
        Option<String>,
        Option<String>,
        Option<String>,
        Option<String>,
        Option<String>,
    )> = sqlx::query_as(
        r#"SELECT e.id, e.title, e.body, e.summary_l1, e.summary_l0,
                  e.entity_type, e.entity_id,
                  COALESCE(a.redacted_text, a.extracted_text)
           FROM company_memory_entries e
           LEFT JOIN memory_artifacts a
                  ON a.id = e.primary_artifact_id AND a.company_id = e.company_id
           WHERE e.company_id = $1
             AND CASE $2::text
               WHEN 'all' THEN true
               WHEN 'shared' THEN e.scope = 'shared'
               WHEN 'agent' THEN e.scope = 'agent' AND e.company_agent_id = $3
               WHEN 'project' THEN e.scope = 'project'
                    AND e.project_id = ANY(company_project_ancestry($1, $3))
               ELSE false
             END
             AND ($4::bool = false OR e.is_latest = true)
             AND ($5::text IS NULL OR e.entity_type = $5)
             AND ($6::text IS NULL OR e.entity_id = $6)
             AND ($7::text IS NULL OR e.context_key = $7)
             AND ($8::text IS NULL OR e.artifact_type = $8)
             AND ($9::timestamptz IS NULL OR e.valid_from IS NULL OR e.valid_from <= $9)
             AND ($9::timestamptz IS NULL OR e.valid_to IS NULL OR e.valid_to >= $9)
             AND ($10::timestamptz IS NULL OR e.document_date >= $10)
             AND ($11::timestamptz IS NULL OR e.document_date <= $11)
             AND ($12::timestamptz IS NULL OR e.event_date >= $12)
             AND ($13::timestamptz IS NULL OR e.event_date <= $13)
           ORDER BY e.id
           LIMIT $14"#,
    )
    .bind(company_id)
    .bind(&options.mode_key)
    .bind(options.scope_target)
    .bind(options.latest_only)
    .bind(options.entity_type.as_deref())
    .bind(options.entity_id.as_deref())
    .bind(options.context_key.as_deref())
    .bind(options.artifact_type.as_deref())
    .bind(options.effective_valid_at())
    .bind(options.document_date_from)
    .bind(options.document_date_to)
    .bind(options.event_date_from)
    .bind(options.event_date_to)
    .bind(limit)
    .fetch_all(pool)
    .await?;
    Ok(rows
        .into_iter()
        .map(
            |(id, title, body, summary_l1, summary_l0, entity_type, entity_id, artifact_text)| {
                (
                    id,
                    bm25_document_text(
                        options.surface,
                        &title,
                        &body,
                        summary_l1.as_deref(),
                        summary_l0.as_deref(),
                        entity_type.as_deref(),
                        entity_id.as_deref(),
                        artifact_text.as_deref(),
                    ),
                )
            },
        )
        .collect())
}

#[allow(clippy::too_many_arguments)]
fn bm25_document_text(
    surface: RetrievalSurface,
    title: &str,
    body: &str,
    summary_l1: Option<&str>,
    summary_l0: Option<&str>,
    entity_type: Option<&str>,
    entity_id: Option<&str>,
    artifact_text: Option<&str>,
) -> String {
    let fields = match surface {
        RetrievalSurface::Full => vec![
            title,
            artifact_text.unwrap_or(body),
            entity_type.unwrap_or_default(),
            entity_id.unwrap_or_default(),
        ],
        RetrievalSurface::L0L1 => vec![
            title,
            summary_l1.unwrap_or_default(),
            summary_l0.unwrap_or_default(),
            entity_type.unwrap_or_default(),
            entity_id.unwrap_or_default(),
        ],
    };
    redact_secret_text(&fields.join(" "))
}

async fn full_corpus_bm25_scored_ids(
    pool: &PgPool,
    company_id: Uuid,
    query: &str,
    options: &HybridSearchOptions,
    limit: usize,
) -> Result<Option<Vec<ScoredCandidate>>, sqlx::Error> {
    let max_documents = max_cached_documents();
    let key = bm25_cache_key(company_id, options);
    let fingerprint = bm25_corpus_fingerprint(pool, company_id, options).await?;
    if fingerprint.document_count > max_documents as i64 {
        bm25_corpus_cache().lock().await.remove(&key);
        return Ok(None);
    }
    let score_limit =
        if options.adaptive_plan(query).primary_intent == RetrievalIntent::ExactFactual {
            limit
        } else {
            usize::try_from(fingerprint.document_count)
                .unwrap_or(max_documents)
                .min(max_documents)
        };
    // The process-wide cache lock is only held for the map lookup/insert themselves.
    // The fingerprint query above and the corpus load / index build below run without
    // it, so a rebuild for one tenant never serializes every other tenant's lexical
    // search behind it. A concurrent miss on the same key may rebuild the index twice;
    // that is wasted work, not a correctness problem.
    let cached_index = {
        let mut cache = bm25_corpus_cache().lock().await;
        match cache.get_mut(&key) {
            Some(entry) if entry.fingerprint == fingerprint => {
                entry.last_used = std::time::Instant::now();
                Some(entry.index.clone())
            }
            _ => None,
        }
    };
    let index = if let Some(index) = cached_index {
        index
    } else {
        let documents = load_bm25_corpus(
            pool,
            company_id,
            options,
            fingerprint.document_count.saturating_add(1),
        )
        .await?;
        let connection = tokio::task::spawn_blocking(move || build_bm25_index(documents))
            .await
            .map_err(|error| sqlx::Error::Protocol(format!("BM25 index task failed: {error}")))?
            .map_err(|error| sqlx::Error::Protocol(format!("BM25 index failed: {error}")))?;
        let index = Arc::new(Mutex::new(connection));
        let mut cache = bm25_corpus_cache().lock().await;
        if cache.len() >= 8 && !cache.contains_key(&key) {
            if let Some(oldest_key) = cache
                .iter()
                .min_by_key(|(_, entry)| entry.last_used)
                .map(|(existing_key, _)| existing_key.clone())
            {
                cache.remove(&oldest_key);
            }
        }
        cache.insert(
            key,
            Bm25CorpusCacheEntry {
                fingerprint,
                index: index.clone(),
                last_used: std::time::Instant::now(),
            },
        );
        index
    };

    let query = query.to_string();
    let ranked = tokio::task::spawn_blocking(move || {
        let mut connection = index
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        bm25_query_index(&mut connection, &query, score_limit)
    })
    .await
    .map_err(|error| sqlx::Error::Protocol(format!("BM25 query task failed: {error}")))?
    .map_err(|error| sqlx::Error::Protocol(format!("BM25 query failed: {error}")))?;
    Ok(Some(ranked))
}

struct DenseCorpusCacheEntry {
    fingerprint: Bm25CorpusFingerprint,
    vectors: Arc<Vec<(Uuid, Vec<f32>)>>,
    /// Updated on every hit/insert so eviction can drop the truly least-recently-used
    /// entry instead of the lexicographically-smallest cache key.
    last_used: std::time::Instant,
}

static DENSE_CORPUS_CACHE: OnceLock<tokio::sync::Mutex<BTreeMap<String, DenseCorpusCacheEntry>>> =
    OnceLock::new();

fn dense_corpus_cache() -> &'static tokio::sync::Mutex<BTreeMap<String, DenseCorpusCacheEntry>> {
    DENSE_CORPUS_CACHE.get_or_init(|| tokio::sync::Mutex::new(BTreeMap::new()))
}

async fn load_dense_corpus(
    pool: &PgPool,
    company_id: Uuid,
    options: &HybridSearchOptions,
    limit: i64,
) -> Result<Vec<(Uuid, Value)>, sqlx::Error> {
    sqlx::query_as(
        r#"SELECT id, embedding_json
           FROM company_memory_entries
           WHERE company_id = $1 AND embedding_json IS NOT NULL
             AND embedding_space = $15
             AND embedding_surface = $16
             AND embedding_source_digest = company_memory_entry_embedding_digest(title,body,summary_l0,summary_l1)
             AND CASE $2::text
               WHEN 'all' THEN true
               WHEN 'shared' THEN scope = 'shared'
               WHEN 'agent' THEN scope = 'agent' AND company_agent_id = $3
               WHEN 'project' THEN scope = 'project'
                    AND project_id = ANY(company_project_ancestry($1, $3))
               ELSE false
             END
             AND ($4::bool = false OR is_latest = true)
             AND ($5::text IS NULL OR entity_type = $5)
             AND ($6::text IS NULL OR entity_id = $6)
             AND ($7::text IS NULL OR context_key = $7)
             AND ($8::text IS NULL OR artifact_type = $8)
             AND ($9::timestamptz IS NULL OR valid_from IS NULL OR valid_from <= $9)
             AND ($9::timestamptz IS NULL OR valid_to IS NULL OR valid_to >= $9)
             AND ($10::timestamptz IS NULL OR document_date >= $10)
             AND ($11::timestamptz IS NULL OR document_date <= $11)
             AND ($12::timestamptz IS NULL OR event_date >= $12)
             AND ($13::timestamptz IS NULL OR event_date <= $13)
           ORDER BY id
           LIMIT $14"#,
    )
    .bind(company_id)
    .bind(&options.mode_key)
    .bind(options.scope_target)
    .bind(options.latest_only)
    .bind(options.entity_type.as_deref())
    .bind(options.entity_id.as_deref())
    .bind(options.context_key.as_deref())
    .bind(options.artifact_type.as_deref())
    .bind(options.effective_valid_at())
    .bind(options.document_date_from)
    .bind(options.document_date_to)
    .bind(options.event_date_from)
    .bind(options.event_date_to)
    .bind(limit)
    .bind(current_embedding_space())
    .bind(options.surface.as_str())
    .fetch_all(pool)
    .await
}

fn cosine_similarity(left: &[f32], right: &[f32]) -> f64 {
    if left.len() != right.len() || left.is_empty() {
        return 0.0;
    }
    let mut dot = 0.0_f64;
    let mut left_norm = 0.0_f64;
    let mut right_norm = 0.0_f64;
    for (&left, &right) in left.iter().zip(right) {
        if !left.is_finite() || !right.is_finite() {
            return 0.0;
        }
        let left = f64::from(left);
        let right = f64::from(right);
        dot += left * right;
        left_norm += left * left;
        right_norm += right * right;
    }
    if left_norm <= f64::EPSILON || right_norm <= f64::EPSILON {
        0.0
    } else {
        (dot / (left_norm.sqrt() * right_norm.sqrt())).clamp(-1.0, 1.0)
    }
}

async fn full_corpus_dense_scored_ids(
    pool: &PgPool,
    company_id: Uuid,
    query_embedding: &[f32],
    options: &HybridSearchOptions,
) -> Result<Option<Vec<ScoredCandidate>>, sqlx::Error> {
    let max_documents = max_cached_documents();
    let key = format!(
        "{}|{}",
        bm25_cache_key(company_id, options),
        current_embedding_space()
    );
    let fingerprint = bm25_corpus_fingerprint(pool, company_id, options).await?;
    if fingerprint.document_count > max_documents as i64 {
        dense_corpus_cache().lock().await.remove(&key);
        return Ok(None);
    }
    // As in full_corpus_bm25_scored_ids: hold the process-wide cache lock only for the
    // map lookup/insert, not across the fingerprint query or the corpus load below, so
    // one tenant's rebuild cannot serialize every other tenant's dense search.
    let cached_vectors = {
        let mut cache = dense_corpus_cache().lock().await;
        match cache.get_mut(&key) {
            Some(entry) if entry.fingerprint == fingerprint => {
                entry.last_used = std::time::Instant::now();
                Some(entry.vectors.clone())
            }
            _ => None,
        }
    };
    let vectors = if let Some(vectors) = cached_vectors {
        vectors
    } else {
        let rows = load_dense_corpus(
            pool,
            company_id,
            options,
            fingerprint.document_count.saturating_add(1),
        )
        .await?;
        let vectors: Arc<Vec<(Uuid, Vec<f32>)>> = Arc::new(
            rows.into_iter()
                .filter_map(|(id, value)| {
                    serde_json::from_value::<Vec<f32>>(value)
                        .ok()
                        .filter(|embedding| !embedding.is_empty())
                        .map(|embedding| (id, embedding))
                })
                .collect(),
        );
        let mut cache = dense_corpus_cache().lock().await;
        if cache.len() >= 8 && !cache.contains_key(&key) {
            if let Some(eviction_key) = cache
                .iter()
                .min_by_key(|(_, entry)| entry.last_used)
                .map(|(existing_key, _)| existing_key.clone())
            {
                cache.remove(&eviction_key);
            }
        }
        cache.insert(
            key,
            DenseCorpusCacheEntry {
                fingerprint,
                vectors: vectors.clone(),
                last_used: std::time::Instant::now(),
            },
        );
        vectors
    };

    let query_embedding = query_embedding.to_vec();
    let mut scored = tokio::task::spawn_blocking(move || {
        vectors
            .iter()
            .filter(|(_, embedding)| embedding.len() == query_embedding.len())
            .map(|(id, embedding)| ScoredCandidate {
                id: *id,
                score: cosine_similarity(&query_embedding, embedding),
            })
            .collect::<Vec<_>>()
    })
    .await
    .map_err(|error| sqlx::Error::Protocol(format!("dense cache task failed: {error}")))?;
    if scored.is_empty() {
        return Ok(None);
    }
    scored.sort_by(|left, right| {
        right
            .score
            .partial_cmp(&left.score)
            .unwrap_or(std::cmp::Ordering::Equal)
            .then_with(|| left.id.cmp(&right.id))
    });
    Ok(Some(scored))
}

fn dense_retrieval_source(
    dense_enabled: bool,
    full_precision_selected: bool,
    embedding_available: bool,
    surface: RetrievalSurface,
) -> &'static str {
    if !dense_enabled {
        "disabled"
    } else if full_precision_selected {
        "entry_embedding_json_full_precision"
    } else if embedding_available {
        match surface {
            RetrievalSurface::L0L1 => "entry_embedding_vec_pgvector",
            RetrievalSurface::Full => "chunk_embedding_vec_pgvector",
        }
    } else {
        "unavailable"
    }
}

async fn stable_candidate_tie_keys(
    pool: &PgPool,
    company_id: Uuid,
    ids: &[Uuid],
) -> Result<HashMap<Uuid, String>, sqlx::Error> {
    if ids.is_empty() {
        return Ok(HashMap::new());
    }
    let rows: Vec<(Uuid, Option<String>, Option<String>, String, String)> = sqlx::query_as(
        r#"SELECT id, entity_type, entity_id, title, body
           FROM company_memory_entries
           WHERE company_id = $1 AND id = ANY($2::uuid[])"#,
    )
    .bind(company_id)
    .bind(ids)
    .fetch_all(pool)
    .await?;
    Ok(rows
        .into_iter()
        .map(|(id, entity_type, entity_id, title, body)| {
            let key = match (entity_type, entity_id) {
                (Some(entity_type), Some(entity_id))
                    if !entity_type.is_empty() && !entity_id.is_empty() =>
                {
                    format!("entity:{entity_type}:{entity_id}")
                }
                _ => format!(
                    "content:{:x}",
                    Sha256::digest(format!("{title}\n{body}").as_bytes())
                ),
            };
            (id, key)
        })
        .collect())
}

fn sort_fused_with_stable_ties(
    fused: &mut [Uuid],
    scores: &HashMap<Uuid, f64>,
    tie_keys: &HashMap<Uuid, String>,
) {
    fused.sort_by(|left, right| {
        scores
            .get(right)
            .copied()
            .unwrap_or_default()
            .partial_cmp(&scores.get(left).copied().unwrap_or_default())
            .unwrap_or(std::cmp::Ordering::Equal)
            .then_with(|| tie_keys.get(left).cmp(&tie_keys.get(right)))
            .then_with(|| left.cmp(right))
    });
}

async fn fts_scored_ids(
    pool: &PgPool,
    company_id: Uuid,
    q_search: &str,
    options: &HybridSearchOptions,
    like_pat: &str,
    limit: i64,
) -> Result<Vec<ScoredCandidate>, sqlx::Error> {
    let lexical_mode = options.adaptive_plan(q_search).lexical_mode;
    let lexical_query = lexical_query_for(q_search, lexical_mode);
    let lexical_mode = match lexical_mode {
        LexicalMode::Plain => "plain",
        LexicalMode::WebsearchOr => "websearch_or",
        LexicalMode::ExactPhrase => "exact_phrase",
    };
    if lexical_mode == "websearch_or" && options.surface == RetrievalSurface::Full {
        match full_corpus_bm25_scored_ids(
            pool,
            company_id,
            q_search,
            options,
            limit.max(1) as usize,
        )
        .await
        {
            Ok(Some(ranked)) if !ranked.is_empty() => return Ok(ranked),
            Ok(_) => {}
            Err(error) => tracing::debug!(
                target: "hsm.company_memory",
                ?error,
                "full-corpus BM25 cache unavailable; using PostgreSQL candidates"
            ),
        }
    }
    let sql = match options.surface {
        RetrievalSurface::L0L1 => {
            r#"SELECT c.memory_id,
                      MAX(ts_rank_cd(
                          to_tsvector(
                              'english',
                              coalesce(e.title, '') || ' ' || coalesce(c.summary_l1, '') || ' ' || coalesce(c.summary_l0, '')
                          ),
                          CASE $17::text
                            WHEN 'exact_phrase' THEN phraseto_tsquery('english', trim($2::text))
                            WHEN 'websearch_or' THEN websearch_to_tsquery('english', trim($2::text))
                            ELSE plainto_tsquery('english', trim($2::text))
                          END
                      ))::float8 AS raw_score,
                      MAX(coalesce(e.title, '') || ' ' || coalesce(c.summary_l1, '') || ' ' || coalesce(c.summary_l0, '')) AS lexical_text
           FROM memory_chunks c
           JOIN company_memory_entries e
             ON e.id = c.memory_id AND e.company_id = c.company_id
           WHERE c.company_id = $1
             AND CASE $4::text
               WHEN 'all' THEN true
               WHEN 'shared' THEN e.scope = 'shared'
               WHEN 'agent' THEN e.scope = 'agent' AND e.company_agent_id = $5
               WHEN 'project' THEN e.scope = 'project'
                    AND e.project_id = ANY(company_project_ancestry($1, $5))
               ELSE false
             END
             AND ($6::bool = false OR e.is_latest = true)
             AND ($7::text IS NULL OR COALESCE(c.entity_type, e.entity_type) = $7)
             AND ($8::text IS NULL OR COALESCE(c.entity_id, e.entity_id) = $8)
             AND ($9::text IS NULL OR COALESCE(c.context_key, e.context_key) = $9)
             AND ($10::text IS NULL OR COALESCE(c.artifact_type, e.artifact_type) = $10)
             AND ($11::timestamptz IS NULL OR COALESCE(c.valid_from, e.valid_from) IS NULL OR COALESCE(c.valid_from, e.valid_from) <= $11)
             AND ($11::timestamptz IS NULL OR COALESCE(c.valid_to, e.valid_to) IS NULL OR COALESCE(c.valid_to, e.valid_to) >= $11)
             AND ($12::timestamptz IS NULL OR COALESCE(c.document_date, e.document_date) >= $12)
             AND ($13::timestamptz IS NULL OR COALESCE(c.document_date, e.document_date) <= $13)
             AND ($14::timestamptz IS NULL OR COALESCE(c.event_date, e.event_date) >= $14)
             AND ($15::timestamptz IS NULL OR COALESCE(c.event_date, e.event_date) <= $15)
             AND (
             to_tsvector(
                    'english',
                    coalesce(e.title, '') || ' ' || coalesce(c.summary_l1, '') || ' ' || coalesce(c.summary_l0, '')
                  ) @@ CASE $17::text
                         WHEN 'exact_phrase' THEN phraseto_tsquery('english', trim($2::text))
                         WHEN 'websearch_or' THEN websearch_to_tsquery('english', trim($2::text))
                         ELSE plainto_tsquery('english', trim($2::text))
                       END
             OR (trim($2::text) <> '' AND
                 concat_ws(' ', e.title, c.summary_l1, c.summary_l0) ILIKE $3 ESCAPE '\')
             )
           GROUP BY c.memory_id
           ORDER BY raw_score DESC,
           MAX(e.updated_at) DESC
           LIMIT $16"#
        }
        RetrievalSurface::Full => {
            r#"SELECT e.id,
                      ts_rank_cd(
                          to_tsvector(
                              'english',
                              coalesce(e.title, '') || ' ' ||
                              coalesce(e.body, '') || ' ' ||
                              coalesce(e.summary_l1, '') || ' ' ||
                              coalesce(e.summary_l0, '') || ' ' ||
                              coalesce(e.entity_type, '') || ' ' ||
                              coalesce(e.entity_id, '')
                          ),
                          CASE $17::text
                            WHEN 'exact_phrase' THEN phraseto_tsquery('english', trim($2::text))
                            WHEN 'websearch_or' THEN websearch_to_tsquery('english', trim($2::text))
                            ELSE plainto_tsquery('english', trim($2::text))
                          END
                      )::float8 AS raw_score,
                      coalesce(e.title, '') || ' ' ||
                      coalesce(e.body, '') || ' ' ||
                      coalesce(e.summary_l1, '') || ' ' ||
                      coalesce(e.summary_l0, '') || ' ' ||
                      coalesce(e.entity_type, '') || ' ' ||
                      coalesce(e.entity_id, '') AS lexical_text
           FROM company_memory_entries e
           WHERE e.company_id = $1
             AND CASE $4::text
               WHEN 'all' THEN true
               WHEN 'shared' THEN e.scope = 'shared'
               WHEN 'agent' THEN e.scope = 'agent' AND e.company_agent_id = $5
               WHEN 'project' THEN e.scope = 'project'
                    AND e.project_id = ANY(company_project_ancestry($1, $5))
               ELSE false
             END
             AND ($6::bool = false OR e.is_latest = true)
             AND ($7::text IS NULL OR e.entity_type = $7)
             AND ($8::text IS NULL OR e.entity_id = $8)
             AND ($9::text IS NULL OR e.context_key = $9)
             AND ($10::text IS NULL OR e.artifact_type = $10)
             AND ($11::timestamptz IS NULL OR e.valid_from IS NULL OR e.valid_from <= $11)
             AND ($11::timestamptz IS NULL OR e.valid_to IS NULL OR e.valid_to >= $11)
             AND ($12::timestamptz IS NULL OR e.document_date >= $12)
             AND ($13::timestamptz IS NULL OR e.document_date <= $13)
             AND ($14::timestamptz IS NULL OR e.event_date >= $14)
             AND ($15::timestamptz IS NULL OR e.event_date <= $15)
             AND (
             to_tsvector(
                    'english',
                    coalesce(e.title, '') || ' ' ||
                    coalesce(e.body, '') || ' ' ||
                    coalesce(e.summary_l1, '') || ' ' ||
                    coalesce(e.summary_l0, '') || ' ' ||
                    coalesce(e.entity_type, '') || ' ' ||
                    coalesce(e.entity_id, '')
                  ) @@ CASE $17::text
                         WHEN 'exact_phrase' THEN phraseto_tsquery('english', trim($2::text))
                         WHEN 'websearch_or' THEN websearch_to_tsquery('english', trim($2::text))
                         ELSE plainto_tsquery('english', trim($2::text))
                       END
             OR (trim($2::text) <> '' AND
                 concat_ws(' ', e.title, e.body, e.summary_l1, e.summary_l0, e.entity_type, e.entity_id)
                     ILIKE $3 ESCAPE '\')
             )
           ORDER BY raw_score DESC,
           e.updated_at DESC
           LIMIT $16"#
        }
    };
    let rows: Vec<(Uuid, f64, String)> = sqlx::query_as(sql)
        .bind(company_id)
        .bind(lexical_query)
        .bind(like_pat)
        .bind(&options.mode_key)
        .bind(options.scope_target)
        .bind(options.latest_only)
        .bind(options.entity_type.as_deref())
        .bind(options.entity_id.as_deref())
        .bind(options.context_key.as_deref())
        .bind(options.artifact_type.as_deref())
        .bind(options.effective_valid_at())
        .bind(options.document_date_from)
        .bind(options.document_date_to)
        .bind(options.event_date_from)
        .bind(options.event_date_to)
        .bind(limit)
        .bind(lexical_mode)
        .fetch_all(pool)
        .await?;
    let fallback: Vec<ScoredCandidate> = rows
        .iter()
        .map(|(id, score, _)| ScoredCandidate {
            id: *id,
            score: *score,
        })
        .collect();
    if lexical_mode != "websearch_or" {
        return Ok(fallback);
    }
    let query = q_search.to_string();
    let reranked =
        tokio::task::spawn_blocking(move || bm25_rerank_candidates(rows, &query, limit as usize))
            .await
            .ok()
            .and_then(Result::ok);
    Ok(match reranked {
        Some(reranked) if !reranked.is_empty() => reranked,
        _ => fallback,
    })
}

async fn recency_ranked_ids(
    pool: &PgPool,
    company_id: Uuid,
    options: &HybridSearchOptions,
    limit: i64,
) -> Result<Vec<Uuid>, sqlx::Error> {
    let rows: Vec<(Uuid,)> = sqlx::query_as(
        r#"SELECT id FROM company_memory_entries
           WHERE company_id = $1
             AND CASE $2::text
               WHEN 'all' THEN true
               WHEN 'shared' THEN scope = 'shared'
               WHEN 'agent' THEN scope = 'agent' AND company_agent_id = $3
               WHEN 'project' THEN scope = 'project'
                    AND project_id = ANY(company_project_ancestry($1, $3))
               ELSE false
             END
             AND ($4::bool = false OR is_latest = true)
             AND ($5::text IS NULL OR entity_type = $5)
             AND ($6::text IS NULL OR entity_id = $6)
             AND ($7::text IS NULL OR context_key = $7)
             AND ($8::text IS NULL OR artifact_type = $8)
             AND ($9::timestamptz IS NULL OR valid_from IS NULL OR valid_from <= $9)
             AND ($9::timestamptz IS NULL OR valid_to IS NULL OR valid_to >= $9)
             AND ($10::timestamptz IS NULL OR document_date >= $10)
             AND ($11::timestamptz IS NULL OR document_date <= $11)
             AND ($12::timestamptz IS NULL OR event_date >= $12)
             AND ($13::timestamptz IS NULL OR event_date <= $13)
           ORDER BY updated_at DESC
           LIMIT $14"#,
    )
    .bind(company_id)
    .bind(&options.mode_key)
    .bind(options.scope_target)
    .bind(options.latest_only)
    .bind(options.entity_type.as_deref())
    .bind(options.entity_id.as_deref())
    .bind(options.context_key.as_deref())
    .bind(options.artifact_type.as_deref())
    .bind(options.effective_valid_at())
    .bind(options.document_date_from)
    .bind(options.document_date_to)
    .bind(options.event_date_from)
    .bind(options.event_date_to)
    .bind(limit)
    .fetch_all(pool)
    .await?;
    Ok(rows.into_iter().map(|r| r.0).collect())
}

async fn temporal_ranked_ids(
    pool: &PgPool,
    company_id: Uuid,
    options: &HybridSearchOptions,
    limit: i64,
) -> Result<Vec<Uuid>, sqlx::Error> {
    let anchor = options
        .valid_at
        .or(options.event_date_to)
        .or(options.event_date_from)
        .or(options.document_date_to)
        .or(options.document_date_from)
        .unwrap_or_else(Utc::now);
    let rows: Vec<(Uuid,)> = sqlx::query_as(
        r#"SELECT id
           FROM company_memory_entries
           WHERE company_id = $1
             AND CASE $2::text
               WHEN 'all' THEN true
               WHEN 'shared' THEN scope = 'shared'
               WHEN 'agent' THEN scope = 'agent' AND company_agent_id = $3
               WHEN 'project' THEN scope = 'project'
                    AND project_id = ANY(company_project_ancestry($1, $3))
               ELSE false
             END
             AND ($4::bool = false OR is_latest = true)
             AND ($5::text IS NULL OR entity_type = $5)
             AND ($6::text IS NULL OR entity_id = $6)
             AND ($7::text IS NULL OR context_key = $7)
             AND ($8::text IS NULL OR artifact_type = $8)
             AND ($9::timestamptz IS NULL OR valid_from IS NULL OR valid_from <= $9)
             AND ($9::timestamptz IS NULL OR valid_to IS NULL OR valid_to >= $9)
             AND ($10::timestamptz IS NULL OR document_date >= $10)
             AND ($11::timestamptz IS NULL OR document_date <= $11)
             AND ($12::timestamptz IS NULL OR event_date >= $12)
             AND ($13::timestamptz IS NULL OR event_date <= $13)
           ORDER BY ABS(EXTRACT(EPOCH FROM (COALESCE(event_date, document_date, updated_at) - $14::timestamptz))) ASC,
                    updated_at DESC
           LIMIT $15"#,
    )
    .bind(company_id)
    .bind(&options.mode_key)
    .bind(options.scope_target)
    .bind(options.latest_only)
    .bind(options.entity_type.as_deref())
    .bind(options.entity_id.as_deref())
    .bind(options.context_key.as_deref())
    .bind(options.artifact_type.as_deref())
    .bind(options.effective_valid_at())
    .bind(options.document_date_from)
    .bind(options.document_date_to)
    .bind(options.event_date_from)
    .bind(options.event_date_to)
    .bind(anchor)
    .bind(limit)
    .fetch_all(pool)
    .await?;
    Ok(rows.into_iter().map(|r| r.0).collect())
}

async fn vector_scored_ids(
    pool: &PgPool,
    company_id: Uuid,
    query_emb: &[f32],
    options: &HybridSearchOptions,
    limit: usize,
) -> Result<Vec<ScoredCandidate>, sqlx::Error> {
    let rows: Vec<(Uuid, f64)> = sqlx::query_as(
        r#"SELECT c.memory_id,
                  GREATEST(0.0, 1.0 - MIN(c.embedding_vec <=> $14::vector))::float8 AS raw_score
           FROM memory_chunks c
           JOIN company_memory_entries e
             ON e.id = c.memory_id AND e.company_id = c.company_id
           WHERE c.company_id = $1
             AND c.embedding_vec IS NOT NULL
             AND c.embedding_space = $16
             AND c.embedding_surface = 'full'
             AND c.embedding_source_digest = company_memory_chunk_embedding_digest(c.text,c.summary_l0,c.summary_l1)
             AND CASE $2::text
               WHEN 'all' THEN true
               WHEN 'shared' THEN e.scope = 'shared'
               WHEN 'agent' THEN e.scope = 'agent' AND e.company_agent_id = $3
               WHEN 'project' THEN e.scope = 'project'
                    AND e.project_id = ANY(company_project_ancestry($1, $3))
               ELSE false
             END
             AND ($4::bool = false OR e.is_latest = true)
             AND ($5::text IS NULL OR COALESCE(c.entity_type, e.entity_type) = $5)
             AND ($6::text IS NULL OR COALESCE(c.entity_id, e.entity_id) = $6)
             AND ($7::text IS NULL OR COALESCE(c.context_key, e.context_key) = $7)
             AND ($8::text IS NULL OR COALESCE(c.artifact_type, e.artifact_type) = $8)
             AND ($9::timestamptz IS NULL OR COALESCE(c.valid_from, e.valid_from) IS NULL OR COALESCE(c.valid_from, e.valid_from) <= $9)
             AND ($9::timestamptz IS NULL OR COALESCE(c.valid_to, e.valid_to) IS NULL OR COALESCE(c.valid_to, e.valid_to) >= $9)
             AND ($10::timestamptz IS NULL OR COALESCE(c.document_date, e.document_date) >= $10)
             AND ($11::timestamptz IS NULL OR COALESCE(c.document_date, e.document_date) <= $11)
             AND ($12::timestamptz IS NULL OR COALESCE(c.event_date, e.event_date) >= $12)
             AND ($13::timestamptz IS NULL OR COALESCE(c.event_date, e.event_date) <= $13)
           GROUP BY c.memory_id
           ORDER BY raw_score DESC
           LIMIT $15"#,
    )
    .bind(company_id)
    .bind(&options.mode_key)
    .bind(options.scope_target)
    .bind(options.latest_only)
    .bind(options.entity_type.as_deref())
    .bind(options.entity_id.as_deref())
    .bind(options.context_key.as_deref())
    .bind(options.artifact_type.as_deref())
    .bind(options.effective_valid_at())
    .bind(options.document_date_from)
    .bind(options.document_date_to)
    .bind(options.event_date_from)
    .bind(options.event_date_to)
    .bind(vector_literal(query_emb))
    .bind(limit as i64)
    .bind(current_embedding_space())
    .fetch_all(pool)
    .await?;
    Ok(rows
        .into_iter()
        .map(|(id, score)| ScoredCandidate { id, score })
        .collect())
}

/// Entry-level vector (embeds title + L0/L1 by default) for summary-surface retrieval.
async fn entry_vector_scored_ids(
    pool: &PgPool,
    company_id: Uuid,
    query_emb: &[f32],
    options: &HybridSearchOptions,
    limit: usize,
) -> Result<Vec<ScoredCandidate>, sqlx::Error> {
    let rows: Vec<(Uuid, f64)> = sqlx::query_as(
        r#"SELECT id,
                  GREATEST(0.0, 1.0 - (embedding_vec <=> $14::vector))::float8 AS raw_score
           FROM company_memory_entries
           WHERE company_id = $1
             AND embedding_vec IS NOT NULL
             AND embedding_space = $16
             AND embedding_surface = 'l0_l1'
             AND embedding_source_digest = company_memory_entry_embedding_digest(title,body,summary_l0,summary_l1)
             AND CASE $2::text
               WHEN 'all' THEN true
               WHEN 'shared' THEN scope = 'shared'
               WHEN 'agent' THEN scope = 'agent' AND company_agent_id = $3
               WHEN 'project' THEN scope = 'project'
                    AND project_id = ANY(company_project_ancestry($1, $3))
               ELSE false
             END
             AND ($4::bool = false OR is_latest = true)
             AND ($5::text IS NULL OR entity_type = $5)
             AND ($6::text IS NULL OR entity_id = $6)
             AND ($7::text IS NULL OR context_key = $7)
             AND ($8::text IS NULL OR artifact_type = $8)
             AND ($9::timestamptz IS NULL OR valid_from IS NULL OR valid_from <= $9)
             AND ($9::timestamptz IS NULL OR valid_to IS NULL OR valid_to >= $9)
             AND ($10::timestamptz IS NULL OR document_date >= $10)
             AND ($11::timestamptz IS NULL OR document_date <= $11)
             AND ($12::timestamptz IS NULL OR event_date >= $12)
             AND ($13::timestamptz IS NULL OR event_date <= $13)
           ORDER BY raw_score DESC
           LIMIT $15"#,
    )
    .bind(company_id)
    .bind(&options.mode_key)
    .bind(options.scope_target)
    .bind(options.latest_only)
    .bind(options.entity_type.as_deref())
    .bind(options.entity_id.as_deref())
    .bind(options.context_key.as_deref())
    .bind(options.artifact_type.as_deref())
    .bind(options.effective_valid_at())
    .bind(options.document_date_from)
    .bind(options.document_date_to)
    .bind(options.event_date_from)
    .bind(options.event_date_to)
    .bind(vector_literal(query_emb))
    .bind(limit as i64)
    .bind(current_embedding_space())
    .fetch_all(pool)
    .await?;
    Ok(rows
        .into_iter()
        .map(|(id, score)| ScoredCandidate { id, score })
        .collect())
}

async fn ppr_ranked_ids(
    pool: &PgPool,
    company_id: Uuid,
    seeds: &[ScoredCandidate],
    options: &HybridSearchOptions,
    max_iterations: usize,
    max_results: usize,
) -> Result<Vec<Uuid>, sqlx::Error> {
    if seeds.is_empty() || max_iterations == 0 || max_results == 0 {
        return Ok(vec![]);
    }
    let node_limit = std::env::var("HSM_MEMORY_PPR_NODE_LIMIT")
        .ok()
        .and_then(|value| value.parse::<i64>().ok())
        .unwrap_or(2_000)
        .clamp(1, 10_000);
    // Seeds must always be present in the graph node set: personalized_pagerank silently
    // drops any seed that is not a known node, and in tenants with more than `node_limit`
    // memories an unconditional `ORDER BY id LIMIT` cut would otherwise exclude the very
    // seeds the walk is supposed to start from. Reserve the seed ids up front and only
    // spend the remaining budget on the UUID-order filler.
    let seed_ids: Vec<Uuid> = {
        let mut ids: Vec<Uuid> = seeds.iter().map(|seed| seed.id).collect();
        ids.sort_unstable();
        ids.dedup();
        ids
    };
    let filler_limit = node_limit.saturating_sub(seed_ids.len() as i64).max(0);
    let mut node_ids: Vec<Uuid> = seed_ids.clone();
    if filler_limit > 0 {
        let filler_rows: Vec<(Uuid,)> = sqlx::query_as(
            r#"SELECT id
           FROM company_memory_entries
           WHERE company_id = $1
             AND CASE $2::text
               WHEN 'all' THEN true
               WHEN 'shared' THEN scope = 'shared'
               WHEN 'agent' THEN scope = 'agent' AND company_agent_id = $3
               WHEN 'project' THEN scope = 'project'
                    AND project_id = ANY(company_project_ancestry($1, $3))
               ELSE false
             END
             AND ($4::bool = false OR is_latest = true)
             AND ($5::text IS NULL OR entity_type = $5)
             AND ($6::text IS NULL OR entity_id = $6)
             AND ($7::text IS NULL OR context_key = $7)
             AND ($8::text IS NULL OR artifact_type = $8)
             AND ($9::timestamptz IS NULL OR valid_from IS NULL OR valid_from <= $9)
             AND ($9::timestamptz IS NULL OR valid_to IS NULL OR valid_to >= $9)
             AND ($10::timestamptz IS NULL OR document_date >= $10)
             AND ($11::timestamptz IS NULL OR document_date <= $11)
             AND ($12::timestamptz IS NULL OR event_date >= $12)
             AND ($13::timestamptz IS NULL OR event_date <= $13)
             AND NOT (id = ANY($15::uuid[]))
           ORDER BY id
           LIMIT $14"#,
        )
        .bind(company_id)
        .bind(&options.mode_key)
        .bind(options.scope_target)
        .bind(options.latest_only)
        .bind(options.entity_type.as_deref())
        .bind(options.entity_id.as_deref())
        .bind(options.context_key.as_deref())
        .bind(options.artifact_type.as_deref())
        .bind(options.effective_valid_at())
        .bind(options.document_date_from)
        .bind(options.document_date_to)
        .bind(options.event_date_from)
        .bind(options.event_date_to)
        .bind(filler_limit)
        .bind(&seed_ids)
        .fetch_all(pool)
        .await?;
        node_ids.extend(filler_rows.into_iter().map(|row| row.0));
    }
    if node_ids.is_empty() {
        return Ok(vec![]);
    }
    let edge_limit = std::env::var("HSM_MEMORY_PPR_EDGE_LIMIT")
        .ok()
        .and_then(|value| value.parse::<i64>().ok())
        .unwrap_or(8_000)
        .clamp(1, 50_000);
    let edge_rows: Vec<(Uuid, Uuid, String, f32)> = sqlx::query_as(
        r#"SELECT from_memory_id, to_memory_id, relation_type, confidence
           FROM memory_edges
           WHERE company_id = $1
             AND from_memory_id = ANY($2::uuid[])
             AND to_memory_id = ANY($2::uuid[])
           ORDER BY from_memory_id, to_memory_id, relation_type
           LIMIT $3"#,
    )
    .bind(company_id)
    .bind(&node_ids)
    .bind(edge_limit)
    .fetch_all(pool)
    .await?;

    let graph = TenantGraph::new(
        company_id.to_string(),
        node_ids
            .iter()
            .map(|id| PprNode::new(id.to_string()))
            .collect(),
        edge_rows
            .into_iter()
            .map(|(from, to, relation, confidence)| {
                PprEdge::new(from.to_string(), to.to_string(), relation)
                    .with_weight(confidence as f64)
                    .bidirectional()
            })
            .collect(),
    );
    let seeds: Vec<PprSeed> = seeds
        .iter()
        .enumerate()
        .map(|(rank, seed)| {
            let rank_fallback = 1.0 - rank as f64 / seeds.len().max(1) as f64;
            PprSeed::new(
                seed.id.to_string(),
                seed.score.max(rank_fallback).max(0.000_001),
            )
        })
        .collect();
    let mut relation_weights = BTreeMap::new();
    for (relation, weight) in [
        ("supports", 1.0),
        ("supersedes", 0.95),
        ("extends", 0.9),
        ("derives", 0.85),
        ("updates", 0.8),
        ("related", 0.65),
        ("contradicts", 0.55),
    ] {
        relation_weights.insert(RelationType::new(relation), weight);
    }
    let config = PprConfig {
        max_iterations: max_iterations.clamp(1, 100),
        max_results: max_results.clamp(1, 500),
        relation_weights,
        ..PprConfig::default()
    };
    let result = personalized_pagerank(&graph, &seeds, &config)
        .map_err(|error| sqlx::Error::Protocol(format!("memory PPR policy failed: {error}")))?;
    Ok(result
        .ranked
        .into_iter()
        .filter_map(|hit| Uuid::parse_str(&hit.node_id.0).ok())
        .collect())
}

async fn lazy_community_ranked_ids(
    pool: &PgPool,
    company_id: Uuid,
    query: &str,
    options: &HybridSearchOptions,
    max_communities: usize,
    max_results: usize,
) -> Result<Vec<Uuid>, sqlx::Error> {
    if max_communities == 0 || max_results == 0 {
        return Ok(vec![]);
    }
    let budgets = CommunityBudgets {
        max_nodes: 2_000,
        max_edges: 8_000,
        max_communities: max_communities.clamp(1, 128),
        max_members_per_community: 64,
        max_summary_chars: 12_000,
        max_citations_per_summary: 64,
        minimum_merge_affinity: 0.35,
    };
    let node_rows: Vec<(Uuid, String, bool)> = sqlx::query_as(
        r#"SELECT id,
                  md5(id::text || '|' || updated_at::text || '|' || title || '|' || COALESCE(summary_l1, '') || '|' || body),
                  is_latest
           FROM company_memory_entries
           WHERE company_id = $1 AND is_latest = true
             AND (valid_from IS NULL OR valid_from <= COALESCE($10::timestamptz, NOW()))
             AND (valid_to IS NULL OR valid_to >= COALESCE($10::timestamptz, NOW()))
             AND CASE $2::text
               WHEN 'all' THEN true
               WHEN 'shared' THEN scope = 'shared'
               WHEN 'agent' THEN scope = 'agent' AND company_agent_id = $3
               WHEN 'project' THEN scope = 'project'
                    AND project_id = ANY(company_project_ancestry($1, $3))
               ELSE false
             END
             AND ($4::text IS NULL OR entity_type = $4)
             AND ($5::text IS NULL OR entity_id = $5)
             AND ($6::text IS NULL OR context_key = $6)
             AND ($7::text IS NULL OR artifact_type = $7)
           ORDER BY
             CASE WHEN to_tsvector(
                 'english', coalesce(title, '') || ' ' || coalesce(summary_l1, '') || ' ' || coalesce(body, '')
             ) @@ plainto_tsquery('english', trim($8::text)) THEN 0 ELSE 1 END,
             updated_at DESC, id
           LIMIT $9"#,
    )
    .bind(company_id)
    .bind(&options.mode_key)
    .bind(options.scope_target)
    .bind(options.entity_type.as_deref())
    .bind(options.entity_id.as_deref())
    .bind(options.context_key.as_deref())
    .bind(options.artifact_type.as_deref())
    .bind(query)
    .bind(budgets.max_nodes as i64)
    .bind(options.effective_valid_at())
    .fetch_all(pool)
    .await?;
    if node_rows.is_empty() {
        return Ok(vec![]);
    }
    let node_ids: Vec<Uuid> = node_rows.iter().map(|row| row.0).collect();
    let edge_rows: Vec<(Uuid, Uuid, String, f32, String)> = sqlx::query_as(
        r#"SELECT from_memory_id, to_memory_id, relation_type, confidence,
                  md5(id::text || '|' || relation_type || '|' || confidence::text || '|' || created_at::text)
           FROM memory_edges
           WHERE company_id = $1
             AND from_memory_id = ANY($2::uuid[])
             AND to_memory_id = ANY($2::uuid[])
           ORDER BY from_memory_id, to_memory_id, relation_type LIMIT $3"#,
    )
    .bind(company_id)
    .bind(&node_ids)
    .bind(budgets.max_edges as i64)
    .fetch_all(pool)
    .await?;
    let nodes: Vec<CommunityNodeInput> = node_rows
        .into_iter()
        .map(
            |(memory_id, source_version, is_latest)| CommunityNodeInput {
                company_id,
                memory_id,
                source_version,
                is_latest,
            },
        )
        .collect();
    let edges: Vec<CommunityEdgeInput> = edge_rows
        .into_iter()
        .map(
            |(from_memory_id, to_memory_id, relation_type, confidence, source_version)| {
                CommunityEdgeInput {
                    company_id,
                    from_memory_id,
                    to_memory_id,
                    relation_type,
                    weight: confidence as f64,
                    source_version,
                }
            },
        )
        .collect();
    let plan = synthesize_memory_communities(company_id, &nodes, &edges, &budgets)
        .map_err(|error| sqlx::Error::Protocol(format!("community synthesis failed: {error}")))?;
    let query_tokens: Vec<String> = query
        .split(|character: char| !character.is_ascii_alphanumeric())
        .filter(|token| token.len() > 2)
        .map(str::to_ascii_lowercase)
        .collect();
    let mut ranked_communities: Vec<(usize, String, Vec<Uuid>)> = Vec::new();
    for community in plan.communities.iter().take(max_communities) {
        let current: Option<(String, Vec<Uuid>)> = sqlx::query_as(
            r#"SELECT summary_text, member_ids FROM memory_community_summaries
               WHERE company_id = $1 AND community_id = $2
                 AND policy_version = $3 AND graph_version = $4 AND source_version = $5
               LIMIT 1"#,
        )
        .bind(company_id)
        .bind(&community.community_id)
        .bind(COMMUNITY_POLICY_VERSION)
        .bind(&community.graph_version)
        .bind(&community.source_version)
        .fetch_optional(pool)
        .await?;
        let (summary_text, member_ids) = if let Some(current) = current {
            current
        } else {
            let member_ids = community.member_ids();
            let rows: Vec<(Uuid, String, String)> = sqlx::query_as(
                r#"SELECT id, title,
                          COALESCE(NULLIF(summary_l1, ''), NULLIF(summary_l0, ''), LEFT(body, 320))
                   FROM company_memory_entries
                   WHERE company_id = $1 AND id = ANY($2::uuid[])"#,
            )
            .bind(company_id)
            .bind(&member_ids)
            .fetch_all(pool)
            .await?;
            let row_map: HashMap<Uuid, (String, String)> = rows
                .into_iter()
                .map(|(id, title, summary)| (id, (title, summary)))
                .collect();
            let mut summary_text = String::new();
            for member in &community.member_sources {
                if let Some((title, summary)) = row_map.get(&member.memory_id) {
                    // Redact before this is written to memory_community_summaries: that
                    // table is append-only (its trigger only allows deleting a row once
                    // a newer version exists), so an unredacted excerpt would outlive
                    // erasure or redaction of the source memory. The BM25 lexical-text
                    // path (bm25_document_text) redacts the same fields.
                    let title = redact_secret_text(title);
                    let excerpt: String = redact_secret_text(summary).chars().take(320).collect();
                    summary_text.push_str(&format!(
                        "[memory:{}] {}: {}\n",
                        member.memory_id, title, excerpt
                    ));
                }
            }
            summary_text = summary_text
                .chars()
                .take(budgets.max_summary_chars)
                .collect();
            let artifact = CommunitySummaryArtifact {
                schema_version: COMMUNITY_SUMMARY_SCHEMA_VERSION,
                policy_version: COMMUNITY_POLICY_VERSION.to_string(),
                company_id,
                community_id: community.community_id.clone(),
                graph_version: community.graph_version.clone(),
                source_version: community.source_version.clone(),
                member_ids: member_ids.clone(),
                summary_text: summary_text.clone(),
                citations: community
                    .member_sources
                    .iter()
                    .map(|member| CommunitySummaryCitation {
                        memory_id: member.memory_id,
                        source_version: member.source_version.clone(),
                    })
                    .collect(),
            };
            validate_community_summary(&artifact, community, &budgets).map_err(|error| {
                sqlx::Error::Protocol(format!("community summary validation failed: {error}"))
            })?;
            let citations = serde_json::to_value(&artifact.citations).map_err(|error| {
                sqlx::Error::Protocol(format!("community citation serialization failed: {error}"))
            })?;
            sqlx::query(
                r#"INSERT INTO memory_community_summaries (
                       company_id, community_id, policy_version, graph_version, source_version,
                       summary_text, member_ids, citations)
                   VALUES ($1,$2,$3,$4,$5,$6,$7,$8)
                   ON CONFLICT (company_id, community_id, policy_version, graph_version, source_version)
                   DO NOTHING"#,
            )
            .bind(company_id)
            .bind(&artifact.community_id)
            .bind(&artifact.policy_version)
            .bind(&artifact.graph_version)
            .bind(&artifact.source_version)
            .bind(&artifact.summary_text)
            .bind(&artifact.member_ids)
            .bind(citations)
            .execute(pool)
            .await?;
            // Bounded retention: every member edit mints a new version, so
            // prune superseded rows beyond the newest few. Best-effort — a
            // prune failure must not fail the search.
            if let Err(error) = sqlx::query(
                r#"DELETE FROM memory_community_summaries
                   WHERE company_id = $1 AND community_id = $2
                     AND id NOT IN (
                         SELECT id FROM memory_community_summaries
                          WHERE company_id = $1 AND community_id = $2
                          ORDER BY created_at DESC, id DESC
                          LIMIT 4)"#,
            )
            .bind(company_id)
            .bind(&community.community_id)
            .execute(pool)
            .await
            {
                tracing::debug!(
                    target: "hsm.company_memory",
                    ?error,
                    "community summary retention prune failed"
                );
            }
            (summary_text, member_ids)
        };
        // Score against member content only, not the leading "[memory:<uuid>]"
        // citation token that prefixes every line: that literal text contains
        // "memory" and hex fragments of the uuid, both of which would otherwise
        // score unrelated communities against common query tokens. The uuid can
        // never itself contain "] ", so the first "] " on a citation-prefixed line
        // is always exactly the marker's closing bracket.
        let lower: String = summary_text
            .lines()
            .map(|line| line.split_once("] ").map_or(line, |(_, rest)| rest))
            .collect::<Vec<_>>()
            .join(" ")
            .to_ascii_lowercase();
        let score = query_tokens
            .iter()
            .filter(|token| lower.contains(token.as_str()))
            .count();
        ranked_communities.push((score, community.community_id.clone(), member_ids));
    }
    ranked_communities
        .sort_by(|left, right| right.0.cmp(&left.0).then_with(|| left.1.cmp(&right.1)));
    let mut seen = std::collections::HashSet::new();
    let mut ranked = Vec::new();
    for (_, _, member_ids) in ranked_communities {
        for memory_id in member_ids {
            if seen.insert(memory_id) {
                ranked.push(memory_id);
                if ranked.len() >= max_results {
                    return Ok(ranked);
                }
            }
        }
    }
    Ok(ranked)
}

#[derive(Deserialize)]
struct RerankResp {
    scores: Vec<RerankScore>,
}

#[derive(Deserialize)]
struct RerankScore {
    id: Uuid,
    score: f64,
}

async fn optional_http_rerank(
    client: &Client,
    query: &str,
    ids: &[Uuid],
    id_to_text: &HashMap<Uuid, String>,
) -> Option<Vec<Uuid>> {
    let url = std::env::var("HSM_MEMORY_RERANK_URL").ok()?;
    if url.trim().is_empty() || ids.len() < 2 {
        return None;
    }
    let candidates: Vec<Value> = ids
        .iter()
        .filter_map(|id| {
            id_to_text.get(id).map(|t| {
                json!({
                    "id": id,
                    "text": t.chars().take(4000).collect::<String>()
                })
            })
        })
        .collect();
    if candidates.is_empty() {
        return None;
    }
    let body = json!({ "query": query, "candidates": candidates });
    let resp = client
        .post(url.trim())
        .json(&body)
        .timeout(Duration::from_secs(25))
        .send()
        .await
        .ok()?;
    if !resp.status().is_success() {
        return None;
    }
    let r: RerankResp = resp.json().await.ok()?;
    // Only accept scores for ids we actually sent as candidates. The external reranker
    // is not trusted to only echo back known ids: a misbehaving or shared reranker
    // returning an arbitrary uuid would otherwise become a search result, and the
    // caller hydrates by id with no company/scope filter of its own.
    let mut pairs: Vec<(Uuid, f64)> = r
        .scores
        .into_iter()
        .filter(|score| ids.contains(&score.id))
        .map(|s| (s.id, s.score))
        .collect();
    if pairs.is_empty() {
        return None;
    }
    pairs.sort_by(|a, b| b.1.partial_cmp(&a.1).unwrap_or(std::cmp::Ordering::Equal));
    Some(pairs.into_iter().map(|x| x.0).collect())
}

/// Built-in reranker using the local Ollama chat model.
///
/// For each candidate we send a single-turn prompt asking the model to rate
/// relevance as a float between 0.0 and 1.0.  The response is expected to be
/// exactly that number (or a very short string that starts with one).
///
/// Enabled when `HSM_MEMORY_RERANK_BUILTIN=true` **and** no external
/// `HSM_MEMORY_RERANK_URL` is configured.  A candidate that fails scoring is
/// given score 0.0, which sinks it below every candidate that scored
/// successfully (it is not kept at its original rank). If every candidate
/// fails — for example because `HSM_MEMORY_RERANK_MODEL` names an
/// embedding-only model that cannot serve `/api/chat` — this returns `None`
/// so the caller does not report a rerank that did not actually happen.
///
/// The chat model is configurable via `HSM_MEMORY_RERANK_MODEL`. It defaults
/// to the embed model only as a last resort; that default is very likely to
/// be an embedding-only model incapable of serving `/api/chat`, in which case
/// every candidate will fail to score and this function returns `None`.
///
/// We limit candidates to the top 20 to keep latency reasonable.
async fn builtin_ollama_rerank(
    client: &Client,
    query: &str,
    ids: &[Uuid],
    id_to_text: &HashMap<Uuid, String>,
) -> Option<Vec<Uuid>> {
    let base = ollama_base_url();
    let model = std::env::var("HSM_MEMORY_RERANK_MODEL").unwrap_or_else(|_| embed_model());
    let url = format!("{}/api/chat", base.trim_end_matches('/'));

    // Limit to top 20 to keep total latency manageable.
    let take = ids.len().min(20);
    let slice = &ids[..take];

    let mut scored: Vec<(Uuid, f64)> = Vec::with_capacity(take);
    let mut any_scored = false;

    for id in slice {
        let text = match id_to_text.get(id) {
            Some(t) => t.chars().take(2000).collect::<String>(),
            None => {
                scored.push((*id, 0.0));
                continue;
            }
        };

        let prompt = format!(
            "Rate how relevant the following text is to the query on a scale from 0.0 to 1.0.\n\
             Output ONLY a single decimal number, nothing else.\n\n\
             Query: {query}\n\nText: {text}"
        );

        let body = serde_json::json!({
            "model": model,
            "stream": false,
            "messages": [{ "role": "user", "content": prompt }]
        });

        let score = match client
            .post(&url)
            .json(&body)
            .timeout(Duration::from_secs(20))
            .send()
            .await
        {
            Ok(resp) if resp.status().is_success() => {
                let v: Value = resp.json().await.unwrap_or(Value::Null);
                let parsed = v
                    .pointer("/message/content")
                    .and_then(|c| c.as_str())
                    .map(str::trim)
                    .and_then(|raw| raw.split_whitespace().next())
                    .and_then(|value| value.parse::<f64>().ok())
                    .filter(|value| value.is_finite());
                match parsed {
                    Some(score) => {
                        any_scored = true;
                        score.clamp(0.0, 1.0)
                    }
                    None => 0.0,
                }
            }
            _ => 0.0,
        };

        scored.push((*id, score));
    }

    // Append any ids beyond our take limit at score 0 (preserve relative order).
    for id in ids.iter().skip(take) {
        scored.push((*id, 0.0));
    }

    if !any_scored {
        // Every candidate failed to score (HTTP failure, or a chat-incapable model
        // such as the embedding-model fallback for HSM_MEMORY_RERANK_MODEL). Report
        // that no reranking happened instead of silently returning the input order
        // relabeled as reranked.
        return None;
    }

    scored.sort_by(|a, b| b.1.partial_cmp(&a.1).unwrap_or(std::cmp::Ordering::Equal));
    let result: Vec<Uuid> = scored.into_iter().map(|x| x.0).collect();
    if result.is_empty() {
        None
    } else {
        Some(result)
    }
}

pub struct HybridMeta {
    pub mode: &'static str,
    pub channels: Vec<String>,
    pub reranked: bool,
    pub expansion_terms: usize,
    pub retrieval_path: String,
    pub retrieval_surface: String,
    pub route_plan: AdaptiveRetrievalPlan,
    pub fusion_strategy: &'static str,
    pub candidate_counts: HashMap<String, usize>,
    pub dense_source: &'static str,
    pub dense_dimensions: Option<usize>,
}

async fn fetch_supporting_chunks(
    pool: &PgPool,
    company_id: Uuid,
    memory_id: Uuid,
) -> Result<Vec<SupportingChunk>, sqlx::Error> {
    let rows: Vec<(Uuid, i32, String, String, Option<String>)> = sqlx::query_as(
        r#"SELECT c.id, c.chunk_index, COALESCE(c.redacted_text, c.text), c.modality, a.source_uri
           FROM memory_chunks c
           LEFT JOIN memory_artifacts a
                ON a.id = c.artifact_id AND a.company_id = c.company_id
           WHERE c.company_id = $1 AND c.memory_id = $2
           ORDER BY c.chunk_index
           LIMIT 3"#,
    )
    .bind(company_id)
    .bind(memory_id)
    .fetch_all(pool)
    .await?;
    Ok(rows
        .into_iter()
        .map(
            |(chunk_id, chunk_index, text, modality, source_label)| SupportingChunk {
                chunk_id,
                chunk_index,
                text: text.chars().take(320).collect(),
                modality,
                source_label,
            },
        )
        .collect())
}

async fn fetch_lineage_summary(
    pool: &PgPool,
    company_id: Uuid,
    memory_id: Uuid,
) -> Result<Option<String>, sqlx::Error> {
    let row: Option<(i32, bool, Option<Uuid>)> = sqlx::query_as(
        r#"SELECT version, is_latest, supersedes_memory_id
           FROM company_memory_entries
           WHERE company_id = $1 AND id = $2"#,
    )
    .bind(company_id)
    .bind(memory_id)
    .fetch_optional(pool)
    .await?;
    Ok(row.map(|(version, is_latest, supersedes)| {
        if supersedes.is_some() {
            format!("v{version}{}", if is_latest { " (latest)" } else { "" })
        } else if is_latest {
            "v1 (latest)".to_string()
        } else {
            format!("v{version}")
        }
    }))
}

/// Single FTS channel on summary surface — low latency for simple queries.
async fn fast_path_search(
    pool: &PgPool,
    company_id: Uuid,
    q_search: &str,
    options: &HybridSearchOptions,
    limit: i64,
    route_plan: AdaptiveRetrievalPlan,
) -> Result<(Vec<ScoredCandidate>, HybridMeta), sqlx::Error> {
    let like_pat = if q_search.is_empty() {
        "%".to_string()
    } else {
        format!("%{}%", q_search.replace('%', "\\%").replace('_', "\\_"))
    };
    let fts_ids = fts_scored_ids(pool, company_id, q_search, options, &like_pat, limit).await?;
    let meta = HybridMeta {
        mode: "fast",
        channels: if fts_ids.is_empty() {
            vec![]
        } else {
            vec!["fts".to_string()]
        },
        reranked: false,
        expansion_terms: 1,
        retrieval_path: route_plan.primary_intent.as_str().to_string(),
        retrieval_surface: options.surface.as_str().to_string(),
        route_plan,
        fusion_strategy: "lexical_raw_score",
        candidate_counts: HashMap::from([("lexical".to_string(), fts_ids.len())]),
        dense_source: "disabled",
        dense_dimensions: None,
    };
    Ok((fts_ids, meta))
}

pub async fn hybrid_search_memory_debug(
    pool: &PgPool,
    company_id: Uuid,
    q_search: &str,
    options: &HybridSearchOptions,
) -> Result<(Vec<HybridMatch>, HybridMeta), sqlx::Error> {
    // list_memory caps its query at 512 chars but other callers reach this
    // seam uncapped, and an unbounded string surfaces as a tsquery 500.
    let bounded_query: String;
    let q_search = if q_search.chars().count() > 512 {
        bounded_query = q_search.chars().take(512).collect();
        bounded_query.as_str()
    } else {
        q_search
    };
    let route_plan = options.adaptive_plan(q_search);
    let mut routed_options = options.clone();
    // Only force the route plan's surface when the classified intent actually requires
    // it: GlobalSynthesis reads community-level summary_l1/summary_l0 text, so it must
    // run on L0L1 regardless of what was requested. build_adaptive_retrieval_plan maps
    // every other intent to `Full`, and unconditionally applying that here used to
    // silently discard a caller's `?surface=` request for every non-GlobalSynthesis
    // query, while the company_memory FTS fallback kept honoring it — the two paths
    // disagreed on the same parameter. Only overriding for the one intent where a
    // different surface is load-bearing keeps both paths honoring the caller otherwise.
    if route_plan.primary_intent == RetrievalIntent::GlobalSynthesis {
        routed_options.surface = route_plan.retrieval_surface;
    }
    let options = &routed_options;
    let route_candidate_limit = route_plan
        .budgets
        .lexical_candidates
        .max(route_plan.budgets.dense_candidates)
        .max(route_plan.budgets.temporal_candidates)
        .max(options.limit.max(1));
    let rrf_out: usize = std::env::var("HSM_MEMORY_HYBRID_LIMIT")
        .ok()
        .and_then(|s| s.parse().ok())
        .unwrap_or(route_candidate_limit);
    let limit_fts: i64 = std::env::var("HSM_MEMORY_HYBRID_FTS_K")
        .ok()
        .and_then(|s| s.parse().ok())
        .unwrap_or(200)
        .min(rrf_out as i64);

    if route_plan.primary_intent == RetrievalIntent::ExactFactual {
        let (fused, meta) =
            fast_path_search(pool, company_id, q_search, options, limit_fts, route_plan).await?;
        let latest_only = options.latest_only;
        let mut matches = Vec::new();
        for candidate in fused.iter().take(options.limit.max(1)) {
            let supporting_chunks = if options.hydrate_evidence {
                fetch_supporting_chunks(pool, company_id, candidate.id).await?
            } else {
                vec![]
            };
            let lineage_summary = if options.hydrate_evidence {
                fetch_lineage_summary(pool, company_id, candidate.id).await?
            } else {
                None
            };
            matches.push(HybridMatch {
                id: candidate.id,
                fused_score: candidate.score,
                channel_scores: HashMap::from([("lexical".to_string(), candidate.score)]),
                matched_via: vec!["fts".to_string()],
                supporting_chunks,
                lineage_summary,
                latest_version_only: latest_only,
            });
        }
        return Ok((matches, meta));
    }

    let client = Client::new();
    let client_embed = client.clone();
    let q_owned = q_search.to_string();
    let query_embedding = options.query_embedding.clone();
    let limit_vec: usize = std::env::var("HSM_MEMORY_HYBRID_VEC_K")
        .ok()
        .and_then(|s| s.parse().ok())
        .unwrap_or(200);
    let limit_rec: i64 = std::env::var("HSM_MEMORY_HYBRID_RECENCY_K")
        .ok()
        .and_then(|s| s.parse().ok())
        .unwrap_or(200);

    let w_rec: f64 = std::env::var("HSM_MEMORY_RRF_WEIGHT_RECENCY")
        .ok()
        .and_then(|s| s.parse().ok())
        .unwrap_or(0.45);

    let w_graph: f64 = std::env::var("HSM_MEMORY_RRF_WEIGHT_GRAPH")
        .ok()
        .and_then(|s| s.parse().ok())
        .unwrap_or(0.8);
    let w_temporal: f64 = std::env::var("HSM_MEMORY_RRF_WEIGHT_TEMPORAL")
        .ok()
        .and_then(|s| s.parse().ok())
        .unwrap_or(0.65);

    let expansion_terms = query_expansion_terms(&client, q_search).await;
    let exp_n = expansion_terms.len();

    let pool_a = pool.clone();
    let pool_b = pool.clone();
    let terms = expansion_terms.clone();
    let opts_fts = options.clone();
    let opts_rec = options.clone();
    let opts_temporal = options.clone();
    let dense_enabled = route_plan.channel_enabled(RetrievalChannel::Dense);
    let recency_enabled = route_plan.channel_enabled(RetrievalChannel::Recency);
    let temporal_enabled = route_plan.channel_enabled(RetrievalChannel::Temporal);

    let fts_parallel = async move {
        let mut channels: Vec<Vec<ScoredCandidate>> = Vec::new();
        for term in terms {
            let like = if term.is_empty() {
                "%".to_string()
            } else {
                format!(
                    "%{}%",
                    term.replace('\\', "\\\\")
                        .replace('%', "\\%")
                        .replace('_', "\\_")
                )
            };
            let ids =
                fts_scored_ids(&pool_a, company_id, &term, &opts_fts, &like, limit_fts).await?;
            if !ids.is_empty() {
                channels.push(ids);
            }
        }
        Ok::<_, sqlx::Error>(channels)
    };

    let embed_parallel = async move {
        if !dense_enabled || !env_bool("HSM_MEMORY_EMBED_ENABLED", true) {
            return None;
        }
        if let Some(embedding) = query_embedding {
            return Some(normalize_embed_dims(embedding));
        }
        ollama_embed_text(&client_embed, &q_owned).await.ok()
    };

    let rec_parallel = async move {
        if recency_enabled {
            recency_ranked_ids(&pool_b, company_id, &opts_rec, limit_rec).await
        } else {
            Ok(vec![])
        }
    };
    let temporal_parallel = async move {
        if temporal_enabled {
            temporal_ranked_ids(pool, company_id, &opts_temporal, limit_rec).await
        } else {
            Ok(vec![])
        }
    };

    let (fts_channels_result, embed_res, rec_res, temporal_res) = tokio::join!(
        fts_parallel,
        embed_parallel,
        rec_parallel,
        temporal_parallel
    );

    let fts_scored_channels: Vec<Vec<ScoredCandidate>> = fts_channels_result.unwrap_or_else(|e| {
        // This is the primary lexical channel, not a secondary enrichment signal like
        // recency/temporal below: losing it silently degrades every search on this
        // request, so operators need a level they actually monitor, not debug.
        tracing::warn!(target: "hsm.company_memory", ?e, "primary lexical (fts) channel failed; continuing with degraded results");
        vec![]
    });
    let recency_ids: Vec<Uuid> = rec_res.unwrap_or_else(|e| {
        tracing::debug!(target: "hsm.company_memory", ?e, "recency channel failed");
        vec![]
    });
    let temporal_ids: Vec<Uuid> = temporal_res.unwrap_or_else(|e| {
        tracing::debug!(target: "hsm.company_memory", ?e, "temporal channel failed");
        vec![]
    });

    let full_precision_dimensions = options
        .query_embedding
        .as_ref()
        .filter(|embedding| embedding.len() > embed_dim_target())
        .map(Vec::len);
    let full_precision_vec = if let Some(embedding) = options
        .query_embedding
        .as_ref()
        .filter(|embedding| embedding.len() > embed_dim_target())
    {
        full_corpus_dense_scored_ids(pool, company_id, embedding, options).await?
    } else {
        None
    };
    let full_precision_selected = full_precision_vec.is_some();
    #[cfg(feature = "dylan-eval")]
    let full_precision_vec = if let Some(ids) = &options.dylan_candidates {
        let scored = full_precision_vec.ok_or_else(|| {
            sqlx::Error::Protocol(
                "DYLAN evaluation requires full-precision eligible vectors".into(),
            )
        })?;
        Some(restrict_dylan_candidates(scored, ids)?)
    } else {
        full_precision_vec
    };
    let vec_scored: Vec<ScoredCandidate> = if let Some(scored) = full_precision_vec {
        scored
    } else if let Some(ref emb) = embed_res {
        match options.surface {
            RetrievalSurface::L0L1 => {
                entry_vector_scored_ids(pool, company_id, emb, options, limit_vec).await?
            }
            RetrievalSurface::Full => {
                vector_scored_ids(pool, company_id, emb, options, limit_vec).await?
            }
        }
    } else {
        vec![]
    };
    let dense_source = dense_retrieval_source(
        dense_enabled,
        full_precision_selected,
        embed_res.is_some(),
        options.surface,
    );
    #[cfg(feature = "dylan-eval")]
    let dense_source = if options.dylan_candidates.is_some() {
        "dylan_eval_replay"
    } else {
        dense_source
    };
    let dense_dimensions = if full_precision_selected {
        full_precision_dimensions
    } else {
        embed_res.as_ref().map(Vec::len)
    };
    let community_ids = if route_plan.channel_enabled(RetrievalChannel::CommunitySummaries) {
        // Availability parity with the sibling channels: community synthesis
        // writes summary artifacts on this read path, and a write failure
        // (grant drift, member deleted between the node scan and the insert)
        // must degrade this one channel, not fail the whole search.
        lazy_community_ranked_ids(
            pool,
            company_id,
            q_search,
            options,
            route_plan.budgets.community_summaries,
            rrf_out,
        )
        .await
        .unwrap_or_else(|e| {
            tracing::debug!(target: "hsm.company_memory", ?e, "community channel failed");
            vec![]
        })
    } else {
        vec![]
    };

    // NOTE: this block previously also built a `weights: Vec<f64>` parallel to
    // `channels`/`names`, pushed from w_fts/w_vec/0.8/w_rec/w_temporal, but nothing
    // ever read that vector — actual fusion below uses min_max_fusion_scored with
    // HSM_MEMORY_FUSION_WEIGHT_LEXICAL/_DENSE (and, for the temporal pass,
    // `temporal_weights`, a separate vector). It was deleted as dead code; w_fts and
    // w_vec (and their HSM_MEMORY_RRF_WEIGHT_FTS/_VEC env vars) had no other reader and
    // were deleted with it. w_rec/w_temporal remain live via `temporal_weights` below.
    let mut channels: Vec<Vec<Uuid>> = Vec::new();
    let mut names: Vec<String> = Vec::new();

    for (i, fts) in fts_scored_channels.iter().enumerate() {
        if !fts.is_empty() {
            channels.push(fts.iter().map(|candidate| candidate.id).collect());
            names.push(format!("fts_{}", i));
        }
    }
    if !vec_scored.is_empty() {
        channels.push(vec_scored.iter().map(|candidate| candidate.id).collect());
        names.push("vector".to_string());
    }
    if !community_ids.is_empty() {
        channels.push(community_ids.clone());
        names.push("community_summaries".to_string());
    }
    if !recency_ids.is_empty() {
        channels.push(recency_ids.clone());
        names.push("recency".to_string());
    }
    if !temporal_ids.is_empty() {
        channels.push(temporal_ids.clone());
        names.push("temporal".to_string());
    }

    let lexical_weight: f64 = std::env::var("HSM_MEMORY_FUSION_WEIGHT_LEXICAL")
        .ok()
        .and_then(|value| value.parse().ok())
        .unwrap_or(0.70);
    let dense_weight: f64 = std::env::var("HSM_MEMORY_FUSION_WEIGHT_DENSE")
        .ok()
        .and_then(|value| value.parse().ok())
        .unwrap_or(0.30);
    let semantic_fused = min_max_fusion_scored(
        &fts_scored_channels,
        &vec_scored,
        lexical_weight,
        dense_weight,
        rrf_out,
    );
    let mut fused_scores: HashMap<Uuid, f64> = semantic_fused
        .iter()
        .map(|candidate| (candidate.id, candidate.score))
        .collect();
    let mut fused: Vec<Uuid> = semantic_fused
        .iter()
        .map(|candidate| candidate.id)
        .collect();
    let tie_keys = stable_candidate_tie_keys(pool, company_id, &fused).await?;
    sort_fused_with_stable_ties(&mut fused, &fused_scores, &tie_keys);
    if !community_ids.is_empty() || !recency_ids.is_empty() || !temporal_ids.is_empty() {
        let semantic_channel = fused.clone();
        let mut temporal_channels = vec![semantic_channel];
        let mut temporal_weights = vec![1.0];
        if !community_ids.is_empty() {
            temporal_channels.push(community_ids.clone());
            temporal_weights.push(0.8);
        }
        if !recency_ids.is_empty() {
            temporal_channels.push(recency_ids.clone());
            temporal_weights.push(w_rec);
        }
        if !temporal_ids.is_empty() {
            temporal_channels.push(temporal_ids.clone());
            temporal_weights.push(w_temporal);
        }
        fused = reciprocal_rank_fusion_weighted(&temporal_channels, &temporal_weights, rrf_out);
        for (rank, id) in fused.iter().enumerate() {
            fused_scores.insert(*id, 1.0 - rank as f64 / fused.len().max(1) as f64);
        }
    }

    let graph_seeds: Vec<ScoredCandidate> = fused
        .iter()
        .take(route_plan.budgets.graph_seeds)
        .enumerate()
        .map(|(rank, id)| ScoredCandidate {
            id: *id,
            score: fused_scores
                .get(id)
                .copied()
                .unwrap_or_else(|| 1.0 - rank as f64 / fused.len().max(1) as f64),
        })
        .collect();
    let graph_ids: Vec<Uuid> =
        if graph_seeds.is_empty() || !route_plan.channel_enabled(RetrievalChannel::GraphPpr) {
            vec![]
        } else {
            ppr_ranked_ids(
                pool,
                company_id,
                &graph_seeds,
                options,
                route_plan.budgets.graph_iterations,
                rrf_out,
            )
            .await?
        };
    if !graph_ids.is_empty() {
        let pre_graph = fused.clone();
        channels.push(graph_ids.clone());
        names.push("graph_ppr".to_string());
        fused = reciprocal_rank_fusion_weighted(&[pre_graph, graph_ids], &[1.0, w_graph], rrf_out);
        for (rank, id) in fused.iter().enumerate() {
            fused_scores.insert(*id, 1.0 - rank as f64 / fused.len().max(1) as f64);
        }
    }

    let mut reranked = false;
    let rerank_url_set = std::env::var("HSM_MEMORY_RERANK_URL")
        .map(|s| !s.trim().is_empty())
        .unwrap_or(false);
    let builtin_rerank = env_bool("HSM_MEMORY_RERANK_BUILTIN", false);

    if route_plan.channel_enabled(RetrievalChannel::Rerank)
        && fused.len() > 2
        && route_plan.budgets.rerank_candidates > 0
        && (rerank_url_set || builtin_rerank)
    {
        // Rerank exactly the head the route plan budgeted for (previously hardcoded to
        // 80, ignoring `route_plan.budgets.rerank_candidates`), fetch text for exactly
        // that head, and pass the reranker only those ids — not the full `fused` list —
        // so it can never be asked to score (or told to keep) an id it has no text for.
        // Everything past the head is appended back after reranking instead of being
        // silently dropped.
        let take = fused.len().min(route_plan.budgets.rerank_candidates);
        let slice: Vec<Uuid> = fused.iter().take(take).copied().collect();
        let tail: Vec<Uuid> = fused.iter().skip(take).copied().collect();
        let rows: Vec<(Uuid, String, String, Option<String>, Option<String>)> = sqlx::query_as(
            r#"SELECT id, title, body, summary_l1, summary_l0
               FROM company_memory_entries WHERE company_id = $1 AND id = ANY($2::uuid[])"#,
        )
        .bind(company_id)
        .bind(&slice[..])
        .fetch_all(pool)
        .await
        .unwrap_or_else(|e| {
            tracing::debug!(target: "hsm.company_memory", ?e, "rerank text fetch failed");
            vec![]
        });
        let fetch_text: HashMap<Uuid, String> = rows
            .into_iter()
            .map(|(id, title, body, s1, s0)| {
                let text = match options.surface {
                    RetrievalSurface::L0L1 => {
                        text_for_embedding_l0_l1(&title, s0.as_deref(), s1.as_deref())
                    }
                    RetrievalSurface::Full => format!("{}\n{}", title, body),
                };
                (id, text)
            })
            .collect();

        // HTTP reranker takes precedence over built-in when both are configured.
        let rerank_result = if rerank_url_set {
            optional_http_rerank(&client, q_search, &slice, &fetch_text).await
        } else {
            builtin_ollama_rerank(&client, q_search, &slice, &fetch_text).await
        };

        if let Some(re) = rerank_result {
            if !re.is_empty() {
                // External rerankers may omit candidates or echo duplicates. Keep
                // every candidate in the bounded head exactly once, in reranked
                // order when returned and original order when omitted, then append
                // the untouched tail.
                let mut seen = std::collections::HashSet::new();
                let mut new_fused: Vec<Uuid> = re
                    .into_iter()
                    .filter(|id| slice.contains(id) && seen.insert(*id))
                    .collect();
                new_fused.extend(slice.iter().filter(|id| !seen.contains(id)).copied());
                new_fused.extend(tail);
                fused = new_fused;
                reranked = true;
            }
        }
    }

    let mut matched_via: HashMap<Uuid, Vec<String>> = HashMap::new();
    let mut channel_scores: HashMap<Uuid, HashMap<String, f64>> = HashMap::new();
    for (index, scored) in fts_scored_channels.iter().enumerate() {
        for candidate in scored {
            channel_scores
                .entry(candidate.id)
                .or_default()
                .insert(format!("lexical_{index}"), candidate.score);
        }
    }
    for candidate in &vec_scored {
        channel_scores
            .entry(candidate.id)
            .or_default()
            .insert("dense".to_string(), candidate.score);
    }
    for (channel_name, ids) in names.iter().zip(channels.iter()) {
        let prefix = if channel_name.starts_with("fts_") {
            "fts".to_string()
        } else {
            channel_name.clone()
        };
        for id in ids {
            let entry = matched_via.entry(*id).or_default();
            if !entry.iter().any(|x| x == &prefix) {
                entry.push(prefix.clone());
            }
        }
    }

    let graph_candidate_count = channels
        .iter()
        .zip(names.iter())
        .find(|(_, name)| name.as_str() == "graph_ppr")
        .map(|(ids, _)| ids.len())
        .unwrap_or(0);
    let meta = HybridMeta {
        mode: "hybrid",
        channels: names,
        reranked,
        expansion_terms: exp_n,
        retrieval_path: route_plan.primary_intent.as_str().to_string(),
        retrieval_surface: options.surface.as_str().to_string(),
        route_plan,
        fusion_strategy: "keyword_dominant_min_max",
        candidate_counts: HashMap::from([
            (
                "lexical".to_string(),
                fts_scored_channels.iter().map(Vec::len).sum(),
            ),
            ("dense".to_string(), vec_scored.len()),
            ("recency".to_string(), recency_ids.len()),
            ("temporal".to_string(), temporal_ids.len()),
            ("community_summaries".to_string(), community_ids.len()),
            ("graph".to_string(), graph_candidate_count),
        ]),
        dense_source,
        dense_dimensions,
    };
    let latest_only = options.latest_only;
    let mut matches = Vec::new();
    for id in fused.iter().take(options.limit.max(1)) {
        let supporting_chunks = if options.hydrate_evidence {
            fetch_supporting_chunks(pool, company_id, *id).await?
        } else {
            vec![]
        };
        let lineage_summary = if options.hydrate_evidence {
            fetch_lineage_summary(pool, company_id, *id).await?
        } else {
            None
        };
        matches.push(HybridMatch {
            id: *id,
            fused_score: fused_scores.get(id).copied().unwrap_or_default(),
            channel_scores: channel_scores.remove(id).unwrap_or_default(),
            matched_via: matched_via.remove(id).unwrap_or_default(),
            supporting_chunks,
            lineage_summary,
            latest_version_only: latest_only,
        });
    }
    // NOTE: matches stay in fused RELEVANCE order. The cache-aware prompt
    // weave (sort by source/prefix for LLM prompt-cache reuse) must NOT run
    // here: this function's order IS the ranking contract for the memory
    // search API, `hybrid_search_memory_ids_with_options`, and retrieval
    // evals. Weaving here silently replaced relevance with an alphabetical
    // source sort for every consumer (found by the LongMemEval full-blend
    // benchmark: query-independent rankings at ~random recall). Prompt
    // assembly opts in via `cache_weave_matches_for_prompt` at its own site.
    Ok((matches, meta))
}

/// Parallel: multiple FTS (query expansion) + pgvector + graph + temporal + recency.
pub async fn hybrid_search_memory_ids_with_options(
    pool: &PgPool,
    company_id: Uuid,
    q_search: &str,
    options: &HybridSearchOptions,
) -> Result<(Vec<Uuid>, HybridMeta), sqlx::Error> {
    let mut ids_only_options = options.clone();
    ids_only_options.hydrate_evidence = false;
    let (matches, meta) =
        hybrid_search_memory_debug(pool, company_id, q_search, &ids_only_options).await?;
    Ok((matches.into_iter().map(|m| m.id).collect(), meta))
}

#[cfg(test)]
#[path = "company_memory_hybrid/community_tests.rs"]
mod community_persistence_tests;

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(feature = "dylan-eval")]
    #[test]
    fn dylan_replay_rejects_candidates_outside_the_eligible_set() {
        let eligible = Uuid::new_v4();
        let outside = Uuid::new_v4();
        let scored = vec![ScoredCandidate {
            id: eligible,
            score: 0.8,
        }];
        assert_eq!(
            restrict_dylan_candidates(scored.clone(), &[eligible]).unwrap(),
            scored
        );
        assert!(restrict_dylan_candidates(scored.clone(), &[outside]).is_err());
        assert!(restrict_dylan_candidates(scored, &[eligible, eligible]).is_err());
    }

    #[test]
    fn websearch_query_sanitizes_punctuation_into_or_tokens() {
        let query = lexical_query_for(
            "Which event: 'Effective Time Management'?",
            LexicalMode::WebsearchOr,
        );
        assert_eq!(
            query,
            "\"Which\" OR \"event\" OR \"Effective\" OR \"Time\" OR \"Management\""
        );
    }

    #[test]
    fn exact_phrase_query_preserves_phrase_contents() {
        assert_eq!(
            lexical_query_for("\"refund policy\"", LexicalMode::ExactPhrase),
            "refund policy"
        );
    }

    #[test]
    fn bounded_bm25_rerank_prioritizes_discriminative_candidate() {
        let relevant = Uuid::new_v4();
        let generic = Uuid::new_v4();
        let ranked = bm25_rerank_candidates(
            vec![
                (
                    generic,
                    1.0,
                    "policy policy policy general company information".to_string(),
                ),
                (
                    relevant,
                    0.5,
                    "the refund policy permits customer reimbursement".to_string(),
                ),
            ],
            "what is the refund policy",
            10,
        )
        .expect("BM25 rerank");
        assert_eq!(ranked[0].id, relevant);
    }

    #[test]
    fn full_bm25_document_prefers_full_artifact_over_bounded_entry() {
        let text = bm25_document_text(
            RetrievalSurface::Full,
            "Incident",
            "bounded entry prefix",
            Some("head summary"),
            Some("short summary"),
            None,
            None,
            Some("full artifact prefix and decisive tail evidence"),
        );
        assert!(text.contains("decisive tail evidence"));
        assert!(!text.contains("head summary"));
        assert!(!text.contains("bounded entry prefix"));
    }

    #[test]
    fn l0_l1_bm25_document_excludes_full_artifact_body() {
        let text = bm25_document_text(
            RetrievalSurface::L0L1,
            "Incident",
            "bounded entry",
            Some("head summary"),
            Some("short summary"),
            None,
            None,
            Some("full artifact decisive tail"),
        );
        assert!(text.contains("head summary"));
        assert!(!text.contains("decisive tail"));
    }

    #[test]
    fn rrf_intersection_boosts_both_lists() {
        let a = Uuid::new_v4();
        let b = Uuid::new_v4();
        let c = Uuid::new_v4();
        let ch1 = vec![a, b];
        let ch2 = vec![b, c];
        let fused = reciprocal_rank_fusion_weighted(&[ch1, ch2], &[1.0, 1.0], 10);
        assert!(fused.len() >= 2);
        assert_eq!(fused[0], b);
    }

    #[test]
    fn keyword_dominant_min_max_fusion_preserves_lexical_winner() {
        let lexical_winner = Uuid::new_v4();
        let dense_winner = Uuid::new_v4();
        let shared = Uuid::new_v4();
        let lexical = vec![vec![
            ScoredCandidate {
                id: lexical_winner,
                score: 9.0,
            },
            ScoredCandidate {
                id: shared,
                score: 4.0,
            },
            ScoredCandidate {
                id: dense_winner,
                score: 1.0,
            },
        ]];
        let dense = vec![
            ScoredCandidate {
                id: dense_winner,
                score: 0.99,
            },
            ScoredCandidate {
                id: shared,
                score: 0.8,
            },
            ScoredCandidate {
                id: lexical_winner,
                score: 0.1,
            },
        ];
        let fused = min_max_fusion_scored(&lexical, &dense, 0.75, 0.25, 10);
        assert_eq!(fused[0].id, lexical_winner);
        assert!(fused[0].score > fused[1].score);
    }

    #[test]
    fn flat_raw_channel_treats_every_present_hit_as_full_match() {
        let first = Uuid::from_u128(1);
        let second = Uuid::from_u128(2);
        let lexical = vec![vec![
            ScoredCandidate {
                id: first,
                score: 0.0,
            },
            ScoredCandidate {
                id: second,
                score: 0.0,
            },
        ]];
        let fused = min_max_fusion_scored(&lexical, &[], 1.0, 0.0, 10);
        assert_eq!(fused[0].id, first);
        assert_eq!(fused[0].score, 1.0);
        assert_eq!(fused[1].score, 1.0);
    }

    #[test]
    fn vector_literal_formats_pgvector_input() {
        let lit = vector_literal(&[0.25, -0.5, 1.0]);
        assert_eq!(lit, "[0.25,-0.5,1]");
    }

    #[test]
    fn embedding_cache_identity_includes_the_embedding_space() {
        let first = embedding_cache_key("ollama:model-a:768", "same text");
        let second = embedding_cache_key("ollama:model-b:768", "same text");
        assert_ne!(first, second);
        assert_eq!(
            first,
            embedding_cache_key("ollama:model-a:768", "same text")
        );
    }

    #[test]
    fn normalize_embed_dims_truncates_qwen_mrl() {
        let long: Vec<f32> = (0..1024).map(|i| i as f32 * 0.001).collect();
        let short = normalize_embed_dims(long);
        assert_eq!(short.len(), 768);
    }

    #[test]
    fn normalize_embed_dims_pads_small_vectors() {
        let short = normalize_embed_dims(vec![1.0, 2.0]);
        assert_eq!(short.len(), 768);
        assert_eq!(short[0], 1.0);
        assert_eq!(short[1], 2.0);
        assert_eq!(short[767], 0.0);
    }

    #[test]
    fn dense_source_attribution_distinguishes_full_precision_from_pgvector() {
        assert_eq!(
            dense_retrieval_source(true, true, true, RetrievalSurface::Full),
            "entry_embedding_json_full_precision"
        );
        assert_eq!(
            dense_retrieval_source(true, false, true, RetrievalSurface::Full),
            "chunk_embedding_vec_pgvector"
        );
        assert_eq!(
            dense_retrieval_source(true, false, true, RetrievalSurface::L0L1),
            "entry_embedding_vec_pgvector"
        );
        assert_eq!(
            dense_retrieval_source(true, false, false, RetrievalSurface::Full),
            "unavailable"
        );
        assert_eq!(
            dense_retrieval_source(false, false, true, RetrievalSurface::Full),
            "disabled"
        );
    }

    #[test]
    fn fused_score_ties_use_stable_entity_keys_instead_of_random_ids() {
        let random_first = Uuid::from_u128(1);
        let random_second = Uuid::from_u128(2);
        let mut fused = vec![random_first, random_second];
        let scores = HashMap::from([(random_first, 0.5), (random_second, 0.5)]);
        let keys = HashMap::from([
            (random_first, "entity:session:zeta".to_string()),
            (random_second, "entity:session:alpha".to_string()),
        ]);
        sort_fused_with_stable_ties(&mut fused, &scores, &keys);
        assert_eq!(fused, vec![random_second, random_first]);
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn stored_vectors_require_current_tenant_source_and_space(pool: PgPool) {
        let company_id: Uuid = sqlx::query_scalar(
            "INSERT INTO companies(slug,display_name) VALUES('vector-revision-test','Vector Revision Test') RETURNING id",
        )
        .fetch_one(&pool).await.unwrap();
        let memory_id: Uuid = sqlx::query_scalar(
            "INSERT INTO company_memory_entries(company_id,scope,title,body) VALUES($1,'shared','A','first') RETURNING id",
        )
        .bind(company_id).fetch_one(&pool).await.unwrap();
        let source = load_entry_embedding_source(&pool, memory_id)
            .await
            .unwrap()
            .unwrap();
        let options = HybridSearchOptions::for_scope("shared", Uuid::nil());
        let vector = vec![0.5_f32; 768];
        assert!(store_entry_embedding_if_current(
            &pool,
            memory_id,
            &source,
            RetrievalSurface::L0L1,
            &vector
        )
        .await
        .unwrap());
        assert_eq!(
            entry_vector_scored_ids(&pool, company_id, &vector, &options, 10)
                .await
                .unwrap()
                .len(),
            1
        );
        assert_eq!(
            load_dense_corpus(&pool, company_id, &options, 10)
                .await
                .unwrap()
                .len(),
            1
        );

        sqlx::query("UPDATE company_memory_entries SET body='second' WHERE id=$1")
            .bind(memory_id)
            .execute(&pool)
            .await
            .unwrap();
        assert!(
            entry_vector_scored_ids(&pool, company_id, &vector, &options, 10)
                .await
                .unwrap()
                .is_empty(),
            "a content edit must make the prior vector cold"
        );
        assert!(load_dense_corpus(&pool, company_id, &options, 10)
            .await
            .unwrap()
            .is_empty());
        assert!(
            !store_entry_embedding_if_current(
                &pool,
                memory_id,
                &source,
                RetrievalSurface::L0L1,
                &vector
            )
            .await
            .unwrap(),
            "an in-flight embedding must not stamp a newer source"
        );
        let current = load_entry_embedding_source(&pool, memory_id)
            .await
            .unwrap()
            .unwrap();
        let mut wrong_tenant = current.clone();
        wrong_tenant.company_id = Uuid::new_v4();
        assert!(!store_entry_embedding_if_current(
            &pool,
            memory_id,
            &wrong_tenant,
            RetrievalSurface::L0L1,
            &vector
        )
        .await
        .unwrap());
        assert!(store_entry_embedding_if_current(
            &pool,
            memory_id,
            &current,
            RetrievalSurface::L0L1,
            &vector
        )
        .await
        .unwrap());
        sqlx::query(
            "UPDATE company_memory_entries SET embedding_space='obsolete-model:768' WHERE id=$1",
        )
        .bind(memory_id)
        .execute(&pool)
        .await
        .unwrap();
        assert!(
            entry_vector_scored_ids(&pool, company_id, &vector, &options, 10)
                .await
                .unwrap()
                .is_empty(),
            "a different model space must not enter the dense route"
        );

        let artifact_id: Uuid = sqlx::query_scalar(
            "INSERT INTO memory_artifacts(company_id,memory_id,media_type,source_type,source_uri,extraction_status) VALUES($1,$2,'text/plain','test','test://vector-revision','indexed') RETURNING id",
        )
        .bind(company_id).bind(memory_id).fetch_one(&pool).await.unwrap();
        let chunk_id: Uuid = sqlx::query_scalar(
            "INSERT INTO memory_chunks(company_id,artifact_id,memory_id,chunk_index,text) VALUES($1,$2,$3,0,'chunk first') RETURNING id",
        )
        .bind(company_id).bind(artifact_id).bind(memory_id).fetch_one(&pool).await.unwrap();
        let chunk_source = load_chunk_embedding_source(&pool, chunk_id)
            .await
            .unwrap()
            .unwrap();
        assert!(
            store_chunk_embedding_if_current(&pool, chunk_id, &chunk_source, &vector)
                .await
                .unwrap()
        );
        assert_eq!(
            vector_scored_ids(&pool, company_id, &vector, &options, 10)
                .await
                .unwrap()
                .len(),
            1
        );
        sqlx::query("UPDATE memory_chunks SET text='chunk second' WHERE id=$1")
            .bind(chunk_id)
            .execute(&pool)
            .await
            .unwrap();
        assert!(vector_scored_ids(&pool, company_id, &vector, &options, 10)
            .await
            .unwrap()
            .is_empty());
        assert!(
            !store_chunk_embedding_if_current(&pool, chunk_id, &chunk_source, &vector)
                .await
                .unwrap()
        );
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn exact_route_executes_only_lexical_retrieval(pool: PgPool) {
        let company_id: Uuid = sqlx::query_scalar(
            "INSERT INTO companies(slug, display_name) VALUES('exact-route-only', 'Exact Route Only') RETURNING id",
        )
        .fetch_one(&pool)
        .await
        .unwrap();
        let memory_id: Uuid = sqlx::query_scalar(
            r#"INSERT INTO company_memory_entries(company_id, scope, title, body)
               VALUES($1, 'shared', 'Incident INC-48291', 'The exact resolution is retained here.')
               RETURNING id"#,
        )
        .bind(company_id)
        .fetch_one(&pool)
        .await
        .unwrap();
        let artifact_id: Uuid = sqlx::query_scalar(
            r#"INSERT INTO memory_artifacts(
                   company_id, memory_id, media_type, source_type, source_uri, extraction_status)
               VALUES($1, $2, 'text/plain', 'test', 'test://exact-route-only', 'indexed')
               RETURNING id"#,
        )
        .bind(company_id)
        .bind(memory_id)
        .fetch_one(&pool)
        .await
        .unwrap();
        sqlx::query(
            r#"INSERT INTO memory_chunks(company_id, artifact_id, memory_id, chunk_index, text)
               VALUES($1, $2, $3, 0, 'Incident INC-48291 exact resolution evidence')"#,
        )
        .bind(company_id)
        .bind(artifact_id)
        .bind(memory_id)
        .execute(&pool)
        .await
        .unwrap();

        let mut options = HybridSearchOptions::for_scope("shared", Uuid::nil());
        options.intent_override = Some(RetrievalIntent::ExactFactual);
        options.limit = 10;
        let (matches, meta) = hybrid_search_memory_debug(&pool, company_id, "INC-48291", &options)
            .await
            .unwrap();

        assert_eq!(matches.first().map(|matched| matched.id), Some(memory_id));
        assert_eq!(meta.mode, "fast");
        assert_eq!(meta.channels, vec!["fts"]);
        assert!(!meta.reranked);
        assert_eq!(meta.fusion_strategy, "lexical_raw_score");
        assert_eq!(meta.candidate_counts.len(), 1);
        assert!(meta.route_plan.channel_enabled(RetrievalChannel::Lexical));
        assert!(!meta.route_plan.channel_enabled(RetrievalChannel::Dense));
        assert!(!meta.route_plan.channel_enabled(RetrievalChannel::Temporal));
        assert!(!meta.route_plan.channel_enabled(RetrievalChannel::GraphPpr));
        assert!(!meta.route_plan.channel_enabled(RetrievalChannel::Rerank));
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn current_retrieval_refreshes_equal_count_and_update_validity_turnover(pool: PgPool) {
        let company_id: Uuid = sqlx::query_scalar(
            "INSERT INTO companies(slug, display_name) VALUES('corpus-turnover', 'Corpus Turnover') RETURNING id",
        )
        .fetch_one(&pool)
        .await
        .unwrap();
        let mut tx = pool.begin().await.unwrap();
        let turn: DateTime<Utc> =
            sqlx::query_scalar("SELECT clock_timestamp() + interval '8 seconds'")
                .fetch_one(&mut *tx)
                .await
                .unwrap();
        let old_id: Uuid = sqlx::query_scalar(
            r#"INSERT INTO company_memory_entries(company_id, scope, title, body, is_latest, valid_to)
               VALUES($1, 'shared', 'Turnover claim A', 'turnover evidence', true, $2) RETURNING id"#,
        )
        .bind(company_id)
        .bind(turn)
        .fetch_one(&mut *tx)
        .await
        .unwrap();
        let new_id: Uuid = sqlx::query_scalar(
            r#"INSERT INTO company_memory_entries(company_id, scope, title, body, is_latest, valid_from)
               VALUES($1, 'shared', 'Turnover claim B', 'turnover evidence', true, $2) RETURNING id"#,
        )
        .bind(company_id)
        .bind(turn)
        .fetch_one(&mut *tx)
        .await
        .unwrap();
        tx.commit().await.unwrap();
        let updates: i64 = sqlx::query_scalar(
            "SELECT count(DISTINCT updated_at) FROM company_memory_entries WHERE company_id=$1",
        )
        .bind(company_id)
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(updates, 1, "fixture must preserve equal update timestamps");

        // The exact-factual public route uses Full/websearch_or, warming the
        // BM25 cache. Keep valid_at implicit so both reads share a cache key.
        let mut options = HybridSearchOptions::for_scope("shared", Uuid::nil());
        options.intent_override = Some(RetrievalIntent::ExactFactual);
        options.surface = RetrievalSurface::Full;
        options.hydrate_evidence = false;
        options.limit = 10;
        let (before, _) = hybrid_search_memory_debug(&pool, company_id, "turnover", &options)
            .await
            .unwrap();
        assert_eq!(
            before.iter().map(|m| m.id).collect::<Vec<_>>(),
            vec![old_id]
        );
        assert!(
            Utc::now() < turn,
            "first retrieval must finish before turnover"
        );

        // Advance through the real validity boundary without updating either
        // row. Own and await the wait; fail rather than hanging on a clock skew.
        tokio::time::timeout(Duration::from_secs(12), async {
            loop {
                let now: DateTime<Utc> = sqlx::query_scalar("SELECT clock_timestamp()")
                    .fetch_one(&pool)
                    .await
                    .unwrap();
                if now > turn {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(25)).await;
            }
        })
        .await
        .expect("database clock must cross the validity boundary");
        let (after, _) = hybrid_search_memory_debug(&pool, company_id, "turnover", &options)
            .await
            .unwrap();
        assert_eq!(
            after.iter().map(|m| m.id).collect::<Vec<_>>(),
            vec![new_id],
            "current retrieval must replace the expired cached claim with the newly valid claim",
        );
    }

    #[test]
    fn cache_weave_groups_hybrid_matches_by_prompt_source() {
        fn matched(source: &str, text: &str) -> HybridMatch {
            HybridMatch {
                id: Uuid::new_v4(),
                fused_score: 1.0,
                channel_scores: HashMap::new(),
                matched_via: vec!["fts".into()],
                supporting_chunks: vec![SupportingChunk {
                    chunk_id: Uuid::new_v4(),
                    chunk_index: 0,
                    text: text.into(),
                    modality: "text".into(),
                    source_label: Some(source.into()),
                }],
                lineage_summary: None,
                latest_version_only: true,
            }
        }

        let mut matches = vec![
            matched("sales", "zeta renewal notes"),
            matched("finance", "margin planning notes"),
            matched("sales", "alpha expansion notes"),
        ];

        cache_weave_matches_for_prompt(&mut matches);

        let sources: Vec<_> = matches
            .iter()
            .map(|m| {
                m.supporting_chunks[0]
                    .source_label
                    .as_deref()
                    .unwrap_or_default()
            })
            .collect();
        assert_eq!(sources, vec!["finance", "sales", "sales"]);
    }
}
