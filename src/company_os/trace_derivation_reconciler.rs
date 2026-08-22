//! Durable projection worker for newly published agent-run traces.
//!
//! Publication and derivation are deliberately separate transactions. A trace
//! becoming public enqueues one immutable unit of work; this worker replays all
//! projections and marks that unit complete in one transaction. Consequently,
//! a crash cannot expose a partially derived job as completed.

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sqlx::types::Json as SqlxJson;
use sqlx::{PgPool, Postgres, Transaction};
use uuid::Uuid;

use super::trace_store::{SkillSnapshotAtRun, TraceStep};

const DERIVATION_SCHEMA_V1: &str = "hsm.trace_derivations.v1";
const MAX_RECONCILE_BATCH: i64 = 100;
const MAX_JOB_ERROR_CHARS: usize = 4_096;

/// Feature-policy snapshot used for deterministic delayed trace derivation.
///
/// `Default` is deliberately conservative: absent or legacy policy JSON does
/// not activate any projection. New trace writers should persist `capture()`.
#[derive(Clone, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
#[serde(default, deny_unknown_fields)]
pub struct TraceDerivationPolicy {
    pub auto_propose_success: bool,
    pub reflex_failure: bool,
    pub context_map_from_trace: bool,
    pub context_map_max_chars: usize,
}

impl TraceDerivationPolicy {
    /// Capture the process policy once, at trace creation time.
    pub fn capture() -> Self {
        Self {
            auto_propose_success: super::env_flags::trace2skill_auto_propose_success_enabled(),
            reflex_failure: super::env_flags::trace2skill_reflex_failure_enabled(),
            context_map_from_trace: super::env_flags::peek_context_map_from_trace_enabled(),
            context_map_max_chars: super::context_map_peek::configured_max_body_chars(),
        }
    }
}

#[derive(Debug)]
struct ClaimedJob {
    company_id: Uuid,
    trace_id: Uuid,
}

#[derive(Debug)]
struct TraceHeader {
    run_id: Option<Uuid>,
    task_id: Option<Uuid>,
    actor: String,
    outcome: String,
    created_at: DateTime<Utc>,
    skill_snapshot: Option<SkillSnapshotAtRun>,
    derivation_schema: String,
    policy: TraceDerivationPolicy,
}

/// Reconcile at most `limit` published traces, one transaction and one locked
/// job at a time. Concurrent workers divide work with `SKIP LOCKED`.
pub(crate) async fn reconcile_published_trace_derivations(
    pool: &PgPool,
    limit: i64,
) -> Result<u64, sqlx::Error> {
    let limit = limit.clamp(0, MAX_RECONCILE_BATCH);
    let mut completed = 0_u64;

    for _ in 0..limit {
        if !reconcile_one(pool).await? {
            break;
        }
        completed += 1;
    }

    Ok(completed)
}

async fn reconcile_one(pool: &PgPool) -> Result<bool, sqlx::Error> {
    let mut tx = pool.begin().await?;
    let claimed = sqlx::query_as::<_, (Uuid, Uuid)>(
        r#"SELECT job.company_id, job.trace_id
           FROM company_trace_derivation_jobs job
           WHERE job.status = 'pending'
             AND job.available_at <= now()
           ORDER BY job.available_at, job.created_at, job.company_id, job.trace_id
           FOR UPDATE OF job SKIP LOCKED
           LIMIT 1"#,
    )
    .fetch_optional(&mut *tx)
    .await?
    .map(|(company_id, trace_id)| ClaimedJob {
        company_id,
        trace_id,
    });

    let Some(claimed) = claimed else {
        tx.rollback().await?;
        return Ok(false);
    };

    match derive_claimed_trace(&mut tx, &claimed).await {
        Ok(()) => {
            tx.commit().await?;
            Ok(true)
        }
        Err(error) => {
            tx.rollback().await?;
            record_failure(pool, &claimed, &error).await?;
            Err(error)
        }
    }
}

async fn derive_claimed_trace(
    tx: &mut Transaction<'_, Postgres>,
    claimed: &ClaimedJob,
) -> Result<(), sqlx::Error> {
    let row = sqlx::query_as::<
        _,
        (
            Option<Uuid>,
            Option<Uuid>,
            String,
            String,
            DateTime<Utc>,
            Option<String>,
            Option<String>,
            Option<String>,
            Option<Uuid>,
            Option<String>,
            Option<String>,
            String,
            SqlxJson<Value>,
        ),
    >(
        r#"SELECT run_id, task_id, actor, outcome, created_at,
                  skill_snapshot_slug, skill_snapshot_body_hash,
                  skill_snapshot_body_excerpt, skill_snapshot_skill_id,
                  skill_snapshot_version, skill_snapshot_content_sha256,
                  derivation_schema, derivation_policy
           FROM agent_run_traces
           WHERE company_id = $1
             AND id = $2
             AND outcome <> 'settlement_pending'"#,
    )
    .bind(claimed.company_id)
    .bind(claimed.trace_id)
    .fetch_one(&mut **tx)
    .await?;

    let skill_snapshot = reconstruct_skill_snapshot(row.5, row.6, row.7, row.8, row.9, row.10)?;
    let policy = serde_json::from_value::<TraceDerivationPolicy>(row.12 .0)
        .map_err(|error| sqlx::Error::Decode(Box::new(error)))?;
    let header = TraceHeader {
        run_id: row.0,
        task_id: row.1,
        actor: row.2,
        outcome: row.3,
        created_at: row.4,
        skill_snapshot,
        derivation_schema: row.11,
        policy,
    };

    if header.derivation_schema != DERIVATION_SCHEMA_V1 {
        return Err(sqlx::Error::Protocol(format!(
            "unsupported trace derivation schema: {}",
            header.derivation_schema
        )));
    }

    let steps = load_trace_steps(tx, claimed).await?;
    let excerpt = header
        .skill_snapshot
        .as_ref()
        .map(|snapshot| snapshot.body_excerpt.as_str());

    let trace_to_skill = super::trace2skill_bridge::propose_skill_from_trace_tx(
        tx,
        claimed.company_id,
        claimed.trace_id,
        header.task_id,
        &header.actor,
        &header.outcome,
        &steps,
        header.skill_snapshot.as_ref(),
        excerpt,
        header.policy.auto_propose_success,
        header.policy.reflex_failure,
    )
    .await?;

    let re_run_outcome = match (header.task_id, header.run_id) {
        (Some(task_id), Some(run_id)) => {
            super::trace2skill_bridge::record_re_run_outcome_tx(
                tx,
                claimed.company_id,
                task_id,
                run_id,
                claimed.trace_id,
                header.created_at,
                &header.outcome,
            )
            .await?
        }
        _ => "not_applicable",
    };

    let context_map = super::context_map_peek::propose_context_map_from_trace_tx(
        tx,
        claimed.company_id,
        claimed.trace_id,
        header.task_id,
        &header.outcome,
        &steps,
        header.policy.context_map_from_trace,
        header.policy.context_map_max_chars,
    )
    .await?;

    let result = json!({
        "schema": DERIVATION_SCHEMA_V1,
        "trace_to_skill": trace_to_skill,
        "re_run_outcome": re_run_outcome,
        "context_map": context_map,
    });
    let updated = sqlx::query(
        r#"UPDATE company_trace_derivation_jobs
           SET status = 'completed',
               result = $3,
               last_error = NULL,
               completed_at = now()
           WHERE company_id = $1
             AND trace_id = $2
             AND status = 'pending'"#,
    )
    .bind(claimed.company_id)
    .bind(claimed.trace_id)
    .bind(SqlxJson(result))
    .execute(&mut **tx)
    .await?;

    if updated.rows_affected() != 1 {
        return Err(sqlx::Error::Protocol(
            "claimed trace-derivation job was not completed exactly once".into(),
        ));
    }

    Ok(())
}

async fn load_trace_steps(
    tx: &mut Transaction<'_, Postgres>,
    claimed: &ClaimedJob,
) -> Result<Vec<TraceStep>, sqlx::Error> {
    let rows = sqlx::query_as::<
        _,
        (
            i16,
            String,
            Option<String>,
            Option<SqlxJson<Value>>,
            Option<SqlxJson<Value>>,
            Option<i32>,
        ),
    >(
        r#"SELECT step.turn, step.step_kind, step.tool_name,
                  step.input, step.output, step.latency_ms
           FROM agent_run_trace_steps step
           JOIN agent_run_traces trace
             ON trace.id = step.trace_id
            AND trace.company_id = $1
           WHERE step.trace_id = $2
             AND trace.outcome <> 'settlement_pending'
           ORDER BY step.turn, step.created_at, step.id"#,
    )
    .bind(claimed.company_id)
    .bind(claimed.trace_id)
    .fetch_all(&mut **tx)
    .await?;

    Ok(rows
        .into_iter()
        .map(
            |(turn, step_kind, tool_name, input, output, latency_ms)| TraceStep {
                turn,
                step_kind,
                tool_name,
                input: input.map(|value| value.0),
                output: output.map(|value| value.0),
                latency_ms,
            },
        )
        .collect())
}

fn reconstruct_skill_snapshot(
    slug: Option<String>,
    body_hash: Option<String>,
    body_excerpt: Option<String>,
    skill_id: Option<Uuid>,
    version: Option<String>,
    content_sha256: Option<String>,
) -> Result<Option<SkillSnapshotAtRun>, sqlx::Error> {
    match (
        slug,
        body_hash,
        body_excerpt,
        skill_id,
        version,
        content_sha256,
    ) {
        (None, None, None, None, None, None) => Ok(None),
        (Some(slug), Some(body_hash), body_excerpt, skill_id, version, content_sha256) => {
            Ok(Some(SkillSnapshotAtRun {
                skill_id: skill_id.unwrap_or_else(Uuid::nil),
                slug,
                version: version.unwrap_or_default(),
                content_sha256: content_sha256.unwrap_or_default(),
                body_hash,
                body_excerpt: body_excerpt.unwrap_or_default(),
            }))
        }
        _ => Err(sqlx::Error::Protocol(
            "incomplete skill snapshot on trace-derivation job".into(),
        )),
    }
}

async fn record_failure(
    pool: &PgPool,
    claimed: &ClaimedJob,
    error: &sqlx::Error,
) -> Result<(), sqlx::Error> {
    let bounded_error: String = error
        .to_string()
        .chars()
        .take(MAX_JOB_ERROR_CHARS)
        .collect();
    let updated = sqlx::query(
        r#"UPDATE company_trace_derivation_jobs
           SET attempt_count = attempt_count + 1,
               last_error = $3,
               available_at = now()
                   + LEAST(300, (1 << LEAST(attempt_count, 8))) * interval '1 second'
           WHERE company_id = $1
             AND trace_id = $2
             AND status = 'pending'"#,
    )
    .bind(claimed.company_id)
    .bind(claimed.trace_id)
    .bind(bounded_error)
    .execute(pool)
    .await?;

    if updated.rows_affected() != 1 {
        return Err(sqlx::Error::Protocol(
            "failed trace-derivation job was not rescheduled exactly once".into(),
        ));
    }

    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn empty_policy_is_conservative() {
        let policy: TraceDerivationPolicy = serde_json::from_value(json!({})).unwrap();
        assert_eq!(policy, TraceDerivationPolicy::default());
        assert!(!policy.auto_propose_success);
        assert!(!policy.reflex_failure);
        assert!(!policy.context_map_from_trace);
        assert_eq!(policy.context_map_max_chars, 0);
    }

    #[test]
    fn policy_round_trips_v1_fields() {
        let policy = TraceDerivationPolicy {
            auto_propose_success: true,
            reflex_failure: false,
            context_map_from_trace: true,
            context_map_max_chars: 1_234,
        };
        let encoded = serde_json::to_value(&policy).unwrap();
        assert_eq!(
            serde_json::from_value::<TraceDerivationPolicy>(encoded).unwrap(),
            policy
        );
    }
}
