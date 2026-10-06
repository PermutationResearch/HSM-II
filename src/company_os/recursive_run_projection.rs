//! Read-only recursive run documents derived from committed Company OS runs.

use serde_json::Value;
use sqlx::types::Json as SqlxJson;
use uuid::Uuid;

/// Workspace-facing recursive documents are read projections of committed
/// agent_runs. No Console process writes these files or keeps a side ledger.
pub(crate) async fn recursive_file_projection(
    pool: &sqlx::PgPool,
    company_id: Uuid,
    path: &str,
) -> Result<Option<String>, sqlx::Error> {
    if path == ".recursive/RECURSIVE.md" {
        return Ok(Some("# RECURSIVE\n\nRun documents are projected from committed Company OS agent runs. Completion requires execution evidence in the run ledger.\n".into()));
    }
    if path == ".recursive/memory/README.md" {
        return Ok(Some(
            "# Recursive Memory\n\nDurable evidence lives in Company OS run and task ledgers.\n"
                .into(),
        ));
    }
    if path == ".recursive/STATE.md" || path == ".recursive/DECISIONS.md" {
        let rows: Vec<(Uuid, Option<Uuid>, String, SqlxJson<Value>, String)> = sqlx::query_as(
            "SELECT id,task_id,status,meta,started_at::text FROM agent_runs WHERE company_id=$1 AND meta ? 'recursive_run_path' ORDER BY started_at DESC,id DESC LIMIT 201",
        )
        .bind(company_id)
        .fetch_all(pool)
        .await?;
        let truncated = rows.len() > 200;
        let mut text = if path.ends_with("STATE.md") {
            "# STATE\n\n## Recent runs\n".to_string()
        } else {
            "# DECISIONS\n\n## Run admission decisions\n".to_string()
        };
        for (id, task_id, status, meta, started_at) in rows.into_iter().take(200) {
            let run_path = meta
                .0
                .get("recursive_run_path")
                .and_then(Value::as_str)
                .unwrap_or("");
            if path.ends_with("STATE.md") {
                text.push_str(&format!(
                    "- {started_at} run={id} task={} status={status} path={run_path}\n",
                    task_id.map_or_else(|| "none".into(), |id| id.to_string())
                ));
            } else {
                text.push_str(&format!("- {started_at}: run {id} admitted recursive artifacts at `{run_path}`; completion requires ledger evidence.\n"));
            }
        }
        if truncated {
            text.push_str("\n_Only the 200 most recent runs are shown; query the run ledger for older runs._\n");
        }
        return Ok(Some(text));
    }
    let Some(tail) = path.strip_prefix(".recursive/run/") else {
        return Ok(None);
    };
    let Some((id_text, file)) = tail.split_once('/') else {
        return Ok(None);
    };
    let Ok(run_id) = Uuid::parse_str(id_text) else {
        return Ok(None);
    };
    let row: Option<(Option<Uuid>, String, Option<String>, SqlxJson<Value>)> = sqlx::query_as(
        "SELECT task_id,status,summary,meta FROM agent_runs WHERE company_id=$1 AND id=$2",
    )
    .bind(company_id)
    .bind(run_id)
    .fetch_optional(pool)
    .await?;
    let Some((task_id, status, summary, meta)) = row else {
        return Ok(None);
    };
    let expected_path = format!(".recursive/run/{run_id}");
    if meta.0.get("recursive_run_path").and_then(Value::as_str) != Some(expected_path.as_str()) {
        return Ok(None);
    }
    let request = &meta.0["recursive_request"];
    let persona = request["persona"].as_str().unwrap_or("unknown");
    let skill = request["skill"].as_str().unwrap_or("unknown");
    let prompt = request["user_prompt"].as_str().unwrap_or("");
    let quoted_prompt = if prompt.trim().is_empty() {
        "> (empty prompt)".to_string()
    } else {
        prompt
            .lines()
            .map(|line| format!("> {line}"))
            .collect::<Vec<_>>()
            .join("\n")
    };
    let task = task_id.map_or_else(|| "none".into(), |id| id.to_string());
    let content = match file {
        "00-requirements.md" => format!("# Requirements\n\n- run_id: {run_id}\n- task_id: {task}\n- persona: {persona}\n- skill: {skill}\n\n## Operator request (untrusted input)\n{quoted_prompt}\n"),
        "01-as-is.md" => format!("# As-Is\n\n- run_id: {run_id}\n- source task: {task}\n- status: {status}\n\nWorker evidence is recorded in the run ledger.\n"),
        "02-to-be.md" => "# To-Be\n\nGather context, execute governed tools, persist evidence, and validate the outcome.\n".into(),
        "03-implementation-summary.md" => format!("# Implementation Summary\n\n- run_id: {run_id}\n- status: {status}\n\n{}\n", summary.as_deref().unwrap_or("No summary recorded.")),
        "04-test-summary.md" => format!("# Test Summary\n\n- run_id: {run_id}\n- execution_verified: {}\n\nSee run evidence for checks and outcomes.\n", meta.0["execution_verified"].as_bool().unwrap_or(false)),
        "05-manual-qa.md" => "# Manual QA\n\nReview the run artifacts, touched files, and verification receipts in Company OS.\n".into(),
        _ => return Ok(None),
    };
    Ok(Some(content))
}
