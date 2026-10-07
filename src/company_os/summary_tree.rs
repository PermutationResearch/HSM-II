//! Shared primitives for the extractive pairwise binary-history summaries.
//!
//! Two Company OS transcripts — companion threads (`chat_history`) and agent
//! rooms (`agent_channel`) — both compress aligned binary message ranges into
//! a fixed per-level char budget and digest their sources for append-only
//! verification. This module is the single home for that algorithm's pure
//! parts, so the two trees cannot drift.

use sha2::{Digest, Sha256};
use uuid::Uuid;

/// Version of the pairwise summary algorithm. A bump changes every digest and,
/// where a tree enforces it, is rejected by a schema `CHECK` until the
/// constraint's literal is updated.
pub const SUMMARY_ALGORITHM: &str = "extractive-pairwise-v1";

/// Byte-safe UTF-8 truncation with an ellipsis. Never splits a character.
pub fn truncate_utf8(text: &str, max_bytes: usize) -> String {
    if text.len() <= max_bytes {
        return text.to_string();
    }
    const ELLIPSIS: &str = "…";
    let suffix = if max_bytes >= ELLIPSIS.len() {
        ELLIPSIS
    } else {
        ""
    };
    let content_limit = max_bytes.saturating_sub(suffix.len());
    let mut end = content_limit.min(text.len());
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    let mut truncated = String::with_capacity(end + suffix.len());
    truncated.push_str(&text[..end]);
    truncated.push_str(suffix);
    truncated
}

/// Per-level char budget for a summary line. Higher levels cover exponentially
/// more messages and get a tighter budget so the assembled view stays bounded.
pub fn summary_char_limit(level: i16) -> usize {
    match level {
        1 => 1200,
        2 => 950,
        3 => 750,
        4 => 600,
        5 => 480,
        _ => 360,
    }
}

/// First sentence of `text`, whitespace-normalized, capped at `max_bytes`.
pub fn first_sentence_excerpt(text: &str, max_bytes: usize) -> String {
    let normalized = text.split_whitespace().collect::<Vec<_>>().join(" ");
    let boundary = normalized
        .char_indices()
        .find_map(|(index, character)| {
            matches!(character, '.' | '!' | '?').then_some(index + character.len_utf8())
        })
        .unwrap_or(normalized.len());
    truncate_utf8(&normalized[..boundary], max_bytes)
}

/// Digest pinning a parent summary to the exact child summaries it merged.
pub fn digest_children(
    left_id: Uuid,
    left_digest: &str,
    right_id: Uuid,
    right_digest: &str,
) -> String {
    let mut digest = Sha256::new();
    digest.update(SUMMARY_ALGORITHM.as_bytes());
    digest.update(left_id.as_bytes());
    digest.update(left_digest.as_bytes());
    digest.update(right_id.as_bytes());
    digest.update(right_digest.as_bytes());
    format!("{:x}", digest.finalize())
}
