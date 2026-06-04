//! Structured trace capture for company-OS agent runs.
//!
//! A `TraceWriter` is opened at the start of a run, collects steps in memory,
//! and flushes everything to Postgres atomically when the run terminates.
//! This is intentionally decoupled from the SFT JSONL capture so the two can
//! evolve independently.

use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use sqlx::types::Json as SqlxJson;
use sqlx::PgPool;
use uuid::Uuid;

/// Skill identity captured at run start (slug + body hash for Reflex pairing).
#[derive(Clone, Debug, Default)]
pub struct SkillSnapshotAtRun {
    pub slug: String,
    pub body_hash: String,
    pub body_excerpt: String,
}

/// Load skill body from `company_skills` for snapshot at trace flush.
pub async fn load_skill_snapshot(
    pool: &PgPool,
    company_id: Uuid,
    slug: &str,
) -> Option<SkillSnapshotAtRun> {
    let normalized = slug.trim();
    if normalized.is_empty() || normalized.eq_ignore_ascii_case("operator-chat") {
        return None;
    }
    let row: Option<(String, String)> = sqlx::query_as(
        r#"SELECT COALESCE(body, ''), COALESCE(description, '')
           FROM company_skills
           WHERE company_id = $1 AND lower(slug) = lower($2)
           LIMIT 1"#,
    )
    .bind(company_id)
    .bind(normalized)
    .fetch_optional(pool)
    .await
    .ok()
    .flatten();
    let (body, description) = row?;
    let combined = if body.trim().is_empty() {
        description
    } else {
        body
    };
    if combined.trim().is_empty() {
        return Some(SkillSnapshotAtRun {
            slug: normalized.to_string(),
            body_hash: crate::company_os::trace2skill_bridge::sha256_hex(""),
            body_excerpt: String::new(),
        });
    }
    let excerpt: String = combined.chars().take(4096).collect();
    Some(SkillSnapshotAtRun {
        slug: normalized.to_string(),
        body_hash: crate::company_os::trace2skill_bridge::sha256_hex(&combined),
        body_excerpt: excerpt,
    })
}

/// One event inside a run (LLM call, tool invocation, routing decision, etc.).
#[derive(Clone, Debug)]
pub struct TraceStep {
    pub turn: i16,
    /// `llm_call` | `tool_start` | `tool_end` | `decision`
    pub step_kind: String,
    pub tool_name: Option<String>,
    pub input: Option<Value>,
    pub output: Option<Value>,
    pub latency_ms: Option<i32>,
}

impl TraceStep {
    pub fn tool_start(turn: i16, tool_name: impl Into<String>, input: Option<Value>) -> Self {
        Self {
            turn,
            step_kind: "tool_start".into(),
            tool_name: Some(tool_name.into()),
            input,
            output: None,
            latency_ms: None,
        }
    }

    pub fn tool_end(
        turn: i16,
        tool_name: impl Into<String>,
        output: Option<Value>,
        latency_ms: Option<i32>,
    ) -> Self {
        Self {
            turn,
            step_kind: "tool_end".into(),
            tool_name: Some(tool_name.into()),
            input: None,
            output,
            latency_ms,
        }
    }
}

/// Aggregate statistics known only once the run has finished.
pub struct RunStats {
    pub total_turns: i16,
    pub total_tool_calls: i16,
    pub total_tokens: Option<i32>,
    pub latency_ms: Option<i32>,
}

/// Accumulates steps in memory during a run and flushes to the DB on `finish`.
pub struct TraceWriter {
    pool: PgPool,
    pub company_id: Uuid,
    pub run_id: Option<Uuid>,
    pub task_id: Option<Uuid>,
    pub actor: String,
    pub prompt_hash: String,
    pub context_snapshot: Value,
    pub skill_snapshot: Option<SkillSnapshotAtRun>,
    steps: Vec<TraceStep>,
}

impl TraceWriter {
    pub fn new(
        pool: PgPool,
        company_id: Uuid,
        run_id: Option<Uuid>,
        task_id: Option<Uuid>,
        actor: String,
        prompt: &str,
        context_snapshot: Value,
        skill_snapshot: Option<SkillSnapshotAtRun>,
    ) -> Self {
        let mut hasher = Sha256::new();
        hasher.update(prompt.as_bytes());
        let prompt_hash = format!("{:x}", hasher.finalize());
        Self {
            pool,
            company_id,
            run_id,
            task_id,
            actor,
            prompt_hash,
            context_snapshot,
            skill_snapshot,
            steps: Vec::new(),
        }
    }

    pub fn record_step(&mut self, step: TraceStep) {
        self.steps.push(step);
    }

    /// Flush header + all steps to the DB. Non-fatal: logs on error, returns None.
    pub async fn finish(
        self,
        outcome: &str,
        failure_class: Option<&str>,
        stats: RunStats,
    ) -> Option<Uuid> {
        let steps = self.steps.clone();
        let skill_snapshot = self.skill_snapshot.clone();
        let skill_excerpt = skill_snapshot.as_ref().map(|s| s.body_excerpt.as_str());
        let error_taxonomy =
            crate::company_os::trace2skill_bridge::build_error_taxonomy(&steps, outcome);
        let result: Result<Uuid, sqlx::Error> = async {
            let trace_id: Uuid = sqlx::query_scalar(
                r#"INSERT INTO agent_run_traces
                   (company_id, run_id, task_id, actor, prompt_hash, context_snapshot,
                    outcome, failure_class, total_turns, total_tool_calls, total_tokens, latency_ms,
                    skill_snapshot_slug, skill_snapshot_body_hash, error_taxonomy)
                   VALUES ($1,$2,$3,$4,$5,$6,$7,$8,$9,$10,$11,$12,$13,$14,$15)
                   RETURNING id"#,
            )
            .bind(self.company_id)
            .bind(self.run_id)
            .bind(self.task_id)
            .bind(&self.actor)
            .bind(&self.prompt_hash)
            .bind(SqlxJson(&self.context_snapshot))
            .bind(outcome)
            .bind(failure_class)
            .bind(stats.total_turns)
            .bind(stats.total_tool_calls)
            .bind(stats.total_tokens)
            .bind(stats.latency_ms)
            .bind(skill_snapshot.as_ref().map(|s| s.slug.as_str()))
            .bind(skill_snapshot.as_ref().map(|s| s.body_hash.as_str()))
            .bind(SqlxJson(&error_taxonomy))
            .fetch_one(&self.pool)
            .await?;

            for step in self.steps {
                sqlx::query(
                    r#"INSERT INTO agent_run_trace_steps
                       (trace_id, turn, step_kind, tool_name, input, output, latency_ms)
                       VALUES ($1,$2,$3,$4,$5,$6,$7)"#,
                )
                .bind(trace_id)
                .bind(step.turn)
                .bind(&step.step_kind)
                .bind(&step.tool_name)
                .bind(step.input.as_ref().map(SqlxJson))
                .bind(step.output.as_ref().map(SqlxJson))
                .bind(step.latency_ms)
                .execute(&self.pool)
                .await?;
            }

            crate::company_os::trace2skill_bridge::propose_skill_from_trace(
                &self.pool,
                self.company_id,
                trace_id,
                self.task_id,
                &self.actor,
                outcome,
                &steps,
                skill_snapshot.as_ref(),
                skill_excerpt,
            )
            .await;

            if let Some(tid) = self.task_id {
                crate::company_os::trace2skill_bridge::record_re_run_outcome(
                    &self.pool, tid, trace_id, outcome,
                )
                .await;
            }

            super::context_map_peek::propose_context_map_from_trace(
                &self.pool,
                self.company_id,
                trace_id,
                self.task_id,
                outcome,
                &steps,
            )
            .await;

            Ok(trace_id)
        }
        .await;

        match result {
            Ok(id) => Some(id),
            Err(e) => {
                tracing::warn!(target: "hsm.trace_store", error = %e, "failed to persist trace");
                None
            }
        }
    }
}

/// Full trace header as JSON (for the API response).
pub async fn load_trace_header(pool: &PgPool, trace_id: Uuid) -> Option<Value> {
    sqlx::query_scalar::<_, SqlxJson<Value>>(
        "SELECT row_to_json(t)::jsonb FROM agent_run_traces t WHERE id = $1",
    )
    .bind(trace_id)
    .fetch_optional(pool)
    .await
    .ok()
    .flatten()
    .map(|j| j.0)
}

/// All steps for a trace, ordered by (turn, created_at).
pub async fn load_trace_steps(pool: &PgPool, trace_id: Uuid) -> Vec<Value> {
    sqlx::query_scalar::<_, SqlxJson<Value>>(
        r#"SELECT row_to_json(s)::jsonb
           FROM agent_run_trace_steps s
           WHERE trace_id = $1
           ORDER BY turn, created_at"#,
    )
    .bind(trace_id)
    .fetch_all(pool)
    .await
    .unwrap_or_default()
    .into_iter()
    .map(|j| j.0)
    .collect()
}

/// Sample recent failed traces for a given failure class (for benchmark curation).
pub async fn sample_traces_for_class(
    pool: &PgPool,
    company_id: Uuid,
    failure_class: &str,
    limit: i64,
) -> Vec<Uuid> {
    sqlx::query_scalar::<_, Uuid>(
        r#"SELECT id FROM agent_run_traces
           WHERE company_id = $1 AND failure_class = $2
           ORDER BY created_at DESC
           LIMIT $3"#,
    )
    .bind(company_id)
    .bind(failure_class)
    .bind(limit)
    .fetch_all(pool)
    .await
    .unwrap_or_default()
}

/// Sample recent success traces for use as regression guards.
pub async fn sample_success_traces(pool: &PgPool, company_id: Uuid, limit: i64) -> Vec<Uuid> {
    sqlx::query_scalar::<_, Uuid>(
        r#"SELECT id FROM agent_run_traces
           WHERE company_id = $1 AND outcome = 'success' AND failure_class IS NULL
           ORDER BY created_at DESC
           LIMIT $2"#,
    )
    .bind(company_id)
    .bind(limit)
    .fetch_all(pool)
    .await
    .unwrap_or_default()
}

/// Sample recent traces from a failure class other than the target (for neighbor set).
pub async fn sample_neighbor_traces(
    pool: &PgPool,
    company_id: Uuid,
    exclude_class: &str,
    limit: i64,
) -> Vec<Uuid> {
    sqlx::query_scalar::<_, Uuid>(
        r#"SELECT id FROM agent_run_traces
           WHERE company_id = $1
             AND failure_class IS NOT NULL
             AND failure_class != $2
           ORDER BY created_at DESC
           LIMIT $3"#,
    )
    .bind(company_id)
    .bind(exclude_class)
    .bind(limit)
    .fetch_all(pool)
    .await
    .unwrap_or_default()
}

/// Extract shell exit code from common tool result strings.
pub fn parse_exit_code_from_tool_message(message: &str) -> Option<i64> {
    let lower = message.to_ascii_lowercase();
    if lower.contains("exit code 0") {
        return Some(0);
    }
    for marker in ["exit code ", "exit code: ", "exit_code="] {
        if let Some(idx) = lower.find(marker) {
            let rest = &message[idx + marker.len()..];
            let digits: String = rest
                .chars()
                .skip_while(|c| !c.is_ascii_digit() && *c != '-')
                .take_while(|c| c.is_ascii_digit() || *c == '-')
                .collect();
            if let Ok(n) = digits.parse() {
                return Some(n);
            }
        }
    }
    None
}

/// Build a compact context_snapshot from the keys present at run time.
/// Intended to be cheap — just record which context sections were injected.
pub fn build_context_snapshot(
    has_goals: bool,
    has_skills: bool,
    has_memories: bool,
    has_handoff: bool,
    skill_slugs: &[&str],
) -> Value {
    json!({
        "has_goals": has_goals,
        "has_skills": has_skills,
        "has_memories": has_memories,
        "has_handoff": has_handoff,
        "skill_slugs": skill_slugs,
    })
}
