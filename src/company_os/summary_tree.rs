//! What remains of the retired extractive pairwise summaries: the algorithm
//! tag their stored nodes carry (still read by `chat_history::zoom_summary`)
//! and a UTF-8-safe truncation helper. Conversation memory now lives in
//! `chat_memory` / `chat_memory_store`.

/// Algorithm tag of the retired pairwise summaries (a schema `CHECK` pins it).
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

