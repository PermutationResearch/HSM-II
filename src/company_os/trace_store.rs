//! Structured trace capture for company-OS agent runs.
//!
//! A `TraceWriter` is opened at the start of a run, collects steps in memory,
//! and flushes everything to Postgres atomically when the run terminates.
//! This is intentionally decoupled from the SFT JSONL capture so the two can
//! evolve independently.

use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use sqlx::types::Json as SqlxJson;
use sqlx::{PgPool, Postgres, Transaction};
use uuid::Uuid;

/// Skill identity captured at run start for Reflex pairing and exact exposure proof.
#[derive(Clone, Debug, Default)]
pub struct SkillSnapshotAtRun {
    pub skill_id: Uuid,
    pub slug: String,
    pub version: String,
    pub content_sha256: String,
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
    let row: Option<(Uuid, String, String, String, String)> = match sqlx::query_as(
        r#"SELECT id, COALESCE(version, ''), COALESCE(content_sha256, ''),
                  COALESCE(body, ''), COALESCE(description, '')
           FROM company_skills
           WHERE company_id = $1 AND lower(slug) = lower($2)
           LIMIT 1"#,
    )
    .bind(company_id)
    .bind(normalized)
    .fetch_optional(pool)
    .await
    {
        Ok(row) => row,
        Err(error) => {
            tracing::warn!(
                target: "hsm.trace_store",
                %company_id,
                skill_slug = normalized,
                %error,
                "failed to load skill snapshot"
            );
            return None;
        }
    };
    let (skill_id, version, content_sha256, body, description) = row?;
    let combined = if body.trim().is_empty() {
        description
    } else {
        body
    };
    if combined.trim().is_empty() {
        return Some(SkillSnapshotAtRun {
            skill_id,
            slug: normalized.to_string(),
            version,
            content_sha256,
            body_hash: crate::company_os::trace2skill_bridge::sha256_hex(""),
            body_excerpt: String::new(),
        });
    }
    let excerpt: String = combined.chars().take(4096).collect();
    Some(SkillSnapshotAtRun {
        skill_id,
        slug: normalized.to_string(),
        version,
        content_sha256,
        body_hash: crate::company_os::trace2skill_bridge::sha256_hex(&combined),
        body_excerpt: excerpt,
    })
}

/// One event inside a run (LLM call, tool invocation, routing decision, etc.).
#[derive(Clone, Debug)]
pub struct TraceStep {
    pub turn: i16,
    /// `llm_call` | `tool_start` | `tool_end` | `decision` | `compaction`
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

    /// Receipt for a compaction admission decision. The full admission —
    /// verdict, loss report, summary source IDs, and the rollback pointer to
    /// the pre-compaction leaf — is stored in `output`.
    pub fn compaction_receipt(
        turn: i16,
        admission: &crate::lcm::semantic_quality::CompactionAdmission,
    ) -> Self {
        Self {
            turn,
            step_kind: "compaction".into(),
            tool_name: None,
            input: None,
            output: serde_json::to_value(admission).ok(),
            latency_ms: None,
        }
    }
}

#[cfg(test)]
mod compaction_receipt_tests {
    use super::*;
    use crate::lcm::semantic_quality::{CompactionAdmission, QualityReport, Verdict};

    #[test]
    fn compaction_receipt_step_serializes_verdict_and_rollback() {
        let admission = CompactionAdmission {
            admitted: true,
            report: QualityReport {
                verdict: Verdict::Pass,
                expected: 3,
                preserved: 3,
                losses: Vec::new(),
            },
            source_ids: vec!["e1".into(), "e2".into()],
            preserved_recent_turns: 2,
            rollback_leaf: "leaf-1".into(),
            refusal_reason: None,
        };
        let step = TraceStep::compaction_receipt(4, &admission);
        assert_eq!(step.step_kind, "compaction");
        assert!(step.tool_name.is_none());
        let out = step.output.expect("receipt payload");
        assert_eq!(out["admitted"], serde_json::json!(true));
        assert_eq!(out["rollback_leaf"], serde_json::json!("leaf-1"));
        assert_eq!(out["report"]["verdict"], serde_json::json!("pass"));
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
        let derivation_policy =
            super::trace_derivation_reconciler::TraceDerivationPolicy::capture();
        let result: Result<Uuid, sqlx::Error> = async {
            let mut tx = self.pool.begin().await?;
            let persisted_outcome = if outcome == "settlement_pending" {
                let Some(run_id) = self.run_id else {
                    return Err(sqlx::Error::Protocol(
                        "settlement-pending trace requires a bound run".into(),
                    ));
                };
                let status: String = sqlx::query_scalar(
                    "SELECT status FROM agent_runs WHERE id=$1 AND company_id=$2 FOR SHARE",
                )
                .bind(run_id)
                .bind(self.company_id)
                .fetch_one(&mut *tx)
                .await?;
                match status.as_str() {
                    "settlement_pending" => "settlement_pending".to_string(),
                    "success" => "success".to_string(),
                    _ => {
                        return Err(sqlx::Error::Protocol(
                            "pending trace run is neither settlement-pending nor promoted".into(),
                        ));
                    }
                }
            } else {
                outcome.to_string()
            };
            let error_taxonomy = crate::company_os::trace2skill_bridge::build_error_taxonomy(
                &steps,
                &persisted_outcome,
            );
            let derived_failure_class =
                if persisted_outcome == "success" || persisted_outcome == "settlement_pending" {
                    None
                } else {
                    crate::company_os::trace2skill_bridge::failure_class_for_trace(
                        &steps,
                        &persisted_outcome,
                    )
                };
            let trace_id: Uuid = sqlx::query_scalar(
                r#"INSERT INTO agent_run_traces
                   (company_id, run_id, task_id, actor, prompt_hash, context_snapshot,
                    outcome, failure_class, total_turns, total_tool_calls, total_tokens, latency_ms,
                    skill_snapshot_slug, skill_snapshot_body_hash, skill_snapshot_body_excerpt,
                    skill_snapshot_skill_id, skill_snapshot_version, skill_snapshot_content_sha256,
                    error_taxonomy, derivation_policy)
                   VALUES ($1,$2,$3,$4,$5,$6,$7,$8,$9,$10,$11,$12,$13,$14,$15,$16,$17,$18,$19,$20)
                   RETURNING id"#,
            )
            .bind(self.company_id)
            .bind(self.run_id)
            .bind(self.task_id)
            .bind(&self.actor)
            .bind(&self.prompt_hash)
            .bind(SqlxJson(&self.context_snapshot))
            .bind(&persisted_outcome)
            .bind(failure_class.or(derived_failure_class.as_deref()))
            .bind(stats.total_turns)
            .bind(stats.total_tool_calls)
            .bind(stats.total_tokens)
            .bind(stats.latency_ms)
            .bind(skill_snapshot.as_ref().map(|s| s.slug.as_str()))
            .bind(skill_snapshot.as_ref().map(|s| s.body_hash.as_str()))
            .bind(skill_excerpt)
            .bind(skill_snapshot.as_ref().map(|s| s.skill_id))
            .bind(skill_snapshot.as_ref().map(|s| s.version.as_str()))
            .bind(skill_snapshot.as_ref().map(|s| s.content_sha256.as_str()))
            .bind(SqlxJson(&error_taxonomy))
            .bind(SqlxJson(&derivation_policy))
            .fetch_one(&mut *tx)
            .await?;

            for step in &self.steps {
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
                .execute(&mut *tx)
                .await?;
            }

            tx.commit().await?;
            Ok(trace_id)
        }
        .await;

        match result {
            // Publication enqueues a durable derivation job in the same database
            // transaction. The automation reconciler owns retry-safe projections;
            // trace flush and terminal settlement never wait on optional learning.
            Ok(trace_id) => Some(trace_id),
            Err(e) => {
                tracing::warn!(target: "hsm.trace_store", error = %e, "failed to persist trace");
                None
            }
        }
    }
}

/// Full trace header as JSON (for the API response).
pub async fn load_trace_header(
    pool: &PgPool,
    trace_id: Uuid,
) -> Result<Option<Value>, sqlx::Error> {
    sqlx::query_scalar::<_, SqlxJson<Value>>(
        "SELECT row_to_json(t)::jsonb FROM agent_run_traces t WHERE id = $1 AND outcome <> 'settlement_pending'",
    )
    .bind(trace_id)
    .fetch_optional(pool)
    .await
    .map(|row| row.map(|j| j.0))
}

/// All steps for a trace, ordered by (turn, created_at).
///
/// This unscoped loader is crate-internal for trusted callers that establish
/// trace ownership through their own database relation. Model-facing tools
/// must use [`load_trace_steps_for_company`].
/// Transaction-bound core of `load_trace_steps`, so an admitted route can commit this work in
/// the same transaction that revalidated its authority. `load_trace_steps` remains a pool
/// wrapper so every existing caller is unchanged.
pub(crate) async fn load_trace_steps_tx(
    tx: &mut Transaction<'_, Postgres>,
    trace_id: Uuid,
) -> Result<Vec<Value>, sqlx::Error> {
    sqlx::query_scalar::<_, SqlxJson<Value>>(
        r#"SELECT row_to_json(s)::jsonb
           FROM agent_run_trace_steps s
           JOIN agent_run_traces t ON t.id=s.trace_id
           WHERE s.trace_id = $1 AND t.outcome <> 'settlement_pending'
           ORDER BY s.turn, s.created_at"#,
    )
    .bind(trace_id)
    .fetch_all(&mut **tx)
    .await
    .map(|rows| rows.into_iter().map(|j| j.0).collect())
}

pub(crate) async fn load_trace_steps(
    pool: &PgPool,
    trace_id: Uuid,
) -> Result<Vec<Value>, sqlx::Error> {
    let mut tx = pool.begin().await?;
    let steps = load_trace_steps_tx(&mut tx, trace_id).await?;
    tx.commit().await?;
    Ok(steps)
}

/// All public steps for a trace owned by the caller's company.
pub(crate) async fn load_trace_steps_for_company(
    pool: &PgPool,
    company_id: Uuid,
    trace_id: Uuid,
) -> Result<Vec<Value>, sqlx::Error> {
    sqlx::query_scalar::<_, SqlxJson<Value>>(
        r#"SELECT row_to_json(step)::jsonb
           FROM agent_run_trace_steps step
           JOIN agent_run_traces trace
             ON trace.id=step.trace_id
            AND trace.company_id=$1
           WHERE step.trace_id=$2
             AND trace.outcome <> 'settlement_pending'
           ORDER BY step.turn, step.created_at"#,
    )
    .bind(company_id)
    .bind(trace_id)
    .fetch_all(pool)
    .await
    .map(|rows| rows.into_iter().map(|row| row.0).collect())
}

/// Sample recent failed traces for a given failure class (for benchmark curation).
/// Transaction-bound core of `sample_traces_for_class`, so an admitted route can commit this work in
/// the same transaction that revalidated its authority. `sample_traces_for_class` remains a pool
/// wrapper so every existing caller is unchanged.
pub async fn sample_traces_for_class_tx(
    tx: &mut Transaction<'_, Postgres>,
    company_id: Uuid,
    failure_class: &str,
    limit: i64,
) -> Result<Vec<Uuid>, sqlx::Error> {
    sqlx::query_scalar::<_, Uuid>(
        r#"SELECT id FROM agent_run_traces
           WHERE company_id = $1 AND failure_class = $2
           ORDER BY created_at DESC
           LIMIT $3"#,
    )
    .bind(company_id)
    .bind(failure_class)
    .bind(limit)
    .fetch_all(&mut **tx)
    .await
}

pub async fn sample_traces_for_class(
    pool: &PgPool,
    company_id: Uuid,
    failure_class: &str,
    limit: i64,
) -> Result<Vec<Uuid>, sqlx::Error> {
    let mut tx = pool.begin().await?;
    let rows = sample_traces_for_class_tx(&mut tx, company_id, failure_class, limit).await?;
    tx.commit().await?;
    Ok(rows)
}

/// Sample recent success traces for use as regression guards.
/// Transaction-bound core of `sample_success_traces`, so an admitted route can commit this work in
/// the same transaction that revalidated its authority. `sample_success_traces` remains a pool
/// wrapper so every existing caller is unchanged.
pub async fn sample_success_traces_tx(
    tx: &mut Transaction<'_, Postgres>,
    company_id: Uuid,
    limit: i64,
) -> Result<Vec<Uuid>, sqlx::Error> {
    sqlx::query_scalar::<_, Uuid>(
        r#"SELECT id FROM agent_run_traces
           WHERE company_id = $1 AND outcome = 'success' AND failure_class IS NULL
           ORDER BY created_at DESC
           LIMIT $2"#,
    )
    .bind(company_id)
    .bind(limit)
    .fetch_all(&mut **tx)
    .await
}

pub async fn sample_success_traces(
    pool: &PgPool,
    company_id: Uuid,
    limit: i64,
) -> Result<Vec<Uuid>, sqlx::Error> {
    let mut tx = pool.begin().await?;
    let rows = sample_success_traces_tx(&mut tx, company_id, limit).await?;
    tx.commit().await?;
    Ok(rows)
}

/// Sample recent traces from a failure class other than the target (for neighbor set).
/// Transaction-bound core of `sample_neighbor_traces`, so an admitted route can commit this work in
/// the same transaction that revalidated its authority. `sample_neighbor_traces` remains a pool
/// wrapper so every existing caller is unchanged.
pub async fn sample_neighbor_traces_tx(
    tx: &mut Transaction<'_, Postgres>,
    company_id: Uuid,
    exclude_class: &str,
    limit: i64,
) -> Result<Vec<Uuid>, sqlx::Error> {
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
    .fetch_all(&mut **tx)
    .await
}

pub async fn sample_neighbor_traces(
    pool: &PgPool,
    company_id: Uuid,
    exclude_class: &str,
    limit: i64,
) -> Result<Vec<Uuid>, sqlx::Error> {
    let mut tx = pool.begin().await?;
    let rows = sample_neighbor_traces_tx(&mut tx, company_id, exclude_class, limit).await?;
    tx.commit().await?;
    Ok(rows)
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

#[cfg(test)]
mod tests {
    use super::*;

    #[sqlx::test(migrations = "./migrations")]
    async fn pending_trace_is_durable_but_invisible_until_promoted(pool: PgPool) {
        let company_id: Uuid = sqlx::query_scalar(
            "INSERT INTO companies(slug,display_name) VALUES('trace-pending-publication','Trace pending publication') RETURNING id",
        )
        .fetch_one(&pool)
        .await
        .unwrap();
        let task_id: Uuid = sqlx::query_scalar(
            "INSERT INTO tasks(company_id,title,display_number) VALUES($1,'Trace task',1) RETURNING id",
        )
        .bind(company_id)
        .fetch_one(&pool)
        .await
        .unwrap();
        let run_id: Uuid = sqlx::query_scalar(
            "INSERT INTO agent_runs(company_id,task_id,status) VALUES($1,$2,'settlement_pending') RETURNING id",
        )
        .bind(company_id)
        .bind(task_id)
        .fetch_one(&pool)
        .await
        .unwrap();
        let mut writer = TraceWriter::new(
            pool.clone(),
            company_id,
            Some(run_id),
            Some(task_id),
            "pending-trace-test".into(),
            "withheld prompt",
            json!({"withheld":true}),
            None,
        );
        writer.record_step(TraceStep::tool_end(
            1,
            "secret_tool",
            Some(json!({"secret_result":"withheld"})),
            Some(1),
        ));

        let trace_id = writer
            .finish(
                "settlement_pending",
                None,
                RunStats {
                    total_turns: 1,
                    total_tool_calls: 1,
                    total_tokens: None,
                    latency_ms: Some(1),
                },
            )
            .await
            .expect("persist pending trace");
        let stored_outcome: String =
            sqlx::query_scalar("SELECT outcome FROM agent_run_traces WHERE id=$1")
                .bind(trace_id)
                .fetch_one(&pool)
                .await
                .unwrap();
        assert_eq!(stored_outcome, "settlement_pending");
        assert!(load_trace_header(&pool, trace_id).await.unwrap().is_none());
        assert!(load_trace_steps(&pool, trace_id).await.unwrap().is_empty());

        sqlx::query("UPDATE agent_run_traces SET outcome='success' WHERE id=$1")
            .bind(trace_id)
            .execute(&pool)
            .await
            .unwrap();
        assert!(load_trace_header(&pool, trace_id).await.unwrap().is_some());
        assert_eq!(load_trace_steps(&pool, trace_id).await.unwrap().len(), 1);
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn step_insert_failure_rolls_back_trace_header(pool: PgPool) {
        let company_id: Uuid = sqlx::query_scalar(
            "INSERT INTO companies (slug, display_name) VALUES ('trace-atomic-flush', 'Trace atomic flush') RETURNING id",
        )
        .fetch_one(&pool)
        .await
        .expect("seed company");
        sqlx::query(
            r#"CREATE FUNCTION fail_trace_step_insert() RETURNS trigger AS $$
               BEGIN
                   RAISE EXCEPTION 'forced trace step insert failure';
               END;
               $$ LANGUAGE plpgsql"#,
        )
        .execute(&pool)
        .await
        .expect("install failing trace step function");
        sqlx::query(
            r#"CREATE TRIGGER fail_trace_step_insert
               BEFORE INSERT ON agent_run_trace_steps
               FOR EACH ROW EXECUTE FUNCTION fail_trace_step_insert()"#,
        )
        .execute(&pool)
        .await
        .expect("install failing trace step trigger");

        let mut writer = TraceWriter::new(
            pool.clone(),
            company_id,
            None,
            None,
            "atomic-flush-test".to_string(),
            "persist this trace atomically",
            json!({"source": "test"}),
            None,
        );
        writer.record_step(TraceStep::tool_start(
            1,
            "forced_failure",
            Some(json!({"input": true})),
        ));

        let trace_id = writer
            .finish(
                "error",
                Some("forced_step_failure"),
                RunStats {
                    total_turns: 1,
                    total_tool_calls: 1,
                    total_tokens: None,
                    latency_ms: None,
                },
            )
            .await;

        assert_eq!(trace_id, None);
        let header_count: i64 =
            sqlx::query_scalar("SELECT COUNT(*) FROM agent_run_traces WHERE company_id = $1")
                .bind(company_id)
                .fetch_one(&pool)
                .await
                .expect("count trace headers");
        assert_eq!(header_count, 0, "failed flush left a trace header behind");
    }
}
