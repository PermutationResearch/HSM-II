//! Decides which text of a retained document an extractor may see.
//!
//! Evidence is "what the customer said". An email carries other people's words:
//! the founder's own messages, quoted history, and header lines. This is the one
//! place that removes them, so every extractor receives the same customer-only view.
//!
//! Excluded text is blanked with spaces of equal byte length (newlines are kept),
//! never deleted, so quotes found in the view keep their byte offsets in the
//! retained original and `Candidate::ground` still points at the right bytes.

use super::RawDocument;

pub(super) enum Offer {
    /// Extract from this view; it has the same byte length as the original text.
    Extract(RawDocument),
    /// Do not extract; the reason is recorded on the extraction receipt.
    Skip(&'static str),
}

pub(super) fn offer(document: &RawDocument) -> Offer {
    if document.source_type != "email" {
        return Offer::Extract(document.clone());
    }
    let headers = document.text.starts_with("From:");
    let customer = document.metadata["customer_email"]
        .as_str()
        .map(str::trim)
        .filter(|address| !address.is_empty());
    // Header-less email text with no customer address makes no authorship claim.
    if headers || customer.is_some() {
        if !headers {
            return Offer::Skip("email sender could not be determined: no From header");
        }
        let Some(customer) = customer else {
            return Offer::Skip("email authorship unknown: no customer address recorded");
        };
        let first = document.text.lines().next().unwrap_or_default();
        let sender = address(first.trim_start_matches("From:"));
        if sender.is_empty() {
            return Offer::Skip("email sender could not be determined: empty From header");
        }
        if !sender.eq_ignore_ascii_case(customer) {
            return Offer::Skip("email was not written by the customer");
        }
    }
    let mut view = document.clone();
    view.text = blank_foreign_text(&document.text, headers);
    Offer::Extract(view)
}

fn address(value: &str) -> &str {
    match (value.rfind('<'), value.rfind('>')) {
        (Some(open), Some(close)) if open < close => value[open + 1..close].trim(),
        _ => value.trim(),
    }
}

fn blank_foreign_text(text: &str, headers: bool) -> String {
    let lines: Vec<&str> = text.split_inclusive('\n').collect();
    let (mut in_headers, mut quoting) = (headers, false);
    let mut out = String::with_capacity(text.len());
    for (index, line) in lines.iter().enumerate() {
        let trimmed = line.trim();
        let excluded = if in_headers {
            in_headers = !trimmed.is_empty();
            in_headers
        } else {
            quoting = quoting || is_reply_marker(trimmed, lines.get(index + 1).copied());
            quoting || trimmed.starts_with('>')
        };
        if excluded {
            for character in line.chars() {
                match character {
                    '\n' | '\r' => out.push(character),
                    _ => out.extend(std::iter::repeat(' ').take(character.len_utf8())),
                }
            }
        } else {
            out.push_str(line);
        }
    }
    out
}

/// "On <date> <name> wrote:" or French "Le <date> <name> a écrit :", possibly wrapped.
fn is_reply_marker(line: &str, next: Option<&str>) -> bool {
    let ends = |text: &str| {
        let text = text.trim();
        text.ends_with("wrote:") || text.ends_with("a écrit :") || text.ends_with("a écrit:")
    };
    (line.starts_with("On ") || line.starts_with("Le "))
        && (ends(line)
            || next.is_some_and(|next| ends(next) && next.trim().split(' ').count() <= 3))
}
