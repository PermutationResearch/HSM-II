//! PEEK-style context map proposals distilled from agent run traces.
//!
//! v1: heuristic distiller (tool paths + short outputs) — no extra LLM call.
//! Promotion is governance-gated via `context_map_promotion` HTTP routes.

use serde_json::{json, Value};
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
        || n.split('_').any(|segment| ORIENTATION_TOOLS.contains(&segment))
}

/// Build distill summary + proposed map body from trace steps.
pub fn distill_context_map_from_steps(
    steps: &[TraceStep],
    task_id: Option<Uuid>,
) -> Option<(String, String, Value)> {
    let mut paths = Vec::<String>::new();
    let mut tools = Vec::<String>::new();
    let mut notes = Vec::<String>::new();

    for step in steps {
        let tool = step.tool_name.as_deref().unwrap_or("").trim();
        if tool.is_empty() {
            continue;
        }
        if !tools.iter().any(|t| t == tool) {
            tools.push(tool.to_string());
        }
        if !is_orientation_tool(tool) {
            continue;
        }
        if let Some(p) = input_path_hint(step.input.as_ref()) {
            if !paths.iter().any(|x| x == &p) {
                paths.push(p);
            }
        }
        if step.step_kind == "tool_end" {
            let snip = output_snippet(step.output.as_ref());
            if !snip.is_empty() {
                notes.push(format!("- **{tool}** (turn {}): {snip}", step.turn));
            }
        }
    }

    if paths.is_empty() && notes.is_empty() && tools.len() < 2 {
        return None;
    }

    let mut sections = Vec::<String>::new();
    if !paths.is_empty() {
        let lines = paths
            .iter()
            .take(24)
            .map(|p| format!("- `{p}`"))
            .collect::<Vec<_>>()
            .join("\n");
        sections.push(format!("### Paths & queries (trace)\n{lines}"));
    }
    if !tools.is_empty() {
        let lines = tools
            .iter()
            .take(16)
            .map(|t| format!("- `{t}`"))
            .collect::<Vec<_>>()
            .join("\n");
        sections.push(format!("### Tools used (trace)\n{lines}"));
    }
    let notes_count = notes.len();
    if !notes.is_empty() {
        let lines = notes.into_iter().take(12).collect::<Vec<_>>().join("\n");
        sections.push(format!("### Observations (trace)\n{lines}"));
    }
    if let Some(tid) = task_id {
        sections.push(format!("### Run context\n- task_id: `{tid}`"));
    }

    let body = sections.join("\n\n");
    let summary = format!(
        "{} paths, {} tools, {} notes",
        paths.len(),
        tools.len(),
        notes_count
    );
    let edits = json!({
        "ops": sections.iter().map(|s| json!({ "op": "add", "section": s })).collect::<Vec<_>>()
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
    let Some((summary, body, edits)) = distill_context_map_from_steps(steps, task_id) else {
        return Ok("not_applicable");
    };
    let body = truncate(&body, max_body_chars);
    if body.trim().is_empty() {
        return Ok("not_applicable");
    }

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
        let out = distill_context_map_from_steps(&steps, None);
        assert!(out.is_some());
        let (_, body, _) = out.unwrap();
        assert!(body.contains("src/company_os"));
        assert!(body.contains("grep"));
    }
}
