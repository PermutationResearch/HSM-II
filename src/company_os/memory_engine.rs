//! Multimodal artifact ingest + chunk substrate for Company OS memory.

use std::collections::HashMap;
use std::path::{Path as StdPath, PathBuf};
use std::sync::{Arc, OnceLock};

use axum::{
    extract::{Extension, Path, Query, State},
    http::{HeaderMap, StatusCode},
    routing::{get, post},
    Json, Router,
};
use chrono::{DateTime, Utc};
use regex::Regex;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use sqlx::types::Json as SqlxJson;
use sqlx::{FromRow, PgPool, Postgres, Transaction};
use tokio::fs;
use tokio::sync::Semaphore;
use uuid::Uuid;

type MemSearchRow = (
    Uuid,
    String,
    String,
    Option<String>,
    Option<String>,
    Option<DateTime<Utc>>,
    Option<DateTime<Utc>>,
    Option<String>,
    Option<String>,
    // writer_model, run_id: provenance carried into the prompt fence.
    Option<String>,
    Option<Uuid>,
);

use crate::console::ConsoleState;
use crate::tools::security::validate_outbound_url;

use super::adaptive_retrieval::RetrievalIntent;
use super::company_memory_hybrid::{
    self as hybrid, HybridMatch, HybridSearchOptions, SupportingChunk,
};
use super::memory_retrieval::{
    artifact_type_from_tags, context_key_from_tags, normalize_artifact_type,
    text_for_embedding_l0_l1, RetrievalPath, RetrievalSurface,
};
use super::memory_summaries::derive_summary_l0_l1;
use super::no_db;
use super::task_note_fence::{
    render_untrusted_memory, MemoryProvenance, UNTRUSTED_MEMORY_PREAMBLE,
};

const DEFAULT_CHUNK_CHARS: usize = 1_600;
/// Cap on one fenced memory entry in a prompt. The pieces inside (summary, two
/// supporting chunks) are already truncated; this bounds the sum.
const MEMORY_FENCE_ENTRY_MAX_CHARS: usize = 1_600;
const DEFAULT_CHUNK_OVERLAP: usize = 180;
const MAX_INGEST_TEXT_CHARS: usize = 250_000;
const MAX_WEB_INGEST_BYTES: usize = 4 * 1024 * 1024;
const MAX_RETRIES: i32 = 3;

static MEMORY_INGEST_SEMAPHORE: OnceLock<Arc<Semaphore>> = OnceLock::new();
static EMAIL_RE: OnceLock<Regex> = OnceLock::new();
static SECRET_RE: OnceLock<Regex> = OnceLock::new();
static PHONEISH_RE: OnceLock<Regex> = OnceLock::new();

pub fn router() -> Router<ConsoleState> {
    Router::new()
        .route(
            "/api/company/companies/:company_id/memory/ingest/web",
            post(post_ingest_web),
        )
        .route(
            "/api/company/companies/:company_id/memory/ingest/file",
            post(post_ingest_file),
        )
        .route(
            "/api/company/companies/:company_id/memory/ingest/audio",
            post(post_ingest_audio),
        )
        .route(
            "/api/company/companies/:company_id/memory/ingest/image",
            post(post_ingest_image),
        )
        .route(
            "/api/company/companies/:company_id/memory/artifacts",
            get(list_memory_artifacts),
        )
        .route(
            "/api/company/companies/:company_id/memory/artifacts/:artifact_id",
            get(get_memory_artifact),
        )
        .route(
            "/api/company/companies/:company_id/memory/artifacts/:artifact_id/retry",
            post(post_retry_artifact),
        )
        .route(
            "/api/company/companies/:company_id/memory/:memory_id/inspect",
            get(get_memory_inspect),
        )
        .route(
            "/api/company/companies/:company_id/memory/retrieval-debug",
            get(get_retrieval_debug),
        )
        .route(
            "/api/company/companies/:company_id/memory/metrics",
            get(get_memory_metrics),
        )
}

fn ingest_semaphore() -> Arc<Semaphore> {
    MEMORY_INGEST_SEMAPHORE
        .get_or_init(|| {
            let permits = std::env::var("HSM_MEMORY_INGEST_CONCURRENCY")
                .ok()
                .and_then(|s| s.parse().ok())
                .filter(|n: &usize| *n >= 1 && *n <= 32)
                .unwrap_or(4);
            Arc::new(Semaphore::new(permits))
        })
        .clone()
}

pub(crate) fn max_chunk_chars() -> usize {
    std::env::var("HSM_MEMORY_CHUNK_CHARS")
        .ok()
        .and_then(|s| s.parse().ok())
        .filter(|n: &usize| *n >= 256 && *n <= 10_000)
        .unwrap_or(DEFAULT_CHUNK_CHARS)
}

pub(crate) fn chunk_overlap_chars() -> usize {
    std::env::var("HSM_MEMORY_CHUNK_OVERLAP")
        .ok()
        .and_then(|s| s.parse().ok())
        .filter(|n: &usize| *n <= 2_000)
        .unwrap_or(DEFAULT_CHUNK_OVERLAP)
}

fn max_ingest_chars() -> usize {
    std::env::var("HSM_MEMORY_INGEST_MAX_CHARS")
        .ok()
        .and_then(|s| s.parse().ok())
        .filter(|n: &usize| *n >= 1_000 && *n <= 2_000_000)
        .unwrap_or(MAX_INGEST_TEXT_CHARS)
}

fn ingest_db_err(context: &str, error: &sqlx::Error) -> (StatusCode, Json<Value>) {
    tracing::error!(target: "hsm.memory_engine", %context, ?error, "memory engine db error");
    (
        StatusCode::INTERNAL_SERVER_ERROR,
        Json(json!({ "error": "Internal database error" })),
    )
}

#[derive(Debug, Clone, Serialize, FromRow)]
pub(super) struct MemoryArtifactRow {
    pub(super) id: Uuid,
    parent_artifact_id: Option<Uuid>,
    company_id: Uuid,
    memory_id: Option<Uuid>,
    media_type: String,
    source_type: String,
    source_uri: Option<String>,
    storage_uri: Option<String>,
    title: Option<String>,
    checksum: Option<String>,
    size_bytes: Option<i64>,
    extraction_status: String,
    extraction_provider: Option<String>,
    retry_count: i32,
    last_error: Option<String>,
    document_date: Option<DateTime<Utc>>,
    event_date: Option<DateTime<Utc>>,
    valid_from: Option<DateTime<Utc>>,
    valid_to: Option<DateTime<Utc>>,
    entity_type: Option<String>,
    entity_id: Option<String>,
    contains_pii: bool,
    redacted_text: Option<String>,
    extracted_text: Option<String>,
    metadata: SqlxJson<Value>,
    created_at: DateTime<Utc>,
    updated_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Serialize, FromRow)]
struct MemoryChunkRow {
    id: Uuid,
    artifact_id: Uuid,
    memory_id: Option<Uuid>,
    chunk_index: i32,
    text: String,
    summary_l0: Option<String>,
    summary_l1: Option<String>,
    token_count: i32,
    modality: String,
    page_number: Option<i32>,
    time_start_ms: Option<i32>,
    time_end_ms: Option<i32>,
    entity_type: Option<String>,
    entity_id: Option<String>,
    document_date: Option<DateTime<Utc>>,
    event_date: Option<DateTime<Utc>>,
    valid_from: Option<DateTime<Utc>>,
    valid_to: Option<DateTime<Utc>>,
    source_range: SqlxJson<Value>,
    contains_pii: bool,
    redacted_text: Option<String>,
}

#[derive(Debug, Clone, Serialize, FromRow)]
struct MemoryDetailRow {
    id: Uuid,
    company_id: Uuid,
    scope: String,
    company_agent_id: Option<Uuid>,
    title: String,
    body: String,
    tags: Vec<String>,
    source: String,
    summary_l0: Option<String>,
    summary_l1: Option<String>,
    kind: String,
    supersedes_memory_id: Option<Uuid>,
    is_latest: bool,
    version: i32,
    document_date: Option<DateTime<Utc>>,
    event_date: Option<DateTime<Utc>>,
    valid_from: Option<DateTime<Utc>>,
    valid_to: Option<DateTime<Utc>>,
    entity_type: Option<String>,
    entity_id: Option<String>,
    source_type: Option<String>,
    source_uri: Option<String>,
    chunk_id: Option<String>,
    source_range: Option<Value>,
    contains_pii: bool,
    redacted_body: Option<String>,
    primary_artifact_id: Option<Uuid>,
    source_artifact_count: i32,
    chunk_count: i32,
    created_at: DateTime<Utc>,
    updated_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
enum IngestSourceKind {
    Web,
    File,
    Audio,
    Image,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
pub(super) struct IngestArtifactPayload {
    source_kind: IngestSourceKind,
    scope: Option<String>,
    company_agent_id: Option<Uuid>,
    title: Option<String>,
    tags: Vec<String>,
    kind: Option<String>,
    source_uri: Option<String>,
    file_path: Option<String>,
    media_type: String,
    provider: Option<String>,
    extracted_text: Option<String>,
    metadata: Value,
    document_date: Option<DateTime<Utc>>,
    event_date: Option<DateTime<Utc>>,
    valid_from: Option<DateTime<Utc>>,
    valid_to: Option<DateTime<Utc>>,
    entity_type: Option<String>,
    entity_id: Option<String>,
}

pub(super) fn watched_web_payload(
    watch_id: Uuid,
    source_uri: String,
    title: Option<String>,
    tags: Vec<String>,
    parent_artifact_id: Option<Uuid>,
    checksum: String,
    size_bytes: i64,
    extracted_text: String,
) -> IngestArtifactPayload {
    IngestArtifactPayload {
        source_kind: IngestSourceKind::Web,
        scope: Some("shared".to_string()),
        company_agent_id: None,
        title,
        tags,
        kind: Some("general".to_string()),
        source_uri: Some(source_uri),
        file_path: None,
        media_type: "web".to_string(),
        provider: Some("http_watch".to_string()),
        extracted_text: Some(extracted_text),
        metadata: json!({
            "watched_source": true,
            "watch_id": watch_id,
            "parent_artifact_id": parent_artifact_id,
            "source_checksum": checksum,
            "source_size_bytes": size_bytes,
        }),
        document_date: None,
        event_date: None,
        valid_from: None,
        valid_to: None,
        entity_type: None,
        entity_id: None,
    }
}

#[derive(Debug, Deserialize)]
struct IngestWebBody {
    url: String,
    #[serde(default)]
    title: Option<String>,
    #[serde(default)]
    tags: Vec<String>,
    #[serde(default)]
    kind: Option<String>,
    #[serde(default)]
    scope: Option<String>,
    #[serde(default)]
    company_agent_id: Option<Uuid>,
    #[serde(default)]
    document_date: Option<DateTime<Utc>>,
    #[serde(default)]
    event_date: Option<DateTime<Utc>>,
    #[serde(default)]
    valid_from: Option<DateTime<Utc>>,
    #[serde(default)]
    valid_to: Option<DateTime<Utc>>,
    #[serde(default)]
    entity_type: Option<String>,
    #[serde(default)]
    entity_id: Option<String>,
}

#[derive(Debug, Deserialize)]
struct IngestFileBody {
    path: String,
    #[serde(default)]
    title: Option<String>,
    #[serde(default)]
    tags: Vec<String>,
    #[serde(default)]
    kind: Option<String>,
    #[serde(default)]
    scope: Option<String>,
    #[serde(default)]
    company_agent_id: Option<Uuid>,
    #[serde(default)]
    extracted_text: Option<String>,
    #[serde(default)]
    document_date: Option<DateTime<Utc>>,
    #[serde(default)]
    event_date: Option<DateTime<Utc>>,
    #[serde(default)]
    valid_from: Option<DateTime<Utc>>,
    #[serde(default)]
    valid_to: Option<DateTime<Utc>>,
    #[serde(default)]
    entity_type: Option<String>,
    #[serde(default)]
    entity_id: Option<String>,
}

#[derive(Debug, Deserialize)]
struct IngestModalBody {
    #[serde(default)]
    source_uri: Option<String>,
    #[serde(default)]
    title: Option<String>,
    extracted_text: String,
    #[serde(default)]
    tags: Vec<String>,
    #[serde(default)]
    kind: Option<String>,
    #[serde(default)]
    scope: Option<String>,
    #[serde(default)]
    company_agent_id: Option<Uuid>,
    #[serde(default)]
    provider: Option<String>,
    #[serde(default)]
    document_date: Option<DateTime<Utc>>,
    #[serde(default)]
    event_date: Option<DateTime<Utc>>,
    #[serde(default)]
    valid_from: Option<DateTime<Utc>>,
    #[serde(default)]
    valid_to: Option<DateTime<Utc>>,
    #[serde(default)]
    entity_type: Option<String>,
    #[serde(default)]
    entity_id: Option<String>,
}

#[derive(Debug, Deserialize)]
struct ArtifactListQuery {
    #[serde(default)]
    status: Option<String>,
    #[serde(default)]
    limit: Option<i64>,
}

#[derive(Debug, Deserialize)]
struct RetrievalDebugQuery {
    q: String,
    #[serde(default)]
    scope: Option<String>,
    #[serde(default)]
    company_agent_id: Option<Uuid>,
    #[serde(default)]
    latest_only: Option<bool>,
    #[serde(default)]
    entity_type: Option<String>,
    #[serde(default)]
    entity_id: Option<String>,
    #[serde(default)]
    valid_at: Option<DateTime<Utc>>,
    #[serde(default)]
    document_date_from: Option<DateTime<Utc>>,
    #[serde(default)]
    document_date_to: Option<DateTime<Utc>>,
    #[serde(default)]
    event_date_from: Option<DateTime<Utc>>,
    #[serde(default)]
    event_date_to: Option<DateTime<Utc>>,
    #[serde(default)]
    limit: Option<usize>,
    #[serde(default)]
    context_key: Option<String>,
    #[serde(default)]
    artifact_type: Option<String>,
    #[serde(default)]
    surface: Option<String>,
    #[serde(default)]
    path: Option<String>,
    #[serde(default)]
    intent: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct MemoryContextAddon {
    pub markdown: String,
    pub match_count: usize,
    pub matches: Vec<HybridMatch>,
}

fn normalize_scope(scope: Option<&str>) -> Result<String, &'static str> {
    let scope = scope.unwrap_or("shared").trim().to_ascii_lowercase();
    if scope == "shared" || scope == "agent" {
        Ok(scope)
    } else {
        Err("scope must be shared or agent")
    }
}

fn normalize_memory_kind(kind: Option<&str>) -> Result<String, &'static str> {
    let kind = kind.unwrap_or("general").trim().to_ascii_lowercase();
    if kind == "general" || kind == "broadcast" {
        Ok(kind)
    } else {
        Err("kind must be general or broadcast")
    }
}

fn normalize_whitespace(text: &str) -> String {
    text.lines()
        .map(str::trim_end)
        .collect::<Vec<_>>()
        .join("\n")
        .trim()
        .to_string()
}

fn truncate_chars(text: &str, max_chars: usize) -> String {
    let mut out = String::new();
    for (idx, ch) in text.chars().enumerate() {
        if idx >= max_chars {
            out.push('…');
            break;
        }
        out.push(ch);
    }
    out
}

fn email_re() -> &'static Regex {
    EMAIL_RE.get_or_init(|| Regex::new(r"(?i)\b[a-z0-9._%+-]+@[a-z0-9.-]+\.[a-z]{2,}\b").unwrap())
}

fn secret_re() -> &'static Regex {
    SECRET_RE.get_or_init(|| {
        Regex::new(
            r"(?i)\b(?:sk-[a-z0-9]{16,}|ghp_[a-z0-9]{20,}|api[_-]?key\s*[:=]\s*[a-z0-9_\-]{10,})\b",
        )
        .unwrap()
    })
}

fn phoneish_re() -> &'static Regex {
    PHONEISH_RE.get_or_init(|| Regex::new(r"\b(?:\+?\d[\d\-\(\) ]{8,}\d)\b").unwrap())
}

fn redact_sensitive_text(text: &str) -> (bool, Option<String>) {
    let mut redacted = text.to_string();
    let mut changed = false;
    for re in [email_re(), secret_re(), phoneish_re()] {
        if re.is_match(&redacted) {
            changed = true;
            redacted = re.replace_all(&redacted, "[redacted]").to_string();
        }
    }
    if changed {
        (true, Some(redacted))
    } else {
        (false, None)
    }
}

pub(crate) fn chunk_text(
    text: &str,
    chunk_size: usize,
    overlap: usize,
) -> Vec<(usize, usize, String)> {
    let chars: Vec<char> = text.chars().collect();
    if chars.is_empty() {
        return Vec::new();
    }
    let mut chunks = Vec::new();
    let mut start = 0usize;
    while start < chars.len() {
        let target_end = (start + chunk_size).min(chars.len());
        let mut end = target_end;
        if target_end < chars.len() {
            for idx in (start + chunk_size / 2..target_end).rev() {
                let ch = chars[idx];
                if ch == '\n' || ch == '.' || ch == '!' || ch == '?' {
                    end = idx + 1;
                    break;
                }
            }
        }
        let chunk = chars[start..end].iter().collect::<String>();
        if !chunk.trim().is_empty() {
            chunks.push((start, end, chunk));
        }
        if end >= chars.len() {
            break;
        }
        // Guarantee forward progress every iteration. `overlap` and
        // `chunk_size` are validated independently (HSM_MEMORY_CHUNK_CHARS
        // and HSM_MEMORY_CHUNK_OVERLAP), so a legal config where
        // `overlap >= end - start` is reachable; in that case
        // `end.saturating_sub(overlap)` can land at or below the current
        // `start` (including 0), which would re-emit the same chunk forever.
        // Fall back to no overlap (jump straight to `end`) whenever the
        // overlapping start would not actually advance.
        let next_start = end.saturating_sub(overlap);
        start = if next_start > start { next_start } else { end };
    }
    chunks
}

/// Sentence-aware semantic chunker.
///
/// Algorithm:
/// 1. Split `text` into sentences (period/question/exclamation boundary, min 20 chars per sentence).
/// 2. Embed each sentence via the in-process embedding cache (Ollama).
/// 3. Compute cosine similarity between adjacent sentence embeddings.
/// 4. Open a new chunk whenever similarity drops below `threshold` **or** the
///    accumulated chunk would exceed `max_chars`.
/// 5. Enforce a `min_chars` floor — short trailing sentences are merged into the
///    previous chunk rather than emitted as stubs.
///
/// Falls back to the character-boundary `chunk_text` when:
/// - Ollama is unavailable (embed returns an error).
/// - The text has fewer than 2 sentences.
/// - The result would produce 0 chunks (shouldn't happen, but defensive).
///
/// Enabled via env var `HSM_MEMORY_SEMANTIC_CHUNKING=true`.
async fn semantic_chunk_text(
    text: &str,
    min_chars: usize,
    max_chars: usize,
    overlap: usize,
    threshold: f32,
) -> Vec<(usize, usize, String)> {
    use crate::company_os::company_memory_hybrid::cached_embed_text;

    // ── 1. Sentence split ─────────────────────────────────────────────────
    // Simple regex-free split: look for sentence-ending punctuation followed
    // by whitespace. We keep a minimum sentence length to avoid splitting on
    // abbreviations like "U.S.".
    let mut sentences: Vec<&str> = Vec::new();
    let mut start = 0;
    let chars: Vec<char> = text.chars().collect();
    for i in 0..chars.len().saturating_sub(1) {
        let ch = chars[i];
        let next = chars[i + 1];
        if (ch == '.' || ch == '!' || ch == '?') && (next == ' ' || next == '\n') {
            let snippet: String = chars[start..=i].iter().collect();
            if snippet.trim().len() >= 20 {
                sentences.push(
                    &text[text.char_indices().nth(start).map(|(b, _)| b).unwrap_or(0)
                        ..text
                            .char_indices()
                            .nth(i + 1)
                            .map(|(b, _)| b)
                            .unwrap_or(text.len())],
                );
                start = i + 1;
            }
        }
    }
    // Flush remainder.
    if start < chars.len() {
        let byte_start = text
            .char_indices()
            .nth(start)
            .map(|(b, _)| b)
            .unwrap_or(text.len());
        let tail = text[byte_start..].trim();
        if !tail.is_empty() {
            sentences.push(&text[byte_start..]);
        }
    }

    if sentences.len() < 2 {
        // Too short to apply semantic splitting — fall back.
        return chunk_text(text, max_chars, overlap);
    }

    // ── 2. Embed sentences ────────────────────────────────────────────────
    let client = reqwest::Client::new();
    let mut embeddings: Vec<Vec<f32>> = Vec::with_capacity(sentences.len());
    for s in &sentences {
        match cached_embed_text(&client, s.trim()).await {
            Ok(e) => embeddings.push(e),
            Err(_) => {
                // Any embed failure → fall back to character chunking.
                return chunk_text(text, max_chars, overlap);
            }
        }
    }

    // ── 3+4. Build chunks based on cosine similarity ──────────────────────
    fn cosine(a: &[f32], b: &[f32]) -> f32 {
        let dot: f32 = a.iter().zip(b.iter()).map(|(x, y)| x * y).sum();
        let na: f32 = a.iter().map(|x| x * x).sum::<f32>().sqrt();
        let nb: f32 = b.iter().map(|x| x * x).sum::<f32>().sqrt();
        if na == 0.0 || nb == 0.0 {
            0.0
        } else {
            (dot / (na * nb)).clamp(-1.0, 1.0)
        }
    }

    let mut chunks: Vec<(usize, usize, String)> = Vec::new();
    // Track byte offsets within `text` for (start_offset, end_offset).
    let sentence_byte_starts: Vec<usize> = sentences
        .iter()
        .map(|s| s.as_ptr() as usize - text.as_ptr() as usize)
        .collect();

    let mut chunk_start_byte = sentence_byte_starts[0];
    let mut chunk_start_char = text[..chunk_start_byte].chars().count();
    let mut chunk_buf = String::new();

    for i in 0..sentences.len() {
        chunk_buf.push_str(sentences[i]);

        let boundary = if i + 1 < sentences.len() {
            let sim = cosine(&embeddings[i], &embeddings[i + 1]);
            sim < threshold || chunk_buf.len() >= max_chars
        } else {
            true // Always flush on last sentence.
        };

        if boundary && chunk_buf.len() >= min_chars {
            let end_byte = sentence_byte_starts
                .get(i + 1)
                .copied()
                .unwrap_or(text.len());
            let chunk_text_str = chunk_buf.trim().to_string();
            let end_char = chunk_start_char + text[chunk_start_byte..end_byte].chars().count();
            if !chunk_text_str.is_empty() {
                chunks.push((chunk_start_char, end_char, chunk_text_str));
            }
            // New chunk starts at next sentence.
            if let Some(&next_byte) = sentence_byte_starts.get(i + 1) {
                chunk_start_byte = next_byte;
                chunk_start_char = text[..next_byte].chars().count();
            }
            chunk_buf = String::new();
        } else if boundary {
            // chunk_buf too short — keep accumulating into next chunk.
        }
    }

    // If chunk_buf has a non-empty remainder that never flushed (e.g. fell short of min_chars),
    // append it to the last chunk or emit as its own if no prior chunks exist.
    if !chunk_buf.trim().is_empty() {
        if let Some(last) = chunks.last_mut() {
            last.2.push('\n');
            last.2.push_str(chunk_buf.trim());
        } else {
            let end_char = text.chars().count();
            chunks.push((0, end_char, chunk_buf.trim().to_string()));
        }
    }

    if chunks.is_empty() {
        chunk_text(text, max_chars, overlap)
    } else {
        chunks
    }
}

fn estimate_tokens(text: &str) -> i32 {
    let tokens = hsm_agent_context::approx_text_tokens(text);
    i32::try_from(tokens.max(1)).unwrap_or(i32::MAX)
}

pub(super) fn bytes_checksum(bytes: &[u8]) -> String {
    let mut hasher = Sha256::new();
    hasher.update(bytes);
    format!("{:x}", hasher.finalize())
}

fn strip_html_tags(html: &str) -> String {
    let mut out = String::with_capacity(html.len());
    // While `Some`, holds everything seen since the last unmatched '<'
    // (starting with that '<' itself), in case it turns out not to be a real
    // tag.
    let mut tag_buf: Option<String> = None;
    for ch in html.chars() {
        match ch {
            '<' => {
                // A pending buffer here means the previous '<' never found a
                // closing '>', so it was not a tag opener after all (common
                // in malformed/real-world HTML, e.g. an unescaped '<' in
                // visible or inline-script text): keep it as literal text
                // and start scanning fresh from this '<', instead of
                // latching "in a tag" indefinitely and silently dropping
                // everything up to the next stray '>' anywhere in the input.
                if let Some(buf) = tag_buf.take() {
                    out.push_str(&buf);
                }
                tag_buf = Some(String::from('<'));
            }
            '>' if tag_buf.is_some() => tag_buf = None,
            _ => match tag_buf.as_mut() {
                Some(buf) => buf.push(ch),
                None => out.push(ch),
            },
        }
    }
    // An unterminated tag at end-of-input is the same case: not a real tag,
    // so its text is not lost.
    if let Some(buf) = tag_buf {
        out.push_str(&buf);
    }
    out.lines()
        .map(str::trim)
        .filter(|line| !line.is_empty())
        .collect::<Vec<_>>()
        .join("\n")
}

fn json_to_pretty_text(raw: &str) -> String {
    serde_json::from_str::<Value>(raw)
        .ok()
        .and_then(|v| serde_json::to_string_pretty(&v).ok())
        .unwrap_or_else(|| raw.to_string())
}

fn csv_to_text(raw: &str, separator: char) -> String {
    let mut lines = raw.lines();
    let Some(header) = lines.next() else {
        return String::new();
    };
    let columns: Vec<&str> = header.split(separator).collect();
    let mut out = format!("Columns: {}\n\n", columns.join(" | "));
    for line in lines.take(80) {
        for (idx, value) in line.split(separator).enumerate() {
            if let Some(col) = columns.get(idx) {
                out.push_str(&format!("{col}: {} | ", value.trim()));
            }
        }
        out.push('\n');
    }
    out
}

fn fallback_binary_text(bytes: &[u8]) -> String {
    let text = String::from_utf8_lossy(bytes);
    let filtered = text
        .chars()
        .map(|ch| {
            if ch.is_control() && ch != '\n' && ch != '\t' {
                ' '
            } else {
                ch
            }
        })
        .collect::<String>();
    normalize_whitespace(&filtered)
}

async fn verify_company(pool: &PgPool, company_id: Uuid) -> Result<(), (StatusCode, Json<Value>)> {
    let exists: bool = sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM companies WHERE id = $1)")
        .bind(company_id)
        .fetch_one(pool)
        .await
        .map_err(|e| ingest_db_err("verify_company", &e))?;
    if exists {
        Ok(())
    } else {
        Err((
            StatusCode::NOT_FOUND,
            Json(json!({ "error": "company not found" })),
        ))
    }
}

async fn verify_company_agent(
    pool: &PgPool,
    company_id: Uuid,
    company_agent_id: Option<Uuid>,
) -> Result<(), (StatusCode, Json<Value>)> {
    let Some(agent_id) = company_agent_id else {
        return Ok(());
    };
    let exists: bool = sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM company_agents WHERE id = $1 AND company_id = $2)",
    )
    .bind(agent_id)
    .bind(company_id)
    .fetch_one(pool)
    .await
    .map_err(|e| ingest_db_err("verify_company_agent", &e))?;
    if exists {
        Ok(())
    } else {
        Err((
            StatusCode::BAD_REQUEST,
            Json(json!({ "error": "company_agent_id not in company" })),
        ))
    }
}

async fn company_home(pool: &PgPool, company_id: Uuid) -> Result<Option<String>, sqlx::Error> {
    sqlx::query_scalar("SELECT hsmii_home FROM companies WHERE id = $1")
        .bind(company_id)
        .fetch_optional(pool)
        .await
}

fn resolve_company_file_path(
    company_home: Option<&str>,
    raw_path: &str,
) -> Result<PathBuf, &'static str> {
    let raw = raw_path.trim();
    if raw.is_empty() {
        return Err("path required");
    }
    let path = StdPath::new(raw);
    if path.is_absolute() {
        return Err("absolute paths are not allowed");
    }
    let Some(home) = company_home else {
        return Err("relative file ingest requires company hsmii_home");
    };
    let base = std::fs::canonicalize(home).map_err(|_| "company hsmii_home is invalid")?;
    let joined = StdPath::new(home).join(path);
    let resolved = std::fs::canonicalize(&joined).map_err(|_| "file path does not exist")?;
    if !resolved.starts_with(&base) {
        return Err("path escapes company workspace");
    }
    Ok(resolved)
}

/// Transaction-bound core of `create_artifact_job`, so an ingest route can commit the artifact
/// row in the same transaction that revalidated its authority.
pub(super) async fn create_artifact_job_tx(
    tx: &mut Transaction<'_, Postgres>,
    company_id: Uuid,
    payload: &IngestArtifactPayload,
) -> Result<MemoryArtifactRow, sqlx::Error> {
    let parent_artifact_id = payload
        .metadata
        .get("parent_artifact_id")
        .and_then(Value::as_str)
        .map(Uuid::parse_str)
        .transpose()
        .map_err(|error| sqlx::Error::Protocol(format!("invalid parent artifact id: {error}")))?;
    sqlx::query_as::<_, MemoryArtifactRow>(
        r#"INSERT INTO memory_artifacts (
               company_id, parent_artifact_id, media_type, source_type, source_uri, title,
               extraction_provider, document_date, event_date, valid_from, valid_to,
               entity_type, entity_id, metadata
           ) VALUES (
               $1, $2, $3, $4, $5, $6,
               $7, $8, $9, $10, $11,
               $12, $13, $14::jsonb
           )
           RETURNING id, company_id, parent_artifact_id, memory_id, media_type, source_type, source_uri, storage_uri,
                     title, checksum, size_bytes, extraction_status, extraction_provider,
                     retry_count, last_error, document_date, event_date, valid_from, valid_to,
                     entity_type, entity_id, contains_pii, redacted_text, extracted_text,
                     metadata, created_at, updated_at"#,
    )
    .bind(company_id)
    .bind(parent_artifact_id)
    .bind(&payload.media_type)
    .bind(match payload.source_kind {
        IngestSourceKind::Web => "web",
        IngestSourceKind::File => "file",
        IngestSourceKind::Audio => "audio",
        IngestSourceKind::Image => "image",
    })
    .bind(payload.source_uri.as_deref())
    .bind(payload.title.as_deref())
    .bind(payload.provider.as_deref())
    .bind(payload.document_date)
    .bind(payload.event_date)
    .bind(payload.valid_from)
    .bind(payload.valid_to)
    .bind(payload.entity_type.as_deref())
    .bind(payload.entity_id.as_deref())
    .bind(SqlxJson(json!({
        "job_payload": payload,
    })))
    .fetch_one(&mut **tx)
    .await
}

async fn create_artifact_job(
    pool: &PgPool,
    company_id: Uuid,
    payload: &IngestArtifactPayload,
) -> Result<MemoryArtifactRow, sqlx::Error> {
    let mut tx = pool.begin().await?;
    let artifact = create_artifact_job_tx(&mut tx, company_id, payload).await?;
    tx.commit().await?;
    Ok(artifact)
}

pub(super) async fn enqueue_artifact_processing(pool: PgPool, artifact_id: Uuid) {
    tokio::spawn(async move {
        if let Err(err) = process_artifact_job(&pool, artifact_id).await {
            tracing::error!(target: "hsm.memory_engine", %artifact_id, error = %err, "artifact ingest failed");
        }
    });
}

async fn read_artifact_job_payload(
    pool: &PgPool,
    artifact_id: Uuid,
) -> Result<(MemoryArtifactRow, IngestArtifactPayload), anyhow::Error> {
    let artifact = sqlx::query_as::<_, MemoryArtifactRow>(
        r#"SELECT id, company_id, parent_artifact_id, memory_id, media_type, source_type, source_uri, storage_uri,
                  title, checksum, size_bytes, extraction_status, extraction_provider,
                  retry_count, last_error, document_date, event_date, valid_from, valid_to,
                  entity_type, entity_id, contains_pii, redacted_text, extracted_text,
                  metadata, created_at, updated_at
           FROM memory_artifacts
           WHERE id = $1"#,
    )
    .bind(artifact_id)
    .fetch_one(pool)
    .await?;
    let payload_val = artifact
        .metadata
        .0
        .get("job_payload")
        .cloned()
        .ok_or_else(|| anyhow::anyhow!("artifact missing job_payload metadata"))?;
    let payload = serde_json::from_value::<IngestArtifactPayload>(payload_val)?;
    Ok((artifact, payload))
}

async fn set_artifact_status(
    pool: &PgPool,
    artifact_id: Uuid,
    status: &str,
    last_error: Option<&str>,
) -> Result<(), sqlx::Error> {
    sqlx::query(
        r#"UPDATE memory_artifacts
           SET extraction_status = $2,
               last_error = $3,
               updated_at = NOW()
           WHERE id = $1"#,
    )
    .bind(artifact_id)
    .bind(status)
    .bind(last_error)
    .execute(pool)
    .await?;
    Ok(())
}

pub(super) async fn extract_text_from_web(url: &str) -> anyhow::Result<(Vec<u8>, String)> {
    let safe_url = validate_outbound_url(url).map_err(anyhow::Error::msg)?;
    let client = reqwest::Client::builder()
        .timeout(std::time::Duration::from_secs(30))
        .redirect(reqwest::redirect::Policy::none())
        .build()?;
    let resp = client.get(safe_url).send().await?;
    if resp.status().is_redirection() {
        anyhow::bail!("web ingest redirects are blocked by outbound policy");
    }
    if !resp.status().is_success() {
        anyhow::bail!("web ingest fetch failed with {}", resp.status());
    }
    if resp.content_length().unwrap_or(0) as usize > MAX_WEB_INGEST_BYTES {
        anyhow::bail!("web ingest response too large (max {MAX_WEB_INGEST_BYTES} bytes)");
    }
    let content_type = resp
        .headers()
        .get(reqwest::header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("")
        .to_ascii_lowercase();
    let bytes = resp.bytes().await?.to_vec();
    if bytes.len() > MAX_WEB_INGEST_BYTES {
        anyhow::bail!("web ingest response too large (max {MAX_WEB_INGEST_BYTES} bytes)");
    }
    let raw_text = String::from_utf8_lossy(&bytes).to_string();
    let text = if content_type.contains("html") {
        strip_html_tags(&raw_text)
    } else if content_type.contains("json") {
        json_to_pretty_text(&raw_text)
    } else {
        normalize_whitespace(&raw_text)
    };
    Ok((bytes, truncate_chars(&text, max_ingest_chars())))
}

async fn extract_text_from_file(
    company_home: Option<&str>,
    raw_path: &str,
    override_text: Option<&str>,
) -> anyhow::Result<(String, Vec<u8>, String)> {
    if let Some(text) = override_text.map(str::trim).filter(|s| !s.is_empty()) {
        return Ok((
            raw_path.to_string(),
            Vec::new(),
            truncate_chars(text, max_ingest_chars()),
        ));
    }
    let resolved = resolve_company_file_path(company_home, raw_path).map_err(anyhow::Error::msg)?;
    let bytes = fs::read(&resolved).await?;
    let extension = resolved
        .extension()
        .and_then(|ext| ext.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();
    let raw_lossy = String::from_utf8_lossy(&bytes).to_string();
    let text = match extension.as_str() {
        "md" | "txt" | "rs" | "ts" | "tsx" | "js" | "jsx" | "py" | "toml" | "yaml" | "yml" => {
            normalize_whitespace(&raw_lossy)
        }
        "json" => json_to_pretty_text(&raw_lossy),
        "csv" => csv_to_text(&raw_lossy, ','),
        "tsv" => csv_to_text(&raw_lossy, '\t'),
        "html" | "htm" => strip_html_tags(&raw_lossy),
        "pdf" => super::document_parse::extract_pdf(&bytes)
            .map(|r| normalize_whitespace(&r.text))
            .map_err(anyhow::Error::msg)?,
        ext if super::document_parse::is_officemd_extension(ext) => {
            super::document_parse::extract_officemd(&bytes, ext)
                .map(|r| normalize_whitespace(&r.text))
                .map_err(anyhow::Error::msg)?
        }
        ext if super::document_parse::is_liteparse_extension(ext) && ext != "pdf" => {
            super::document_parse::extract_liteparse(&bytes, ext)
                .map(|r| normalize_whitespace(&r.text))
                .map_err(anyhow::Error::msg)?
        }
        _ => fallback_binary_text(&bytes),
    };
    Ok((
        resolved.to_string_lossy().to_string(),
        bytes,
        truncate_chars(&text, max_ingest_chars()),
    ))
}

fn build_artifact_title(payload: &IngestArtifactPayload, fallback_text: &str) -> String {
    if let Some(title) = payload
        .title
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        return title.to_string();
    }
    if let Some(source_uri) = payload.source_uri.as_deref() {
        let last = source_uri.rsplit('/').next().unwrap_or(source_uri).trim();
        if !last.is_empty() {
            return truncate_chars(last, 140);
        }
    }
    let first_line = fallback_text
        .lines()
        .next()
        .unwrap_or("Imported memory")
        .trim();
    if first_line.is_empty() {
        "Imported memory".to_string()
    } else {
        truncate_chars(first_line, 140)
    }
}

async fn persist_memory_from_artifact(
    pool: &PgPool,
    artifact: &MemoryArtifactRow,
    payload: &IngestArtifactPayload,
    extracted_text: &str,
    checksum: Option<&str>,
    size_bytes: Option<i64>,
) -> anyhow::Result<(Uuid, Vec<(Uuid, String)>)> {
    let title = build_artifact_title(payload, extracted_text);
    let scope = normalize_scope(payload.scope.as_deref()).map_err(anyhow::Error::msg)?;
    let kind = normalize_memory_kind(payload.kind.as_deref()).map_err(anyhow::Error::msg)?;
    let cleaned = normalize_whitespace(extracted_text);
    let (contains_pii, redacted) = redact_sensitive_text(&cleaned);
    let retrieval_body = redacted.as_deref().unwrap_or(&cleaned);
    let summary_source = truncate_chars(retrieval_body, 8_000);
    let (summary_l0, summary_l1) = derive_summary_l0_l1(&title, &summary_source);
    // Semantic chunking splits on embedding-similarity boundaries instead of
    // character positions.  Enable via HSM_MEMORY_SEMANTIC_CHUNKING=true.
    // Falls back to character-boundary chunking on any Ollama error.
    let semantic_threshold: f32 = std::env::var("HSM_MEMORY_SEMANTIC_THRESHOLD")
        .ok()
        .and_then(|s| s.trim().parse().ok())
        .unwrap_or(0.7);
    let chunks = if std::env::var("HSM_MEMORY_SEMANTIC_CHUNKING")
        .map(|s| {
            matches!(
                s.trim().to_ascii_lowercase().as_str(),
                "1" | "true" | "yes" | "on"
            )
        })
        .unwrap_or(false)
    {
        semantic_chunk_text(
            &summary_source,
            DEFAULT_CHUNK_CHARS / 4, // min_chars — avoid tiny orphan chunks
            max_chunk_chars(),
            chunk_overlap_chars(),
            semantic_threshold,
        )
        .await
    } else {
        chunk_text(&summary_source, max_chunk_chars(), chunk_overlap_chars())
    };

    let context_key = context_key_from_tags(&payload.tags);
    let artifact_type =
        artifact_type_from_tags(&payload.tags).unwrap_or_else(|| "general".to_string());

    let mut tx = pool.begin().await?;
    // Extraction may finish after an operator withdrew the linked capture.
    // Own the live artifact before writing any candidate/current memory so a
    // deleted source cannot be resurrected by a stale background job.
    let live_artifact: Option<Uuid> = sqlx::query_scalar(
        "SELECT id FROM memory_artifacts WHERE company_id=$1 AND id=$2 FOR UPDATE",
    )
    .bind(artifact.company_id)
    .bind(artifact.id)
    .fetch_optional(&mut *tx)
    .await?;
    anyhow::ensure!(live_artifact.is_some(), "memory capture was removed");
    let chunk_count = i32::try_from(chunks.len()).unwrap_or(i32::MAX);
    let mut mem_req = super::memory_arbitrator::MemoryWriteRequest {
        company_id: artifact.company_id,
        scope: scope.clone(),
        company_agent_id: payload.company_agent_id,
        project_id: None,
        title: title.clone(),
        body: cleaned.clone(),
        tags: payload.tags.clone(),
        source: format!("ingest:{}", artifact.source_type),
        kind: Some(kind.clone()),
        context_key: context_key.clone(),
        artifact_type: Some(artifact_type.clone()),
        summary_l0: summary_l0.clone(),
        summary_l1: summary_l1.clone(),
        source_type: Some(artifact.source_type.clone()),
        source_uri: artifact.source_uri.clone(),
        entity_type: payload.entity_type.clone(),
        entity_id: payload.entity_id.clone(),
        provenance: super::memory_arbitrator::MemoryWriteProvenance {
            written_by: Some("memory_engine".into()),
            ..Default::default()
        },
        admission: crate::company_os::memory_arbitrator::MemoryWriteAdmission::RequireReview,
        is_latest: None,
        ingest: Some(super::memory_arbitrator::MemoryIngestExtra {
            document_date: payload.document_date,
            event_date: payload.event_date,
            valid_from: payload.valid_from,
            valid_to: payload.valid_to,
            contains_pii,
            redacted_body: redacted.clone(),
            chunk_count,
        }),
        supersession: None,
    };
    let memory_id = match super::memory_arbitrator::write_memory_tx(&mut tx, &mut mem_req).await? {
        super::memory_arbitrator::MemoryWriteTxOutcome::Stored { memory_id, .. } => memory_id,
        super::memory_arbitrator::MemoryWriteTxOutcome::Denied { denial } => {
            let denial_error = denial.error();
            super::memory_arbitrator::rollback_and_persist_memory_denial(pool, tx, denial).await?;
            return Err(denial_error.into());
        }
    };

    sqlx::query(
        r#"UPDATE memory_artifacts
           SET memory_id = $2,
               checksum = COALESCE($3, checksum),
               size_bytes = COALESCE($4, size_bytes),
               extracted_text = $5,
               redacted_text = $6,
               contains_pii = $7,
               extraction_status = 'summarized',
               updated_at = NOW()
           WHERE id = $1"#,
    )
    .bind(artifact.id)
    .bind(memory_id)
    .bind(checksum)
    .bind(size_bytes)
    .bind(&cleaned)
    .bind(redacted.as_deref())
    .bind(contains_pii)
    .execute(&mut *tx)
    .await?;

    sqlx::query(
        r#"UPDATE company_memory_entries
           SET primary_artifact_id = $2
           WHERE id = $1"#,
    )
    .bind(memory_id)
    .bind(artifact.id)
    .execute(&mut *tx)
    .await?;

    let modality = artifact.media_type.clone();
    let mut embed_queue = Vec::new();
    for (idx, (start_offset, end_offset, text)) in chunks.into_iter().enumerate() {
        let chunk_text = text.trim().to_string();
        if chunk_text.is_empty() {
            continue;
        }
        let (chunk_l0, chunk_l1) =
            derive_summary_l0_l1(&title, &truncate_chars(&chunk_text, 2_500));
        let chunk_pii = redact_sensitive_text(&chunk_text);
        let chunk_row_id: Uuid = sqlx::query_scalar(
            r#"INSERT INTO memory_chunks (
                   company_id, artifact_id, memory_id, chunk_index, text, summary_l0, summary_l1,
                   token_count, modality, start_offset, end_offset, document_date, event_date,
                   valid_from, valid_to, entity_type, entity_id, source_range, contains_pii, redacted_text,
                   context_key, artifact_type
               ) VALUES (
                   $1, $2, $3, $4, $5, $6, $7,
                   $8, $9, $10, $11, $12, $13,
                   $14, $15, $16, $17, $18::jsonb, $19, $20,
                   $21, $22
               )
               RETURNING id"#,
        )
        .bind(artifact.company_id)
        .bind(artifact.id)
        .bind(memory_id)
        .bind(i32::try_from(idx).unwrap_or(i32::MAX))
        .bind(&chunk_text)
        .bind(&chunk_l0)
        .bind(&chunk_l1)
        .bind(estimate_tokens(&chunk_text))
        .bind(&modality)
        .bind(i32::try_from(start_offset).ok())
        .bind(i32::try_from(end_offset).ok())
        .bind(payload.document_date)
        .bind(payload.event_date)
        .bind(payload.valid_from)
        .bind(payload.valid_to)
        .bind(payload.entity_type.as_deref())
        .bind(payload.entity_id.as_deref())
        .bind(SqlxJson(json!({
            "start_char": start_offset,
            "end_char": end_offset,
        })))
        .bind(chunk_pii.0)
        .bind(chunk_pii.1.as_deref())
        .bind(context_key.as_deref())
        .bind(&artifact_type)
        .fetch_one(&mut *tx)
        .await?;
        let embed_source = match RetrievalSurface::from_param_and_env(None) {
            RetrievalSurface::L0L1 => {
                text_for_embedding_l0_l1(&title, chunk_l0.as_deref(), chunk_l1.as_deref())
            }
            RetrievalSurface::Full => chunk_pii
                .1
                .unwrap_or_else(|| chunk_text.clone())
                .chars()
                .take(6_000)
                .collect(),
        };
        if !embed_source.trim().is_empty() {
            embed_queue.push((chunk_row_id, embed_source));
        }
    }

    sqlx::query(
        r#"UPDATE memory_artifacts
           SET extraction_status = 'indexed',
               updated_at = NOW()
           WHERE id = $1"#,
    )
    .bind(artifact.id)
    .execute(&mut *tx)
    .await?;

    tx.commit().await?;
    super::memory_arbitrator::spawn_memory_embed(pool, memory_id, title, cleaned);
    Ok((memory_id, embed_queue))
}

fn push_extractive_fact_candidate(facts: &mut Vec<String>, candidate: &str) {
    let candidate = candidate.trim();
    let length = candidate.chars().count();
    if !(40..=600).contains(&length)
        || facts.len() >= 24
        || facts.iter().any(|existing| existing == candidate)
    {
        return;
    }
    facts.push(candidate.to_string());
}

fn extractive_fact_candidates(text: &str) -> Vec<String> {
    let characters: Vec<(usize, char)> = text.char_indices().collect();
    let mut facts = Vec::new();
    let mut segment_start = 0;
    for (position, (byte_start, ch)) in characters.iter().enumerate() {
        let byte_end = *byte_start + ch.len_utf8();
        let sentence_end = matches!(*ch, '.' | '!' | '?')
            && characters
                .get(position + 1)
                .is_some_and(|(_, next)| next.is_whitespace());
        if *ch == '\n' || sentence_end {
            push_extractive_fact_candidate(&mut facts, &text[segment_start..byte_end]);
            segment_start = byte_end;
            if facts.len() >= 24 {
                break;
            }
        }
    }
    if facts.len() < 24 && segment_start < text.len() {
        push_extractive_fact_candidate(&mut facts, &text[segment_start..]);
    }
    facts
}

async fn persist_watched_source_artifact(
    pool: &PgPool,
    artifact: &MemoryArtifactRow,
    payload: &IngestArtifactPayload,
    extracted_text: &str,
    checksum: Option<&str>,
    size_bytes: Option<i64>,
) -> anyhow::Result<usize> {
    let cleaned = normalize_whitespace(extracted_text);
    let (contains_pii, redacted_text) = redact_sensitive_text(&cleaned);
    let candidate_source = redacted_text.as_deref().unwrap_or(&cleaned);
    let facts = extractive_fact_candidates(candidate_source);
    let title = build_artifact_title(payload, &cleaned);
    let watch_id = payload
        .metadata
        .get("watch_id")
        .and_then(Value::as_str)
        .and_then(|value| Uuid::parse_str(value).ok())
        .ok_or_else(|| anyhow::anyhow!("watched source payload is missing watch_id"))?;
    let context_key = context_key_from_tags(&payload.tags);
    let artifact_type =
        artifact_type_from_tags(&payload.tags).unwrap_or_else(|| "general".to_string());
    let mut tx =
        company_os_core::database::begin_tenant_transaction(pool, artifact.company_id).await?;

    for (index, fact) in facts.iter().enumerate() {
        let candidate_title = format!("{} — fact {}", title, index + 1);
        let (summary_l0, summary_l1) = derive_summary_l0_l1(&candidate_title, fact);
        let mut tags = payload.tags.clone();
        tags.push("extractive_fact_candidate".to_string());
        tags.push(format!("memory_artifact:{}", artifact.id));
        tags.push(format!("memory_source_watch:{watch_id}"));
        let mut request = super::memory_arbitrator::MemoryWriteRequest {
            admission: super::memory_arbitrator::MemoryWriteAdmission::RequireReview,
            company_id: artifact.company_id,
            scope: "shared".to_string(),
            company_agent_id: None,
            project_id: None,
            title: candidate_title,
            body: fact.clone(),
            tags,
            source: "memory_source_watch".to_string(),
            kind: Some("general".to_string()),
            context_key: context_key.clone(),
            artifact_type: Some(artifact_type.clone()),
            summary_l0,
            summary_l1,
            source_type: Some("import".to_string()),
            source_uri: payload.source_uri.clone(),
            entity_type: Some("memory_artifact_version".to_string()),
            entity_id: Some(artifact.id.to_string()),
            provenance: super::memory_arbitrator::MemoryWriteProvenance {
                written_by: Some("memory_source_watch".to_string()),
                ..Default::default()
            },
            is_latest: None,
            ingest: None,
            supersession: None,
        };
        match super::memory_arbitrator::write_memory_tx(&mut tx, &mut request).await? {
            super::memory_arbitrator::MemoryWriteTxOutcome::Stored { .. } => {
                anyhow::bail!("watched source fact bypassed human review");
            }
            super::memory_arbitrator::MemoryWriteTxOutcome::Denied { denial } => {
                super::memory_arbitrator::retain_memory_candidate_tx(&mut tx, &denial).await?;
            }
        }
    }

    let metadata = SqlxJson(json!({
        "watched_source": true,
        "watch_id": watch_id,
        "parent_artifact_id": artifact.parent_artifact_id,
        "source_checksum": checksum,
        "candidate_count": facts.len(),
    }));
    let updated = sqlx::query(
        r#"UPDATE memory_artifacts
           SET memory_id=NULL, checksum=$3, size_bytes=$4, extracted_text=$5,
               redacted_text=$6, contains_pii=$7, extraction_status='indexed',
               metadata=$8, updated_at=NOW()
           WHERE company_id=$1 AND id=$2"#,
    )
    .bind(artifact.company_id)
    .bind(artifact.id)
    .bind(checksum)
    .bind(size_bytes)
    .bind(&cleaned)
    .bind(redacted_text.as_deref())
    .bind(contains_pii)
    .bind(metadata)
    .execute(&mut *tx)
    .await?;
    if updated.rows_affected() != 1 {
        anyhow::bail!("watched source artifact disappeared before indexing");
    }
    tx.commit().await?;
    Ok(facts.len())
}
async fn process_artifact_job(pool: &PgPool, artifact_id: Uuid) -> anyhow::Result<()> {
    let permit = ingest_semaphore().acquire_owned().await?;
    let (artifact, payload) = read_artifact_job_payload(pool, artifact_id).await?;
    set_artifact_status(pool, artifact_id, "extracting", None).await?;

    let extraction: anyhow::Result<(Option<String>, Option<i64>, String)> = async {
        match payload.source_kind {
            IngestSourceKind::Web => {
                if payload
                    .metadata
                    .get("watched_source")
                    .and_then(Value::as_bool)
                    == Some(true)
                {
                    let text = payload
                        .extracted_text
                        .as_deref()
                        .map(str::trim)
                        .filter(|text| !text.is_empty())
                        .ok_or_else(|| anyhow::anyhow!("watched source payload is missing text"))?;
                    let checksum = payload
                        .metadata
                        .get("source_checksum")
                        .and_then(Value::as_str)
                        .ok_or_else(|| {
                            anyhow::anyhow!("watched source payload is missing checksum")
                        })?;
                    let size_bytes = payload
                        .metadata
                        .get("source_size_bytes")
                        .and_then(Value::as_i64)
                        .ok_or_else(|| {
                            anyhow::anyhow!("watched source payload is missing byte size")
                        })?;
                    Ok((
                        Some(checksum.to_string()),
                        Some(size_bytes),
                        truncate_chars(text, max_ingest_chars()),
                    ))
                } else {
                    let source_uri = payload
                        .source_uri
                        .as_deref()
                        .ok_or_else(|| anyhow::anyhow!("url required"))?;
                    let (bytes, text) = extract_text_from_web(source_uri).await?;
                    Ok((
                        Some(bytes_checksum(&bytes)),
                        Some(i64::try_from(bytes.len()).unwrap_or(i64::MAX)),
                        text,
                    ))
                }
            }
            IngestSourceKind::File => {
                let path = payload
                    .file_path
                    .as_deref()
                    .ok_or_else(|| anyhow::anyhow!("file path required"))?;
                let home = company_home(pool, artifact.company_id).await?;
                let (resolved, bytes, text) = extract_text_from_file(
                    home.as_deref(),
                    path,
                    payload.extracted_text.as_deref(),
                )
                .await?;
                sqlx::query("UPDATE memory_artifacts SET storage_uri = $2 WHERE id = $1")
                    .bind(artifact_id)
                    .bind(&resolved)
                    .execute(pool)
                    .await?;
                Ok((
                    if bytes.is_empty() {
                        None
                    } else {
                        Some(bytes_checksum(&bytes))
                    },
                    if bytes.is_empty() {
                        None
                    } else {
                        Some(i64::try_from(bytes.len()).unwrap_or(i64::MAX))
                    },
                    text,
                ))
            }
            IngestSourceKind::Audio | IngestSourceKind::Image => {
                let text = payload
                    .extracted_text
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .ok_or_else(|| anyhow::anyhow!("extracted_text required for this modality"))?;
                Ok((
                    None,
                    Some(i64::try_from(text.len()).unwrap_or(i64::MAX)),
                    truncate_chars(text, max_ingest_chars()),
                ))
            }
        }
    }
    .await;

    match extraction {
        Ok((checksum, size_bytes, extracted_text)) => {
            set_artifact_status(pool, artifact_id, "chunked", None).await?;
            if payload
                .metadata
                .get("watched_source")
                .and_then(Value::as_bool)
                == Some(true)
            {
                let candidate_count = match persist_watched_source_artifact(
                    pool,
                    &artifact,
                    &payload,
                    &extracted_text,
                    checksum.as_deref(),
                    size_bytes,
                )
                .await
                {
                    Ok(count) => count,
                    Err(error) => {
                        let message = truncate_chars(&error.to_string(), 600);
                        set_artifact_status(pool, artifact_id, "retry_waiting", Some(&message))
                            .await?;
                        return Err(error);
                    }
                };
                crate::telemetry::client().record_technical(
                    "company.memory.source_refresh.completed",
                    json!({
                        "artifact_id": artifact_id,
                        "company_id": artifact.company_id,
                        "parent_artifact_id": artifact.parent_artifact_id,
                        "candidate_count": candidate_count,
                    }),
                );
                drop(permit);
                return Ok(());
            }
            let (memory_id, chunk_embeddings) = persist_memory_from_artifact(
                pool,
                &artifact,
                &payload,
                &extracted_text,
                checksum.as_deref(),
                size_bytes,
            )
            .await?;
            let title = build_artifact_title(&payload, &extracted_text);
            let body = extracted_text.chars().take(12_000).collect::<String>();
            let pool_embed = pool.clone();
            tokio::spawn(async move {
                hybrid::embed_row_after_write(pool_embed.clone(), memory_id, title, body).await;
                hybrid::embed_chunks_after_write(pool_embed, chunk_embeddings).await;
            });
            crate::telemetry::client().record_technical(
                "company.memory.ingest.completed",
                json!({
                    "artifact_id": artifact_id,
                    "company_id": artifact.company_id,
                    "source_type": artifact.source_type,
                    "media_type": artifact.media_type,
                    "memory_id": memory_id,
                }),
            );
        }
        Err(error) => {
            let next_retry = artifact.retry_count + 1;
            let status = if next_retry >= MAX_RETRIES {
                "dead_letter"
            } else {
                "retry_waiting"
            };
            sqlx::query(
                r#"UPDATE memory_artifacts
                   SET extraction_status = $2,
                       retry_count = retry_count + 1,
                       last_error = $3,
                       updated_at = NOW()
                   WHERE id = $1"#,
            )
            .bind(artifact_id)
            .bind(status)
            .bind(truncate_chars(&error.to_string(), 600))
            .execute(pool)
            .await?;
            crate::telemetry::client().record_technical(
                "company.memory.ingest.failed",
                json!({
                    "artifact_id": artifact_id,
                    "company_id": artifact.company_id,
                    "source_type": artifact.source_type,
                    "media_type": artifact.media_type,
                    "status": status,
                    "retry_count": next_retry,
                }),
            );
        }
    }
    drop(permit);
    Ok(())
}

/// Queue ingest for a file already stored under the company `hsmii_home` workspace.
pub async fn enqueue_workspace_file_ingest(
    pool: &PgPool,
    company_id: Uuid,
    rel_path: &str,
    extracted_text: Option<String>,
) -> Result<Value, sqlx::Error> {
    let raw_path = rel_path.trim();
    let media_type = StdPath::new(raw_path)
        .extension()
        .and_then(|ext| ext.to_str())
        .map(|ext| ext.to_ascii_lowercase())
        .unwrap_or_else(|| "text".to_string());
    let payload = IngestArtifactPayload {
        source_kind: IngestSourceKind::File,
        scope: Some("shared".to_string()),
        company_agent_id: None,
        title: None,
        tags: vec![],
        kind: None,
        source_uri: Some(raw_path.to_string()),
        file_path: Some(raw_path.to_string()),
        media_type,
        provider: Some("workspace_upload".to_string()),
        extracted_text,
        metadata: json!({ "origin": "workspace_upload" }),
        document_date: None,
        event_date: None,
        valid_from: None,
        valid_to: None,
        entity_type: None,
        entity_id: None,
    };
    let artifact = create_artifact_job(pool, company_id, &payload).await?;
    enqueue_artifact_processing(pool.clone(), artifact.id).await;
    Ok(json!({
        "artifact": artifact,
        "queued": true,
    }))
}

async fn create_and_enqueue(
    st: &ConsoleState,
    headers: &HeaderMap,
    admission: &super::http_api::VerifiedMutationAdmission,
    company_id: Uuid,
    payload: IngestArtifactPayload,
) -> Result<(StatusCode, Json<Value>), (StatusCode, Json<Value>)> {
    let Some(ref pool) = st.company_db else {
        return Err(no_db());
    };
    // Read-only prechecks run before the transaction opens, so they never need a second
    // connection while the handler already holds one.
    verify_company(pool, company_id).await?;
    let scope = normalize_scope(payload.scope.as_deref())
        .map_err(|e| (StatusCode::BAD_REQUEST, Json(json!({ "error": e }))))?;
    if scope == "agent" && payload.company_agent_id.is_none() {
        return Err((
            StatusCode::BAD_REQUEST,
            Json(json!({ "error": "company_agent_id required for agent scope" })),
        ));
    }
    verify_company_agent(pool, company_id, payload.company_agent_id).await?;
    let mut tx = pool
        .begin()
        .await
        .map_err(|e| ingest_db_err("create_artifact_job", &e))?;
    admission.require_company(company_id)?;
    super::http_api::lock_mutation_authority_tx(
        &mut tx,
        company_id,
        super::work_package_governance::SCOPE_MEMORY,
    )
    .await?;
    let (actor, governance) = super::http_api::revalidate_mutation_admission_tx(
        &mut tx,
        headers,
        admission,
        super::work_package_governance::SCOPE_MEMORY,
    )
    .await?;
    let artifact = create_artifact_job_tx(&mut tx, company_id, &payload)
        .await
        .map_err(|e| ingest_db_err("create_artifact_job", &e))?;

    super::tool_catalog::record_governed_receipt_tx(
        &mut tx,
        company_id,
        &actor,
        "memory_artifact_ingest_queued",
        "memory_artifact",
        &artifact.id.to_string(),
        json!({
            "source_type": &artifact.source_type,
            "media_type": &artifact.media_type,
            "provider": &artifact.extraction_provider,
            "scope": payload.scope,
        }),
        &governance,
    )
    .await?;
    tx.commit()
        .await
        .map_err(|e| ingest_db_err("create_artifact_job", &e))?;
    // Enqueue only AFTER the commit: the background worker uses its own connection and would not
    // see an artifact that is still uncommitted.
    enqueue_artifact_processing(pool.clone(), artifact.id).await;
    Ok((
        StatusCode::ACCEPTED,
        Json(json!({
            "artifact": artifact,
            "queued": true,
        })),
    ))
}

async fn post_ingest_web(
    State(st): State<ConsoleState>,
    Path(company_id): Path<Uuid>,
    headers: HeaderMap,
    Extension(admission): Extension<super::http_api::VerifiedMutationAdmission>,
    Json(body): Json<IngestWebBody>,
) -> Result<(StatusCode, Json<Value>), (StatusCode, Json<Value>)> {
    let url = body.url.trim();
    if url.is_empty() {
        return Err((
            StatusCode::BAD_REQUEST,
            Json(json!({ "error": "url required" })),
        ));
    }
    create_and_enqueue(
        &st,
        &headers,
        &admission,
        company_id,
        IngestArtifactPayload {
            source_kind: IngestSourceKind::Web,
            scope: body.scope,
            company_agent_id: body.company_agent_id,
            title: body.title,
            tags: body.tags,
            kind: body.kind,
            source_uri: Some(url.to_string()),
            file_path: None,
            media_type: "web".to_string(),
            provider: Some("http_fetch".to_string()),
            extracted_text: None,
            metadata: json!({}),
            document_date: body.document_date,
            event_date: body.event_date,
            valid_from: body.valid_from,
            valid_to: body.valid_to,
            entity_type: body.entity_type,
            entity_id: body.entity_id,
        },
    )
    .await
}

async fn post_ingest_file(
    State(st): State<ConsoleState>,
    Path(company_id): Path<Uuid>,
    headers: HeaderMap,
    Extension(admission): Extension<super::http_api::VerifiedMutationAdmission>,
    Json(body): Json<IngestFileBody>,
) -> Result<(StatusCode, Json<Value>), (StatusCode, Json<Value>)> {
    let raw_path = body.path.trim();
    if raw_path.is_empty() {
        return Err((
            StatusCode::BAD_REQUEST,
            Json(json!({ "error": "path required" })),
        ));
    }
    let media_type = StdPath::new(raw_path)
        .extension()
        .and_then(|ext| ext.to_str())
        .map(|ext| ext.to_ascii_lowercase())
        .unwrap_or_else(|| "text".to_string());
    create_and_enqueue(
        &st,
        &headers,
        &admission,
        company_id,
        IngestArtifactPayload {
            source_kind: IngestSourceKind::File,
            scope: body.scope,
            company_agent_id: body.company_agent_id,
            title: body.title,
            tags: body.tags,
            kind: body.kind,
            source_uri: Some(raw_path.to_string()),
            file_path: Some(raw_path.to_string()),
            media_type,
            provider: Some("filesystem".to_string()),
            extracted_text: body.extracted_text,
            metadata: json!({}),
            document_date: body.document_date,
            event_date: body.event_date,
            valid_from: body.valid_from,
            valid_to: body.valid_to,
            entity_type: body.entity_type,
            entity_id: body.entity_id,
        },
    )
    .await
}

async fn post_ingest_audio(
    State(st): State<ConsoleState>,
    Path(company_id): Path<Uuid>,
    headers: HeaderMap,
    Extension(admission): Extension<super::http_api::VerifiedMutationAdmission>,
    Json(body): Json<IngestModalBody>,
) -> Result<(StatusCode, Json<Value>), (StatusCode, Json<Value>)> {
    if body.extracted_text.trim().is_empty() {
        return Err((
            StatusCode::BAD_REQUEST,
            Json(json!({ "error": "extracted_text required" })),
        ));
    }
    create_and_enqueue(
        &st,
        &headers,
        &admission,
        company_id,
        IngestArtifactPayload {
            source_kind: IngestSourceKind::Audio,
            scope: body.scope,
            company_agent_id: body.company_agent_id,
            title: body.title,
            tags: body.tags,
            kind: body.kind,
            source_uri: body.source_uri,
            file_path: None,
            media_type: "audio".to_string(),
            provider: body.provider,
            extracted_text: Some(body.extracted_text),
            metadata: json!({}),
            document_date: body.document_date,
            event_date: body.event_date,
            valid_from: body.valid_from,
            valid_to: body.valid_to,
            entity_type: body.entity_type,
            entity_id: body.entity_id,
        },
    )
    .await
}

async fn post_ingest_image(
    State(st): State<ConsoleState>,
    Path(company_id): Path<Uuid>,
    headers: HeaderMap,
    Extension(admission): Extension<super::http_api::VerifiedMutationAdmission>,
    Json(body): Json<IngestModalBody>,
) -> Result<(StatusCode, Json<Value>), (StatusCode, Json<Value>)> {
    if body.extracted_text.trim().is_empty() {
        return Err((
            StatusCode::BAD_REQUEST,
            Json(json!({ "error": "extracted_text required" })),
        ));
    }
    create_and_enqueue(
        &st,
        &headers,
        &admission,
        company_id,
        IngestArtifactPayload {
            source_kind: IngestSourceKind::Image,
            scope: body.scope,
            company_agent_id: body.company_agent_id,
            title: body.title,
            tags: body.tags,
            kind: body.kind,
            source_uri: body.source_uri,
            file_path: None,
            media_type: "image".to_string(),
            provider: body.provider,
            extracted_text: Some(body.extracted_text),
            metadata: json!({}),
            document_date: body.document_date,
            event_date: body.event_date,
            valid_from: body.valid_from,
            valid_to: body.valid_to,
            entity_type: body.entity_type,
            entity_id: body.entity_id,
        },
    )
    .await
}

async fn list_memory_artifacts(
    State(st): State<ConsoleState>,
    Path(company_id): Path<Uuid>,
    Query(query): Query<ArtifactListQuery>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let Some(ref pool) = st.company_db else {
        return Err(no_db());
    };
    verify_company(pool, company_id).await?;
    let limit = query.limit.unwrap_or(100).clamp(1, 500);
    let rows = sqlx::query_as::<_, MemoryArtifactRow>(
        r#"SELECT id, company_id, parent_artifact_id, memory_id, media_type, source_type, source_uri, storage_uri,
                  title, checksum, size_bytes, extraction_status, extraction_provider,
                  retry_count, last_error, document_date, event_date, valid_from, valid_to,
                  entity_type, entity_id, contains_pii, redacted_text, extracted_text,
                  metadata, created_at, updated_at
           FROM memory_artifacts
           WHERE company_id = $1
             AND ($2::text IS NULL OR extraction_status = $2)
           ORDER BY created_at DESC
           LIMIT $3"#,
    )
    .bind(company_id)
    .bind(query.status.as_deref())
    .bind(limit)
    .fetch_all(pool)
    .await
    .map_err(|e| ingest_db_err("list_memory_artifacts", &e))?;
    Ok(Json(json!({ "artifacts": rows })))
}

async fn get_memory_artifact(
    State(st): State<ConsoleState>,
    Path((company_id, artifact_id)): Path<(Uuid, Uuid)>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let Some(ref pool) = st.company_db else {
        return Err(no_db());
    };
    let artifact = sqlx::query_as::<_, MemoryArtifactRow>(
        r#"SELECT id, company_id, parent_artifact_id, memory_id, media_type, source_type, source_uri, storage_uri,
                  title, checksum, size_bytes, extraction_status, extraction_provider,
                  retry_count, last_error, document_date, event_date, valid_from, valid_to,
                  entity_type, entity_id, contains_pii, redacted_text, extracted_text,
                  metadata, created_at, updated_at
           FROM memory_artifacts
           WHERE company_id = $1 AND id = $2"#,
    )
    .bind(company_id)
    .bind(artifact_id)
    .fetch_optional(pool)
    .await
    .map_err(|e| ingest_db_err("get_memory_artifact", &e))?;
    let Some(artifact) = artifact else {
        return Err((
            StatusCode::NOT_FOUND,
            Json(json!({ "error": "artifact not found" })),
        ));
    };
    let chunks = sqlx::query_as::<_, MemoryChunkRow>(
        r#"SELECT id, artifact_id, memory_id, chunk_index, text, summary_l0, summary_l1, token_count,
                  modality, page_number, time_start_ms, time_end_ms, entity_type, entity_id,
                  document_date, event_date, valid_from, valid_to, source_range, contains_pii, redacted_text
           FROM memory_chunks
           WHERE company_id = $1 AND artifact_id = $2
           ORDER BY chunk_index"#,
    )
    .bind(company_id)
    .bind(artifact_id)
    .fetch_all(pool)
    .await
    .map_err(|e| ingest_db_err("get_memory_artifact_chunks", &e))?;
    Ok(Json(json!({
        "artifact": artifact,
        "chunks": chunks,
    })))
}

async fn post_retry_artifact(
    State(st): State<ConsoleState>,
    Path((company_id, artifact_id)): Path<(Uuid, Uuid)>,
    headers: HeaderMap,
    Extension(admission): Extension<super::http_api::VerifiedMutationAdmission>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let Some(ref pool) = st.company_db else {
        return Err(no_db());
    };
    let mut tx = pool.begin().await.map_err(|error| {
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "error": error.to_string() })),
        )
    })?;
    admission.require_company(company_id)?;
    super::http_api::lock_mutation_authority_tx(
        &mut tx,
        company_id,
        super::work_package_governance::SCOPE_MEMORY,
    )
    .await?;
    let (actor, governance) = super::http_api::revalidate_mutation_admission_tx(
        &mut tx,
        &headers,
        &admission,
        super::work_package_governance::SCOPE_MEMORY,
    )
    .await?;
    let updated: Option<Uuid> = sqlx::query_scalar(
        r#"UPDATE memory_artifacts
           SET extraction_status = 'queued',
               last_error = NULL,
               updated_at = NOW()
           WHERE company_id = $1 AND id = $2
             AND extraction_status IN ('retry_waiting', 'failed', 'dead_letter')
           RETURNING id"#,
    )
    .bind(company_id)
    .bind(artifact_id)
    .fetch_optional(&mut *tx)
    .await
    .map_err(|e| ingest_db_err("post_retry_artifact", &e))?;
    let Some(updated_id) = updated else {
        return Err((
            StatusCode::BAD_REQUEST,
            Json(json!({ "error": "artifact not retryable" })),
        ));
    };
    super::tool_catalog::record_governed_receipt_tx(
        &mut tx,
        company_id,
        &actor,
        "memory_artifact_retry_queued",
        "memory_artifact",
        &updated_id.to_string(),
        json!({ "artifact_id": updated_id }),
        &governance,
    )
    .await?;
    tx.commit().await.map_err(|error| {
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "error": error.to_string() })),
        )
    })?;
    enqueue_artifact_processing(pool.clone(), artifact_id).await;
    Ok(Json(json!({ "ok": true, "artifact_id": artifact_id })))
}

async fn get_memory_inspect(
    State(st): State<ConsoleState>,
    Path((company_id, memory_id)): Path<(Uuid, Uuid)>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let Some(ref pool) = st.company_db else {
        return Err(no_db());
    };
    let memory = sqlx::query_as::<_, MemoryDetailRow>(
        r#"SELECT id, company_id, scope, company_agent_id, title, body, tags, source, summary_l0, summary_l1, kind,
                  supersedes_memory_id, is_latest, version, document_date, event_date, valid_from, valid_to,
                  entity_type, entity_id, source_type, source_uri, chunk_id, source_range, contains_pii,
                  redacted_body, primary_artifact_id, source_artifact_count, chunk_count, created_at, updated_at
           FROM company_memory_entries
           WHERE company_id = $1 AND id = $2"#,
    )
    .bind(company_id)
    .bind(memory_id)
    .fetch_optional(pool)
    .await
    .map_err(|e| ingest_db_err("get_memory_inspect", &e))?;
    let Some(memory) = memory else {
        return Err((
            StatusCode::NOT_FOUND,
            Json(json!({ "error": "memory entry not found" })),
        ));
    };
    let artifacts = sqlx::query_as::<_, MemoryArtifactRow>(
        r#"SELECT id, company_id, parent_artifact_id, memory_id, media_type, source_type, source_uri, storage_uri,
                  title, checksum, size_bytes, extraction_status, extraction_provider,
                  retry_count, last_error, document_date, event_date, valid_from, valid_to,
                  entity_type, entity_id, contains_pii, redacted_text, extracted_text,
                  metadata, created_at, updated_at
           FROM memory_artifacts
           WHERE company_id = $1 AND memory_id = $2
           ORDER BY created_at ASC"#,
    )
    .bind(company_id)
    .bind(memory_id)
    .fetch_all(pool)
    .await
    .map_err(|e| ingest_db_err("get_memory_inspect_artifacts", &e))?;
    let chunks = sqlx::query_as::<_, MemoryChunkRow>(
        r#"SELECT id, artifact_id, memory_id, chunk_index, text, summary_l0, summary_l1, token_count,
                  modality, page_number, time_start_ms, time_end_ms, entity_type, entity_id,
                  document_date, event_date, valid_from, valid_to, source_range, contains_pii, redacted_text
           FROM memory_chunks
           WHERE company_id = $1 AND memory_id = $2
           ORDER BY chunk_index
           LIMIT 120"#,
    )
    .bind(company_id)
    .bind(memory_id)
    .fetch_all(pool)
    .await
    .map_err(|e| ingest_db_err("get_memory_inspect_chunks", &e))?;
    let lineage: Vec<Value> = sqlx::query_scalar(
        r#"WITH RECURSIVE chain AS (
             SELECT id, supersedes_memory_id, version, is_latest
             FROM company_memory_entries
             WHERE company_id = $1 AND id = $2
           UNION ALL
             SELECT m.id, m.supersedes_memory_id, m.version, m.is_latest
             FROM company_memory_entries m
             JOIN chain c ON m.id = c.supersedes_memory_id
             WHERE m.company_id = $1
           )
           SELECT jsonb_build_object(
               'id', id,
               'version', version,
               'is_latest', is_latest,
               'supersedes_memory_id', supersedes_memory_id
           )
           FROM chain
           ORDER BY version DESC"#,
    )
    .bind(company_id)
    .bind(memory_id)
    .fetch_all(pool)
    .await
    .map_err(|e| ingest_db_err("get_memory_inspect_lineage", &e))?;
    Ok(Json(json!({
        "memory": memory,
        "artifacts": artifacts,
        "chunks": chunks,
        "lineage": lineage,
        "jsonld": {
            "context": super::memory_jsonld::CONTEXT_IRI,
            "export_path": format!(
                "/api/company/companies/{company_id}/memory/{memory_id}/export-jsonld"
            ),
        },
    })))
}

fn build_search_options(q: &RetrievalDebugQuery) -> Result<HybridSearchOptions, &'static str> {
    let scope = q.scope.as_deref().unwrap_or("shared");
    let mut opts =
        HybridSearchOptions::for_scope(scope, q.company_agent_id.unwrap_or_else(Uuid::nil));
    opts.latest_only = q.latest_only.unwrap_or(true);
    opts.entity_type = q.entity_type.clone();
    opts.entity_id = q.entity_id.clone();
    opts.valid_at = q.valid_at.or(opts.valid_at);
    opts.document_date_from = q.document_date_from;
    opts.document_date_to = q.document_date_to;
    opts.event_date_from = q.event_date_from;
    opts.event_date_to = q.event_date_to;
    opts.context_key = q
        .context_key
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_ascii_lowercase);
    if let Some(ref at) = q.artifact_type {
        if let Ok(n) = normalize_artifact_type(Some(at.as_str())) {
            opts.artifact_type = Some(n);
        }
    }
    opts.surface = RetrievalSurface::from_param_and_env(q.surface.as_deref());
    opts.path = RetrievalPath::from_param_and_env(q.path.as_deref());
    opts.intent_override = RetrievalIntent::parse_override(q.intent.as_deref())?;
    opts.limit = q.limit.unwrap_or(24).clamp(1, 100);
    Ok(opts)
}

pub async fn build_memory_context_addon(
    pool: &PgPool,
    company_id: Uuid,
    query: &str,
    options: &HybridSearchOptions,
    heading: &str,
) -> Result<MemoryContextAddon, sqlx::Error> {
    let (mut matches, _meta) =
        hybrid::hybrid_search_memory_debug(pool, company_id, query, options).await?;
    // Prompt assembly is the one place the cache-aware weave belongs: group
    // evidence by source/prefix for LLM prompt-cache reuse. The search itself
    // returns relevance order (its ranking contract).
    hybrid::cache_weave_matches_for_prompt(&mut matches);
    if matches.is_empty() {
        return Ok(MemoryContextAddon {
            markdown: String::new(),
            match_count: 0,
            matches,
        });
    }
    let ids: Vec<Uuid> = matches.iter().map(|m| m.id).collect();
    let rows: Vec<MemSearchRow> =
        sqlx::query_as(
            r#"SELECT e.id, e.title, COALESCE(e.redacted_body, e.body), e.summary_l1, e.entity_type, e.event_date, e.document_date,
                      e.source_type, e.written_by, e.writer_model, e.run_id
               FROM company_memory_entries e
               JOIN unnest($1::uuid[]) WITH ORDINALITY AS u(id, ord) ON e.id = u.id
               ORDER BY u.ord"#,
        )
        .bind(&ids)
        .fetch_all(pool)
        .await?;
    let row_map: HashMap<Uuid, _> = rows.into_iter().map(|row| (row.0, row)).collect();
    let contested =
        super::memory_arbitrator::unresolved_contradictions(pool, company_id, &ids).await?;
    let mut markdown = format!("## {heading}\n\n{UNTRUSTED_MEMORY_PREAMBLE}");
    for matched in &matches {
        let Some((
            id,
            title,
            body,
            summary_l1,
            entity_type,
            event_date,
            document_date,
            source_type,
            written_by,
            writer_model,
            run_id,
        )) = row_map.get(&matched.id)
        else {
            continue;
        };
        // Everything below is writer-controlled text, so it all sits inside
        // the fence; only the provenance the fence names is trusted metadata.
        let mut inner = String::new();
        if !matched.matched_via.is_empty() {
            inner.push_str(&format!(
                "- matched via: {}\n",
                matched.matched_via.join(", ")
            ));
        }
        if let Some(entity_type) = entity_type {
            inner.push_str(&format!("- entity: {entity_type}\n"));
        }
        if let Some(event_date) = event_date {
            inner.push_str(&format!("- event date: {event_date}\n"));
        } else if let Some(document_date) = document_date {
            inner.push_str(&format!("- document date: {document_date}\n"));
        }
        let body_use = summary_l1
            .as_ref()
            .filter(|s| !s.trim().is_empty())
            .unwrap_or(body);
        inner.push_str(&truncate_chars(body_use, 600));
        inner.push('\n');
        if !matched.supporting_chunks.is_empty() {
            inner.push_str("Supporting chunks:\n");
            for SupportingChunk {
                text,
                modality,
                source_label,
                ..
            } in matched.supporting_chunks.iter().take(2)
            {
                let label = source_label.as_deref().unwrap_or(modality);
                inner.push_str(&format!("- [{label}] {}\n", truncate_chars(text, 180)));
            }
        }
        let provenance = MemoryProvenance {
            id: id.to_string(),
            written_by: written_by.as_deref(),
            writer_model: writer_model.as_deref(),
            source: source_type.as_deref(),
            run_id: run_id.map(|r| r.to_string()),
            contested_with: super::memory_arbitrator::contested_ids(&contested, *id),
        };
        markdown.push_str(&render_untrusted_memory(
            &provenance,
            title,
            &inner,
            MEMORY_FENCE_ENTRY_MAX_CHARS,
        ));
        markdown.push('\n');
    }
    Ok(MemoryContextAddon {
        markdown,
        match_count: matches.len(),
        matches,
    })
}

async fn get_retrieval_debug(
    State(st): State<ConsoleState>,
    Path(company_id): Path<Uuid>,
    Query(query): Query<RetrievalDebugQuery>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let Some(ref pool) = st.company_db else {
        return Err(no_db());
    };
    let q = query.q.trim();
    if q.is_empty() {
        return Err((
            StatusCode::BAD_REQUEST,
            Json(json!({ "error": "q required" })),
        ));
    }
    let options = build_search_options(&query)
        .map_err(|error| (StatusCode::BAD_REQUEST, Json(json!({ "error": error }))))?;
    let (matches, meta) = hybrid::hybrid_search_memory_debug(pool, company_id, q, &options)
        .await
        .map_err(|e| ingest_db_err("get_retrieval_debug", &e))?;
    Ok(Json(json!({
        "query": q,
        "meta": {
            "mode": meta.mode,
            "channels": meta.channels,
            "reranked": meta.reranked,
            "expansion_terms": meta.expansion_terms,
            "retrieval_path": meta.retrieval_path,
            "retrieval_surface": meta.retrieval_surface,
            "route_plan": meta.route_plan,
            "fusion_strategy": meta.fusion_strategy,
            "candidate_counts": meta.candidate_counts,
        },
        "matches": matches,
    })))
}

async fn get_memory_metrics(
    State(st): State<ConsoleState>,
    Path(company_id): Path<Uuid>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let Some(ref pool) = st.company_db else {
        return Err(no_db());
    };
    let statuses: Vec<(String, i64)> = sqlx::query_as(
        r#"SELECT extraction_status, COUNT(*)::bigint
           FROM memory_artifacts
           WHERE company_id = $1
           GROUP BY extraction_status
           ORDER BY extraction_status"#,
    )
    .bind(company_id)
    .fetch_all(pool)
    .await
    .map_err(|e| ingest_db_err("get_memory_metrics_statuses", &e))?;
    let modalities: Vec<(String, i64)> = sqlx::query_as(
        r#"SELECT media_type, COUNT(*)::bigint
           FROM memory_artifacts
           WHERE company_id = $1
           GROUP BY media_type
           ORDER BY media_type"#,
    )
    .bind(company_id)
    .fetch_all(pool)
    .await
    .map_err(|e| ingest_db_err("get_memory_metrics_modalities", &e))?;
    let retrieval_ready: i64 = sqlx::query_scalar(
        r#"SELECT COUNT(*)::bigint
           FROM memory_chunks
           WHERE company_id = $1 AND embedding_vec IS NOT NULL"#,
    )
    .bind(company_id)
    .fetch_one(pool)
    .await
    .map_err(|e| ingest_db_err("get_memory_metrics_embeddings", &e))?;
    Ok(Json(json!({
        "company_id": company_id,
        "artifact_status_counts": statuses.into_iter().map(|(k, v)| json!({ "status": k, "count": v })).collect::<Vec<_>>(),
        "artifact_modality_counts": modalities.into_iter().map(|(k, v)| json!({ "media_type": k, "count": v })).collect::<Vec<_>>(),
        "chunk_embeddings_ready": retrieval_ready,
    })))
}

#[cfg(test)]
mod chunk_text_tests {
    use super::chunk_text;

    /// Regression test: HSM_MEMORY_CHUNK_CHARS and HSM_MEMORY_CHUNK_OVERLAP
    /// are validated independently (256..=10_000 and 0..=2_000), so a legal
    /// config with overlap >= the chunk actually produced used to make
    /// `start = end.saturating_sub(overlap)` land at or below the previous
    /// `start`, re-emitting the same chunk forever. Run off the main thread
    /// under a timeout: a real infinite loop cannot be observed to
    /// "complete", only shown to not complete in time.
    #[test]
    fn chunk_text_terminates_when_overlap_exceeds_chunk_size() {
        let chunk_size = 256usize;
        // overlap > chunk_size, legal per the validation ranges.
        let overlap = 300usize;
        // No punctuation, so the sentence-boundary search never shortens
        // `end` below `target_end`, keeping every produced chunk exactly
        // `chunk_size` chars (the reproduction the finding describes).
        let text: String = "a".repeat(4_000);

        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let _ = tx.send(chunk_text(&text, chunk_size, overlap));
        });
        let chunks = rx
            .recv_timeout(std::time::Duration::from_secs(5))
            .expect("chunk_text must terminate even when overlap >= chunk_size");

        // Every start must strictly increase; the chunker must reach the end
        // of the text rather than looping on the same span.
        let mut prev_start = None;
        for (start, _end, _text) in &chunks {
            if let Some(p) = prev_start {
                assert!(*start > p, "chunk start did not advance: {p} -> {start}");
            }
            prev_start = Some(*start);
        }
        assert!(!chunks.is_empty());
    }

    #[test]
    fn chunk_text_normal_overlap_still_overlaps() {
        let text: String = "a".repeat(1_000);
        let chunks = chunk_text(&text, 256, 32);
        assert!(chunks.len() > 1);
        // With a sane overlap, consecutive chunks should share `overlap` chars.
        let (_s0, e0, _) = chunks[0];
        let (s1, _e1, _) = chunks[1];
        assert_eq!(s1, e0 - 32, "consecutive chunks should overlap by 32 chars");
    }
}
