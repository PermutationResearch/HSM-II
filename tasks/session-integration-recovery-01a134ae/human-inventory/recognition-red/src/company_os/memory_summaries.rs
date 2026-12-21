//! Cheap L0/L1-style summaries when callers omit `summary_l0` / `summary_l1`.

/// Byte offset of the boundary after at most `max_chars` characters of `s`
/// (or `s.len()` if `s` has `max_chars` characters or fewer). Unlike slicing
/// directly by `max_chars` as if it were a byte count, this always lands on
/// a UTF-8 char boundary, so `&s[..char_boundary_for_max_chars(s, n)]` and
/// `String::truncate` never panic on multi-byte input (accented text,
/// emoji, CJK, …).
fn char_boundary_for_max_chars(s: &str, max_chars: usize) -> usize {
    s.char_indices()
        .nth(max_chars)
        .map(|(i, _)| i)
        .unwrap_or(s.len())
}

/// First “sentence-ish” fragment up to `max_chars` (aligned with `memory.rs` spirit).
fn clip_first_sentence_ish(text: &str, max_chars: usize) -> String {
    let trimmed = text.trim();
    if trimmed.is_empty() {
        return String::new();
    }
    let first_sentence_end = trimmed
        .find(['.', '!', '?'])
        .map(|i| i + 1)
        .unwrap_or(trimmed.len());
    let char_bound = char_boundary_for_max_chars(trimmed, max_chars);
    let end = first_sentence_end.min(char_bound).min(trimmed.len());
    let mut s = trimmed[..end].to_string();
    if end < trimmed.len() && !s.ends_with('.') && !s.ends_with('!') && !s.ends_with('?') {
        s.push('…');
    }
    s
}

fn first_n_sentences_ish(text: &str, max_sentences: usize, max_chars: usize) -> String {
    let trimmed = text.trim();
    if trimmed.is_empty() {
        return String::new();
    }
    let chars: Vec<char> = trimmed.chars().collect();
    let mut sentences = Vec::new();
    let mut start = 0usize;
    for (i, &c) in chars.iter().enumerate() {
        if (c == '.' || c == '!' || c == '?') && i + 1 < chars.len() && chars[i + 1].is_whitespace()
        {
            let sentence: String = chars[start..=i].iter().collect();
            sentences.push(sentence);
            start = i + 1;
            if sentences.len() >= max_sentences {
                break;
            }
        }
    }
    if sentences.is_empty() {
        let end = char_boundary_for_max_chars(trimmed, max_chars);
        let mut s = trimmed[..end].to_string();
        if end < trimmed.len() {
            s.push('…');
        }
        return s;
    }
    let mut overview = sentences.join(" ").trim().to_string();
    if overview.chars().count() > max_chars {
        let cut = char_boundary_for_max_chars(&overview, max_chars);
        overview.truncate(cut);
        overview.push('…');
    }
    overview
}

/// Returns `(summary_l0, summary_l1)` suitable for DB storage.
pub fn derive_summary_l0_l1(title: &str, body: &str) -> (Option<String>, Option<String>) {
    let combined = format!("{} {}", title.trim(), body.trim());
    let t = combined.trim();
    if t.is_empty() {
        return (None, None);
    }
    let l0 = clip_first_sentence_ish(t, 80);
    let l1 = first_n_sentences_ish(t, 3, 500);
    let l0 = (!l0.is_empty()).then_some(l0);
    let l1 = (!l1.is_empty()).then_some(l1);
    (l0, l1)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Regression test: `clip_first_sentence_ish` used to slice at a raw
    /// byte offset (`max_chars`) instead of a char boundary, which panics
    /// when the boundary falls inside a multi-byte character. No '.', '!',
    /// or '?' means the sentence-boundary search never shortens `end` below
    /// `max_chars`, forcing the byte-offset cut.
    #[test]
    fn clip_first_sentence_ish_no_panic_on_multibyte_boundary() {
        for text in ["中".repeat(90), "🙂".repeat(90), "é".repeat(90)] {
            let s = clip_first_sentence_ish(&text, 80);
            assert_eq!(
                s.trim_end_matches('…').chars().count(),
                80,
                "should keep exactly max_chars characters for {text:?}"
            );
        }
    }

    #[test]
    fn first_n_sentences_ish_no_panic_on_multibyte_boundary_without_sentences() {
        for text in ["中".repeat(600), "🙂".repeat(600), "é".repeat(600)] {
            let s = first_n_sentences_ish(&text, 3, 500);
            assert_eq!(s.trim_end_matches('…').chars().count(), 500);
        }
    }

    #[test]
    fn first_n_sentences_ish_no_panic_on_multibyte_overview_truncation() {
        // Forces the "has sentences" branch, then overflows max_chars so
        // `overview.truncate(max_chars)` runs on multi-byte text.
        let text = format!("{}. more", "中".repeat(600));
        let s = first_n_sentences_ish(&text, 3, 500);
        assert!(s.ends_with('…'));
    }

    #[test]
    fn clip_first_sentence_ish_still_prefers_sentence_boundary() {
        let s = clip_first_sentence_ish("Hello world. Trailing text here.", 80);
        assert_eq!(s, "Hello world.");
    }
}
