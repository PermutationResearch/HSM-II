//! Heading outline from company `context_markdown` for bootstrap-style LLM context.

/// Extract `#` / `##` / `###` lines (trimmed) as a short bullet TOC.
///
/// Skips lines inside fenced code blocks (``` or ~~~) and requires an ATX-style
/// space (or end of line) after the leading `#` run, so shell shebangs,
/// hashtag-style text, and `#`-prefixed code comments are not mistaken for
/// markdown headings.
pub fn heading_outline(markdown: &str, max_lines: usize) -> String {
    let mut out = Vec::new();
    let mut fence: Option<(char, usize)> = None;
    for line in markdown.lines() {
        let trimmed = line.trim();
        if let Some((fence_char, fence_len)) = fence {
            let run = trimmed.chars().take_while(|&ch| ch == fence_char).count();
            if run >= fence_len && trimmed[run..].trim().is_empty() {
                fence = None;
            }
            continue;
        }
        let fence_char = trimmed.chars().next();
        if let Some(ch @ ('`' | '~')) = fence_char {
            let run = trimmed.chars().take_while(|&c| c == ch).count();
            if run >= 3 && (ch != '`' || !trimmed[run..].contains('`')) {
                fence = Some((ch, run));
                continue;
            }
        }
        let t = trimmed;
        let hashes = t.chars().take_while(|&c| c == '#').count();
        let after_hashes = &t[hashes..];
        let is_heading =
            hashes > 0 && (after_hashes.is_empty() || after_hashes.starts_with(char::is_whitespace));
        if is_heading {
            out.push(format!("- {}", after_hashes.trim()));
        }
        if out.len() >= max_lines {
            break;
        }
    }
    if out.is_empty() {
        return String::new();
    }
    out.join("\n")
}
