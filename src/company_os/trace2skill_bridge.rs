//! Auto-bridge from persisted traces to trace-skill promotion proposals (Reflex loop).
//!
//! Success path: optional via `HSM_TRACE2SKILL_AUTO_PROPOSE=1`.
//! Failure path: default-on via `HSM_TRACE2SKILL_REFLEX=1` (set `0` to disable).

use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use sqlx::PgPool;
use uuid::Uuid;

use super::env_flags;
use super::trace_store::{SkillSnapshotAtRun, TraceStep};

pub fn sha256_hex(text: &str) -> String {
    let mut hasher = Sha256::new();
    hasher.update(text.as_bytes());
    format!("{:x}", hasher.finalize())
}

fn step_output_text(output: Option<&Value>) -> String {
    let Some(o) = output else {
        return String::new();
    };
    if let Some(s) = o.as_str() {
        return s.to_ascii_lowercase();
    }
    let mut parts = Vec::new();
    if let Some(msg) = o.get("message").and_then(|v| v.as_str()) {
        parts.push(msg.to_ascii_lowercase());
    }
    if let Some(detail) = o.get("detail").and_then(|v| v.as_str()) {
        parts.push(detail.to_ascii_lowercase());
    }
    if parts.is_empty() {
        o.to_string().to_ascii_lowercase()
    } else {
        parts.join(" ")
    }
}

/// Classify tool/shell failures from trace steps for Reflex proposals.
pub fn build_error_taxonomy(steps: &[TraceStep], outcome: &str) -> Value {
    let mut tool_failures = Vec::new();
    let mut categories = Vec::<String>::new();

    for step in steps {
        if step.step_kind != "tool_end" {
            continue;
        }
        let tool = step.tool_name.as_deref().unwrap_or("unknown");
        let output = step.output.as_ref();
        let mut exit_code = output
            .and_then(|o| o.get("exit_code").or_else(|| o.get("exitCode")))
            .and_then(|v| v.as_i64());
        if exit_code.is_none() {
            if let Some(msg) = output
                .and_then(|o| o.get("message"))
                .and_then(|v| v.as_str())
            {
                exit_code = super::trace_store::parse_exit_code_from_tool_message(msg);
            }
        }

        let text = step_output_text(output);

        let is_shell = tool.contains("bash")
            || tool.contains("shell")
            || tool.eq_ignore_ascii_case("execute_command")
            || tool.eq_ignore_ascii_case("run_terminal_cmd");

        let tool_success = output
            .and_then(|o| o.get("success"))
            .and_then(|v| v.as_bool());
        let failed = exit_code.is_some_and(|c| c != 0)
            || tool_success == Some(false)
            || (is_shell && exit_code.is_none() && text.contains("failed"))
            || text.contains("exit code")
                && !text.contains("exit code 0")
                && !text.contains("exit code: 0");

        if !failed {
            continue;
        }

        let category = classify_failure_text(&text, tool);
        if !categories.iter().any(|c| c == &category) {
            categories.push(category.clone());
        }

        tool_failures.push(json!({
            "tool": tool,
            "turn": step.turn,
            "exit_code": exit_code,
            "category": category,
            "summary": truncate_summary(&text, 400),
        }));
    }

    if outcome != "success" && tool_failures.is_empty() {
        categories.push("worker_error".into());
    }

    json!({
        "outcome": outcome,
        "categories": categories,
        "tool_failures": tool_failures,
        "has_shell_failure": tool_failures.iter().any(|f| {
            f.get("tool")
                .and_then(|t| t.as_str())
                .is_some_and(|t| t.contains("bash") || t.contains("shell"))
        }),
    })
}

fn classify_failure_text(text: &str, tool: &str) -> String {
    if text.contains("missing script")
        || text.contains("npm err!")
        || text.contains("pnpm") && text.contains("missing")
        || text.contains("script not found")
    {
        return "missing_script".into();
    }
    if text.contains("enoent")
        || text.contains("no such file")
        || text.contains("not found")
            && (text.contains("file") || text.contains("path") || text.contains("directory"))
    {
        return "missing_file".into();
    }
    if text.contains("404")
        || text.contains("410")
        || text.contains("econnrefused")
        || text.contains("connection refused")
        || text.contains("getaddrinfo")
        || text.contains("stale")
        || text.contains("endpoint")
    {
        return "stale_endpoint".into();
    }
    if text.contains("timeout") || text.contains("timed out") {
        return "timeout".into();
    }
    if tool.contains("bash") || tool.contains("shell") {
        return "shell_nonzero_exit".into();
    }
    "tool_failure".into()
}

fn truncate_summary(s: &str, max: usize) -> String {
    let t = s.trim();
    if t.chars().count() <= max {
        t.to_string()
    } else {
        t.chars().take(max).collect::<String>() + "…"
    }
}

fn build_proposed_body(
    trace_id: Uuid,
    actor: &str,
    outcome: &str,
    skill: Option<&SkillSnapshotAtRun>,
    taxonomy: &Value,
    skill_body_excerpt: Option<&str>,
) -> String {
    let mut out = String::new();
    out.push_str("## Reflex trace reflection\n\n");
    out.push_str(&format!("- Trace: `{trace_id}`\n"));
    out.push_str(&format!("- Outcome: `{outcome}`\n"));
    out.push_str(&format!("- Actor: `{actor}`\n"));

    if let Some(s) = skill {
        out.push_str(&format!(
            "- Skill at run: `{}` (body hash `{}`)\n",
            s.slug, s.body_hash
        ));
    }

    if let Some(cats) = taxonomy.get("categories").and_then(|v| v.as_array()) {
        if !cats.is_empty() {
            out.push_str("\n### Error taxonomy\n\n");
            for c in cats {
                if let Some(s) = c.as_str() {
                    out.push_str(&format!("- `{s}`\n"));
                }
            }
        }
    }

    if let Some(failures) = taxonomy.get("tool_failures").and_then(|v| v.as_array()) {
        if !failures.is_empty() {
            out.push_str("\n### Tool failures\n\n");
            for f in failures {
                let tool = f.get("tool").and_then(|v| v.as_str()).unwrap_or("?");
                let cat = f.get("category").and_then(|v| v.as_str()).unwrap_or("?");
                let summary = f.get("summary").and_then(|v| v.as_str()).unwrap_or("");
                out.push_str(&format!("- **{tool}** ({cat}): {summary}\n"));
            }
        }
    }

    out.push_str("\n### Suggested patch (review before promote)\n\n");
    out.push_str(
        "- Replace hardcoded commands, file paths, or endpoints with values verified against the workspace.\n\
         - Re-run the originating task after approval to confirm the patch.\n",
    );

    if let Some(excerpt) = skill_body_excerpt.filter(|s| !s.is_empty()) {
        out.push_str("\n### Skill excerpt at run\n\n");
        out.push_str(excerpt);
        out.push('\n');
    }

    out
}

/// Update promotions waiting on a verification re-run when the task trace flushes.
pub async fn record_re_run_outcome(pool: &PgPool, task_id: Uuid, trace_id: Uuid, outcome: &str) {
    let normalized = if outcome == "success" {
        "success"
    } else {
        "error"
    };
    let _ = sqlx::query(
        r#"UPDATE trace_skill_promotions
           SET re_run_trace_id = $2,
               re_run_outcome = $3,
               re_run_at = now(),
               updated_at = now()
           WHERE re_run_task_id = $1
             AND status = 'proposed'
             AND re_run_outcome IS NULL"#,
    )
    .bind(task_id)
    .bind(trace_id)
    .bind(normalized)
    .execute(pool)
    .await;
}

/// Create a trace-skill proposal row after trace flush (inert until verifier approves).
pub async fn propose_skill_from_trace(
    pool: &PgPool,
    company_id: Uuid,
    trace_id: Uuid,
    task_id: Option<Uuid>,
    actor: &str,
    outcome: &str,
    steps: &[TraceStep],
    skill_snapshot: Option<&SkillSnapshotAtRun>,
    skill_body_excerpt: Option<&str>,
) -> Option<Uuid> {
    let taxonomy = build_error_taxonomy(steps, outcome);
    let has_tool_failures = taxonomy
        .get("tool_failures")
        .and_then(|v| v.as_array())
        .is_some_and(|a| !a.is_empty());

    let is_success = outcome == "success";
    let is_failure = outcome == "error" || outcome == "failure" || outcome == "timeout";

    // Reflex: tool/shell failures even when the worker run finished with outcome=success.
    if is_success && has_tool_failures && env_flags::trace2skill_reflex_failure_enabled() {
        return insert_proposal(
            pool,
            company_id,
            trace_id,
            task_id,
            actor,
            outcome,
            &taxonomy,
            skill_snapshot,
            skill_body_excerpt,
            true,
        )
        .await;
    }

    if is_success && !env_flags::trace2skill_auto_propose_success_enabled() {
        return None;
    }
    if is_failure && !env_flags::trace2skill_reflex_failure_enabled() {
        return None;
    }
    if !is_success && !is_failure {
        return None;
    }

    if is_failure {
        let has_signal = has_tool_failures || outcome != "success";
        if !has_signal {
            return None;
        }
        return insert_proposal(
            pool,
            company_id,
            trace_id,
            task_id,
            actor,
            outcome,
            &taxonomy,
            skill_snapshot,
            skill_body_excerpt,
            true,
        )
        .await;
    }

    insert_proposal(
        pool,
        company_id,
        trace_id,
        task_id,
        actor,
        outcome,
        &json!({}),
        skill_snapshot,
        skill_body_excerpt,
        false,
    )
    .await
}

async fn insert_proposal(
    pool: &PgPool,
    company_id: Uuid,
    trace_id: Uuid,
    task_id: Option<Uuid>,
    actor: &str,
    outcome: &str,
    taxonomy: &Value,
    skill_snapshot: Option<&SkillSnapshotAtRun>,
    skill_body_excerpt: Option<&str>,
    from_failure: bool,
) -> Option<Uuid> {
    let task_title: Option<String> = if let Some(tid) = task_id {
        sqlx::query_scalar("SELECT title FROM tasks WHERE id = $1 AND company_id = $2")
            .bind(tid)
            .bind(company_id)
            .fetch_optional(pool)
            .await
            .ok()
            .flatten()
    } else {
        None
    };

    let slug = skill_snapshot
        .map(|s| s.slug.clone())
        .or_else(|| task_id.map(|t| format!("trace2skill-task-{}", &t.to_string()[..8])))
        .unwrap_or_else(|| format!("trace2skill-{}", &trace_id.to_string()[..8]));

    let name = if from_failure {
        format!(
            "Reflex patch: {}",
            task_title.clone().unwrap_or_else(|| slug.clone())
        )
    } else {
        task_title
            .clone()
            .unwrap_or_else(|| "Trace-derived skill".into())
    };

    let description = if from_failure {
        format!(
            "Auto-proposed Reflex patch from failed trace `{trace_id}` (taxonomy: {}).",
            taxonomy
                .get("categories")
                .and_then(|v| v.as_array())
                .map(|a| a.len())
                .unwrap_or(0)
        )
    } else {
        format!(
            "Auto-proposed from successful trace `{trace_id}` for task `{}`.",
            task_id
                .map(|t| t.to_string())
                .unwrap_or_else(|| "none".into())
        )
    };

    let body = build_proposed_body(
        trace_id,
        actor,
        outcome,
        skill_snapshot,
        taxonomy,
        skill_body_excerpt,
    );

    let promotion_id: Result<Uuid, sqlx::Error> = sqlx::query_scalar(
        r#"INSERT INTO trace_skill_promotions
           (company_id, trace_id, proposed_skill_slug, proposed_name, proposed_description,
            proposed_body, proposed_by, source_outcome, error_taxonomy,
            skill_snapshot_slug, skill_snapshot_body_hash)
           VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11)
           RETURNING id"#,
    )
    .bind(company_id)
    .bind(trace_id)
    .bind(&slug)
    .bind(&name)
    .bind(&description)
    .bind(&body)
    .bind(if from_failure {
        "trace2skill_reflex"
    } else {
        "trace2skill_auto"
    })
    .bind(outcome)
    .bind(sqlx::types::Json(taxonomy))
    .bind(skill_snapshot.map(|s| s.slug.as_str()))
    .bind(skill_snapshot.map(|s| s.body_hash.as_str()))
    .fetch_one(pool)
    .await;

    match promotion_id {
        Ok(id) => {
            let _ = sqlx::query(
                r#"INSERT INTO governance_events
                   (company_id, actor, action, subject_type, subject_id, payload, severity)
                   VALUES ($1, $2, 'trace_skill_proposed', 'trace_skill_promotion', $3, $4, $5)"#,
            )
            .bind(company_id)
            .bind(if from_failure {
                "trace2skill_reflex"
            } else {
                "trace2skill_auto"
            })
            .bind(id.to_string())
            .bind(sqlx::types::Json(json!({
                "trace_id": trace_id,
                "task_id": task_id,
                "skill_slug": slug,
                "source_outcome": outcome,
                "error_taxonomy": taxonomy,
                "activation": "none",
                "auto": true,
                "reflex": from_failure,
            })))
            .bind(if from_failure { "medium" } else { "info" })
            .execute(pool)
            .await;
            Some(id)
        }
        Err(e) => {
            tracing::warn!(target: "hsm.trace2skill_bridge", error = %e, "auto skill proposal failed");
            None
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::company_os::trace_store::TraceStep;

    #[test]
    fn taxonomy_detects_exit_code_in_message_field() {
        let steps = vec![TraceStep {
            turn: 0,
            step_kind: "tool_end".into(),
            tool_name: Some("bash".into()),
            input: None,
            output: Some(json!({
                "success": false,
                "message": "Command failed (exit code 254)\n\nstdout:\n\nstderr:\nnpm ERR!"
            })),
            latency_ms: None,
        }];
        let tax = build_error_taxonomy(&steps, "success");
        assert_eq!(tax["tool_failures"].as_array().unwrap().len(), 1);
        assert!(tax["has_shell_failure"].as_bool().unwrap());
    }

    #[test]
    fn taxonomy_detects_missing_script_and_shell_exit() {
        let steps = vec![TraceStep {
            turn: 1,
            step_kind: "tool_end".into(),
            tool_name: Some("bash".into()),
            input: None,
            output: Some(json!({
                "exit_code": 1,
                "detail": "npm ERR! Missing script: \"smoke\""
            })),
            latency_ms: None,
        }];
        let tax = build_error_taxonomy(&steps, "error");
        let cats = tax["categories"].as_array().unwrap();
        assert!(cats.iter().any(|c| c == "missing_script"));
        assert_eq!(tax["tool_failures"].as_array().unwrap().len(), 1);
    }
}
