//! Pre-parser limits and duplicate input fields, which the upstream AST otherwise collapses.

use crate::CompileError;
use serde_json::{Map, Value};
use std::collections::BTreeSet;

pub(super) const MAX_DOCUMENT_BYTES: usize = 32_768;
pub(super) const MAX_DEPTH: usize = 16;
pub(super) const MAX_NODES: usize = 8_192;
pub(super) const MAX_ITEMS: usize = 500;
pub(super) const MAX_VARIABLES: usize = 32;

pub(super) fn error(code: &'static str, message: impl Into<String>) -> CompileError {
    CompileError::new(code, message)
}
fn limit() -> CompileError {
    error(
        "graphql_limit_exceeded",
        "GraphQL input exceeds document, depth, node, collection or variable limits",
    )
}

pub(super) fn variables(values: &Map<String, Value>) -> Result<(), CompileError> {
    if values.len() > MAX_VARIABLES {
        return Err(limit());
    }
    let mut pending: Vec<_> = values.values().map(|v| (v, 1)).collect();
    let mut count = 0;
    let mut bytes = values.keys().map(String::len).sum::<usize>();
    while let Some((value, depth)) = pending.pop() {
        count += 1;
        if depth > MAX_DEPTH || count > MAX_NODES || bytes > MAX_DOCUMENT_BYTES {
            return Err(limit());
        }
        match value {
            Value::Object(fields) => {
                if fields.len() > MAX_ITEMS {
                    return Err(limit());
                }
                bytes += fields.keys().map(String::len).sum::<usize>();
                pending.extend(fields.values().map(|v| (v, depth + 1)));
            }
            Value::Array(items) => {
                if items.len() > MAX_ITEMS {
                    return Err(limit());
                }
                pending.extend(items.iter().map(|v| (v, depth + 1)));
            }
            Value::String(value) => bytes += value.len(),
            _ => bytes += 32,
        }
    }
    if bytes > MAX_DOCUMENT_BYTES {
        return Err(limit());
    }
    Ok(())
}

#[derive(Clone, Copy)]
enum Token<'a> {
    Name(&'a str),
    Punct(u8),
    Other,
}

// This scan does not parse GraphQL. It bounds recursion before graphql-parser runs,
// and preserves duplicate object-key detection before its BTreeMap AST loses keys.
pub(super) fn document(source: &str) -> Result<(), CompileError> {
    if source.is_empty() || source.len() > MAX_DOCUMENT_BYTES {
        return Err(limit());
    }
    let bytes = source.as_bytes();
    let mut tokens = Vec::new();
    let mut i = 0;
    while i < bytes.len() {
        let start = i;
        match bytes[i] {
            0xef if bytes.get(i..i + 3) == Some(b"\xef\xbb\xbf") => {
                i += 3;
            }
            b'#' => {
                while i < bytes.len() && !matches!(bytes[i], b'\r' | b'\n') {
                    i += 1;
                }
            }
            b'"' => {
                i = string_end(bytes, i);
                tokens.push(Token::Other);
            }
            b'_' | b'a'..=b'z' | b'A'..=b'Z' => {
                i += 1;
                while i < bytes.len() && (bytes[i].is_ascii_alphanumeric() || bytes[i] == b'_') {
                    i += 1;
                }
                tokens.push(Token::Name(&source[start..i]));
            }
            b if b.is_ascii_whitespace() || b == b',' => {
                i += 1;
            }
            b => {
                tokens.push(Token::Punct(b));
                i += 1;
            }
        }
        if tokens.len() > MAX_NODES {
            return Err(limit());
        }
    }
    let mut nesting = Vec::new();
    let mut objects: Vec<(usize, BTreeSet<&str>)> = Vec::new();
    for (index, token) in tokens.iter().enumerate() {
        match token {
            Token::Punct(b'{' | b'[' | b'(') => {
                nesting.push(*token);
                if nesting.len() > MAX_DEPTH {
                    return Err(limit());
                }
                if matches!(token, Token::Punct(b'{')) {
                    objects.push((nesting.len(), BTreeSet::new()));
                }
            }
            Token::Punct(b'}' | b']' | b')') => {
                if matches!(token, Token::Punct(b'}')) {
                    objects.pop();
                }
                nesting.pop(); // Matching syntax is graphql-parser's responsibility.
            }
            Token::Name(name) if matches!(tokens.get(index + 1), Some(Token::Punct(b':'))) => {
                let Some((depth, names)) = objects.last_mut() else {
                    continue;
                };
                if *depth == nesting.len() && !names.insert(name) {
                    return Err(error(
                        "graphql_input_error",
                        "duplicate literal object fields are forbidden",
                    ));
                }
            }
            _ => {}
        }
    }
    Ok(())
}

fn string_end(bytes: &[u8], start: usize) -> usize {
    let block = bytes.get(start..start + 3) == Some(b"\"\"\"");
    let mut i = start + if block { 3 } else { 1 };
    while i < bytes.len() {
        // Match graphql-parser 0.4's block boundary rule, including slash parity.
        if block && bytes.get(i..i + 3) == Some(b"\"\"\"") {
            if bytes[i - 1] != b'\\' {
                return i + 3;
            }
            // The upstream match_indices scan consumes escaped triples without overlap.
            i += 3;
            continue;
        }
        if !block && bytes[i] == b'"' {
            return i + 1;
        }
        if !block && bytes[i] == b'\\' {
            i = (i + 2).min(bytes.len());
            continue;
        }
        i += 1;
    }
    i
}
