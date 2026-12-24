//! An MCP server over stdio, limited to the checkout it was started in.

use crate::embed::Embedder;
use crate::grep::grep;
use crate::search::{search, Mode, Query};
use crate::store::Store;
use crate::sync::sync;
use anyhow::{anyhow, bail, Result};
use serde_json::{json, Value};
use std::io::{BufRead, Write};
use std::path::{Component, Path};

const PROTOCOL: &str = "2025-06-18";
const MAX_RESULTS: u64 = 50;
const MAX_LINE_CHARS: usize = 400;

pub fn serve(
    store: &mut Store,
    root: &Path,
    embedder: &dyn Embedder,
    input: impl BufRead,
    mut output: impl Write,
) -> Result<()> {
    for line in input.lines() {
        let line = line?;
        if line.trim().is_empty() {
            continue;
        }
        let reply = match serde_json::from_str::<Value>(&line) {
            Ok(request) => handle(store, root, embedder, &request),
            Err(_) => Some(failure(&Value::Null, -32700, "parse error")),
        };
        if let Some(reply) = reply {
            writeln!(output, "{reply}")?;
            output.flush()?;
        }
    }
    Ok(())
}

fn failure(id: &Value, code: i64, message: &str) -> Value {
    json!({"jsonrpc": "2.0", "id": id, "error": {"code": code, "message": message}})
}

fn handle(
    store: &mut Store,
    root: &Path,
    embedder: &dyn Embedder,
    request: &Value,
) -> Option<Value> {
    // A message without an id is a notification and gets no reply.
    let id = request.get("id")?;
    let result = match request["method"].as_str().unwrap_or("") {
        "initialize" => json!({
            "protocolVersion": PROTOCOL,
            "capabilities": {"tools": {}},
            "serverInfo": {"name": "code-index", "version": env!("CARGO_PKG_VERSION")},
        }),
        "ping" => json!({}),
        "tools/list" => tools(),
        "tools/call" => {
            let params = &request["params"];
            let name = params["name"].as_str().unwrap_or("");
            match call(store, root, embedder, name, &params["arguments"]) {
                Ok(text) => json!({"content": [{"type": "text", "text": text}], "isError": false}),
                Err(error) => json!({
                    "content": [{"type": "text", "text": format!("{error:#}")}], "isError": true}),
            }
        }
        _ => return Some(failure(id, -32601, "method not found")),
    };
    Some(json!({"jsonrpc": "2.0", "id": id, "result": result}))
}

fn tools() -> Value {
    let limit = json!({"type": "integer", "minimum": 1, "maximum": MAX_RESULTS});
    let read_only = json!({"readOnlyHint": true, "openWorldHint": false});
    json!({"tools": [
        {
            "name": "code_search",
            "description": "Find code by meaning or keywords. Use when you do not know the exact name. Returns whole functions or types with their path and lines.",
            "inputSchema": {"type": "object", "required": ["query"], "properties": {
                "query": {"type": "string", "description": "What the code does, or words it contains"},
                "limit": limit}},
            "annotations": read_only,
        },
        {
            "name": "code_grep",
            "description": "Find every line matching exact text or a regular expression. Use when you know the name or string.",
            "inputSchema": {"type": "object", "required": ["pattern"], "properties": {
                "pattern": {"type": "string"},
                "regex": {"type": "boolean", "description": "Treat pattern as a regular expression (default false)"},
                "path": {"type": "string", "description": "Only this file or directory, relative to the checkout"},
                "limit": limit}},
            "annotations": read_only,
        },
        {
            "name": "code_index_status",
            "description": "How many files and chunks are indexed, and how many have vectors.",
            "inputSchema": {"type": "object", "properties": {}},
            "annotations": read_only,
        },
    ]})
}

fn call(
    store: &mut Store,
    root: &Path,
    embedder: &dyn Embedder,
    name: &str,
    arguments: &Value,
) -> Result<String> {
    let text = |key: &str| {
        arguments[key]
            .as_str()
            .filter(|value| !value.is_empty())
            .ok_or_else(|| anyhow!("`{key}` is required"))
    };
    let limit = |default: u64| {
        arguments["limit"]
            .as_u64()
            .unwrap_or(default)
            .clamp(1, MAX_RESULTS) as usize
    };
    match name {
        "code_search" => {
            let query = Query {
                text: text("query")?,
                mode: Mode::Hybrid,
                within: None,
                limit: limit(8),
            };
            let (namespace, _) = sync(store, root)?;
            let results = search(store, namespace, root, embedder, query)?;
            let mut out = String::new();
            for hit in &results.hits {
                out.push_str(&format!(
                    "{}:{}-{}  [{}]\n{}\n\n",
                    hit.path,
                    hit.start_line,
                    hit.end_line,
                    hit.signals.join("+"),
                    hit.text
                ));
            }
            if results.hits.is_empty() {
                out.push_str("No matches.\n");
            }
            if let Some(note) = results.note {
                out.push_str(&format!("Note: {note}\n"));
            }
            Ok(out)
        }
        "code_grep" => {
            let pattern = text("pattern")?;
            let within = arguments["path"].as_str();
            if let Some(path) = within {
                let inside = Path::new(path)
                    .components()
                    .all(|part| matches!(part, Component::Normal(_)));
                if !inside {
                    bail!("`path` must be a plain path inside the checkout");
                }
            }
            let literal = !arguments["regex"].as_bool().unwrap_or(false);
            let (namespace, _) = sync(store, root)?;
            let limit = limit(MAX_RESULTS);
            let found = grep(store, namespace, root, pattern, literal, within, limit + 1)?;
            let mut out = String::new();
            for hit in found.iter().take(limit) {
                let line: String = hit.text.chars().take(MAX_LINE_CHARS).collect();
                out.push_str(&format!("{}:{}: {line}\n", hit.path, hit.line));
            }
            if found.is_empty() {
                out.push_str("No matches.\n");
            } else if found.len() > limit {
                out.push_str(&format!("Stopped at {limit} matches; there are more.\n"));
            }
            Ok(out)
        }
        "code_index_status" => {
            let (namespace, _) = sync(store, root)?;
            Ok(serde_json::to_string_pretty(
                &store.status(namespace, &embedder.space())?,
            )?)
        }
        _ => bail!("unknown tool `{name}`"),
    }
}
