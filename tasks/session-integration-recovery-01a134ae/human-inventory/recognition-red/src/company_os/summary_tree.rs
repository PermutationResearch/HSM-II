//! Shared primitives for the pairwise binary-history summaries.
//!
//! Two Company OS transcripts — companion threads (`chat_history`) and agent
//! rooms (`agent_channel`) — compress aligned binary message ranges into a
//! tree. This module is the single home for that algorithm's pure parts, so
//! the two trees cannot drift.
//!
//! # Merge algorithm (`merge-pairwise-v2`)
//!
//! A node's text is a list of *segments*, one per line, each labelled with the
//! sub-range it covers: `[17-24] operator: …; companion: … / operator: …`.
//! A leaf has one segment per source unit (a companion turn or a room
//! message). A parent concatenates its children's segments and, while there
//! are more segments than its byte budget can carry legibly, merges adjacent
//! segment pairs into one coarser segment. Every segment's text is then
//! compressed to an equal share of the budget, splitting the share across the
//! text's parts rather than cutting the tail. So every level represents its
//! whole span — coarser as the span grows — instead of keeping a prefix of
//! its earliest turns (the defect of `extractive-pairwise-v1`).
//!
//! # Context cover
//!
//! [`fit_cover`] renders a contiguous cover of an old range under a byte
//! budget. Each line keeps its range header even when its body must shrink to
//! nothing, so a range can become coarser but never silently disappears.

use std::collections::HashMap;

use sha2::{Digest, Sha256};
use uuid::Uuid;

/// Version of the pairwise summary algorithm. A bump changes every digest and
/// is rejected by the trees' schema `CHECK` until the constraint admits it.
pub const SUMMARY_ALGORITHM: &str = "merge-pairwise-v2";

const LEAF_BUDGET_BYTES: usize = 1000;
const BUDGET_STEP_BYTES: usize = 200;
const MAX_NODE_BUDGET_BYTES: usize = 2400;
/// Below this per-segment share a parent coarsens instead of shrinking.
const MIN_SEGMENT_BYTES: usize = 120;
/// Below this per-part share a text becomes a keyword gist.
const MIN_PART_BYTES: usize = 28;
const ELLIPSIS: &str = "…";
/// Separators a merged text is split on, coarsest first.
const PART_SEPARATORS: [&str; 2] = [" / ", "; "];

/// Byte-safe UTF-8 truncation with an ellipsis. Never splits a character.
pub fn truncate_utf8(text: &str, max_bytes: usize) -> String {
    if text.len() <= max_bytes {
        return text.to_string();
    }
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

/// Byte budget of a node's text at `level`. Budgets grow slowly with the span
/// (a level-6 node covers 64 units) and stay far below the schema's
/// 4000-character cap.
pub fn summary_byte_limit(level: i16) -> usize {
    let level = usize::try_from(level.max(1)).unwrap_or(1);
    (LEAF_BUDGET_BYTES + BUDGET_STEP_BYTES * (level - 1)).min(MAX_NODE_BUDGET_BYTES)
}

/// One labelled sub-range of a summary node.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Segment {
    pub start: i64,
    pub end: i64,
    pub text: String,
}

impl Segment {
    fn label(&self) -> String {
        if self.start == self.end {
            format!("[{}]", self.start)
        } else {
            format!("[{}-{}]", self.start, self.end)
        }
    }

    fn render(&self) -> String {
        if self.text.is_empty() {
            self.label()
        } else {
            format!("{} {}", self.label(), self.text)
        }
    }
}

/// Collapse every whitespace run to one space.
pub fn normalize_whitespace(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// Render segments as node text, one per line.
pub fn render_segments(segments: &[Segment]) -> String {
    segments
        .iter()
        .map(Segment::render)
        .collect::<Vec<_>>()
        .join("\n")
}

/// Parse node text back into segments. Text that is not a contiguous segment
/// list exactly covering `start..=end` is treated as one segment over the
/// whole range, so foreign or legacy text still keeps its coverage.
pub fn parse_segments(text: &str, start: i64, end: i64) -> Vec<Segment> {
    let whole = || {
        vec![Segment {
            start,
            end,
            text: normalize_whitespace(text),
        }]
    };
    let mut segments = Vec::new();
    let mut expected = start;
    for line in text.lines().filter(|line| !line.trim().is_empty()) {
        let Some(segment) = parse_segment_line(line) else {
            return whole();
        };
        if segment.start != expected || segment.end < segment.start || segment.end > end {
            return whole();
        }
        expected = segment.end + 1;
        segments.push(segment);
    }
    if segments.is_empty() || expected != end + 1 {
        return whole();
    }
    segments
}

fn parse_segment_line(line: &str) -> Option<Segment> {
    let rest = line.trim().strip_prefix('[')?;
    let close = rest.find(']')?;
    let range = &rest[..close];
    let text = rest[close + 1..].trim().to_string();
    let (start, end) = match range.split_once('-') {
        Some((start, end)) => (start.parse().ok()?, end.parse().ok()?),
        None => {
            let unit = range.parse().ok()?;
            (unit, unit)
        }
    };
    Some(Segment { start, end, text })
}

/// Leaf summary: one segment per source unit `(sequence, text)`, each
/// compressed to an equal share of the level-1 budget.
pub fn leaf_summary(units: &[(i64, String)]) -> String {
    summarize_units(units, summary_byte_limit(1))
}

/// Segment-form summary of arbitrary source units within `budget` bytes,
/// coarsening adjacent units when there are too many to show individually.
pub fn summarize_units(units: &[(i64, String)], budget: usize) -> String {
    let segments = units
        .iter()
        .map(|(sequence, text)| Segment {
            start: *sequence,
            end: *sequence,
            text: normalize_whitespace(text),
        })
        .collect();
    render_segments(&fit_segments(segments, budget))
}

/// Parent summary over two adjacent children: every child segment survives,
/// pairwise-coarsened until the parent's budget can carry them.
pub fn merge_summaries(level: i16, left: (&str, i64, i64), right: (&str, i64, i64)) -> String {
    let mut segments = parse_segments(left.0, left.1, left.2);
    segments.extend(parse_segments(right.0, right.1, right.2));
    render_segments(&fit_segments(segments, summary_byte_limit(level)))
}

/// Compress existing node text covering `start..=end` to at most `max_bytes`,
/// coarsening segments rather than dropping any sub-range. Returns an empty
/// string when not even one segment label fits.
pub fn compress_summary(text: &str, start: i64, end: i64, max_bytes: usize) -> String {
    if text.len() <= max_bytes {
        return text.to_string();
    }
    let rendered = render_segments(&fit_segments(parse_segments(text, start, end), max_bytes));
    if rendered.len() <= max_bytes {
        rendered
    } else {
        String::new()
    }
}

/// Merge adjacent segment pairs once. The last segment stays alone when the
/// count is odd.
fn coarsen(segments: Vec<Segment>) -> Vec<Segment> {
    let mut merged = Vec::with_capacity(segments.len().div_ceil(2));
    let mut iter = segments.into_iter();
    while let Some(left) = iter.next() {
        match iter.next() {
            Some(right) => merged.push(Segment {
                start: left.start,
                end: right.end,
                text: join_parts(&left.text, &right.text),
            }),
            None => merged.push(left),
        }
    }
    merged
}

fn join_parts(left: &str, right: &str) -> String {
    match (left.is_empty(), right.is_empty()) {
        (true, _) => right.to_string(),
        (_, true) => left.to_string(),
        _ => format!("{left}{}{right}", PART_SEPARATORS[0]),
    }
}

fn label_overhead(segments: &[Segment]) -> usize {
    // label + one space per segment, plus newlines between segments.
    segments.iter().map(|s| s.label().len() + 1).sum::<usize>() + segments.len().saturating_sub(1)
}

/// Fit segments into `budget` bytes: coarsen until each segment can get a
/// legible share, then water-fill the remaining bytes across segment texts.
fn fit_segments(mut segments: Vec<Segment>, budget: usize) -> Vec<Segment> {
    if segments.is_empty() {
        return segments;
    }
    let max_segments = (budget / MIN_SEGMENT_BYTES).max(1);
    while segments.len() > max_segments
        || (segments.len() > 1 && label_overhead(&segments) >= budget)
    {
        segments = coarsen(segments);
    }
    let available = budget.saturating_sub(label_overhead(&segments));
    let shares = water_fill(
        &segments.iter().map(|s| s.text.len()).collect::<Vec<_>>(),
        available,
    );
    for (segment, share) in segments.iter_mut().zip(shares) {
        segment.text = compress_text(&segment.text, share);
    }
    segments
}

/// Equal shares of `available`, where items shorter than their share keep
/// their full length and donate the rest to the others.
fn water_fill(lengths: &[usize], available: usize) -> Vec<usize> {
    let mut shares = vec![0usize; lengths.len()];
    let mut open: Vec<usize> = (0..lengths.len()).collect();
    let mut remaining = available;
    while !open.is_empty() {
        let share = remaining / open.len();
        let (fits, long): (Vec<usize>, Vec<usize>) =
            open.iter().partition(|&&index| lengths[index] <= share);
        if fits.is_empty() {
            for index in &long {
                shares[*index] = share;
            }
            break;
        }
        for index in fits {
            shares[index] = lengths[index];
            remaining -= lengths[index];
        }
        open = long;
    }
    shares
}

/// Compress text to `max_bytes` while keeping every part represented: split on
/// the coarsest separator present and give each part an equal share; when the
/// share would be illegible, fall back to a keyword gist of the whole text.
pub fn compress_text(text: &str, max_bytes: usize) -> String {
    let text = text.trim();
    if text.len() <= max_bytes {
        return text.to_string();
    }
    if max_bytes == 0 {
        return String::new();
    }
    for separator in PART_SEPARATORS {
        let parts: Vec<&str> = text
            .split(separator)
            .map(str::trim)
            .filter(|part| !part.is_empty())
            .collect();
        if parts.len() < 2 {
            continue;
        }
        let separator_bytes = separator.len() * (parts.len() - 1);
        let available = max_bytes.saturating_sub(separator_bytes);
        if available / parts.len() < MIN_PART_BYTES {
            return keyword_gist(text, max_bytes);
        }
        let shares = water_fill(
            &parts.iter().map(|part| part.len()).collect::<Vec<_>>(),
            available,
        );
        return parts
            .iter()
            .zip(shares)
            .map(|(part, share)| compress_text(part, share))
            .collect::<Vec<_>>()
            .join(separator);
    }
    truncate_words(text, max_bytes)
}

/// Word-boundary truncation with an ellipsis; falls back to byte truncation
/// when the first word alone is too long.
pub fn truncate_words(text: &str, max_bytes: usize) -> String {
    if text.len() <= max_bytes {
        return text.to_string();
    }
    let limit = max_bytes.saturating_sub(ELLIPSIS.len());
    let mut end = limit.min(text.len());
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    match text[..end].rfind(' ') {
        Some(space) if space > 0 => format!("{}{ELLIPSIS}", text[..space].trim_end()),
        _ => truncate_utf8(text, max_bytes),
    }
}

const STOPWORDS: &[&str] = &[
    "the",
    "and",
    "for",
    "are",
    "but",
    "not",
    "you",
    "your",
    "with",
    "this",
    "that",
    "from",
    "have",
    "has",
    "had",
    "was",
    "were",
    "will",
    "would",
    "can",
    "could",
    "should",
    "what",
    "when",
    "where",
    "which",
    "who",
    "how",
    "why",
    "about",
    "into",
    "they",
    "them",
    "then",
    "there",
    "their",
    "our",
    "out",
    "all",
    "any",
    "its",
    "it's",
    "just",
    "also",
    "been",
    "being",
    "does",
    "did",
    "done",
    "here",
    "some",
    "more",
    "most",
    "very",
    "than",
    "too",
    "yes",
    "okay",
    "operator",
    "companion",
    "les",
    "des",
    "une",
    "est",
    "pour",
    "dans",
    "que",
    "qui",
    "avec",
    "pas",
    "sur",
    "par",
    "mais",
    "aux",
    "ces",
    "son",
    "ses",
    "vous",
    "nous",
];

/// Deterministic keyword gist: the most salient distinct terms of the whole
/// text (frequency, digits and capitals score higher), listed in order of
/// first appearance, within `max_bytes`.
pub fn keyword_gist(text: &str, max_bytes: usize) -> String {
    #[derive(Default)]
    struct Term {
        first: usize,
        display: String,
        score: usize,
    }
    let mut terms: HashMap<String, Term> = HashMap::new();
    for (position, raw) in text.split_whitespace().enumerate() {
        let token = raw.trim_matches(|c: char| !c.is_alphanumeric() && c != '$' && c != '%');
        let key = token.to_lowercase();
        let has_digit = token.chars().any(|c| c.is_ascii_digit());
        if (token.chars().count() < 3 && !has_digit) || STOPWORDS.contains(&key.as_str()) {
            continue;
        }
        let capitalized = token.chars().next().is_some_and(char::is_uppercase);
        let term = terms.entry(key).or_insert_with(|| Term {
            first: position,
            display: token.to_string(),
            score: 0,
        });
        term.score += 2 + usize::from(has_digit) * 2 + usize::from(capitalized);
    }
    let mut ranked: Vec<Term> = terms.into_values().collect();
    ranked.sort_by(|a, b| b.score.cmp(&a.score).then(a.first.cmp(&b.first)));
    let mut chosen: Vec<&Term> = Vec::new();
    let mut used = 0usize;
    for term in &ranked {
        let cost = term.display.len() + if chosen.is_empty() { 0 } else { 2 };
        if used + cost > max_bytes {
            continue;
        }
        used += cost;
        chosen.push(term);
    }
    if chosen.is_empty() {
        return truncate_utf8(text, max_bytes);
    }
    chosen.sort_by_key(|term| term.first);
    chosen
        .iter()
        .map(|term| term.display.as_str())
        .collect::<Vec<_>>()
        .join(", ")
}

/// One line of an assembled history cover, oldest first. `body` is node text
/// in segment form (or empty when only the range header can be shown).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CoverLine {
    pub start: i64,
    pub end: i64,
    pub header: String,
    pub body: String,
}

impl CoverLine {
    fn rendered_len(&self) -> usize {
        self.header.len()
            + if self.body.is_empty() {
                0
            } else {
                1 + self.body.len()
            }
    }

    fn render(&self) -> String {
        if self.body.is_empty() {
            self.header.clone()
        } else {
            format!("{}\n{}", self.header, self.body)
        }
    }
}

/// Rendered byte length of `lines` joined by blank lines.
pub fn cover_len(lines: &[CoverLine]) -> usize {
    lines.iter().map(CoverLine::rendered_len).sum::<usize>() + 2 * lines.len().saturating_sub(1)
}

/// Fit a contiguous, oldest-first cover into `budget` bytes. Bodies shrink
/// (segment-aware) before any header is touched; if the headers alone exceed
/// the budget, the oldest adjacent lines merge into one coarser line whose
/// header still names the merged range. `merged_header(start, end)` renders
/// that header. Nothing in the covered range is ever dropped.
pub fn fit_cover(
    mut lines: Vec<CoverLine>,
    budget: usize,
    merged_header: impl Fn(i64, i64) -> String,
) -> String {
    let header_cost = |lines: &[CoverLine]| {
        lines.iter().map(|line| line.header.len()).sum::<usize>()
            + 2 * lines.len().saturating_sub(1)
    };
    while lines.len() > 1 && header_cost(&lines) > budget {
        let right = lines.remove(1);
        let left = &mut lines[0];
        left.body = join_parts_lines(&left.body, &right.body);
        left.end = right.end;
        left.header = merged_header(left.start, left.end);
    }
    if cover_len(&lines) > budget {
        // One newline joins header and body; it is charged to the body share.
        let available = budget.saturating_sub(header_cost(&lines));
        let shares = water_fill(
            &lines
                .iter()
                .map(|line| line.body.len() + usize::from(!line.body.is_empty()))
                .collect::<Vec<_>>(),
            available,
        );
        for (line, share) in lines.iter_mut().zip(shares) {
            line.body = compress_summary(&line.body, line.start, line.end, share.saturating_sub(1));
        }
    }
    lines
        .iter()
        .map(CoverLine::render)
        .collect::<Vec<_>>()
        .join("\n\n")
}

fn join_parts_lines(left: &str, right: &str) -> String {
    match (left.is_empty(), right.is_empty()) {
        (true, _) => right.to_string(),
        (_, true) => left.to_string(),
        _ => format!("{left}\n{right}"),
    }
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

#[cfg(test)]
mod tests {
    use super::*;

    fn turn(sequence: i64, fact: &str) -> (i64, String) {
        (
            sequence,
            format!("operator: tell me about {fact} please; companion: noted, {fact} is recorded"),
        )
    }

    /// Build a full tree bottom-up over `turns` (a power of two) and return
    /// the root text.
    fn root_over(turns: &[(i64, String)]) -> (String, i16) {
        let mut level_nodes: Vec<(String, i64, i64)> = turns
            .chunks(2)
            .map(|pair| (leaf_summary(pair), pair[0].0, pair[pair.len() - 1].0))
            .collect();
        let mut level = 1i16;
        while level_nodes.len() > 1 {
            level += 1;
            level_nodes = level_nodes
                .chunks(2)
                .map(|pair| {
                    let (l, r) = (&pair[0], &pair[1]);
                    (
                        merge_summaries(level, (&l.0, l.1, l.2), (&r.0, r.1, r.2)),
                        l.1,
                        r.2,
                    )
                })
                .collect();
        }
        (level_nodes.remove(0).0, level)
    }

    #[test]
    fn every_level_keeps_its_whole_span_represented() {
        let turns: Vec<(i64, String)> = (1..=64)
            .map(|sequence| turn(sequence, &format!("Fact{sequence:02}")))
            .collect();
        let (root, level) = root_over(&turns);
        assert_eq!(level, 6);
        assert!(root.len() <= summary_byte_limit(6), "root fits its budget");
        let segments = parse_segments(&root, 1, 64);
        assert!(segments.len() > 1, "root keeps several sub-ranges: {root}");
        assert_eq!(segments.first().map(|s| s.start), Some(1));
        assert_eq!(segments.last().map(|s| s.end), Some(64));
        // The latest quarter of the span must be as present as the first.
        assert!(
            root.contains("Fact64") || root.contains("Fact63") || root.contains("Fact61"),
            "late turns survive in the root: {root}"
        );
        assert!(
            root.contains("Fact01") || root.contains("Fact02"),
            "early turns survive in the root: {root}"
        );
        // Prefix truncation would have kept only nested "Turns 1-…" headers.
        for quarter in [(1, 16), (17, 32), (33, 48), (49, 64)] {
            assert!(
                segments
                    .iter()
                    .any(|s| s.start <= quarter.1 && s.end >= quarter.0 && !s.text.is_empty()),
                "quarter {quarter:?} has text in the root: {root}"
            );
        }
    }

    #[test]
    fn compress_text_shares_bytes_across_parts_instead_of_cutting_the_tail() {
        let text = "operator: first question about the Dupont invoice; companion: finance owns it \
                    / operator: second question about payroll; companion: due on the 15th";
        let compressed = compress_text(text, 110);
        assert!(compressed.len() <= 110, "{compressed}");
        assert!(
            compressed.contains("Dupont") || compressed.contains("first"),
            "{compressed}"
        );
        assert!(
            compressed.contains("payroll")
                || compressed.contains("15th")
                || compressed.contains("second"),
            "{compressed}"
        );
    }

    #[test]
    fn parse_segments_falls_back_to_one_segment_for_foreign_text() {
        let segments = parse_segments("Turns 1-4: earlier [1-2] something", 1, 4);
        assert_eq!(segments.len(), 1);
        assert_eq!((segments[0].start, segments[0].end), (1, 4));
        let round_trip = render_segments(&[
            Segment {
                start: 1,
                end: 2,
                text: "a".into(),
            },
            Segment {
                start: 3,
                end: 4,
                text: "b".into(),
            },
        ]);
        assert_eq!(parse_segments(&round_trip, 1, 4).len(), 2);
    }

    #[test]
    fn fit_cover_shrinks_bodies_but_keeps_every_range_header() {
        let lines: Vec<CoverLine> = (0..6)
            .map(|index| {
                let start = index * 8 + 1;
                let end = start + 7;
                CoverLine {
                    start,
                    end,
                    header: format!("[summary turns {start}-{end}; level 3]"),
                    body: render_segments(
                        &(start..=end)
                            .map(|unit| Segment {
                                start: unit,
                                end: unit,
                                text: format!("operator: question {unit} with plenty of words to compress; companion: answer {unit}"),
                            })
                            .collect::<Vec<_>>(),
                    ),
                }
            })
            .collect();
        let rendered = fit_cover(lines, 900, |s, e| {
            format!("[summary turns {s}-{e}; merged]")
        });
        assert!(rendered.len() <= 900, "{} > 900", rendered.len());
        for index in 0..6 {
            let start = index * 8 + 1;
            assert!(
                rendered.contains(&format!("[summary turns {start}-{}", start + 7)),
                "range starting {start} must stay covered: {rendered}"
            );
        }
    }

    #[test]
    fn fit_cover_merges_headers_when_even_headers_overflow() {
        let lines: Vec<CoverLine> = (1..=10)
            .map(|unit| CoverLine {
                start: unit,
                end: unit,
                header: format!("[older turn {unit}; raw transcript excerpt]"),
                body: format!("[{unit}] operator: hi {unit}"),
            })
            .collect();
        let rendered = fit_cover(lines, 160, |s, e| format!("[turns {s}-{e}; merged]"));
        assert!(rendered.len() <= 160, "{rendered}");
        // Coverage: the first and last units are still named.
        assert!(rendered.contains("[turns 1-"), "{rendered}");
        assert!(
            rendered.contains("turn 10;") || rendered.contains("-10;"),
            "{rendered}"
        );
    }
}
