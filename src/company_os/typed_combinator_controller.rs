//! Deterministic typed combinator controller for long prompt shaping.
//!
//! Runtime-side control layer for Company OS worker/chat prompts:
//! explicit `Split -> Filter -> Reduce` over long prompt payloads.

use std::cmp::Ordering;
use std::collections::HashSet;

#[derive(Clone, Debug)]
pub struct TypedControllerStats {
    pub applied: bool,
    pub original_chars: usize,
    pub reduced_chars: usize,
    pub chunk_count: usize,
    pub kept_chunks: usize,
}

impl TypedControllerStats {
    pub fn summary(&self) -> String {
        if !self.applied {
            return format!(
                "typed-controller: bypassed (chars {} below threshold or disabled)",
                self.original_chars
            );
        }
        format!(
            "typed-controller: Split({}) -> Filter(top={}) -> Reduce; chars {} -> {}",
            self.chunk_count, self.kept_chunks, self.original_chars, self.reduced_chars
        )
    }
}

#[derive(Clone, Debug)]
struct ScoredChunk {
    index: usize,
    score: i32,
    text: String,
}

fn env_usize(name: &str, default: usize) -> usize {
    std::env::var(name)
        .ok()
        .and_then(|s| s.parse::<usize>().ok())
        .filter(|v| *v > 0)
        .unwrap_or(default)
}

fn env_bool(name: &str, default: bool) -> bool {
    std::env::var(name)
        .ok()
        .and_then(|v| match v.trim().to_ascii_lowercase().as_str() {
            "1" | "true" | "yes" | "on" => Some(true),
            "0" | "false" | "no" | "off" => Some(false),
            _ => None,
        })
        .unwrap_or(default)
}

fn chunk_text(input: &str, chunk_chars: usize) -> Vec<String> {
    if input.is_empty() {
        return Vec::new();
    }
    let mut chunks = Vec::new();
    let mut current = String::with_capacity(chunk_chars.max(256));
    let mut current_len = 0usize;
    for ch in input.chars() {
        current.push(ch);
        current_len += 1;
        if current_len >= chunk_chars {
            chunks.push(std::mem::take(&mut current));
            current_len = 0;
        }
    }
    if !current.is_empty() {
        chunks.push(current);
    }
    chunks
}

fn tokenize_keywords(s: &str) -> HashSet<String> {
    s.split(|c: char| !c.is_alphanumeric() && c != '_' && c != '-')
        .map(|t| t.trim().to_ascii_lowercase())
        .filter(|t| t.len() >= 3)
        .take(64)
        .collect()
}

pub fn extract_task_query(full_prompt: &str) -> String {
    if let Some(idx) = full_prompt.find("## Your task") {
        return full_prompt[idx..].chars().take(1800).collect::<String>();
    }
    if let Some(idx) = full_prompt.find("## Message from") {
        return full_prompt[idx..].chars().take(1800).collect::<String>();
    }
    let tail: String = full_prompt.chars().rev().take(1400).collect();
    tail.chars().rev().collect()
}

fn score_chunk(chunk: &str, keywords: &HashSet<String>) -> i32 {
    if keywords.is_empty() {
        return 0;
    }
    let mut score = 0i32;
    let lower = chunk.to_ascii_lowercase();
    for kw in keywords {
        if lower.contains(kw) {
            score += 3;
        }
    }
    if lower.contains("## your execution identity") || lower.contains("## your identity") {
        score += 8;
    }
    if lower.contains("## your task") || lower.contains("## message from") {
        score += 10;
    }
    if lower.contains("company_id") || lower.contains("task_id") || lower.contains("run_id") {
        score += 4;
    }
    score
}

fn extract_bound_company_context(full_prompt: &str) -> Option<String> {
    let mut company_id: Option<String> = None;
    let mut task_id: Option<String> = None;
    let mut run_id: Option<String> = None;
    for line in full_prompt.lines() {
        let t = line.trim();
        if let Some(v) = t.strip_prefix("- **company_id**:") {
            company_id = Some(v.trim().to_string());
        } else if let Some(v) = t.strip_prefix("- **task_id**:") {
            task_id = Some(v.trim().to_string());
        } else if let Some(v) = t.strip_prefix("- **run_id**:") {
            run_id = Some(v.trim().to_string());
        }
    }
    if company_id.is_none() && task_id.is_none() {
        return None;
    }
    Some(format!(
        "- company_id: {}\n- task_id: {}\n- run_id: {}\n\
         Pass these on every company_* tool call (or omit — server injects from worker scope).",
        company_id.unwrap_or_else(|| "(unknown)".to_string()),
        task_id.unwrap_or_else(|| "(unknown)".to_string()),
        run_id.unwrap_or_else(|| "(unknown)".to_string()),
    ))
}

/// Apply deterministic typed combinator shaping to long prompts.
///
/// Controlled by env vars:
/// - `HSM_TYPED_CONTROLLER_ENABLED` (default: true)
/// - `HSM_TYPED_CONTROLLER_MIN_CHARS` (default: 12000)
/// - `HSM_TYPED_CONTROLLER_CHUNK_CHARS` (default: 3200)
/// - `HSM_TYPED_CONTROLLER_KEEP_TOP_K` (default: 6)
pub fn apply_typed_combinator_controller(full_prompt: &str) -> (String, TypedControllerStats) {
    let enabled = env_bool("HSM_TYPED_CONTROLLER_ENABLED", true);
    let min_chars = env_usize("HSM_TYPED_CONTROLLER_MIN_CHARS", 12_000);
    let chunk_chars = env_usize("HSM_TYPED_CONTROLLER_CHUNK_CHARS", 3_200);
    let keep_top_k = env_usize("HSM_TYPED_CONTROLLER_KEEP_TOP_K", 6);

    let original_chars = full_prompt.chars().count();
    if !enabled || original_chars < min_chars {
        return (
            full_prompt.to_string(),
            TypedControllerStats {
                applied: false,
                original_chars,
                reduced_chars: original_chars,
                chunk_count: 1,
                kept_chunks: 1,
            },
        );
    }

    // Split
    let chunks = chunk_text(full_prompt, chunk_chars.max(512));
    if chunks.len() <= 1 {
        return (
            full_prompt.to_string(),
            TypedControllerStats {
                applied: false,
                original_chars,
                reduced_chars: original_chars,
                chunk_count: chunks.len().max(1),
                kept_chunks: chunks.len().max(1),
            },
        );
    }

    // Filter (score + top-k)
    let query = extract_task_query(full_prompt);
    let keywords = tokenize_keywords(&query);
    let mut scored: Vec<ScoredChunk> = chunks
        .iter()
        .enumerate()
        .map(|(i, c)| ScoredChunk {
            index: i,
            score: score_chunk(c, &keywords),
            text: c.clone(),
        })
        .collect();

    scored.sort_by(|a, b| match b.score.cmp(&a.score) {
        Ordering::Equal => a.index.cmp(&b.index),
        other => other,
    });
    let mut kept = scored
        .into_iter()
        .take(keep_top_k.min(chunks.len()))
        .collect::<Vec<_>>();
    kept.sort_by(|a, b| a.index.cmp(&b.index));

    // Reduce (deterministic concatenation with explicit trace)
    // Preserve routing prefix (e.g. "/agent ") so handle_message routes correctly
    let routing_prefix = if full_prompt.starts_with("/agent ") {
        "/agent "
    } else if full_prompt.starts_with("/hermes ") {
        "/hermes "
    } else {
        ""
    };
    let mut reduced = String::new();
    reduced.push_str(routing_prefix);
    reduced.push_str(
        "## Typed Combinator Controller (deterministic)\n\n\
         Applied plan: `Split -> Filter(top-k by task overlap) -> Reduce(concat)`.\n\
         This is runtime control (not LLM-generated code).\n\n",
    );
    reduced.push_str("### Reduced prompt payload\n\n");
    for c in &kept {
        reduced.push_str(&format!(
            "#### Chunk {} (score={})\n{}\n\n",
            c.index + 1,
            c.score,
            c.text
        ));
    }

    if let Some(bound) = extract_bound_company_context(full_prompt) {
        reduced.push_str("### Bound context (always use for company_* tools)\n\n");
        reduced.push_str(&bound);
        reduced.push('\n');
    }

    let reduced_chars = reduced.chars().count();
    (
        reduced,
        TypedControllerStats {
            applied: true,
            original_chars,
            reduced_chars,
            chunk_count: chunks.len(),
            kept_chunks: kept.len(),
        },
    )
}
