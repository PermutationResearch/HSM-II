//! Hybrid search: keywords and vectors, fused by rank.

use crate::embed::{cosine, pack, Embedder};
use crate::store::{location, Location, Namespace, Store};
use crate::sync::read_chunk;
use anyhow::Result;
use rusqlite::params;
use std::collections::HashMap;
use std::path::Path;

const RRF_K: f64 = 60.0;
/// How deep each signal is read before fusion.
const DEPTH: usize = 100;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Mode {
    Hybrid,
    Keyword,
    Vector,
}

#[derive(Clone, Copy, Debug)]
pub struct Query<'a> {
    pub text: &'a str,
    pub mode: Mode,
    /// Only this file or directory, relative to the checkout.
    pub within: Option<&'a str>,
    pub limit: usize,
}

#[derive(Clone, Debug, serde::Serialize)]
pub struct Hit {
    pub path: String,
    pub start_line: usize,
    pub end_line: usize,
    pub score: f64,
    /// Which signals ranked this chunk: `keyword`, `vector`.
    pub signals: Vec<&'static str>,
    pub text: String,
}

#[derive(Clone, Debug, serde::Serialize)]
pub struct Results {
    pub hits: Vec<Hit>,
    /// Why the vector signal is missing, when it is.
    pub note: Option<String>,
}

const STOPWORDS: &[&str] = &[
    "a", "an", "and", "are", "as", "at", "be", "by", "code", "do", "does", "for", "from", "how",
    "in", "is", "it", "of", "on", "or", "that", "the", "this", "to", "we", "what", "when", "where",
    "which", "with",
];

/// Splits `parseHTTPHeader` into `parse`, `http`, `header`.
fn camel_parts(word: &str) -> Vec<String> {
    let chars: Vec<char> = word.chars().collect();
    let starts_part = |i: usize| {
        let after_lower = chars.get(i + 1).is_some_and(|next| next.is_lowercase());
        i > 0 && chars[i].is_uppercase() && (!chars[i - 1].is_uppercase() || after_lower)
    };
    let mut parts: Vec<String> = Vec::new();
    for (i, c) in chars.iter().enumerate() {
        if parts.is_empty() || starts_part(i) {
            parts.push(String::new());
        }
        if let Some(part) = parts.last_mut() {
            part.extend(c.to_lowercase());
        }
    }
    parts
}

/// Lowercase words of `text`; identifiers also yield their parts, so
/// `parseHttpHeader` and `parse_http_header` both match "http header".
fn words(text: &str) -> Vec<String> {
    let mut out = Vec::new();
    for token in text.split(|c: char| !(c.is_alphanumeric() || c == '_')) {
        let parts: Vec<String> = token.split('_').flat_map(camel_parts).collect();
        if parts.len() > 1 {
            out.push(parts.concat());
        }
        out.extend(parts);
    }
    out
}

pub(crate) fn index_words(text: &str) -> String {
    words(text).join(" ")
}

/// An FTS5 query matching any word of `query`, or `None` when none is left.
fn match_any(query: &str) -> Option<String> {
    let mut terms = words(query);
    terms.sort();
    terms.dedup();
    let useful: Vec<String> = terms
        .iter()
        .filter(|term| !STOPWORDS.contains(&term.as_str()))
        .map(|term| format!("\"{term}\""))
        .collect();
    (!useful.is_empty()).then(|| useful.join(" OR "))
}

/// SQL that keeps files at or under parameter `?3`, or all when it is null.
const WITHIN: &str = "(?3 IS NULL OR f.path = ?3 OR substr(f.path, 1, length(?3) + 1) = ?3 || '/')";

type Ranked = Vec<(i64, Location)>;

fn by_keyword(store: &Store, namespace: Namespace, query: &Query<'_>) -> Result<Ranked> {
    let Some(terms) = match_any(query.text) else {
        return Ok(Vec::new());
    };
    let mut statement = store.db.prepare_cached(&format!(
        "SELECT f.path, c.start_line, c.end_line, c.hash, c.id
         FROM words w JOIN chunks c ON c.id = w.rowid JOIN files f ON f.id = c.file
         WHERE words MATCH ?1 AND f.namespace = ?2 AND {WITHIN}
         ORDER BY bm25(words, 1.0, 2.0), f.path, c.start_line LIMIT {DEPTH}"
    ))?;
    let rows = statement.query_map(params![terms, namespace.0, query.within], |row| {
        Ok((row.get(4)?, location(row)?))
    })?;
    Ok(rows.collect::<rusqlite::Result<_>>()?)
}

fn by_vector(
    store: &Store,
    namespace: Namespace,
    query: &Query<'_>,
    embedder: &dyn Embedder,
) -> Result<Ranked> {
    let space = embedder.space();
    let any: bool = store.db.query_row(
        "SELECT EXISTS(SELECT 1 FROM vectors WHERE model = ?1)",
        [&space],
        |row| row.get(0),
    )?;
    if !any {
        return Ok(Vec::new());
    }
    let vectors = embedder.embed(&[embedder.query_text(query.text)])?;
    let target = pack(vectors.first().map_or(&[][..], Vec::as_slice))?;
    let mut statement = store.db.prepare_cached(&format!(
        "SELECT c.id, v.vector FROM files f JOIN chunks c ON c.file = f.id
         JOIN vectors v ON v.model = ?1 AND v.hash = c.hash
         WHERE f.namespace = ?2 AND {WITHIN}"
    ))?;
    let mut scored: Vec<(f32, i64)> = statement
        .query_map(params![space, namespace.0, query.within], |row| {
            Ok((cosine(&target, row.get_ref(1)?.as_blob()?), row.get(0)?))
        })?
        .collect::<rusqlite::Result<_>>()?;
    scored.sort_by(|a, b| b.0.total_cmp(&a.0).then(a.1.cmp(&b.1)));
    scored.truncate(DEPTH);
    let mut find = store.db.prepare_cached(
        "SELECT f.path, c.start_line, c.end_line, c.hash
         FROM chunks c JOIN files f ON f.id = c.file WHERE c.id = ?1",
    )?;
    scored
        .into_iter()
        .map(|(_, id)| Ok((id, find.query_row([id], location)?)))
        .collect()
}

/// Finds chunks for `query`. Text comes from disk; a chunk whose lines changed
/// since the last sync is left out rather than shown wrong.
pub fn search(
    store: &Store,
    namespace: Namespace,
    root: &Path,
    embedder: &dyn Embedder,
    query: Query<'_>,
) -> Result<Results> {
    let query = Query {
        within: query
            .within
            .map(|dir| dir.trim_end_matches('/'))
            .filter(|dir| !dir.is_empty()),
        ..query
    };
    let mut lists: Vec<(&'static str, Ranked)> = Vec::new();
    let mut note = None;
    if query.mode != Mode::Vector {
        lists.push(("keyword", by_keyword(store, namespace, &query)?));
    }
    if query.mode != Mode::Keyword {
        match by_vector(store, namespace, &query, embedder) {
            Ok(ranked) if ranked.is_empty() => {
                note = Some("no vectors yet; run `code-index sync --embed`".to_owned());
            }
            Ok(ranked) => lists.push(("vector", ranked)),
            Err(error) if query.mode == Mode::Hybrid => {
                note = Some(format!("vector search unavailable: {error:#}"));
            }
            Err(error) => return Err(error),
        }
    }
    let mut fused: HashMap<i64, (f64, Vec<&'static str>, Location)> = HashMap::new();
    for (signal, ranked) in lists {
        for (rank, (id, at)) in ranked.into_iter().enumerate() {
            let entry = fused.entry(id).or_insert((0.0, Vec::new(), at));
            entry.0 += 1.0 / (RRF_K + rank as f64 + 1.0);
            entry.1.push(signal);
        }
    }
    let mut order: Vec<_> = fused.into_values().collect();
    order.sort_by(|a, b| {
        b.0.total_cmp(&a.0)
            .then_with(|| (&a.2.path, a.2.start_line).cmp(&(&b.2.path, b.2.start_line)))
    });
    let mut hits = Vec::new();
    for (score, signals, at) in order {
        if hits.len() == query.limit {
            break;
        }
        if let Some(text) = read_chunk(root, &at)? {
            hits.push(Hit {
                path: at.path,
                start_line: at.start_line,
                end_line: at.end_line,
                score,
                signals,
                text,
            });
        }
    }
    Ok(Results { hits, note })
}
