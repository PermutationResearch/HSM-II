//! Token estimation and receipted truncation primitives.
//!
//! ## Provenance (Apache-2.0 §4)
//!
//! Derived from nanocodex `crates/nanocodex/src/model/compaction.rs`, pinned
//! at commit `81386c9885c96c91fba235d634e391b198e660f1`
//! (<https://github.com/gakonst/nanocodex>, `MIT OR Apache-2.0`,
//! Copyright (c) 2026 Nanocodex Contributors). Vendored reference source
//! lives at `third_party/nanocodex/`; see its `PROVENANCE.md`.
//!
//! **Modifications from upstream:**
//! - Estimates operate on this crate's [`TranscriptItem`] model, not the
//!   OpenAI Responses `ResponseItem` wire type.
//! - The native image-decoding path (`image` crate + SHA-1 LRU cache) for
//!   `detail: original` estimates is NOT ported; every base64 image uses the
//!   conservative resized-image estimate. Decoding untrusted image bytes in
//!   process is an attack surface Company OS does not need for an estimate.
//! - WASM variants are dropped.
//!
//! Ported unchanged: bytes/4 ceiling token approximation, char-boundary-safe
//! middle truncation with the explicit `…N tokens truncated…` receipt, the
//! resized-image byte estimate (7 373), and the encrypted-output 9/16
//! adjustment.

use crate::transcript::{MessageRole, OutputPart, TranscriptItem};

pub(crate) const APPROX_BYTES_PER_TOKEN: usize = 4;
/// Serialized-byte estimate for an image after provider-side resizing.
pub(crate) const RESIZED_IMAGE_BYTES_ESTIMATE: usize = 7_373;

pub(crate) const fn approx_tokens(bytes: usize) -> usize {
    bytes.saturating_add(APPROX_BYTES_PER_TOKEN - 1) / APPROX_BYTES_PER_TOKEN
}

/// Middle truncation to a token budget, preserving head and tail around an
/// explicit truncation receipt. Never splits a UTF-8 character.
pub fn truncate_middle_with_token_budget(text: &str, max_tokens: usize) -> String {
    if text.is_empty() {
        return String::new();
    }
    let max_bytes = max_tokens.saturating_mul(APPROX_BYTES_PER_TOKEN);
    if max_tokens > 0 && text.len() <= max_bytes {
        return text.to_owned();
    }
    if max_bytes == 0 {
        return format!("…{} tokens truncated…", approx_tokens(text.len()));
    }
    let left_budget = max_bytes / 2;
    let right_budget = max_bytes - left_budget;
    let prefix_end = floor_char_boundary(text, left_budget);
    let suffix_start =
        ceil_char_boundary(text, text.len().saturating_sub(right_budget)).max(prefix_end);
    let removed = approx_tokens(text.len().saturating_sub(max_bytes));
    format!(
        "{}…{removed} tokens truncated…{}",
        &text[..prefix_end],
        &text[suffix_start..]
    )
}

fn floor_char_boundary(text: &str, target: usize) -> usize {
    let mut boundary = target.min(text.len());
    while !text.is_char_boundary(boundary) {
        boundary = boundary.saturating_sub(1);
    }
    boundary
}

fn ceil_char_boundary(text: &str, target: usize) -> usize {
    let mut boundary = target.min(text.len());
    while !text.is_char_boundary(boundary) {
        boundary = boundary.saturating_add(1);
    }
    boundary
}

/// Estimated model-visible tokens for one transcript item.
pub fn estimate_item_tokens(item: &TranscriptItem) -> u64 {
    u64::try_from(approx_tokens(model_visible_len(item))).unwrap_or(u64::MAX)
}

/// Estimated model-visible serialized length, with the upstream adjustments:
/// base64 image payloads count as their post-resize estimate and encrypted
/// payloads count at 9/16 of their base64 length.
fn model_visible_len(item: &TranscriptItem) -> usize {
    let raw = serde_json::to_vec(item).map_or(0, |encoded| encoded.len());
    let (payload, replacement) = estimate_adjustments(item);
    raw.saturating_sub(payload).saturating_add(replacement)
}

fn estimate_adjustments(item: &TranscriptItem) -> (usize, usize) {
    let TranscriptItem::ToolOutput { parts, .. } = item else {
        return (0, 0);
    };
    parts.iter().fold(
        (0usize, 0usize),
        |(payload, replacement), part| match part {
            OutputPart::Image { data_url } => match base64_image_payload(data_url) {
                Some(image_payload) => (
                    payload.saturating_add(image_payload.len()),
                    replacement.saturating_add(RESIZED_IMAGE_BYTES_ESTIMATE),
                ),
                None => (payload, replacement),
            },
            OutputPart::Encrypted { payload: encrypted } => (
                payload.saturating_add(encrypted.len()),
                replacement.saturating_add(encrypted.len().saturating_mul(9).div_ceil(16)),
            ),
            OutputPart::Text { .. } => (payload, replacement),
        },
    )
}

/// Extracts the base64 payload of an `image/*` data URL, or `None` for
/// remote URLs and non-image payloads (those serialize at face value).
fn base64_image_payload(image_url: &str) -> Option<&str> {
    if !image_url
        .get(.."data:".len())
        .is_some_and(|prefix| prefix.eq_ignore_ascii_case("data:"))
    {
        return None;
    }
    let (metadata, payload) = image_url.split_once(',')?;
    let mut metadata = metadata["data:".len()..].split(';');
    let mime = metadata.next().unwrap_or_default();
    let base64 = metadata.any(|part| part.eq_ignore_ascii_case("base64"));
    (mime
        .get(.."image/".len())
        .is_some_and(|prefix| prefix.eq_ignore_ascii_case("image/"))
        && base64)
        .then_some(payload)
}

/// Total estimated tokens for a slice of items.
pub fn estimate_items_tokens(items: &[TranscriptItem]) -> u64 {
    items
        .iter()
        .map(estimate_item_tokens)
        .fold(0, u64::saturating_add)
}

/// Text token count of a message item (images/other roles contribute zero).
pub(crate) fn message_text_token_count(item: &TranscriptItem) -> usize {
    let TranscriptItem::Message { content, .. } = item else {
        return 0;
    };
    approx_tokens(content.len())
}

/// True for items the model produced (assistant output, tool calls, or an
/// installed compaction summary) as opposed to caller-supplied input.
pub(crate) fn is_model_generated(item: &TranscriptItem) -> bool {
    match item {
        TranscriptItem::Message { role, .. } => *role == MessageRole::Assistant,
        TranscriptItem::ToolCall { .. } | TranscriptItem::Compaction { .. } => true,
        TranscriptItem::ToolOutput { .. } => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::transcript::{MessageRole, OutputPart, TranscriptItem};

    #[test]
    fn approx_tokens_is_a_ceiling() {
        assert_eq!(approx_tokens(0), 0);
        assert_eq!(approx_tokens(1), 1);
        assert_eq!(approx_tokens(4), 1);
        assert_eq!(approx_tokens(5), 2);
    }

    #[test]
    fn middle_truncation_keeps_head_tail_and_receipt() {
        let text = "a".repeat(100);
        let truncated = truncate_middle_with_token_budget(&text, 10);
        assert!(truncated.len() < text.len());
        assert!(truncated.contains("tokens truncated…"));
        assert!(truncated.starts_with("aaaa"));
        assert!(truncated.ends_with("aaaa"));
        // Within budget: returned verbatim.
        assert_eq!(truncate_middle_with_token_budget("short", 10), "short");
    }

    #[test]
    fn middle_truncation_never_splits_multibyte_chars() {
        let text = "家".repeat(200); // 3 bytes each
        let truncated = truncate_middle_with_token_budget(&text, 10);
        assert!(truncated.contains("tokens truncated…"));
        // Would panic on a bad boundary; also must remain valid UTF-8 slices.
        assert!(truncated
            .chars()
            .all(|c| c == '家' || "…0123456789 tokensruncated".contains(c)));
    }

    #[test]
    fn zero_budget_yields_receipt_only() {
        let out = truncate_middle_with_token_budget(&"x".repeat(40), 0);
        assert_eq!(out, "…10 tokens truncated…");
    }

    #[test]
    fn image_data_urls_are_estimated_at_resized_size() {
        let big_payload = "A".repeat(400_000);
        let with_image = TranscriptItem::ToolOutput {
            call_id: "c".into(),
            parts: vec![OutputPart::Image {
                data_url: format!("data:image/png;base64,{big_payload}"),
            }],
        };
        let tokens = estimate_item_tokens(&with_image);
        // The 400k payload must have collapsed to the ~7.4k estimate.
        assert!(tokens < 3_000, "estimate too large: {tokens}");
        // Remote URLs are NOT adjusted.
        let remote = TranscriptItem::ToolOutput {
            call_id: "c".into(),
            parts: vec![OutputPart::Image {
                data_url: "https://example.com/big.png".into(),
            }],
        };
        assert!(estimate_item_tokens(&remote) < 100);
    }

    #[test]
    fn encrypted_payloads_use_the_nine_sixteenths_adjustment() {
        let payload = "E".repeat(16_000);
        let item = TranscriptItem::ToolOutput {
            call_id: "c".into(),
            parts: vec![OutputPart::Encrypted { payload }],
        };
        let tokens = estimate_item_tokens(&item);
        // 16000 * 9/16 = 9000 bytes -> ~2250 tokens (plus envelope).
        assert!((2_000..3_000).contains(&tokens), "{tokens}");
    }

    #[test]
    fn model_generated_classification() {
        assert!(is_model_generated(&TranscriptItem::Message {
            role: MessageRole::Assistant,
            content: "hi".into(),
            reasoning: Vec::new(),
        }));
        assert!(!is_model_generated(&TranscriptItem::Message {
            role: MessageRole::User,
            content: "hi".into(),
            reasoning: Vec::new(),
        }));
        assert!(is_model_generated(&TranscriptItem::Compaction {
            summary: "s".into(),
        }));
    }
}
