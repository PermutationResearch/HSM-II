//! Auto-bridge from persisted traces to trace-skill promotion proposals (Reflex loop).
//!
//! Success path: optional via `HSM_TRACE2SKILL_AUTO_PROPOSE=1`.
//! Failure path: default-on via `HSM_TRACE2SKILL_REFLEX=1` (set `0` to disable).

use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use sqlx::{PgPool, Postgres, Transaction};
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
            || mentions_nonzero_exit_code(&text);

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

/// Return the durable failure-class identity used by the terminal failure
/// ledger. The worker supplies the ledger's class when it is already present;
/// this fallback keeps standalone trace writers fail-closed and searchable.
pub fn failure_class_for_trace(steps: &[TraceStep], outcome: &str) -> Option<String> {
    if outcome == "success" || outcome == "settlement_pending" {
        return None;
    }
    let taxonomy = build_error_taxonomy(steps, outcome);
    taxonomy
        .get("categories")
        .and_then(Value::as_array)
        .and_then(|categories| categories.iter().find_map(Value::as_str))
        .map(str::to_string)
        .or_else(|| Some("worker_error".to_string()))
}

fn classify_failure_text(text: &str, tool: &str) -> String {
    if text.contains("missing script")
        || (text.contains("npm err!") && text.contains("missing"))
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
    {
        return "stale_endpoint".into();
    }
    if text.contains("timeout") || text.contains("timed out") {
        return "timeout".into();
    }
    // Weaker, bare-word signal: checked after the timeout branch so a genuine
    // timeout whose message happens to mention "endpoint" is not misclassified.
    if text.contains("endpoint") {
        return "stale_endpoint".into();
    }
    if tool.contains("bash") || tool.contains("shell") {
        return "shell_nonzero_exit".into();
    }
    "tool_failure".into()
}

/// True if `text` mentions an "exit code"/"exit code:" occurrence whose digits
/// are non-zero. Scans every occurrence rather than bailing out just because
/// *some* substep in a multi-step blob reported "exit code 0"; falls back to
/// the coarse whole-text heuristic when no numeric exit code is present at all.
fn mentions_nonzero_exit_code(text: &str) -> bool {
    let marker = "exit code";
    let mut idx = 0usize;
    let mut saw_digits = false;
    while let Some(rel) = text[idx..].find(marker) {
        let after = idx + rel + marker.len();
        let tail = text[after..].trim_start_matches(|c: char| c == ':' || c == ' ');
        let digits: String = tail.chars().take_while(char::is_ascii_digit).collect();
        if !digits.is_empty() {
            saw_digits = true;
            if digits.bytes().any(|b| b != b'0') {
                return true;
            }
        }
        idx = after;
    }
    !saw_digits
        && text.contains(marker)
        && !text.contains("exit code 0")
        && !text.contains("exit code: 0")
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

/// Update a promotion waiting on this exact verification run.
///
/// The claimed timestamp rejects traces from an earlier run of the same task. A
/// fresh claim without an expected run binding is a transient launch race, not
/// a definitive no-match: callers must retry after the launch transaction binds
/// `re_run_expected_run_id`.
pub(crate) async fn record_re_run_outcome_tx(
    tx: &mut Transaction<'_, Postgres>,
    company_id: Uuid,
    task_id: Uuid,
    run_id: Uuid,
    trace_id: Uuid,
    trace_created_at: chrono::DateTime<chrono::Utc>,
    outcome: &str,
) -> Result<&'static str, sqlx::Error> {
    let normalized = if outcome == "success" {
        "success"
    } else {
        "error"
    };
    let updated = sqlx::query(
        r#"UPDATE trace_skill_promotions
           SET re_run_trace_id = $4,
               re_run_outcome = $6,
               re_run_at = now(),
               updated_at = now()
           WHERE company_id = $1
             AND re_run_task_id = $2
             AND re_run_expected_run_id = $3
             AND status = 'proposed'
             AND re_run_outcome IS NULL
             AND re_run_claimed_at <= $5
             AND EXISTS (
                   SELECT 1 FROM tasks task
                   WHERE task.id = trace_skill_promotions.re_run_task_id
                     AND task.company_id = trace_skill_promotions.company_id
             )
             AND EXISTS (
                   SELECT 1 FROM agent_runs run
                   WHERE run.id = $3
                     AND run.company_id = trace_skill_promotions.company_id
                     AND run.task_id = trace_skill_promotions.re_run_task_id
             )"#,
    )
    .bind(company_id)
    .bind(task_id)
    .bind(run_id)
    .bind(trace_id)
    .bind(trace_created_at)
    .bind(normalized)
    .execute(&mut **tx)
    .await?;

    if updated.rows_affected() > 0 {
        return Ok("updated");
    }

    let expected_run_binding_pending: bool = sqlx::query_scalar(
        r#"SELECT EXISTS(
               SELECT 1
               FROM trace_skill_promotions promotion
               JOIN tasks task
                 ON task.id = promotion.re_run_task_id
                AND task.company_id = promotion.company_id
               WHERE promotion.company_id = $1
                 AND promotion.re_run_task_id = $2
                 AND promotion.status = 'proposed'
                 AND promotion.re_run_outcome IS NULL
                 AND promotion.re_run_claimed_at <= $3
                 AND promotion.re_run_expected_run_id IS NULL
           )"#,
    )
    .bind(company_id)
    .bind(task_id)
    .bind(trace_created_at)
    .fetch_one(&mut **tx)
    .await?;
    if expected_run_binding_pending {
        return Err(sqlx::Error::Protocol(
            "trace rerun expected-run binding pending".into(),
        ));
    }

    Ok("no_match")
}

/// Compatibility wrapper for complete traces written outside a caller-owned transaction.
pub async fn record_re_run_outcome(
    pool: &PgPool,
    task_id: Uuid,
    trace_id: Uuid,
    outcome: &str,
) -> Result<&'static str, sqlx::Error> {
    let mut tx = pool.begin().await?;
    let trace: Option<(Uuid, Uuid, chrono::DateTime<chrono::Utc>)> = sqlx::query_as(
        r#"SELECT company_id, run_id, created_at
           FROM agent_run_traces
           WHERE id = $1 AND task_id = $2
             AND outcome <> 'settlement_pending'
             AND trace_complete"#,
    )
    .bind(trace_id)
    .bind(task_id)
    .fetch_optional(&mut *tx)
    .await?;
    let disposition = match trace {
        Some((company_id, run_id, created_at)) => {
            record_re_run_outcome_tx(
                &mut tx, company_id, task_id, run_id, trace_id, created_at, outcome,
            )
            .await?
        }
        None => "no_match",
    };
    tx.commit().await?;
    Ok(disposition)
}

/// Create a trace-skill proposal after trace flush (inert until verifier approval).
///
/// Feature decisions are frozen by the caller so a retry cannot change meaning
/// when process environment changes between attempts.
pub(crate) async fn propose_skill_from_trace_tx(
    tx: &mut Transaction<'_, Postgres>,
    company_id: Uuid,
    trace_id: Uuid,
    task_id: Option<Uuid>,
    actor: &str,
    outcome: &str,
    steps: &[TraceStep],
    skill_snapshot: Option<&SkillSnapshotAtRun>,
    skill_body_excerpt: Option<&str>,
    auto_propose_success: bool,
    reflex_failure: bool,
) -> Result<&'static str, sqlx::Error> {
    let taxonomy = build_error_taxonomy(steps, outcome);
    let has_tool_failures = taxonomy
        .get("tool_failures")
        .and_then(|v| v.as_array())
        .is_some_and(|a| !a.is_empty());

    let is_success = outcome == "success";
    let is_failure = outcome == "error" || outcome == "failure" || outcome == "timeout";

    let from_failure = if is_success {
        if has_tool_failures && reflex_failure {
            true
        } else if auto_propose_success {
            false
        } else {
            return Ok("disabled");
        }
    } else if is_failure {
        if !reflex_failure {
            return Ok("disabled");
        }
        true
    } else {
        return Ok("not_applicable");
    };

    let empty_taxonomy = json!({});
    insert_proposal_tx(
        tx,
        company_id,
        trace_id,
        task_id,
        actor,
        outcome,
        if from_failure {
            &taxonomy
        } else {
            &empty_taxonomy
        },
        skill_snapshot,
        skill_body_excerpt,
        from_failure,
    )
    .await
}

/// Pool wrapper retained for the complete-trace writer.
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
) -> Result<&'static str, sqlx::Error> {
    let auto_propose_success = env_flags::trace2skill_auto_propose_success_enabled();
    let reflex_failure = env_flags::trace2skill_reflex_failure_enabled();
    let mut tx = pool.begin().await?;
    let disposition = propose_skill_from_trace_tx(
        &mut tx,
        company_id,
        trace_id,
        task_id,
        actor,
        outcome,
        steps,
        skill_snapshot,
        skill_body_excerpt,
        auto_propose_success,
        reflex_failure,
    )
    .await?;
    tx.commit().await?;
    Ok(disposition)
}

async fn insert_proposal_tx(
    tx: &mut Transaction<'_, Postgres>,
    company_id: Uuid,
    trace_id: Uuid,
    task_id: Option<Uuid>,
    actor: &str,
    outcome: &str,
    taxonomy: &Value,
    skill_snapshot: Option<&SkillSnapshotAtRun>,
    skill_body_excerpt: Option<&str>,
    from_failure: bool,
) -> Result<&'static str, sqlx::Error> {
    let task_title: Option<String> = if let Some(tid) = task_id {
        sqlx::query_scalar("SELECT title FROM tasks WHERE id = $1 AND company_id = $2")
            .bind(tid)
            .bind(company_id)
            .fetch_optional(&mut **tx)
            .await?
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

    let self_improvement_link = if from_failure && outcome != "success" {
        let failure_id: Option<Uuid> = sqlx::query_scalar(
            r#"SELECT failure.id
               FROM agent_run_traces trace
               JOIN run_failure_events failure
                 ON failure.company_id=trace.company_id
                AND failure.run_id=trace.run_id
                AND failure.failure_class=trace.failure_class
                AND failure.source='run_terminal'
               WHERE trace.company_id=$1 AND trace.id=$2
                 AND trace.run_id IS NOT NULL
                 AND trace.failure_class IS NOT NULL
               ORDER BY failure.created_at,failure.id LIMIT 1
               FOR SHARE OF trace"#,
        )
        .bind(company_id)
        .bind(trace_id)
        .fetch_optional(&mut **tx)
        .await?;
        let failure_id = failure_id.ok_or_else(|| {
            sqlx::Error::Protocol(
                "failed trace lacks an exact terminal failure event with the same class".into(),
            )
        })?;

        let existing: Option<(Uuid, Uuid, Option<Uuid>)> = sqlx::query_as(
            r#"SELECT id,failure_event_id,trace_id
               FROM self_improvement_proposals
               WHERE company_id=$1
                 AND (trace_id=$2 OR (failure_event_id=$3 AND status NOT IN ('rejected','rolled_back')))
               ORDER BY (trace_id=$2) DESC,created_at,id LIMIT 1
               FOR UPDATE"#,
        )
        .bind(company_id)
        .bind(trace_id)
        .bind(failure_id)
        .fetch_optional(&mut **tx)
        .await?;
        let proposal_id = if let Some((proposal_id, linked_failure, linked_trace)) = existing {
            if linked_failure != failure_id
                || linked_trace.is_some_and(|linked_trace| linked_trace != trace_id)
            {
                return Err(sqlx::Error::Protocol(
                    "existing self-improvement proposal conflicts with exact trace/failure link"
                        .into(),
                ));
            }
            sqlx::query(
                r#"UPDATE self_improvement_proposals
                   SET trace_id=$3,updated_at=now()
                   WHERE company_id=$1 AND id=$2
                     AND failure_event_id=$4
                     AND (trace_id IS NULL OR trace_id=$3)"#,
            )
            .bind(company_id)
            .bind(proposal_id)
            .bind(trace_id)
            .bind(failure_id)
            .execute(&mut **tx)
            .await?;
            proposal_id
        } else {
            sqlx::query_scalar(
                r#"INSERT INTO self_improvement_proposals
                   (company_id,failure_event_id,trace_id,proposal_type,target_surface,
                    patch_kind,proposed_patch,rationale,auto_apply_eligible)
                   VALUES ($1,$2,$3,'instruction_patch','skill_markdown','trace2skill_reflex',
                           $4,$5,true)
                   RETURNING id"#,
            )
            .bind(company_id)
            .bind(failure_id)
            .bind(trace_id)
            .bind(sqlx::types::Json(json!({
                "rule": body,
                "skill_slug": slug,
                "trace_id": trace_id,
                "failure_event_id": failure_id,
            })))
            .bind(format!(
                "Trace-derived Reflex proposal for terminal failure {failure_id} from trace {trace_id}"
            ))
            .fetch_one(&mut **tx)
            .await?
        };
        Some((failure_id, proposal_id))
    } else {
        None
    };

    let promotion_id: Option<Uuid> = sqlx::query_scalar(
        r#"INSERT INTO trace_skill_promotions
           (company_id, trace_id, proposed_skill_slug, proposed_name, proposed_description,
            proposed_body, proposed_by, source_outcome, error_taxonomy,
            skill_snapshot_slug, skill_snapshot_body_hash, self_improvement_proposal_id)
           VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12)
           ON CONFLICT DO NOTHING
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
    .bind(self_improvement_link.map(|(_, proposal_id)| proposal_id))
    .fetch_optional(&mut **tx)
    .await?;

    let (id, disposition) = if let Some(id) = promotion_id {
        (id, "created")
    } else {
        let existing: (Uuid, Option<Uuid>) = sqlx::query_as(
            r#"SELECT id,self_improvement_proposal_id
               FROM trace_skill_promotions
               WHERE company_id=$1 AND trace_id=$2
                 AND proposed_by IN ('trace2skill_auto','trace2skill_reflex')
               FOR UPDATE"#,
        )
        .bind(company_id)
        .bind(trace_id)
        .fetch_one(&mut **tx)
        .await?;
        if let Some((_, proposal_id)) = self_improvement_link {
            if existing.1.is_some_and(|linked| linked != proposal_id) {
                return Err(sqlx::Error::Protocol(
                    "trace promotion conflicts with authoritative self-improvement proposal".into(),
                ));
            }
            sqlx::query(
                r#"UPDATE trace_skill_promotions
                   SET self_improvement_proposal_id=$3,updated_at=now()
                   WHERE company_id=$1 AND id=$2
                     AND (self_improvement_proposal_id IS NULL OR self_improvement_proposal_id=$3)"#,
            )
            .bind(company_id)
            .bind(existing.0)
            .bind(proposal_id)
            .execute(&mut **tx)
            .await?;
        }
        (existing.0, "existing")
    };

    sqlx::query(
        r#"INSERT INTO governance_events
           (company_id, actor, action, subject_type, subject_id, payload, severity, origin)
           SELECT $1, $2, 'trace_skill_proposed', 'trace_skill_promotion', $3, $4, $5, 'system'
           WHERE NOT EXISTS (
               SELECT 1 FROM governance_events_stored
               WHERE company_id=$1 AND action='trace_skill_proposed'
                 AND subject_type='trace_skill_promotion' AND subject_id=$3
                 AND payload->>'trace_id'=$6::text
                 AND payload->>'self_improvement_proposal_id' IS NOT DISTINCT FROM $7::text
           )"#,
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
        "failure_event_id": self_improvement_link.map(|(failure_id, _)| failure_id),
        "self_improvement_proposal_id": self_improvement_link.map(|(_, proposal_id)| proposal_id),
    })))
    .bind(if from_failure { "medium" } else { "info" })
    .bind(trace_id)
    .bind(self_improvement_link.map(|(_, proposal_id)| proposal_id))
    .execute(&mut **tx)
    .await?;

    Ok(disposition)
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
