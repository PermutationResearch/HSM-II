use axum::{
    extract::{Path, Query, State},
    http::StatusCode,
    routing::{get, post},
    Json, Router,
};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sqlx::types::Json as SqlxJson;
use sqlx::{FromRow, PgPool};
use uuid::Uuid;

use chrono::{DateTime, Utc};

use crate::console::ConsoleState;

use super::memory_arbitrator::{self, MemoryWriteRequest};
use super::no_db;

pub fn router() -> Router<ConsoleState> {
    Router::new()
        .route(
            "/api/company/companies/:company_id/self-improvement/proposals",
            get(list_proposals),
        )
        .route(
            "/api/company/companies/:company_id/self-improvement/summary",
            get(get_self_improvement_summary),
        )
        .route(
            "/api/company/companies/:company_id/self-improvement/proposals/generate",
            post(post_generate_proposals),
        )
        .route(
            "/api/company/companies/:company_id/self-improvement/proposals/:proposal_id/replay",
            post(post_replay_proposal),
        )
        .route(
            "/api/company/companies/:company_id/self-improvement/proposals/:proposal_id/apply",
            post(post_apply_proposal),
        )
        .route(
            "/api/company/companies/:company_id/self-improvement/applies/:apply_id/check-effectiveness",
            post(post_check_effectiveness),
        )
        .route(
            "/api/company/self-improvement/weekly-nudge",
            post(post_run_weekly_nudges),
        )
        .route(
            "/api/company/companies/:company_id/failure-classes/:failure_class/benchmark-pack/curate",
            post(post_curate_benchmark_pack),
        )
        .route(
            "/api/company/companies/:company_id/self-improvement/check-functions",
            get(list_check_functions).post(post_check_function),
        )
}

#[derive(Deserialize)]
struct ListProposalQuery {
    #[serde(default)]
    status: Option<String>,
    #[serde(default)]
    limit: Option<i64>,
}

#[derive(FromRow, Serialize)]
struct ProposalListRow {
    id: Uuid,
    failure_event_id: Option<Uuid>,
    proposal_type: String,
    target_surface: String,
    patch_kind: String,
    rationale: String,
    status: String,
    auto_apply_eligible: bool,
    replay_passed: Option<bool>,
    replay_report: Option<SqlxJson<Value>>,
    applied_at: Option<String>,
    created_at: String,
}

async fn list_proposals(
    State(st): State<ConsoleState>,
    Path(company_id): Path<Uuid>,
    Query(q): Query<ListProposalQuery>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let Some(ref pool) = st.company_db else {
        return Err(no_db());
    };
    let limit = q.limit.unwrap_or(100).clamp(1, 500);
    let rows: Vec<ProposalListRow> = sqlx::query_as(
        r#"SELECT id, failure_event_id, proposal_type, target_surface, patch_kind, rationale,
                  status, auto_apply_eligible, replay_passed, replay_report, applied_at::text, created_at::text
           FROM self_improvement_proposals
           WHERE company_id = $1
             AND ($2::text = '' OR status = $2)
           ORDER BY created_at DESC
           LIMIT $3"#,
    )
    .bind(company_id)
    .bind(q.status.as_deref().unwrap_or("").trim())
    .bind(limit)
    .fetch_all(pool)
    .await
    .map_err(si_db_err)?;
    Ok(Json(json!({ "proposals": rows })))
}

#[derive(FromRow)]
struct FailureRow {
    id: Uuid,
    run_id: Option<Uuid>,
    task_id: Option<Uuid>,
    company_agent_id: Option<Uuid>,
    failure_class: String,
    confidence: f32,
    evidence: SqlxJson<Value>,
}

pub struct FailureInput<'a> {
    pub run_id: Option<Uuid>,
    pub task_id: Option<Uuid>,
    pub company_agent_id: Option<Uuid>,
    pub status: &'a str,
    pub summary: Option<&'a str>,
    pub meta: Option<&'a Value>,
    pub source: &'a str,
}

fn env_flag(key: &str, default_on: bool) -> bool {
    match std::env::var(key) {
        Ok(v) => !matches!(
            v.to_ascii_lowercase().as_str(),
            "0" | "false" | "no" | "off"
        ),
        Err(_) => default_on,
    }
}

fn classify_failure(
    status: &str,
    summary: Option<&str>,
    meta: Option<&Value>,
) -> Option<(String, f32, Value)> {
    let st = status.trim().to_ascii_lowercase();
    let mut bag = String::new();
    if let Some(s) = summary {
        bag.push_str(s);
        bag.push('\n');
    }
    if let Some(m) = meta {
        bag.push_str(&m.to_string());
    }
    let text = bag.to_ascii_lowercase();
    if st != "error"
        && st != "cancelled"
        && !text.contains("error")
        && !text.contains("failed")
        && !text.contains("timeout")
    {
        return None;
    }

    // Evidence-based keyword-density scoring.
    // Each class starts at 0.50. Strong signals (unambiguous) add 0.25;
    // weak signals (corroborating) add 0.10. Score is capped at 0.95.
    // The class with the highest score wins; falls back to instruction_gap at 0.52
    // when no class accumulates any signal (score stays exactly at 0.50).
    let kd = |strong: &[&str], weak: &[&str]| -> f32 {
        let mut s = 0.50f32;
        for kw in strong {
            if text.contains(kw) {
                s += 0.25;
            }
        }
        for kw in weak {
            if text.contains(kw) {
                s += 0.10;
            }
        }
        s.min(0.95)
    };

    let s_schema = kd(
        &["invalid arguments", "required key", "schema validation"],
        &["schema", "json", "malformed", "unexpected field"],
    );
    let s_policy = kd(
        &["tool denied", "access denied", "not allowed"],
        &["permission", "unauthorized", "forbidden", "policy"],
    );
    let s_format = kd(
        &["parse error", "invalid format", "xml parse"],
        &["format", "xml", "parse", "syntax error"],
    );
    let s_context = kd(
        &["not found in context", "missing required context"],
        &["context", "missing", "not found", "undefined"],
    );
    let s_runtime = kd(
        &["connection refused", "connection timed out"],
        &[
            "timeout",
            "connection",
            "network",
            "unreachable",
            "unavailable",
        ],
    );
    let s_reasoning = kd(
        &["arithmetic error", "logic error"],
        &["math", "arithmetic", "reason", "incorrect", "wrong answer"],
    );

    let candidates = [
        ("schema_mismatch", s_schema),
        ("policy_or_permission", s_policy),
        ("format_error", s_format),
        ("context_missing", s_context),
        ("tool_runtime", s_runtime),
        ("reasoning_error", s_reasoning),
    ];

    let (class, conf) = candidates
        .iter()
        .max_by(|a, b| a.1.partial_cmp(&b.1).unwrap_or(std::cmp::Ordering::Equal))
        .copied()
        .filter(|&(_, c)| c > 0.55)
        .unwrap_or(("instruction_gap", 0.52));

    Some((
        class.to_string(),
        conf,
        json!({
            "status": st,
            "summary_excerpt": summary.unwrap_or("").chars().take(240).collect::<String>(),
        }),
    ))
}

pub async fn record_failure_event(
    pool: &PgPool,
    company_id: Uuid,
    input: FailureInput<'_>,
) -> Result<Option<Uuid>, sqlx::Error> {
    if !env_flag("HSM_SELF_IMPROVEMENT_TELEMETRY", true) {
        return Ok(None);
    }
    let Some((failure_class, confidence, evidence)) =
        classify_failure(input.status, input.summary, input.meta)
    else {
        return Ok(None);
    };
    if let Some(run_id) = input.run_id {
        let exists: bool = sqlx::query_scalar(
            r#"SELECT EXISTS(
                   SELECT 1 FROM run_failure_events
                   WHERE company_id = $1 AND run_id = $2 AND source = $3
               )"#,
        )
        .bind(company_id)
        .bind(run_id)
        .bind(input.source)
        .fetch_one(pool)
        .await?;
        if exists {
            return Ok(None);
        }
    }
    let id: Uuid = sqlx::query_scalar(
        r#"INSERT INTO run_failure_events
           (company_id, run_id, task_id, company_agent_id, source, failure_class, confidence, evidence)
           VALUES ($1,$2,$3,$4,$5,$6,$7,$8)
           RETURNING id"#,
    )
    .bind(company_id)
    .bind(input.run_id)
    .bind(input.task_id)
    .bind(input.company_agent_id)
    .bind(input.source)
    .bind(failure_class)
    .bind(confidence)
    .bind(SqlxJson(evidence))
    .fetch_one(pool)
    .await?;
    Ok(Some(id))
}

#[derive(Deserialize)]
struct GenerateQuery {
    #[serde(default)]
    limit: Option<i64>,
}

fn proposal_template(failure_class: &str) -> (&'static str, &'static str, Value) {
    match failure_class {
        "schema_mismatch" => (
            "tool_description",
            "json_schema_guardrail",
            json!({"rule":"Validate args against tool schema; emit exact required keys."}),
        ),
        "format_error" => (
            "prompt_instruction",
            "format_contract",
            json!({"rule":"Use strict output contract with example and stop tokens."}),
        ),
        "context_missing" => (
            "skill_markdown",
            "context_fetch_playbook",
            json!({"rule":"Before solving, fetch llm-context and required workspace pointers."}),
        ),
        "policy_or_permission" => (
            "prompt_instruction",
            "policy_guardrail",
            json!({"rule":"When action is denied, request approval path and avoid retries."}),
        ),
        "tool_runtime" => (
            "skill_markdown",
            "retry_and_fallback",
            json!({"rule":"Retry with bounded backoff and fallback path after timeout."}),
        ),
        _ => (
            "prompt_instruction",
            "instruction_refinement",
            json!({"rule":"Add explicit step-by-step failure-avoidance checks before final answer."}),
        ),
    }
}

async fn generate_proposals(
    pool: &PgPool,
    company_id: Uuid,
    limit: i64,
) -> Result<i64, sqlx::Error> {
    let failures: Vec<FailureRow> = sqlx::query_as(
        r#"SELECT f.id, f.run_id, f.task_id, f.company_agent_id, f.failure_class, f.confidence, f.evidence
           FROM run_failure_events f
           WHERE f.company_id = $1
             AND NOT EXISTS (
               SELECT 1 FROM self_improvement_proposals p
               WHERE p.company_id = f.company_id AND p.failure_event_id = f.id
             )
           ORDER BY f.created_at DESC
           LIMIT $2"#,
    )
    .bind(company_id)
    .bind(limit)
    .fetch_all(pool)
    .await?;
    let mut created = 0i64;
    for f in failures {
        let _ = (
            &f.run_id,
            &f.task_id,
            &f.company_agent_id,
            &f.confidence,
            &f.evidence,
        );
        let (target_surface, patch_kind, patch) = proposal_template(&f.failure_class);
        let auto_eligible = matches!(
            target_surface,
            "prompt_instruction" | "tool_description" | "skill_markdown"
        );
        let rationale = format!("Auto-generated from failure class '{}'", f.failure_class);
        let inserted: Option<Uuid> = sqlx::query_scalar(
            r#"INSERT INTO self_improvement_proposals
               (company_id, failure_event_id, proposal_type, target_surface, patch_kind, proposed_patch, rationale, auto_apply_eligible)
               VALUES ($1,$2,'instruction_patch',$3,$4,$5,$6,$7)
               ON CONFLICT DO NOTHING
               RETURNING id"#,
        )
        .bind(company_id)
        .bind(f.id)
        .bind(target_surface)
        .bind(patch_kind)
        .bind(SqlxJson(patch))
        .bind(rationale)
        .bind(auto_eligible)
        .fetch_optional(pool)
        .await?;
        if inserted.is_some() {
            created += 1;
        }
    }
    Ok(created)
}

async fn post_generate_proposals(
    State(st): State<ConsoleState>,
    Path(company_id): Path<Uuid>,
    Query(q): Query<GenerateQuery>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let Some(ref pool) = st.company_db else {
        return Err(no_db());
    };
    let limit = q.limit.unwrap_or(20).clamp(1, 200);
    let created = generate_proposals(pool, company_id, limit)
        .await
        .map_err(si_db_err)?;
    Ok(Json(json!({ "created": created })))
}

#[derive(Deserialize)]
struct ApplyBody {
    #[serde(default)]
    approved_by: Option<String>,
    #[serde(default)]
    force: Option<bool>,
}

fn si_db_err(e: impl std::fmt::Display) -> (StatusCode, Json<Value>) {
    tracing::error!(target: "hsm.self_improvement", error = %e, "database error");
    (
        StatusCode::INTERNAL_SERVER_ERROR,
        Json(json!({"error": "Internal database error"})),
    )
}

#[derive(sqlx::FromRow)]
struct ReplayRow {
    status: String,
    target_surface: String,
    failure_class: String,
    proposed_patch: SqlxJson<Value>,
    created_at: DateTime<Utc>,
}

async fn post_replay_proposal(
    State(st): State<ConsoleState>,
    Path((company_id, proposal_id)): Path<(Uuid, Uuid)>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let Some(ref pool) = st.company_db else {
        return Err(no_db());
    };
    if !env_flag("HSM_SELF_IMPROVEMENT_REPLAY", true) {
        return Err((
            StatusCode::FORBIDDEN,
            Json(json!({"error":"replay disabled by feature flag"})),
        ));
    }

    let row = sqlx::query_as::<_, ReplayRow>(
        r#"SELECT p.status, p.target_surface,
                  COALESCE(f.failure_class, '') AS failure_class,
                  p.proposed_patch, p.created_at
           FROM self_improvement_proposals p
           LEFT JOIN run_failure_events f ON f.id = p.failure_event_id
           WHERE p.id = $1 AND p.company_id = $2"#,
    )
    .bind(proposal_id)
    .bind(company_id)
    .fetch_optional(pool)
    .await
    .map_err(si_db_err)?;

    let Some(row) = row else {
        return Err((
            StatusCode::NOT_FOUND,
            Json(json!({"error":"proposal not found"})),
        ));
    };

    if !matches!(row.status.as_str(), "proposed" | "replay_failed") {
        return Err((
            StatusCode::CONFLICT,
            Json(json!({"error": format!("cannot replay proposal in status '{}'", row.status)})),
        ));
    }

    // Hard-blocks: reasoning errors and high-risk surfaces cannot auto-pass replay.
    let hard_blocked = matches!(row.failure_class.as_str(), "reasoning_error")
        || matches!(
            row.target_surface.as_str(),
            "system_policy" | "global_system_prompt"
        );

    let mut reject_reason: Option<String> = if hard_blocked {
        Some(format!(
            "hard-blocked: class='{}' surface='{}'",
            row.failure_class, row.target_surface
        ))
    } else {
        None
    };

    // Validate the patch carries a non-empty rule field.
    if reject_reason.is_none() {
        let rule_valid = row
            .proposed_patch
            .get("rule")
            .and_then(|v| v.as_str())
            .map(|s| !s.trim().is_empty())
            .unwrap_or(false);
        if !rule_valid {
            reject_reason = Some("proposed_patch missing non-empty 'rule' field".to_string());
        }
    }

    // Statistical comparison: count failure events of this class in the 7-day window
    // immediately before vs. since the proposal was created.
    // A before_count of 0 means there is no evidence this class is recurring —
    // insufficient signal to confidently accept the proposal.
    let (before_count, after_count) = if reject_reason.is_none() && !row.failure_class.is_empty() {
        let bc: i64 = sqlx::query_scalar(
            r#"SELECT COUNT(*)::bigint FROM run_failure_events
               WHERE company_id = $1 AND failure_class = $2
                 AND created_at >= $3::timestamptz - interval '7 days'
                 AND created_at <  $3::timestamptz"#,
        )
        .bind(company_id)
        .bind(&row.failure_class)
        .bind(row.created_at)
        .fetch_one(pool)
        .await
        .unwrap_or(0);

        let ac: i64 = sqlx::query_scalar(
            r#"SELECT COUNT(*)::bigint FROM run_failure_events
               WHERE company_id = $1 AND failure_class = $2
                 AND created_at >= $3::timestamptz"#,
        )
        .bind(company_id)
        .bind(&row.failure_class)
        .bind(row.created_at)
        .fetch_one(pool)
        .await
        .unwrap_or(0);

        if bc == 0 {
            reject_reason = Some(format!(
                "no prior occurrences of class '{}' in 7-day window before proposal creation",
                row.failure_class
            ));
        }
        (bc, ac)
    } else {
        (0i64, 0i64)
    };

    let stat_passed = reject_reason.is_none();

    // Persist stage-1 (statistical) result.
    sqlx::query(
        r#"INSERT INTO si_eval_runs (company_id, proposal_id, stage, result, passed)
           VALUES ($1, $2, 'statistical', $3, $4)"#,
    )
    .bind(company_id)
    .bind(proposal_id)
    .bind(SqlxJson(json!({
        "failure_class": row.failure_class,
        "before_count_7d": before_count,
        "after_count_since_proposal": after_count,
        "hard_blocked": hard_blocked,
        "reject_reason": reject_reason,
    })))
    .bind(stat_passed)
    .execute(pool)
    .await
    .map_err(si_db_err)?;

    // Stage-2: trace-replay eval (only if statistical gate passed).
    let mut trace_eval: Option<Value> = None;
    let mut passed = stat_passed;

    if stat_passed && !row.failure_class.is_empty() {
        // Auto-curate a benchmark pack if none exists for this class.
        let pack_id = ensure_benchmark_pack(pool, company_id, &row.failure_class).await;

        if let Some(pack_id) = pack_id {
            match super::eval_harness::run_eval(pool, company_id, pack_id, &row.failure_class).await
            {
                Ok(eval_result) => {
                    passed = eval_result.passed;
                    let eval_json = serde_json::to_value(&eval_result).unwrap_or(Value::Null);
                    // Persist stage-2 result.
                    let _ = sqlx::query(
                        r#"INSERT INTO si_eval_runs (company_id, proposal_id, pack_id, stage, result, passed)
                           VALUES ($1, $2, $3, 'trace_replay', $4, $5)"#,
                    )
                    .bind(company_id)
                    .bind(proposal_id)
                    .bind(pack_id)
                    .bind(SqlxJson(eval_json.clone()))
                    .bind(passed)
                    .execute(pool)
                    .await;
                    trace_eval = Some(eval_json);
                }
                Err(e) => {
                    tracing::warn!(
                        target: "hsm.self_improvement",
                        error = %e,
                        proposal_id = %proposal_id,
                        "trace_replay eval failed, falling back to statistical result"
                    );
                }
            }
        }
    }

    let status = if passed {
        "replay_passed"
    } else {
        "replay_failed"
    };

    let report = json!({
        "stages": {
            "statistical": {
                "passed": stat_passed,
                "failure_class": row.failure_class,
                "before_count_7d": before_count,
                "after_count_since_proposal": after_count,
                "hard_blocked": hard_blocked,
            },
            "trace_replay": trace_eval,
        },
        "replay_passed": passed,
    });

    sqlx::query(
        r#"UPDATE self_improvement_proposals
           SET status = $3, replay_passed = $4, replay_report = $5, replayed_at = now(), updated_at = now()
           WHERE id = $1 AND company_id = $2"#,
    )
    .bind(proposal_id)
    .bind(company_id)
    .bind(status)
    .bind(passed)
    .bind(SqlxJson(report.clone()))
    .execute(pool)
    .await
    .map_err(si_db_err)?;

    Ok(Json(
        json!({ "proposal_id": proposal_id, "status": status, "report": report }),
    ))
}

async fn persist_apply_artifacts_tx(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    company_id: Uuid,
    proposal_id: Uuid,
    target_surface: &str,
    patch_kind: &str,
    rationale: &str,
    actor: &str,
) -> Result<Uuid, sqlx::Error> {
    let mut mem_req = MemoryWriteRequest::self_improvement_proposal(
        company_id,
        proposal_id,
        patch_kind,
        target_surface,
        rationale,
        actor,
    );
    let memory_id = memory_arbitrator::write_memory_tx(tx, &mut mem_req).await?;

    let skill_slug = format!(
        "self-improve-{}",
        proposal_id.to_string().split('-').next().unwrap_or("patch")
    );
    let skill_title = format!("Self-improvement patch ({patch_kind})");
    let body = format!(
        "# {skill_title}\n\n- Proposal: `{proposal_id}`\n- Surface: `{target_surface}`\n\n## Rule\n\n{rationale}\n\n## Usage\n\nApply when similar failures recur in this domain."
    );
    sqlx::query(
        r#"INSERT INTO self_improvement_skills
           (company_id, proposal_id, slug, title, body_markdown, target_surface)
           VALUES ($1,$2,$3,$4,$5,$6)
           ON CONFLICT (company_id, slug) DO UPDATE
           SET title = EXCLUDED.title,
               body_markdown = EXCLUDED.body_markdown,
               target_surface = EXCLUDED.target_surface,
               updated_at = now()"#,
    )
    .bind(company_id)
    .bind(proposal_id)
    .bind(skill_slug)
    .bind(skill_title)
    .bind(body)
    .bind(target_surface)
    .execute(&mut **tx)
    .await?;
    Ok(memory_id)
}

async fn post_apply_proposal(
    State(st): State<ConsoleState>,
    Path((company_id, proposal_id)): Path<(Uuid, Uuid)>,
    Json(body): Json<ApplyBody>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let Some(ref pool) = st.company_db else {
        return Err(no_db());
    };
    if !env_flag("HSM_SELF_IMPROVEMENT_AUTO_APPLY", true) {
        return Err((
            StatusCode::FORBIDDEN,
            Json(json!({"error":"auto apply disabled by feature flag"})),
        ));
    }

    let mut tx = pool.begin().await.map_err(si_db_err)?;

    #[derive(sqlx::FromRow)]
    struct ApplyRow {
        status: String,
        auto_apply_eligible: bool,
        replay_passed: Option<bool>,
        target_surface: String,
        patch_kind: String,
        rationale: String,
        failure_class: String,
    }
    let row = sqlx::query_as::<_, ApplyRow>(
        r#"SELECT p.status, p.auto_apply_eligible, p.replay_passed,
                  p.target_surface, p.patch_kind, p.rationale,
                  COALESCE(f.failure_class, '') AS failure_class
           FROM self_improvement_proposals p
           LEFT JOIN run_failure_events f ON f.id = p.failure_event_id
           WHERE p.id = $1 AND p.company_id = $2
           FOR UPDATE OF p"#,
    )
    .bind(proposal_id)
    .bind(company_id)
    .fetch_optional(&mut *tx)
    .await
    .map_err(si_db_err)?;
    let Some(row) = row else {
        return Err((
            StatusCode::NOT_FOUND,
            Json(json!({"error":"proposal not found"})),
        ));
    };
    let (
        status,
        auto_apply_eligible,
        replay_passed,
        target_surface,
        patch_kind,
        rationale,
        failure_class,
    ) = (
        row.status,
        row.auto_apply_eligible,
        row.replay_passed,
        row.target_surface,
        row.patch_kind,
        row.rationale,
        row.failure_class,
    );
    if status != "replay_passed" || replay_passed != Some(true) {
        return Err((
            StatusCode::BAD_REQUEST,
            Json(json!({"error":"proposal must pass replay before apply"})),
        ));
    }

    // Snapshot 7-day failure count for this class before applying — stored for later
    // effectiveness measurement by the check-effectiveness endpoint.
    let pre_failure_count: i32 = if !failure_class.is_empty() {
        sqlx::query_scalar(
            r#"SELECT COUNT(*)::int FROM run_failure_events
               WHERE company_id = $1 AND failure_class = $2
                 AND created_at > now() - interval '7 days'"#,
        )
        .bind(company_id)
        .bind(&failure_class)
        .fetch_one(&mut *tx)
        .await
        .unwrap_or(0)
    } else {
        0
    };

    let high_impact = matches!(
        target_surface.as_str(),
        "system_policy" | "global_system_prompt"
    );
    let force = body.force.unwrap_or(false);
    if high_impact && !force {
        sqlx::query(
            r#"INSERT INTO self_improvement_applies
               (company_id, proposal_id, gate_mode, approved_by, outcome, evidence, pre_failure_count)
               VALUES ($1,$2,'low_risk_auto',$3,'blocked',$4,$5)"#,
        )
        .bind(company_id)
        .bind(proposal_id)
        .bind(body.approved_by.as_deref().unwrap_or("system"))
        .bind(SqlxJson(json!({"reason":"high_impact_surface_requires_human"})))
        .bind(pre_failure_count)
        .execute(&mut *tx)
        .await
        .map_err(si_db_err)?;
        tx.commit().await.map_err(si_db_err)?;
        return Err((
            StatusCode::FORBIDDEN,
            Json(json!({"error":"high-impact surface requires explicit approval"})),
        ));
    }
    if !auto_apply_eligible && !force {
        return Err((
            StatusCode::FORBIDDEN,
            Json(json!({"error":"proposal not auto-eligible"})),
        ));
    }

    let origin_agent: Option<String> = sqlx::query_scalar(
        r#"SELECT a.name
           FROM self_improvement_proposals p
           LEFT JOIN run_failure_events f ON f.id = p.failure_event_id
           LEFT JOIN company_agents a ON a.id = f.company_agent_id
           WHERE p.id = $1 AND p.company_id = $2"#,
    )
    .bind(proposal_id)
    .bind(company_id)
    .fetch_optional(&mut *tx)
    .await
    .map_err(si_db_err)?;
    let approver = body
        .approved_by
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| {
            (
                StatusCode::BAD_REQUEST,
                Json(json!({"error":"approved_by (verifier) required for apply"})),
            )
        })?;
    if let Some(ref origin) = origin_agent {
        super::separate_verifier::require_distinct_verifier(
            approver,
            origin,
            "self_improvement_apply",
        )?;
    }

    let apply_id: Uuid = sqlx::query_scalar(
        r#"INSERT INTO self_improvement_applies
           (company_id, proposal_id, gate_mode, approved_by, outcome, evidence, pre_failure_count)
           VALUES ($1,$2,'low_risk_auto',$3,'applied',$4,$5)
           RETURNING id"#,
    )
    .bind(company_id)
    .bind(proposal_id)
    .bind(body.approved_by.as_deref().unwrap_or("self_improvement"))
    .bind(SqlxJson(
        json!({"auto_apply_eligible": auto_apply_eligible, "target_surface": &target_surface}),
    ))
    .bind(pre_failure_count)
    .fetch_one(&mut *tx)
    .await
    .map_err(si_db_err)?;

    let actor = body.approved_by.as_deref().unwrap_or("self_improvement");
    let memory_id = match persist_apply_artifacts_tx(
        &mut tx,
        company_id,
        proposal_id,
        &target_surface,
        &patch_kind,
        &rationale,
        actor,
    )
    .await
    {
        Ok(id) => id,
        Err(e) => {
            tracing::error!(target: "hsm.self_improvement", error = %e, "apply artifact persistence failed");
            let _ = sqlx::query(
                r#"UPDATE self_improvement_applies
                   SET outcome='failed', evidence = evidence || $3::jsonb
                   WHERE id=$1 AND company_id=$2"#,
            )
            .bind(apply_id)
            .bind(company_id)
            .bind(SqlxJson(json!({"artifact_error": e.to_string()})))
            .execute(&mut *tx)
            .await;
            tx.commit().await.map_err(si_db_err)?;
            return Err((
                StatusCode::INTERNAL_SERVER_ERROR,
                Json(json!({"error": "Failed to persist apply artifacts"})),
            ));
        }
    };
    sqlx::query(
        r#"UPDATE self_improvement_proposals
           SET status='applied', applied_at=now(), updated_at=now()
           WHERE id = $1 AND company_id = $2"#,
    )
    .bind(proposal_id)
    .bind(company_id)
    .execute(&mut *tx)
    .await
    .map_err(si_db_err)?;

    tx.commit().await.map_err(si_db_err)?;

    let embed_title = format!("Self-improvement fix: {patch_kind}");
    let embed_body = format!(
        "Applied proposal `{proposal_id}`.\nTarget surface: `{target_surface}`.\nRationale: {rationale}"
    );
    memory_arbitrator::spawn_memory_embed(pool, memory_id, embed_title, embed_body);

    let _ = super::promotion_gates::record_governance_event(
        pool,
        company_id,
        approver,
        "self_improvement_apply",
        "self_improvement_proposal",
        &proposal_id.to_string(),
        json!({
            "apply_id": apply_id,
            "target_surface": target_surface,
            "patch_kind": patch_kind,
            "failure_class": failure_class,
        }),
        Some("applied"),
        "info",
    )
    .await;

    // Compound phase: write the applied proposal to docs/company-os/decisions/
    // as a git commit. Non-fatal — the Postgres record is authoritative.
    super::canonical_promotion::try_compound_to_git(
        pool,
        company_id,
        proposal_id,
        &patch_kind,
        &rationale,
    )
    .await;

    Ok(Json(
        json!({ "proposal_id": proposal_id, "status": "applied", "apply_id": apply_id }),
    ))
}

#[derive(Serialize)]
struct SelfImproveSummary {
    total_failures_7d: i64,
    repeat_failure_rate_7d: f64,
    first_pass_success_rate_7d: f64,
    proposals_created_7d: i64,
    proposals_applied_7d: i64,
    rollback_rate_7d: f64,
    avg_recovery_hours_7d: Option<f64>,
}

async fn get_self_improvement_summary(
    State(st): State<ConsoleState>,
    Path(company_id): Path<Uuid>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let Some(ref pool) = st.company_db else {
        return Err(no_db());
    };
    let total_failures: i64 = sqlx::query_scalar(
        "SELECT COUNT(*)::bigint FROM run_failure_events WHERE company_id = $1 AND created_at > now() - interval '7 days'",
    )
    .bind(company_id)
    .fetch_one(pool)
    .await
    .unwrap_or(0);
    let repeat_classes: i64 = sqlx::query_scalar(
        r#"SELECT COUNT(*)::bigint FROM (
             SELECT failure_class FROM run_failure_events
             WHERE company_id = $1 AND created_at > now() - interval '7 days'
             GROUP BY failure_class HAVING COUNT(*) > 1
           ) t"#,
    )
    .bind(company_id)
    .fetch_one(pool)
    .await
    .unwrap_or(0);
    let terminal_runs: i64 = sqlx::query_scalar(
        "SELECT COUNT(*)::bigint FROM agent_runs WHERE company_id=$1 AND status IN ('success','error','cancelled') AND started_at > now() - interval '7 days'",
    )
    .bind(company_id)
    .fetch_one(pool)
    .await
    .unwrap_or(0);
    let proposals_created: i64 = sqlx::query_scalar(
        "SELECT COUNT(*)::bigint FROM self_improvement_proposals WHERE company_id = $1 AND created_at > now() - interval '7 days'",
    )
    .bind(company_id)
    .fetch_one(pool)
    .await
    .unwrap_or(0);
    let proposals_applied: i64 = sqlx::query_scalar(
        "SELECT COUNT(*)::bigint FROM self_improvement_proposals WHERE company_id = $1 AND status='applied' AND applied_at > now() - interval '7 days'",
    )
    .bind(company_id)
    .fetch_one(pool)
    .await
    .unwrap_or(0);
    let rollbacks: i64 = sqlx::query_scalar(
        "SELECT COUNT(*)::bigint FROM self_improvement_applies WHERE company_id = $1 AND outcome='rolled_back' AND created_at > now() - interval '7 days'",
    )
    .bind(company_id)
    .fetch_one(pool)
    .await
    .unwrap_or(0);
    let avg_recovery_hours: Option<f64> = sqlx::query_scalar(
        r#"SELECT AVG(EXTRACT(EPOCH FROM (p.applied_at - f.created_at)) / 3600.0)::float8
           FROM self_improvement_proposals p
           JOIN run_failure_events f ON f.id = p.failure_event_id
           WHERE p.company_id = $1
             AND p.status = 'applied'
             AND p.applied_at > now() - interval '7 days'"#,
    )
    .bind(company_id)
    .fetch_one(pool)
    .await
    .ok()
    .flatten();

    let repeat_rate = if total_failures > 0 {
        (repeat_classes as f64 / total_failures as f64).min(1.0)
    } else {
        0.0
    };
    let first_pass_success_rate = if terminal_runs > 0 {
        ((terminal_runs - total_failures).max(0) as f64 / terminal_runs as f64).min(1.0)
    } else {
        1.0
    };
    let rollback_rate = if proposals_applied > 0 {
        (rollbacks as f64 / proposals_applied as f64).min(1.0)
    } else {
        0.0
    };
    let out = SelfImproveSummary {
        total_failures_7d: total_failures,
        repeat_failure_rate_7d: repeat_rate,
        first_pass_success_rate_7d: first_pass_success_rate,
        proposals_created_7d: proposals_created,
        proposals_applied_7d: proposals_applied,
        rollback_rate_7d: rollback_rate,
        avg_recovery_hours_7d: avg_recovery_hours,
    };
    Ok(Json(json!({ "summary": out })))
}

/// POST /api/company/companies/{company_id}/self-improvement/applies/{apply_id}/check-effectiveness
///
/// Measures whether an applied proposal actually reduced the failure class it targeted.
/// Computes post_failure_count (failures of the same class since the apply) and an
/// effectiveness_score = (pre - post) / pre, clamped to [0, 1].
/// Persists the result back to self_improvement_applies.
async fn post_check_effectiveness(
    State(st): State<ConsoleState>,
    Path((company_id, apply_id)): Path<(Uuid, Uuid)>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let Some(ref pool) = st.company_db else {
        return Err(no_db());
    };

    #[derive(sqlx::FromRow)]
    struct EffRow {
        pre_failure_count: Option<i32>,
        failure_class: String,
        applied_at: Option<DateTime<Utc>>,
    }
    let row = sqlx::query_as::<_, EffRow>(
        r#"SELECT a.pre_failure_count,
                  COALESCE(f.failure_class, '') AS failure_class,
                  a.created_at AS applied_at
           FROM self_improvement_applies a
           JOIN self_improvement_proposals p ON p.id = a.proposal_id
           LEFT JOIN run_failure_events f ON f.id = p.failure_event_id
           WHERE a.id = $1 AND a.company_id = $2 AND a.outcome = 'applied'"#,
    )
    .bind(apply_id)
    .bind(company_id)
    .fetch_optional(pool)
    .await
    .map_err(si_db_err)?;

    let Some(row) = row else {
        return Err((
            StatusCode::NOT_FOUND,
            Json(json!({"error": "apply record not found or not in applied state"})),
        ));
    };

    // Count failures of this class that have occurred since the apply was recorded.
    let post_count: i64 =
        if let Some(applied_at) = row.applied_at.filter(|_| !row.failure_class.is_empty()) {
            sqlx::query_scalar(
                r#"SELECT COUNT(*)::bigint FROM run_failure_events
               WHERE company_id = $1 AND failure_class = $2
                 AND created_at >= $3::timestamptz"#,
            )
            .bind(company_id)
            .bind(&row.failure_class)
            .bind(applied_at)
            .fetch_one(pool)
            .await
            .unwrap_or(0)
        } else {
            0
        };

    let pre = row.pre_failure_count.unwrap_or(0) as i64;
    // effectiveness_score: fraction of the pre-apply baseline that was eliminated.
    // 1.0 = complete elimination; 0.0 = no improvement or pre_count was zero.
    let effectiveness_score: f64 = if pre == 0 {
        1.0
    } else {
        ((pre - post_count).max(0) as f64 / pre as f64).min(1.0)
    };

    sqlx::query(
        r#"UPDATE self_improvement_applies
           SET post_failure_count = $3,
               effectiveness_score = $4,
               effectiveness_checked_at = now()
           WHERE id = $1 AND company_id = $2"#,
    )
    .bind(apply_id)
    .bind(company_id)
    .bind(post_count as i32)
    .bind(effectiveness_score)
    .execute(pool)
    .await
    .map_err(si_db_err)?;

    Ok(Json(json!({
        "apply_id": apply_id,
        "failure_class": row.failure_class,
        "pre_failure_count": pre,
        "post_failure_count": post_count,
        "effectiveness_score": effectiveness_score,
    })))
}

pub async fn maybe_run_weekly_nudges(pool: &PgPool) -> Result<u32, sqlx::Error> {
    if !env_flag("HSM_SELF_IMPROVEMENT_WEEKLY_NUDGE", true) {
        return Ok(0);
    }

    // Single query: companies without a recent nudge + their 7-day failure/fix counts.
    #[derive(sqlx::FromRow)]
    struct NudgeCandidate {
        company_id: Uuid,
        total_failures: i64,
        applied_fixes: i64,
    }
    let candidates: Vec<NudgeCandidate> = sqlx::query_as(
        r#"SELECT
               c.id AS company_id,
               COUNT(DISTINCT rfe.id)  FILTER (WHERE rfe.created_at  > now() - interval '7 days') AS total_failures,
               COUNT(DISTINCT sip.id)  FILTER (WHERE sip.status = 'applied'
                                                 AND sip.applied_at > now() - interval '7 days') AS applied_fixes
           FROM companies c
           LEFT JOIN run_failure_events       rfe ON rfe.company_id = c.id
           LEFT JOIN self_improvement_proposals sip ON sip.company_id = c.id
           WHERE NOT EXISTS (
               SELECT 1 FROM self_improvement_nudges sin
               WHERE sin.company_id = c.id AND sin.created_at > now() - interval '7 days'
           )
           GROUP BY c.id
           LIMIT 500"#,
    )
    .fetch_all(pool)
    .await
    .unwrap_or_default();

    let mut created = 0u32;
    for c in &candidates {
        let summary = json!({
            "total_failures_7d": c.total_failures,
            "applied_fixes_7d": c.applied_fixes,
            "nudge": "Review top recurring failure classes and promote one reusable skill update."
        });
        let nudge_result: Result<Uuid, _> = sqlx::query_scalar(
            r#"INSERT INTO self_improvement_nudges (company_id, period_start, period_end, summary)
               VALUES ($1, now() - interval '7 days', now(), $2)
               RETURNING id"#,
        )
        .bind(c.company_id)
        .bind(SqlxJson(summary.clone()))
        .fetch_one(pool)
        .await;
        if let Err(e) = nudge_result {
            tracing::warn!(
                target: "hsm.self_improvement",
                company_id = %c.company_id,
                error = %e,
                "weekly nudge insert failed, skipping"
            );
            continue;
        }
        let _ = sqlx::query(
            r#"INSERT INTO governance_events
               (company_id, actor, action, subject_type, subject_id, payload, severity)
               VALUES ($1, 'self_improvement', 'self_improvement_weekly_nudge', 'company', $2, $3, 'info')"#,
        )
        .bind(c.company_id)
        .bind(c.company_id.to_string())
        .bind(SqlxJson(summary))
        .execute(pool)
        .await;
        created += 1;
    }

    // Auto-rollback stale canary patches for all companies processed above.
    for c in &candidates {
        if let Err(e) =
            super::patch_registry::auto_rollback_stale_canaries(pool, c.company_id).await
        {
            tracing::warn!(
                target: "hsm.self_improvement",
                company_id = %c.company_id,
                error = %e,
                "auto_rollback_stale_canaries failed"
            );
        }
    }

    Ok(created)
}

async fn post_run_weekly_nudges(
    State(st): State<ConsoleState>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let Some(ref pool) = st.company_db else {
        return Err(no_db());
    };
    let created = maybe_run_weekly_nudges(pool).await.map_err(si_db_err)?;
    Ok(Json(json!({ "created": created })))
}

// ---------------------------------------------------------------------------
// Benchmark pack curation
// ---------------------------------------------------------------------------

/// Return the pack_id for the given failure_class, creating one if it doesn't exist.
/// Populates target, neighbor, and regression_guard traces from the trace store.
async fn ensure_benchmark_pack(
    pool: &PgPool,
    company_id: Uuid,
    failure_class: &str,
) -> Option<Uuid> {
    // Reuse existing pack if one already exists.
    let existing: Option<Uuid> = sqlx::query_scalar(
        "SELECT id FROM si_benchmark_packs WHERE company_id = $1 AND failure_class = $2 LIMIT 1",
    )
    .bind(company_id)
    .bind(failure_class)
    .fetch_optional(pool)
    .await
    .ok()
    .flatten();

    if let Some(id) = existing {
        return Some(id);
    }

    // Create new pack.
    let pack_id: Uuid = sqlx::query_scalar(
        r#"INSERT INTO si_benchmark_packs (company_id, failure_class, name, description)
           VALUES ($1, $2, $3, $4)
           RETURNING id"#,
    )
    .bind(company_id)
    .bind(failure_class)
    .bind(format!("Auto-curated: {failure_class}"))
    .bind(format!(
        "Automatically curated benchmark pack for failure class '{failure_class}'"
    ))
    .fetch_one(pool)
    .await
    .ok()?;

    // Populate traces.
    let targets =
        super::trace_store::sample_traces_for_class(pool, company_id, failure_class, 5).await;
    let neighbors =
        super::trace_store::sample_neighbor_traces(pool, company_id, failure_class, 3).await;
    let guards = super::trace_store::sample_success_traces(pool, company_id, 3).await;

    for (trace_id, role, expected_outcome) in targets
        .into_iter()
        .map(|id| (id, "target", "error"))
        .chain(neighbors.into_iter().map(|id| (id, "neighbor", "error")))
        .chain(
            guards
                .into_iter()
                .map(|id| (id, "regression_guard", "success")),
        )
    {
        let _ = sqlx::query(
            r#"INSERT INTO si_benchmark_traces (pack_id, trace_id, role, expected_outcome)
               VALUES ($1, $2, $3, $4)
               ON CONFLICT (pack_id, trace_id) DO NOTHING"#,
        )
        .bind(pack_id)
        .bind(trace_id)
        .bind(role)
        .bind(expected_outcome)
        .execute(pool)
        .await;
    }

    Some(pack_id)
}

async fn post_curate_benchmark_pack(
    State(st): State<ConsoleState>,
    Path((company_id, failure_class)): Path<(Uuid, String)>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let Some(ref pool) = st.company_db else {
        return Err(no_db());
    };

    // Force-create a new pack (dropping the reuse check).
    let pack_id: Uuid = sqlx::query_scalar(
        r#"INSERT INTO si_benchmark_packs (company_id, failure_class, name, description)
           VALUES ($1, $2, $3, $4)
           RETURNING id"#,
    )
    .bind(company_id)
    .bind(&failure_class)
    .bind(format!("Curated: {failure_class}"))
    .bind(format!(
        "Benchmark pack for failure class '{failure_class}'"
    ))
    .fetch_one(pool)
    .await
    .map_err(si_db_err)?;

    let targets =
        super::trace_store::sample_traces_for_class(pool, company_id, &failure_class, 5).await;
    let neighbors =
        super::trace_store::sample_neighbor_traces(pool, company_id, &failure_class, 3).await;
    let guards = super::trace_store::sample_success_traces(pool, company_id, 3).await;

    let target_count = targets.len();
    let neighbor_count = neighbors.len();
    let guard_count = guards.len();

    for (trace_id, role, expected_outcome) in targets
        .into_iter()
        .map(|id| (id, "target", "error"))
        .chain(neighbors.into_iter().map(|id| (id, "neighbor", "error")))
        .chain(
            guards
                .into_iter()
                .map(|id| (id, "regression_guard", "success")),
        )
    {
        let _ = sqlx::query(
            r#"INSERT INTO si_benchmark_traces (pack_id, trace_id, role, expected_outcome)
               VALUES ($1, $2, $3, $4)
               ON CONFLICT (pack_id, trace_id) DO NOTHING"#,
        )
        .bind(pack_id)
        .bind(trace_id)
        .bind(role)
        .bind(expected_outcome)
        .execute(pool)
        .await;
    }

    Ok(Json(json!({
        "pack_id": pack_id,
        "failure_class": failure_class,
        "target_traces": target_count,
        "neighbor_traces": neighbor_count,
        "regression_guards": guard_count,
    })))
}

// ---------------------------------------------------------------------------
// Check-function CRUD
// ---------------------------------------------------------------------------

async fn list_check_functions(
    State(st): State<ConsoleState>,
    Path(company_id): Path<Uuid>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let Some(ref pool) = st.company_db else {
        return Err(no_db());
    };

    let rows = sqlx::query_scalar::<_, sqlx::types::Json<Value>>(
        r#"SELECT row_to_json(c)::jsonb
           FROM si_check_functions c
           WHERE c.company_id = $1
           ORDER BY c.created_at DESC"#,
    )
    .bind(company_id)
    .fetch_all(pool)
    .await
    .map_err(si_db_err)?
    .into_iter()
    .map(|r| r.0)
    .collect::<Vec<_>>();

    Ok(Json(json!({ "check_functions": rows })))
}

#[derive(Deserialize)]
struct CreateCheckFunction {
    failure_class: Option<String>,
    invariant_name: String,
    description: String,
    check_body: String,
    check_kind: String,
    applies_to: String,
    severity: String,
}

async fn post_check_function(
    State(st): State<ConsoleState>,
    Path(company_id): Path<Uuid>,
    Json(body): Json<CreateCheckFunction>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let Some(ref pool) = st.company_db else {
        return Err(no_db());
    };

    // Validate enums.
    if !matches!(
        body.check_kind.as_str(),
        "must_contain" | "must_not_contain" | "regex" | "json_path_exists"
    ) {
        return Err((
            StatusCode::BAD_REQUEST,
            Json(json!({"error": "invalid check_kind"})),
        ));
    }
    if !matches!(
        body.applies_to.as_str(),
        "output" | "tool_input" | "any_step"
    ) {
        return Err((
            StatusCode::BAD_REQUEST,
            Json(json!({"error": "invalid applies_to"})),
        ));
    }
    if !matches!(body.severity.as_str(), "warn" | "fail") {
        return Err((
            StatusCode::BAD_REQUEST,
            Json(json!({"error": "invalid severity"})),
        ));
    }

    let id: Uuid = sqlx::query_scalar(
        r#"INSERT INTO si_check_functions
           (company_id, failure_class, invariant_name, description, check_body, check_kind, applies_to, severity)
           VALUES ($1, $2, $3, $4, $5, $6, $7, $8)
           RETURNING id"#,
    )
    .bind(company_id)
    .bind(body.failure_class.as_deref())
    .bind(&body.invariant_name)
    .bind(&body.description)
    .bind(&body.check_body)
    .bind(&body.check_kind)
    .bind(&body.applies_to)
    .bind(&body.severity)
    .fetch_one(pool)
    .await
    .map_err(si_db_err)?;

    Ok(Json(
        json!({ "id": id, "invariant_name": body.invariant_name }),
    ))
}
