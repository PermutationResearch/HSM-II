//! Exact search: a trigram index picks candidate files, the files decide.

use crate::merkle::read_text;
use crate::store::{Namespace, Store};
use anyhow::{Context, Result};
use regex::Regex;
use regex_syntax::hir::{Hir, HirKind};
use rusqlite::params;
use std::path::Path;

#[derive(Clone, Debug, Eq, PartialEq, serde::Serialize)]
pub struct Match {
    pub path: String,
    pub line: usize,
    pub text: String,
}

/// Text every match of `hir` must contain.
fn required(hir: &Hir, out: &mut Vec<String>) {
    match hir.kind() {
        HirKind::Literal(literal) => {
            if let Ok(text) = std::str::from_utf8(&literal.0) {
                out.push(text.to_owned());
            }
        }
        HirKind::Capture(capture) => required(&capture.sub, out),
        HirKind::Repetition(repetition) if repetition.min > 0 => required(&repetition.sub, out),
        HirKind::Concat(parts) => parts.iter().for_each(|part| required(part, out)),
        _ => {}
    }
}

/// An FTS5 query for files holding every trigram of every literal, or `None`
/// when the pattern does not guarantee one.
fn trigram_query(literals: &[String]) -> Option<String> {
    let mut grams: Vec<String> = Vec::new();
    for literal in literals {
        let chars: Vec<char> = literal.chars().collect();
        grams.extend(chars.windows(3).map(|gram| {
            let gram: String = gram.iter().collect();
            format!("\"{}\"", gram.replace('"', "\"\""))
        }));
    }
    grams.sort();
    grams.dedup();
    (!grams.is_empty()).then(|| grams.join(" AND "))
}

/// Lines matching `pattern`, in path and line order. `within` limits the
/// search to one relative file or directory.
pub fn grep(
    store: &Store,
    namespace: Namespace,
    root: &Path,
    pattern: &str,
    literal: bool,
    within: Option<&str>,
    limit: usize,
) -> Result<Vec<Match>> {
    let source = if literal {
        regex::escape(pattern)
    } else {
        pattern.to_owned()
    };
    let regex = Regex::new(&source).context("invalid pattern")?;
    let mut literals = Vec::new();
    required(&regex_syntax::parse(&source)?, &mut literals);
    let paths: Vec<String> = match trigram_query(&literals) {
        Some(grams) => store
            .db
            .prepare_cached(
                "SELECT f.path FROM trigrams t JOIN files f ON f.id = t.rowid
                 WHERE trigrams MATCH ?1 AND f.namespace = ?2 ORDER BY f.path",
            )?
            .query_map(params![grams, namespace.0], |row| row.get(0))?
            .collect::<rusqlite::Result<_>>()?,
        None => store
            .db
            .prepare_cached("SELECT path FROM files WHERE namespace = ?1 ORDER BY path")?
            .query_map([namespace.0], |row| row.get(0))?
            .collect::<rusqlite::Result<_>>()?,
    };
    let mut found = Vec::new();
    for path in paths {
        if within.is_some_and(|dir| !is_within(&path, dir)) {
            continue;
        }
        let Some(text) = read_text(&root.join(&path))? else {
            continue;
        };
        let lines = text.lines().enumerate();
        for (index, line) in lines.filter(|(_, line)| regex.is_match(line)) {
            if found.len() == limit {
                return Ok(found);
            }
            found.push(Match {
                path: path.clone(),
                line: index + 1,
                text: line.to_owned(),
            });
        }
    }
    Ok(found)
}

fn is_within(path: &str, dir: &str) -> bool {
    let dir = dir.trim_end_matches('/');
    dir.is_empty()
        || path
            .strip_prefix(dir)
            .is_some_and(|rest| rest.is_empty() || rest.starts_with('/'))
}
