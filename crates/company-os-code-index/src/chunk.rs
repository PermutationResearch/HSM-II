//! Splits a file into units an agent would want to read whole.

use crate::sha256_hex;
use tree_sitter::{Node, Parser};

/// Units above this are split at child boundaries.
const MAX_CHUNK_BYTES: usize = 2_400;
/// Neighbours are merged while they stay below this.
const MERGE_BELOW_BYTES: usize = 800;
/// Window for text without a grammar.
const WINDOW_LINES: usize = 40;

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Chunk {
    /// First and last line, 1-based and inclusive.
    pub start_line: usize,
    pub end_line: usize,
    pub text: String,
    pub hash: String,
}

fn language(path: &str) -> Option<tree_sitter::Language> {
    let extension = path.rsplit_once('.')?.1;
    Some(match extension {
        "rs" => tree_sitter_rust::LANGUAGE.into(),
        "py" | "pyi" => tree_sitter_python::LANGUAGE.into(),
        "js" | "jsx" | "mjs" | "cjs" => tree_sitter_javascript::LANGUAGE.into(),
        "ts" | "mts" | "cts" => tree_sitter_typescript::LANGUAGE_TYPESCRIPT.into(),
        "tsx" => tree_sitter_typescript::LANGUAGE_TSX.into(),
        "go" => tree_sitter_go::LANGUAGE.into(),
        "java" => tree_sitter_java::LANGUAGE.into(),
        "c" | "h" => tree_sitter_c::LANGUAGE.into(),
        "cc" | "cpp" | "cxx" | "hh" | "hpp" | "hxx" => tree_sitter_cpp::LANGUAGE.into(),
        _ => return None,
    })
}

/// Chunks cover every non-blank line exactly once, in order.
pub fn chunks(path: &str, text: &str) -> Vec<Chunk> {
    let lines: Vec<&str> = text.lines().collect();
    if lines.is_empty() {
        return Vec::new();
    }
    // `starts` holds the 0-based first line of each piece.
    let starts = syntax_starts(path, text, &lines)
        .unwrap_or_else(|| (0..lines.len()).step_by(WINDOW_LINES).collect());
    let mut out = Vec::new();
    for (index, &start) in starts.iter().enumerate() {
        let end = starts.get(index + 1).copied().unwrap_or(lines.len());
        push_piece(&lines, start, end, &mut out);
    }
    out
}

/// Emits `[start, end)` without surrounding blank lines, splitting it when a
/// single unit is still too large.
fn push_piece(lines: &[&str], mut start: usize, mut end: usize, out: &mut Vec<Chunk>) {
    while start < end && lines[start].trim().is_empty() {
        start += 1;
    }
    while end > start && lines[end - 1].trim().is_empty() {
        end -= 1;
    }
    if start == end {
        return;
    }
    if end - start > 1 && size(lines, start, end) > MAX_CHUNK_BYTES * 2 {
        let middle = start + (end - start) / 2;
        push_piece(lines, start, middle, out);
        push_piece(lines, middle, end, out);
        return;
    }
    let text = lines[start..end].join("\n");
    out.push(Chunk {
        start_line: start + 1,
        end_line: end,
        hash: sha256_hex(text.as_bytes()),
        text,
    });
}

fn size(lines: &[&str], start: usize, end: usize) -> usize {
    lines[start..end].iter().map(|line| line.len() + 1).sum()
}

fn syntax_starts(path: &str, text: &str, lines: &[&str]) -> Option<Vec<usize>> {
    let mut parser = Parser::new();
    parser.set_language(&language(path)?).ok()?;
    let tree = parser.parse(text, None)?;
    let mut units = Vec::new();
    collect_units(tree.root_node(), &mut units);
    if units.is_empty() {
        return None;
    }
    let mut starts: Vec<usize> = vec![0];
    for (index, &(start, big)) in units.iter().enumerate() {
        let current = starts[starts.len() - 1];
        if start <= current {
            continue;
        }
        let end = units
            .get(index + 1)
            .map_or(lines.len(), |next| next.0.max(start));
        let so_far = size(lines, current, start);
        let grown = size(lines, current, end);
        // A definition starts its own chunk; small neighbours share one.
        if grown > MAX_CHUNK_BYTES || so_far >= MERGE_BELOW_BYTES || big {
            starts.push(start);
        }
    }
    Some(starts)
}

/// Lists `(first line, is a sizeable unit)`, descending into oversized nodes.
fn collect_units(node: Node<'_>, units: &mut Vec<(usize, bool)>) {
    let mut cursor = node.walk();
    // Comments and attributes belong to the unit that follows them.
    let mut lead: Option<usize> = None;
    for child in node.named_children(&mut cursor) {
        let row = child.start_position().row;
        if matches!(
            child.kind(),
            "comment"
                | "line_comment"
                | "block_comment"
                | "attribute_item"
                | "decorator"
                | "inner_attribute_item"
        ) {
            lead.get_or_insert(row);
            continue;
        }
        let bytes = child.end_byte() - child.start_byte();
        units.push((lead.take().unwrap_or(row), bytes >= MERGE_BELOW_BYTES));
        if bytes > MAX_CHUNK_BYTES {
            collect_units(child, units);
        }
    }
}
