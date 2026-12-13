//! PEEK-style context map proposals distilled from agent run traces.
//!
//! Heuristic distiller (tool paths + short outputs) with structured v2 edits;
//! no extra LLM call.
//! Promotion is governance-gated via `context_map_promotion` HTTP routes.

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use sqlx::{PgPool, Postgres, Transaction};
use uuid::Uuid;

use super::env_flags;
use super::trace_store::TraceStep;

const ORIENTATION_TOOLS: &[&str] = &[
    "list_directory",
    "glob",
    "grep",
    "read_file",
    "read",
    "company_memory_search",
    "company_memory_list_artifacts",
    "workspace",
];

/// The body is deliberately self-describing: the next promotion can merge by
/// key instead of appending another copy of the same orientation fact.
pub(super) const MAP_V2_PREFIX: &str = "PEEK_CONTEXT_MAP_V2\n";

#[derive(Clone, Debug, Deserialize, Serialize)]
pub(super) struct ContextMapEntry {
    pub key: String,
    pub kind: String,
    /// 4 = prior manual map, 3 = location, 2 = observation, 1 = tool inventory.
    pub priority: u8,
    pub text: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub trace_id: Option<Uuid>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub task_id: Option<Uuid>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub turn: Option<i16>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tool: Option<String>,
}

#[derive(Deserialize, Serialize)]
struct ContextMapDocument {
    version: u8,
    entries: Vec<ContextMapEntry>,
}

fn entry_key(kind: &str, text: &str) -> String {
    let digest = Sha256::digest(format!("{kind}\0{text}").as_bytes());
    let hex = format!("{digest:x}");
    format!("{kind}:{}", &hex[..32])
}

fn entry(
    kind: &str,
    priority: u8,
    text: String,
    trace_id: Uuid,
    task_id: Option<Uuid>,
    turn: Option<i16>,
    tool: Option<String>,
) -> ContextMapEntry {
    ContextMapEntry {
        key: entry_key(kind, &text),
        kind: kind.into(),
        priority,
        text,
        trace_id: Some(trace_id),
        task_id,
        turn,
        tool,
    }
}

pub(super) fn parse_context_map_body(body: &str) -> Vec<ContextMapEntry> {
    if let Some(json) = body.strip_prefix(MAP_V2_PREFIX) {
        if let Ok(doc) = serde_json::from_str::<ContextMapDocument>(json) {
            if doc.version == 2 {
                return doc.entries;
            }
        }
    }
    let legacy = body.trim();
    if legacy.is_empty() {
        return Vec::new();
    }
    vec![ContextMapEntry {
        key: entry_key("legacy", legacy),
        kind: "legacy".into(),
        priority: 4,
        text: legacy.into(),
        trace_id: None,
        task_id: None,
        turn: None,
        tool: None,
    }]
}

/// New entries win ties. Eviction removes the lowest priority entry first;
/// nothing is cut mid-entry, so a retained fact keeps its provenance.
pub(super) fn bounded_context_map(
    new_entries: Vec<ContextMapEntry>,
    prior_entries: Vec<ContextMapEntry>,
    max_chars: usize,
) -> (String, Vec<ContextMapEntry>) {
    let mut entries = Vec::<ContextMapEntry>::new();
    let mut seen = std::collections::HashSet::<String>::new();
    for candidate in new_entries.into_iter().chain(prior_entries) {
        if seen.insert(candidate.key.clone()) {
            entries.push(candidate);
        }
    }
    entries.sort_by_key(|entry| std::cmp::Reverse(entry.priority));
    entries.truncate(256);
    loop {
        let body = format!(
            "{MAP_V2_PREFIX}{}",
            serde_json::to_string_pretty(&ContextMapDocument {
                version: 2,
                entries: entries.clone(),
            })
            .expect("context map entries serialize")
        );
        if body.chars().count() <= max_chars || entries.is_empty() {
            return (body, entries);
        }
        entries.pop();
    }
}

pub(crate) fn configured_max_body_chars() -> usize {
    std::env::var("HSM_PEEK_CONTEXT_MAP_MAX_CHARS")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(8_000)
}

fn truncate(s: &str, max: usize) -> String {
    if max == 0 {
        return String::new();
    }
    if s.chars().count() <= max {
        return s.to_string();
    }
    s.chars().take(max.saturating_sub(1)).collect::<String>() + "…"
}

fn input_path_hint(input: Option<&Value>) -> Option<String> {
    let o = input?;
    for key in [
        "path",
        "file_path",
        "file",
        "directory",
        "dir",
        "query",
        "pattern",
    ] {
        if let Some(s) = o.get(key).and_then(|v| v.as_str()) {
            let t = s.trim();
            if !t.is_empty() && t.len() <= 512 {
                return Some(t.to_string());
            }
        }
    }
    None
}

fn output_snippet(output: Option<&Value>) -> String {
    let Some(o) = output else {
        return String::new();
    };
    if let Some(s) = o.as_str() {
        return truncate(s.trim(), 400);
    }
    if let Some(msg) = o.get("message").and_then(|v| v.as_str()) {
        return truncate(msg.trim(), 400);
    }
    truncate(&o.to_string(), 400)
}

fn is_orientation_tool(name: &str) -> bool {
    let n = name.trim().to_ascii_lowercase();
    // Whole-name match covers the multi-word literal tool names above
    // (e.g. "company_memory_search"); the per-segment fallback keeps
    // matching an underscore-delimited family like "workspace_colgrep"
    // without the unanchored substring match this replaces, which let
    // an unrelated tool merely containing "read" (e.g. "thread",
    // "spreadsheet") get misclassified as an orientation tool.
    ORIENTATION_TOOLS.contains(&n.as_str())
        || n.split('_')
            .any(|segment| ORIENTATION_TOOLS.contains(&segment))
}

/// Build distill summary + proposed map body from trace steps.
pub fn distill_context_map_from_steps(
    steps: &[TraceStep],
    task_id: Option<Uuid>,
    trace_id: Uuid,
    max_body_chars: usize,
) -> Option<(String, String, Value)> {
    let mut entries = Vec::<ContextMapEntry>::new();
    let mut last_path = std::collections::HashMap::<(i16, String), String>::new();

    for step in steps {
        let tool = step.tool_name.as_deref().unwrap_or("").trim();
        if tool.is_empty() {
            continue;
        }
        entries.push(entry(
            "tool",
            1,
            tool.to_string(),
            trace_id,
            task_id,
            Some(step.turn),
            Some(tool.to_string()),
        ));
        if !is_orientation_tool(tool) {
            continue;
        }
        if let Some(p) = input_path_hint(step.input.as_ref()) {
            last_path.insert((step.turn, tool.to_string()), p.clone());
            entries.push(entry(
                "path",
                3,
                p,
                trace_id,
                task_id,
                Some(step.turn),
                Some(tool.to_string()),
            ));
        }
        if step.step_kind == "tool_end" {
            let snip = output_snippet(step.output.as_ref());
            if !snip.is_empty() {
                let source_path = last_path.get(&(step.turn, tool.to_string()));
                let path_label = source_path
                    .map(|path| format!(" [{path}]"))
                    .unwrap_or_default();
                let mut observation = entry(
                    "observation",
                    2,
                    format!("{tool}{path_label}: {snip}"),
                    trace_id,
                    task_id,
                    Some(step.turn),
                    Some(tool.to_string()),
                );
                if let Some(path) = source_path {
                    // A later read of the same source supersedes its previous
                    // observation instead of retaining contradictory snippets.
                    observation.key = entry_key("observation-source", &format!("{tool}:{path}"));
                }
                entries.push(observation);
            }
        }
    }

    if entries.is_empty() || (entries.len() == 1 && entries[0].kind == "tool") {
        return None;
    }
    let (body, retained) = bounded_context_map(entries, Vec::new(), max_body_chars);
    if retained.is_empty() {
        return None;
    }
    let summary = format!(
        "{} paths, {} tools, {} observations; {} entries retained under {} characters",
        retained.iter().filter(|e| e.kind == "path").count(),
        retained.iter().filter(|e| e.kind == "tool").count(),
        retained.iter().filter(|e| e.kind == "observation").count(),
        retained.len(),
        max_body_chars,
    );
    let edits = json!({
        "version": 2,
        "ops": retained.iter().map(|entry| json!({ "op": "upsert", "entry": entry })).collect::<Vec<_>>()
    });
    Some((summary, body, edits))
}

/// Insert a proposal when the frozen policy is enabled and distillation produced content.
pub(crate) async fn propose_context_map_from_trace_tx(
    tx: &mut Transaction<'_, Postgres>,
    company_id: Uuid,
    trace_id: Uuid,
    task_id: Option<Uuid>,
    outcome: &str,
    steps: &[TraceStep],
    enabled: bool,
    max_body_chars: usize,
) -> Result<&'static str, sqlx::Error> {
    if !enabled {
        return Ok("disabled");
    }
    if outcome != "success" {
        return Ok("not_applicable");
    }
    let Some((summary, body, edits)) =
        distill_context_map_from_steps(steps, task_id, trace_id, max_body_chars)
    else {
        return Ok("not_applicable");
    };

    let superseded: Option<Uuid> = sqlx::query_scalar(
        r#"SELECT id FROM company_memory_entries
           WHERE company_id = $1
             AND scope = 'shared'
             AND artifact_type = 'context_map'
             AND COALESCE(is_latest, true) = true
           ORDER BY created_at DESC
           LIMIT 1"#,
    )
    .bind(company_id)
    .fetch_optional(&mut **tx)
    .await?;

    let proposal_id: Option<Uuid> = sqlx::query_scalar(
        r#"INSERT INTO context_map_proposals
           (company_id, trace_id, task_id, source_outcome, distill_summary,
            proposed_edits, proposed_body, proposed_by, superseded_memory_id)
           VALUES ($1,$2,$3,$4,$5,$6,$7,'peek_trace',$8)
           ON CONFLICT DO NOTHING
           RETURNING id"#,
    )
    .bind(company_id)
    .bind(trace_id)
    .bind(task_id)
    .bind(outcome)
    .bind(&summary)
    .bind(sqlx::types::Json(edits))
    .bind(&body)
    .bind(superseded)
    .fetch_optional(&mut **tx)
    .await?;

    let Some(proposal_id) = proposal_id else {
        return Ok("existing");
    };

    sqlx::query(
        r#"INSERT INTO governance_events
           (company_id, actor, action, subject_type, subject_id, payload, severity)
           VALUES ($1, 'peek_trace', 'context_map_proposed', 'context_map_proposal', $2, $3, 'medium')"#,
    )
    .bind(company_id)
    .bind(proposal_id.to_string())
    .bind(sqlx::types::Json(json!({
        "trace_id": trace_id,
        "task_id": task_id,
        "distill_summary": summary,
    })))
    .execute(&mut **tx)
    .await?;

    Ok("created")
}

/// Pool wrapper retained for the complete-trace writer.
pub async fn propose_context_map_from_trace(
    pool: &PgPool,
    company_id: Uuid,
    trace_id: Uuid,
    task_id: Option<Uuid>,
    outcome: &str,
    steps: &[TraceStep],
) -> Result<&'static str, sqlx::Error> {
    let enabled = env_flags::peek_context_map_from_trace_enabled();
    let frozen_max_body_chars = configured_max_body_chars();
    let mut tx = pool.begin().await?;
    let disposition = propose_context_map_from_trace_tx(
        &mut tx,
        company_id,
        trace_id,
        task_id,
        outcome,
        steps,
        enabled,
        frozen_max_body_chars,
    )
    .await?;
    tx.commit().await?;
    Ok(disposition)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn distill_extracts_paths_and_tools() {
        let steps = vec![
            TraceStep::tool_start(
                1,
                "grep",
                Some(json!({ "pattern": "context_map", "path": "src/company_os" })),
            ),
            TraceStep::tool_end(
                1,
                "grep",
                Some(json!({ "message": "src/company_os/context_map_peek.rs:1:mod" })),
                Some(12),
            ),
        ];
        let trace_id = Uuid::new_v4();
        let out = distill_context_map_from_steps(&steps, None, trace_id, 8_000);
        assert!(out.is_some());
        let (_, body, edits) = out.unwrap();
        assert!(body.contains("src/company_os"));
        assert!(body.contains("grep"));
        assert_eq!(edits["version"], 2);
        assert!(edits["ops"]
            .as_array()
            .unwrap()
            .iter()
            .all(|op| op["entry"]["trace_id"] == trace_id.to_string()));
    }

    #[test]
    fn repeated_context_upserts_and_evicts_lower_priority_entries() {
        let first_trace = Uuid::new_v4();
        let second_trace = Uuid::new_v4();
        let first = vec![
            TraceStep::tool_start(1, "read_file", Some(json!({"path": "src/company_os"}))),
            TraceStep::tool_end(1, "read_file", Some(json!("source of truth")), None),
        ];
        let second = vec![
            TraceStep::tool_start(2, "read_file", Some(json!({"path": "src/company_os"}))),
            TraceStep::tool_end(2, "read_file", Some(json!("new observation")), None),
        ];
        let (_, first_body, _) =
            distill_context_map_from_steps(&first, None, first_trace, 8_000).unwrap();
        let (_, second_body, _) =
            distill_context_map_from_steps(&second, None, second_trace, 8_000).unwrap();
        let (unbounded, all) = bounded_context_map(
            parse_context_map_body(&second_body),
            parse_context_map_body(&first_body),
            8_000,
        );
        assert_eq!(all.iter().filter(|entry| entry.kind == "path").count(), 1);
        assert_eq!(
            all.iter()
                .filter(|entry| entry.kind == "observation")
                .count(),
            1
        );
        assert!(!unbounded.contains("source of truth"));
        assert!(unbounded.contains("new observation"));
        assert!(
            all.iter()
                .find(|entry| entry.kind == "path")
                .unwrap()
                .trace_id
                == Some(second_trace)
        );
        let path_only_size = bounded_context_map(
            all.iter()
                .filter(|entry| entry.kind == "path")
                .cloned()
                .collect(),
            Vec::new(),
            8_000,
        )
        .0
        .chars()
        .count();
        let (bounded, retained) = bounded_context_map(
            parse_context_map_body(&second_body),
            parse_context_map_body(&first_body),
            path_only_size,
        );
        assert!(unbounded.chars().count() > path_only_size);
        assert!(bounded.chars().count() <= path_only_size);
        assert_eq!(retained.len(), 1);
        assert_eq!(retained[0].kind, "path");
        assert_eq!(retained[0].trace_id, Some(second_trace));
    }

    #[test]
    fn prior_manual_map_is_retained_ahead_of_trace_observations() {
        let prior = parse_context_map_body("Operator approval is required before promotion.");
        let budget = bounded_context_map(Vec::new(), prior.clone(), 8_000)
            .0
            .chars()
            .count();
        let proposed = vec![entry(
            "observation",
            2,
            "A trace snippet that must be verified".into(),
            Uuid::new_v4(),
            None,
            Some(1),
            Some("read_file".into()),
        )];
        let (body, retained) = bounded_context_map(proposed, prior, budget);
        assert_eq!(retained.len(), 1);
        assert_eq!(retained[0].kind, "legacy");
        assert!(body.contains("Operator approval is required"));
    }
}
