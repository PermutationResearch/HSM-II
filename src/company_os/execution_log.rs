//! Durable per-task execution event log (google/ax-style seq + fork).
//!
//! Events are stored in `task_events` with monotonic `seq` per `task_id`.
//! Clients catch up with `GET …/events?after_seq=N`; harnesses append via
//! `POST …/execution-events`.

use axum::{
    extract::{Path, Query, State},
    http::{HeaderMap, StatusCode},
    Extension, Json, Router,
};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sqlx::types::Json as SqlxJson;
use sqlx::{PgPool, Postgres, Transaction};
use std::collections::{BTreeMap, BTreeSet};
use uuid::Uuid;

use crate::console::ConsoleState;
use hsm_api_contract::{canonical_input_digest, PlanStepEvidenceV1};

use super::no_db;

/// Derived checkpoint envelope for the executable-plan scheduler. Recovery
/// folds settled result/evidence and control events, never this cached cursor.
#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ExecutablePlanCheckpointV1 {
    pub schema: String,
    pub plan_digest: String,
    pub input_digest: String,
    pub task_id: Uuid,
    pub run_id: Uuid,
    pub completed_node_ids: Vec<String>,
    /// Exact results for every completed node.  The scheduler must be able to
    /// reconstruct enclosing sequence/parallel results after a crash without
    /// pretending that a completed leaf returned `null`.
    pub completed_node_outputs: BTreeMap<String, Value>,
    pub bindings: Value,
    pub next_node_id: Option<String>,
    /// The exact graph occurrence that owns an approval. Missing on legacy
    /// envelopes; such envelopes remain readable but cannot authorize resume.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub next_invocation_key: Option<String>,
    pub status: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub approval_key: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub suspend_prompt: Option<String>,
    pub checkpoint_digest: String,
}

pub const EXECUTABLE_PLAN_CHECKPOINT_SCHEMA_V1: &str =
    "hsm.company_os.executable_plan_checkpoint.v1";
pub const EXECUTABLE_PLAN_CHECKPOINT_EVENT: &str = "executable_plan_checkpoint";
pub const EXECUTABLE_PLAN_STEP_RESULT_EVENT: &str = "executable_plan_step_result";
pub const EXECUTABLE_PLAN_EFFECT_STARTED_EVENT: &str = "executable_plan_effect_started";
pub const EXECUTABLE_PLAN_STEP_EVIDENCE_EVENT: &str = "executable_plan_step_evidence";
pub const EXECUTABLE_PLAN_STEP_RETRY_SCHEDULED_EVENT: &str = "executable_plan_step_retry_scheduled";
pub const EXECUTABLE_PLAN_SUSPENDED_EVENT: &str = "executable_plan_suspended";
pub const EXECUTABLE_PLAN_TERMINAL_EVENT: &str = "executable_plan_terminal";
pub const EXECUTABLE_PLAN_WORKSPACE_JOURNAL_EVENT: &str = "executable_plan_workspace_journal";

/// Scheduler evidence is written only by the governed runtime.  In
/// particular, accepting checkpoint envelopes through the generic event API
/// would let a client fabricate a resume cursor that merely *looks* persisted.
fn is_scheduler_internal_event(event_type: &str) -> bool {
    matches!(
        event_type.trim(),
        EXECUTABLE_PLAN_CHECKPOINT_EVENT
            | EXECUTABLE_PLAN_STEP_RESULT_EVENT
            | EXECUTABLE_PLAN_EFFECT_STARTED_EVENT
            | EXECUTABLE_PLAN_STEP_EVIDENCE_EVENT
            | EXECUTABLE_PLAN_STEP_RETRY_SCHEDULED_EVENT
            | EXECUTABLE_PLAN_SUSPENDED_EVENT
            | EXECUTABLE_PLAN_TERMINAL_EVENT
            | EXECUTABLE_PLAN_WORKSPACE_JOURNAL_EVENT
            | "code_mode_checkpoint"
    )
}

impl ExecutablePlanCheckpointV1 {
    pub fn seal(mut self) -> Result<Self, String> {
        self.completed_node_ids.sort();
        self.completed_node_ids.dedup();
        if !self.bindings.is_object() {
            return Err("checkpoint bindings must be a JSON object".into());
        }
        self.checkpoint_digest = self.canonical_digest()?;
        self.validate()?;
        Ok(self)
    }

    pub fn validate(&self) -> Result<(), String> {
        if self.schema != EXECUTABLE_PLAN_CHECKPOINT_SCHEMA_V1 {
            return Err("unsupported executable-plan checkpoint schema".into());
        }
        if self.plan_digest.trim().is_empty() || self.input_digest.trim().is_empty() {
            return Err("checkpoint plan and input digests are required".into());
        }
        if self.task_id.is_nil() || self.run_id.is_nil() {
            return Err("checkpoint task and run ids must be non-nil".into());
        }
        if !matches!(
            self.status.as_str(),
            "running" | "suspended" | "succeeded" | "failed" | "reconciliation_required"
        ) {
            return Err("checkpoint status is not recognized".into());
        }
        if !self.bindings.is_object() {
            return Err("checkpoint bindings must be a JSON object".into());
        }
        let completed_ids = self
            .completed_node_ids
            .iter()
            .map(String::as_str)
            .collect::<BTreeSet<_>>();
        if completed_ids.len() != self.completed_node_ids.len()
            || completed_ids
                .iter()
                .any(|node_id| node_id.trim().is_empty())
        {
            return Err("checkpoint completed node ids must be unique and non-empty".into());
        }
        let output_ids = self
            .completed_node_outputs
            .keys()
            .map(String::as_str)
            .collect::<BTreeSet<_>>();
        if output_ids != completed_ids {
            return Err(
                "checkpoint completed node outputs must exactly match completed node ids".into(),
            );
        }
        if self
            .next_invocation_key
            .as_deref()
            .is_some_and(|key| key.trim().is_empty())
        {
            return Err("checkpoint suspension occurrence must be non-empty when present".into());
        }
        let has_suspension_data = self.next_node_id.is_some()
            || self.next_invocation_key.is_some()
            || self.approval_key.is_some()
            || self.suspend_prompt.is_some();
        if self.status == "suspended" {
            if self
                .next_node_id
                .as_deref()
                .is_none_or(|value| value.trim().is_empty())
                || self
                    .approval_key
                    .as_deref()
                    .is_none_or(|value| value.trim().is_empty())
                || self
                    .suspend_prompt
                    .as_deref()
                    .is_none_or(|value| value.trim().is_empty())
            {
                return Err(
                    "a suspended checkpoint requires node id, approval key, and prompt".into(),
                );
            }
        } else if has_suspension_data {
            return Err("only suspended checkpoints may carry suspension data".into());
        }
        let expected = self.canonical_digest()?;
        if self.checkpoint_digest != expected {
            return Err(format!("checkpoint digest mismatch; expected {expected}"));
        }
        Ok(())
    }

    pub fn canonical_digest(&self) -> Result<String, String> {
        let mut value = serde_json::to_value(self).map_err(|error| error.to_string())?;
        if let Value::Object(object) = &mut value {
            object.remove("checkpointDigest");
        }
        Ok(canonical_input_digest(&value))
    }
}

/// Append a scheduler checkpoint after its step result and evidence events.
pub async fn append_executable_plan_checkpoint_tx(
    tx: &mut Transaction<'_, Postgres>,
    company_id: Uuid,
    checkpoint: &ExecutablePlanCheckpointV1,
    actor: &str,
) -> Result<ExecutionEventRow, sqlx::Error> {
    checkpoint
        .validate()
        .map_err(|error| sqlx::Error::Protocol(error.into()))?;
    append_tx(
        tx,
        checkpoint.task_id,
        company_id,
        EXECUTABLE_PLAN_CHECKPOINT_EVENT,
        actor,
        serde_json::to_value(checkpoint)
            .map_err(|error| sqlx::Error::Protocol(error.to_string().into()))?,
    )
    .await
}

/// Append a standalone scheduler checkpoint when there is no surrounding
/// step/terminal transaction (for example, the initial admission cursor).
pub async fn append_executable_plan_checkpoint(
    pool: &PgPool,
    company_id: Uuid,
    checkpoint: &ExecutablePlanCheckpointV1,
    actor: &str,
) -> Result<ExecutionEventRow, sqlx::Error> {
    let mut tx = pool.begin().await?;
    let row = append_executable_plan_checkpoint_tx(&mut tx, company_id, checkpoint, actor).await?;
    tx.commit().await?;
    Ok(row)
}

pub async fn append_plan_step_result(
    pool: &PgPool,
    task_id: Uuid,
    company_id: Uuid,
    actor: &str,
    payload: Value,
) -> Result<ExecutionEventRow, sqlx::Error> {
    append(
        pool,
        task_id,
        company_id,
        EXECUTABLE_PLAN_STEP_RESULT_EVENT,
        actor,
        payload,
    )
    .await
}

pub async fn append_plan_step_evidence(
    pool: &PgPool,
    task_id: Uuid,
    company_id: Uuid,
    actor: &str,
    payload: Value,
) -> Result<ExecutionEventRow, sqlx::Error> {
    append(
        pool,
        task_id,
        company_id,
        EXECUTABLE_PLAN_STEP_EVIDENCE_EVENT,
        actor,
        payload,
    )
    .await
}

/// Load the last checkpoint for an admitted plan/run.  Resume callers should
/// use this query instead of accepting a model-supplied checkpoint blob; the
/// task-event row is the authority for the cursor and its sequence.
pub async fn latest_executable_plan_checkpoint(
    pool: &PgPool,
    task_id: Uuid,
    company_id: Uuid,
    run_id: Uuid,
    plan_digest: &str,
) -> Result<Option<(ExecutionEventRow, ExecutablePlanCheckpointV1)>, sqlx::Error> {
    let row = sqlx::query_as::<_, ExecutionEventRow>(
        "SELECT id, seq, event_type, actor, payload, created_at
         FROM task_events
         WHERE task_id=$1 AND company_id=$2 AND event_type=$3
           AND payload->>'runId'=$4 AND payload->>'planDigest'=$5
         ORDER BY seq DESC LIMIT 1",
    )
    .bind(task_id)
    .bind(company_id)
    .bind(EXECUTABLE_PLAN_CHECKPOINT_EVENT)
    .bind(run_id.to_string())
    .bind(plan_digest)
    .fetch_optional(pool)
    .await?;
    let Some(row) = row else { return Ok(None) };
    let checkpoint = serde_json::from_value::<ExecutablePlanCheckpointV1>(row.payload.0.clone())
        .map_err(|error| sqlx::Error::Protocol(error.to_string().into()))?;
    checkpoint
        .validate()
        .map_err(|error| sqlx::Error::Protocol(error.into()))?;
    Ok(Some((row, checkpoint)))
}

/// Return every validated checkpoint envelope for one plan/run in authoritative
/// task-event order. The scheduler folds these when resuming a fan-out: each
/// parallel branch can commit an independently complete checkpoint, so the
/// final cursor alone is not necessarily the union of settled occurrences.
pub async fn executable_plan_checkpoint_history(
    pool: &PgPool,
    task_id: Uuid,
    company_id: Uuid,
    run_id: Uuid,
    plan_digest: &str,
) -> Result<Vec<(ExecutionEventRow, ExecutablePlanCheckpointV1)>, sqlx::Error> {
    let rows = sqlx::query_as::<_, ExecutionEventRow>(
        "SELECT id, seq, event_type, actor, payload, created_at
         FROM task_events
         WHERE task_id=$1 AND company_id=$2 AND event_type=$3
           AND payload->>'runId'=$4 AND payload->>'planDigest'=$5
         ORDER BY seq ASC",
    )
    .bind(task_id)
    .bind(company_id)
    .bind(EXECUTABLE_PLAN_CHECKPOINT_EVENT)
    .bind(run_id.to_string())
    .bind(plan_digest)
    .fetch_all(pool)
    .await?;
    rows.into_iter()
        .map(|row| {
            let checkpoint =
                serde_json::from_value::<ExecutablePlanCheckpointV1>(row.payload.0.clone())
                    .map_err(|error| sqlx::Error::Protocol(error.to_string().into()))?;
            checkpoint
                .validate()
                .map_err(|error| sqlx::Error::Protocol(error.into()))?;
            Ok((row, checkpoint))
        })
        .collect()
}

/// Load every validated evidence row for one plan/run in task-event order.
/// Child-plan composition uses this rather than trusting a model-side list of
/// receipts: the event ledger is the authority for the complete receipt set.
pub async fn executable_plan_step_evidence_history(
    pool: &PgPool,
    task_id: Uuid,
    company_id: Uuid,
    run_id: Uuid,
    plan_digest: &str,
    input_digest: &str,
) -> Result<Vec<(ExecutionEventRow, PlanStepEvidenceV1)>, sqlx::Error> {
    let rows = sqlx::query_as::<_, ExecutionEventRow>(
        "SELECT id, seq, event_type, actor, payload, created_at
         FROM task_events
         WHERE task_id=$1 AND company_id=$2 AND event_type=$3
           AND payload->>'runId'=$4 AND payload->>'planDigest'=$5
           AND payload->>'inputDigest'=$6
         ORDER BY seq ASC",
    )
    .bind(task_id)
    .bind(company_id)
    .bind(EXECUTABLE_PLAN_STEP_EVIDENCE_EVENT)
    .bind(run_id.to_string())
    .bind(plan_digest)
    .bind(input_digest)
    .fetch_all(pool)
    .await?;
    rows.into_iter()
        .map(|row| {
            let evidence = serde_json::from_value::<PlanStepEvidenceV1>(row.payload.0.clone())
                .map_err(|error| sqlx::Error::Protocol(error.to_string().into()))?;
            evidence
                .validate()
                .map_err(|error| sqlx::Error::Protocol(error.to_string().into()))?;
            if evidence.company_id != company_id
                || evidence.task_id != Some(task_id)
                || evidence.run_id != run_id
                || evidence.plan_digest != plan_digest
                || evidence.input_digest != input_digest
            {
                return Err(sqlx::Error::Protocol(
                    "executable-plan evidence history mixes identity scopes".into(),
                ));
            }
            Ok((row, evidence))
        })
        .collect()
}

#[derive(Debug, Deserialize)]
pub struct EventsQuery {
    /// Return events with `seq > after_seq` (AX `--last-seq` catch-up).
    #[serde(default)]
    pub after_seq: Option<i64>,
    #[serde(default = "default_limit")]
    pub limit: i64,
}

fn default_limit() -> i64 {
    500
}

#[derive(Debug, Deserialize)]
pub struct AppendExecutionEventBody {
    pub event_type: String,
    #[serde(default)]
    pub actor: Option<String>,
    #[serde(default)]
    pub payload: Value,
}

#[derive(Debug, Deserialize)]
pub struct ForkTaskBody {
    /// Copy events with `seq <= from_seq` into the new task (required).
    pub from_seq: i64,
    #[serde(default)]
    pub title_suffix: Option<String>,
    #[serde(default)]
    pub actor: Option<String>,
}

#[derive(sqlx::FromRow, Serialize)]
pub struct ExecutionEventRow {
    pub id: Uuid,
    pub seq: i64,
    pub event_type: String,
    pub actor: String,
    pub payload: SqlxJson<Value>,
    pub created_at: chrono::DateTime<chrono::Utc>,
}

pub(crate) const REQUIRED_DISPATCH_RECEIPT_RUN_GUARD_SQL: &str = r#"SELECT id
       FROM agent_runs
       WHERE id=$1
         AND task_id=$2
         AND company_id=$3
         AND external_system='hsm'
         AND status='running'
         AND meta->>'dispatch_generation'=$4
         AND worker_lease_generation=$4::uuid
         AND worker_lease_expires_at > NOW()
       FOR UPDATE"#;

pub(crate) async fn lock_dispatch_task_before_run_tx(
    tx: &mut Transaction<'_, Postgres>,
    task_id: Uuid,
    company_id: Uuid,
) -> Result<(), sqlx::Error> {
    let locked: Option<Uuid> = sqlx::query_scalar(
        r#"/* dispatch_receipt_task_lock */
           SELECT id FROM tasks
           WHERE id=$1 AND company_id=$2
           FOR UPDATE"#,
    )
    .bind(task_id)
    .bind(company_id)
    .fetch_optional(&mut **tx)
    .await?;
    if locked == Some(task_id) {
        Ok(())
    } else {
        Err(sqlx::Error::RowNotFound)
    }
}

/// Next monotonic seq for a task (call inside a transaction when batching).
pub async fn next_seq_tx(
    tx: &mut Transaction<'_, Postgres>,
    task_id: Uuid,
) -> Result<i64, sqlx::Error> {
    sqlx::query_scalar(
        r#"UPDATE tasks
           SET next_event_seq = next_event_seq + 1
           WHERE id = $1
           RETURNING next_event_seq"#,
    )
    .bind(task_id)
    .fetch_one(&mut **tx)
    .await
}

pub async fn next_seq(pool: &PgPool, task_id: Uuid) -> Result<i64, sqlx::Error> {
    sqlx::query_scalar(
        r#"UPDATE tasks
           SET next_event_seq = next_event_seq + 1
           WHERE id = $1
           RETURNING next_event_seq"#,
    )
    .bind(task_id)
    .fetch_one(pool)
    .await
}

async fn next_seq_for_company_tx(
    tx: &mut Transaction<'_, Postgres>,
    task_id: Uuid,
    company_id: Uuid,
) -> Result<i64, sqlx::Error> {
    sqlx::query_scalar(
        r#"UPDATE tasks
           SET next_event_seq = next_event_seq + 1
           WHERE id = $1 AND company_id = $2
           RETURNING next_event_seq"#,
    )
    .bind(task_id)
    .bind(company_id)
    .fetch_one(&mut **tx)
    .await
}

/// Append one execution event with assigned `seq`.
pub async fn append_tx(
    tx: &mut Transaction<'_, Postgres>,
    task_id: Uuid,
    company_id: Uuid,
    event_type: &str,
    actor: &str,
    payload: Value,
) -> Result<ExecutionEventRow, sqlx::Error> {
    let seq = next_seq_for_company_tx(tx, task_id, company_id).await?;
    sqlx::query_as::<_, ExecutionEventRow>(
        r#"INSERT INTO task_events (task_id, company_id, event_type, actor, payload, seq)
           VALUES ($1, $2, $3, $4, $5, $6)
           RETURNING id, seq, event_type, actor, payload, created_at"#,
    )
    .bind(task_id)
    .bind(company_id)
    .bind(event_type)
    .bind(actor)
    .bind(SqlxJson(payload))
    .bind(seq)
    .fetch_one(&mut **tx)
    .await
}

/// Append one execution event with assigned `seq`.
pub async fn append(
    pool: &PgPool,
    task_id: Uuid,
    company_id: Uuid,
    event_type: &str,
    actor: &str,
    payload: Value,
) -> Result<ExecutionEventRow, sqlx::Error> {
    let mut tx = pool.begin().await?;
    let row = append_tx(&mut tx, task_id, company_id, event_type, actor, payload).await?;
    tx.commit().await?;
    Ok(row)
}

/// Append a required worker receipt only while the exact dispatch generation
/// still owns a running HSM run. The run fence and task receipt commit together.
pub async fn append_for_running_dispatch(
    pool: &PgPool,
    run_id: Uuid,
    task_id: Uuid,
    company_id: Uuid,
    dispatch_generation: Uuid,
    event_type: &str,
    actor: &str,
    payload: Value,
) -> Result<ExecutionEventRow, sqlx::Error> {
    let mut tx = pool.begin().await?;
    lock_dispatch_task_before_run_tx(&mut tx, task_id, company_id).await?;
    let guarded_run: Option<Uuid> = sqlx::query_scalar(REQUIRED_DISPATCH_RECEIPT_RUN_GUARD_SQL)
        .bind(run_id)
        .bind(task_id)
        .bind(company_id)
        .bind(dispatch_generation.to_string())
        .fetch_optional(&mut *tx)
        .await?;
    if guarded_run != Some(run_id) {
        return Err(sqlx::Error::RowNotFound);
    }
    let row = append_tx(&mut tx, task_id, company_id, event_type, actor, payload).await?;
    tx.commit().await?;
    Ok(row)
}

/// Fire-and-forget append (matches legacy `emit_task_event` ergonomics).
pub async fn append_fire_and_forget(
    pool: &PgPool,
    task_id: Uuid,
    company_id: Uuid,
    event_type: &str,
    actor: &str,
    payload: Value,
) {
    let _ = append(pool, task_id, company_id, event_type, actor, payload).await;
}

pub async fn list_after_seq(
    pool: &PgPool,
    task_id: Uuid,
    after_seq: i64,
    limit: i64,
) -> Result<Vec<ExecutionEventRow>, sqlx::Error> {
    let limit = limit.clamp(1, 2000);
    sqlx::query_as::<_, ExecutionEventRow>(
        r#"SELECT id, seq, event_type, actor, payload, created_at
           FROM task_events
           WHERE task_id = $1 AND seq > $2
           ORDER BY seq ASC
           LIMIT $3"#,
    )
    .bind(task_id)
    .bind(after_seq)
    .bind(limit)
    .fetch_all(pool)
    .await
}

pub fn row_to_json(row: &ExecutionEventRow) -> Value {
    json!({
        "id": row.id,
        "seq": row.seq,
        "event_type": row.event_type,
        "actor": row.actor,
        "payload": row.payload.0,
        "created_at": row.created_at,
    })
}

async fn task_company_id(pool: &PgPool, task_id: Uuid) -> Result<Option<Uuid>, sqlx::Error> {
    sqlx::query_scalar("SELECT company_id FROM tasks WHERE id = $1")
        .bind(task_id)
        .fetch_optional(pool)
        .await
}

pub async fn fork_task(
    pool: &PgPool,
    src_task_id: Uuid,
    from_seq: i64,
    title_suffix: Option<&str>,
    actor: &str,
) -> Result<(Uuid, i64), ForkError> {
    let mut tx = pool.begin().await.map_err(ForkError::Db)?;
    let result = fork_task_tx(&mut tx, src_task_id, from_seq, title_suffix, actor).await?;
    tx.commit().await.map_err(ForkError::Db)?;
    Ok(result)
}

async fn fork_task_tx(
    tx: &mut Transaction<'_, Postgres>,
    src_task_id: Uuid,
    from_seq: i64,
    title_suffix: Option<&str>,
    actor: &str,
) -> Result<(Uuid, i64), ForkError> {
    if from_seq < 1 {
        return Err(ForkError::InvalidSeq);
    }

    #[derive(sqlx::FromRow)]
    struct SrcTask {
        company_id: Uuid,
        title: String,
        specification: Option<String>,
        context_notes: serde_json::Value,
        capability_refs: serde_json::Value,
        primary_goal_id: Option<Uuid>,
        owner_persona: Option<String>,
    }

    let src = sqlx::query_as::<_, SrcTask>(
        r#"SELECT company_id, title, specification, context_notes, capability_refs,
                  primary_goal_id, owner_persona
           FROM tasks WHERE id = $1"#,
    )
    .bind(src_task_id)
    .fetch_optional(&mut **tx)
    .await
    .map_err(ForkError::Db)?;

    let Some(src) = src else {
        return Err(ForkError::NotFound);
    };

    let suffix = title_suffix
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("(fork)");
    let new_title = format!("{} {}", src.title, suffix);
    let display_number = super::http_tasks::next_task_display_number_tx(tx, src.company_id)
        .await
        .map_err(ForkError::Db)?;

    let new_id: Uuid = sqlx::query_scalar(
        r#"INSERT INTO tasks (
               company_id, display_number, title, specification, state, owner_persona,
               context_notes, capability_refs, primary_goal_id,
               parent_task_id, forked_from_task_id, forked_from_seq
           )
           VALUES ($1, $2, $3, $4, 'open', $5, $6, $7, $8, $9, $10, $11)
           RETURNING id"#,
    )
    .bind(src.company_id)
    .bind(display_number)
    .bind(&new_title)
    .bind(&src.specification)
    .bind(src.owner_persona.as_deref().unwrap_or(actor))
    .bind(&src.context_notes)
    .bind(&src.capability_refs)
    .bind(src.primary_goal_id)
    .bind(src_task_id)
    .bind(src_task_id)
    .bind(from_seq)
    .fetch_one(&mut **tx)
    .await
    .map_err(ForkError::Db)?;
    super::human_preferences::inherit_task_subject_tx(tx, src.company_id, new_id, src_task_id)
        .await
        .map_err(ForkError::Db)?;

    let copied: Vec<(Uuid, i64, String, String, SqlxJson<Value>)> = sqlx::query_as(
        r#"SELECT id, seq, event_type, actor, payload
           FROM task_events
           WHERE task_id = $1 AND seq <= $2
           ORDER BY seq ASC"#,
    )
    .bind(src_task_id)
    .bind(from_seq)
    .fetch_all(&mut **tx)
    .await
    .map_err(ForkError::Db)?;

    for (source_event_id, source_seq, event_type, ev_actor, payload) in &copied {
        // A fork inherits history, not proof that its own worker received input.
        let inherited = company_os_api::worker_events::is_host_only_execution_event(event_type)
            || is_scheduler_internal_event(event_type);
        let inherited_payload = inherited.then(|| {
            SqlxJson(json!({
                "source_task_id":src_task_id, "source_event_id":source_event_id,
                "source_seq":source_seq, "source_event_type":event_type,
                "source_actor":ev_actor, "source_payload":payload.0,
            }))
        });
        let seq = next_seq_for_company_tx(tx, new_id, src.company_id)
            .await
            .map_err(ForkError::Db)?;
        sqlx::query(
            r#"INSERT INTO task_events (task_id, company_id, event_type, actor, payload, seq)
               VALUES ($1, $2, $3, $4, $5, $6)"#,
        )
        .bind(new_id)
        .bind(src.company_id)
        .bind(if inherited {
            "inherited_execution_event"
        } else {
            event_type.as_str()
        })
        .bind(if inherited { actor } else { ev_actor.as_str() })
        .bind(inherited_payload.as_ref().unwrap_or(payload))
        .bind(seq)
        .execute(&mut **tx)
        .await
        .map_err(ForkError::Db)?;
    }

    let seq = next_seq_for_company_tx(tx, new_id, src.company_id)
        .await
        .map_err(ForkError::Db)?;
    sqlx::query(
        r#"INSERT INTO task_events (task_id, company_id, event_type, actor, payload, seq)
           VALUES ($1, $2, 'fork', $3, $4, $5)"#,
    )
    .bind(new_id)
    .bind(src.company_id)
    .bind(actor)
    .bind(SqlxJson(json!({
        "forked_from_task_id": src_task_id,
        "forked_from_seq": from_seq,
        "copied_events": copied.len(),
    })))
    .bind(seq)
    .execute(&mut **tx)
    .await
    .map_err(ForkError::Db)?;

    Ok((new_id, from_seq))
}

#[derive(Debug)]
pub enum ForkError {
    NotFound,
    InvalidSeq,
    Db(sqlx::Error),
}

impl From<sqlx::Error> for ForkError {
    fn from(e: sqlx::Error) -> Self {
        ForkError::Db(e)
    }
}

// ── HTTP handlers ─────────────────────────────────────────────────────────────

pub fn router() -> Router<ConsoleState> {
    Router::new()
        .route(
            "/api/company/companies/:company_id/tasks/:task_id/events",
            axum::routing::get(get_company_execution_events_handler),
        )
        .route(
            "/api/company/tasks/:task_id/execution-events",
            axum::routing::post(post_append_execution_event),
        )
        .route(
            "/api/company/tasks/:task_id/fork",
            axum::routing::post(post_fork_task),
        )
}

pub async fn get_company_execution_events_handler(
    Path((company_id, task_id)): Path<(Uuid, Uuid)>,
    Query(q): Query<EventsQuery>,
    State(st): State<ConsoleState>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let Some(ref pool) = st.company_db else {
        return Err(no_db());
    };
    let limit = q.limit.clamp(1, 2000);
    let after_seq = q.after_seq.unwrap_or(0).max(0);
    let task_exists: bool =
        sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM tasks WHERE company_id=$1 AND id=$2)")
            .bind(company_id)
            .bind(task_id)
            .fetch_one(pool)
            .await
            .map_err(db_err)?;
    if !task_exists {
        return Err((
            StatusCode::NOT_FOUND,
            Json(json!({"error":"task not found in company"})),
        ));
    }
    let mut rows = sqlx::query_as::<_, ExecutionEventRow>(
        r#"SELECT id,seq,event_type,actor,payload,created_at
           FROM task_events
           WHERE company_id=$1 AND task_id=$2 AND seq>$3
           ORDER BY seq ASC LIMIT $4"#,
    )
    .bind(company_id)
    .bind(task_id)
    .bind(after_seq)
    .bind(limit + 1)
    .fetch_all(pool)
    .await
    .map_err(db_err)?;
    let has_more = rows.len() > limit as usize;
    if has_more {
        rows.truncate(limit as usize);
    }
    let last_seq = rows.last().map(|row| row.seq);
    let items = rows.iter().map(row_to_json).collect::<Vec<_>>();
    Ok(Json(json!({
        "company_id":company_id,
        "task_id":task_id,
        "events":items,
        "after_seq":after_seq,
        "last_seq":last_seq,
        "next_after_seq":has_more.then_some(last_seq).flatten(),
        "has_more":has_more,
        "limit":limit,
    })))
}

async fn post_append_execution_event(
    Path(task_id): Path<Uuid>,
    State(st): State<ConsoleState>,
    headers: HeaderMap,
    Extension(admission): Extension<super::http_api::VerifiedMutationAdmission>,
    Json(body): Json<AppendExecutionEventBody>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let Some(ref pool) = st.company_db else {
        return Err(no_db());
    };
    let Some(company_id) = task_company_id(pool, task_id).await.map_err(db_err)? else {
        return Err((
            StatusCode::NOT_FOUND,
            Json(json!({ "error": "task not found" })),
        ));
    };
    admission.require_company(company_id)?;
    let event_type = body.event_type.trim();
    if company_os_api::worker_events::is_host_only_execution_event(event_type) {
        return Err(host_only_event_refusal(
            &st,
            company_id,
            Some(task_id),
            None,
            body.actor.clone(),
        )
        .await);
    }
    if is_scheduler_internal_event(event_type) {
        return Err(scheduler_event_refusal(
            &st,
            company_id,
            task_id,
            body.actor.clone(),
            event_type,
        )
        .await);
    }
    if event_type.is_empty() {
        return Err((
            StatusCode::BAD_REQUEST,
            Json(json!({ "error": "event_type required" })),
        ));
    }
    let mut tx = pool.begin().await.map_err(db_err)?;
    super::http_api::lock_mutation_authority_tx(
        &mut tx,
        company_id,
        super::work_package_governance::SCOPE_TASKS,
    )
    .await?;
    let (verified_actor, governance) = super::http_api::revalidate_mutation_admission_tx(
        &mut tx,
        &headers,
        &admission,
        super::work_package_governance::SCOPE_TASKS,
    )
    .await?;
    let task_exists: Option<Uuid> =
        sqlx::query_scalar("SELECT id FROM tasks WHERE id=$1 AND company_id=$2 FOR UPDATE")
            .bind(task_id)
            .bind(company_id)
            .fetch_optional(&mut *tx)
            .await
            .map_err(db_err)?;
    if task_exists.is_none() {
        return Err((
            StatusCode::NOT_FOUND,
            Json(json!({ "error": "task not found" })),
        ));
    }
    let row = append_tx(
        &mut tx,
        task_id,
        company_id,
        event_type,
        &verified_actor,
        body.payload,
    )
    .await
    .map_err(db_err)?;
    super::tool_catalog::record_governed_receipt_tx(
        &mut tx,
        company_id,
        &verified_actor,
        "task_execution_event_appended",
        "task_event",
        &row.id.to_string(),
        json!({"task_id": task_id, "event_type": event_type, "seq": row.seq}),
        &governance,
    )
    .await?;
    tx.commit().await.map_err(db_err)?;
    Ok(Json(json!({ "event": row_to_json(&row) })))
}

async fn post_fork_task(
    Path(task_id): Path<Uuid>,
    State(st): State<ConsoleState>,
    headers: HeaderMap,
    Extension(admission): Extension<super::http_api::VerifiedMutationAdmission>,
    Json(body): Json<ForkTaskBody>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let Some(ref pool) = st.company_db else {
        return Err(no_db());
    };
    let Some(company_id) = task_company_id(pool, task_id).await.map_err(db_err)? else {
        return Err((
            StatusCode::NOT_FOUND,
            Json(json!({ "error": "task not found" })),
        ));
    };
    admission.require_company(company_id)?;
    let mut tx = pool.begin().await.map_err(db_err)?;
    super::http_api::lock_mutation_authority_tx(
        &mut tx,
        company_id,
        super::work_package_governance::SCOPE_TASKS,
    )
    .await?;
    let (actor, governance) = super::http_api::revalidate_mutation_admission_tx(
        &mut tx,
        &headers,
        &admission,
        super::work_package_governance::SCOPE_TASKS,
    )
    .await?;
    match fork_task_tx(
        &mut tx,
        task_id,
        body.from_seq,
        body.title_suffix.as_deref(),
        &actor,
    )
    .await
    {
        Ok((new_id, from_seq)) => {
            super::tool_catalog::record_governed_receipt_tx(
                &mut tx,
                company_id,
                &actor,
                "task_forked",
                "task",
                &new_id.to_string(),
                json!({"source_task_id": task_id, "from_seq": from_seq}),
                &governance,
            )
            .await?;
            tx.commit().await.map_err(db_err)?;
            Ok(Json(json!({
                "forked": true,
                "src_task_id": task_id,
                "dest_task_id": new_id,
                "from_seq": from_seq,
            })))
        }
        Err(ForkError::NotFound) => Err((
            StatusCode::NOT_FOUND,
            Json(json!({ "error": "task not found" })),
        )),
        Err(ForkError::InvalidSeq) => Err((
            StatusCode::BAD_REQUEST,
            Json(json!({ "error": "from_seq must be >= 1" })),
        )),
        Err(ForkError::Db(e)) => Err(db_err(e)),
    }
}

pub async fn get_execution_events_handler(
    Path(task_id): Path<Uuid>,
    Query(q): Query<EventsQuery>,
    State(st): State<ConsoleState>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let Some(ref pool) = st.company_db else {
        return Err(no_db());
    };
    let limit = q.limit.clamp(1, 2000);
    let rows = if let Some(after) = q.after_seq {
        list_after_seq(pool, task_id, after, limit)
            .await
            .map_err(db_err)?
    } else {
        sqlx::query_as::<_, ExecutionEventRow>(
            r#"SELECT id, seq, event_type, actor, payload, created_at
               FROM task_events WHERE task_id=$1
               ORDER BY seq ASC LIMIT $2"#,
        )
        .bind(task_id)
        .bind(limit)
        .fetch_all(pool)
        .await
        .map_err(db_err)?
    };
    let last_seq = rows.last().map(|r| r.seq);
    let items: Vec<Value> = rows.iter().map(row_to_json).collect();
    Ok(Json(json!({
        "task_id": task_id,
        "events": items,
        "last_seq": last_seq,
    })))
}

fn db_err(e: sqlx::Error) -> (StatusCode, Json<Value>) {
    (
        StatusCode::INTERNAL_SERVER_ERROR,
        Json(json!({ "error": e.to_string() })),
    )
}

pub(crate) async fn host_only_event_refusal(
    st: &ConsoleState,
    company_id: Uuid,
    task_id: Option<Uuid>,
    run_id: Option<Uuid>,
    actor: Option<String>,
) -> (StatusCode, Json<Value>) {
    let status = StatusCode::FORBIDDEN;
    let refusal = json!({
        "error":"host_only_execution_event",
        "message":"worker delivery evidence can only be recorded by the host transport",
    });
    if let Some(task_id) = task_id {
        super::http_worker::record_dispatch_refusal(
            st,
            company_id,
            task_id,
            actor,
            hsm_agent_runtime::RuntimeSurface::Console,
            status,
            &refusal,
            None,
        )
        .await;
    } else {
        super::http_worker::record_governance_refusal(
            st,
            company_id,
            "company-os-admission",
            "run_event_append_refused",
            "agent_run",
            run_id.map(|id| id.to_string()).unwrap_or_default(),
            status,
            &refusal,
        )
        .await;
    }
    (status, Json(refusal))
}

async fn scheduler_event_refusal(
    st: &ConsoleState,
    company_id: Uuid,
    task_id: Uuid,
    actor: Option<String>,
    event_type: &str,
) -> (StatusCode, Json<Value>) {
    let status = StatusCode::FORBIDDEN;
    let refusal = json!({
        "error": "scheduler_execution_event_reserved",
        "message": "scheduler checkpoints and evidence can only be written by the governed plan runtime",
        "event_type": event_type,
    });
    super::http_worker::record_dispatch_refusal(
        st,
        company_id,
        task_id,
        actor,
        hsm_agent_runtime::RuntimeSurface::Console,
        status,
        &refusal,
        None,
    )
    .await;
    (status, Json(refusal))
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use super::*;
    use tokio::sync::Barrier;

    #[test]
    fn checkpoint_requires_an_output_for_every_completed_occurrence() {
        let checkpoint = ExecutablePlanCheckpointV1 {
            schema: EXECUTABLE_PLAN_CHECKPOINT_SCHEMA_V1.into(),
            plan_digest: "sha256:plan".into(),
            input_digest: "sha256:input".into(),
            task_id: Uuid::new_v4(),
            run_id: Uuid::new_v4(),
            completed_node_ids: vec!["settled-leaf".into()],
            completed_node_outputs: BTreeMap::new(),
            bindings: json!({"inputs": {}}),
            next_node_id: None,
            next_invocation_key: None,
            status: "running".into(),
            approval_key: None,
            suspend_prompt: None,
            checkpoint_digest: String::new(),
        };

        let error = checkpoint
            .validate()
            .expect_err("a completion without output cannot be replayed");
        assert!(error.contains("outputs must exactly match"));
    }

    async fn seed_task(pool: &PgPool, slug: &str) -> (Uuid, Uuid) {
        let company_id: Uuid = sqlx::query_scalar(
            "INSERT INTO companies(slug,display_name) VALUES($1,$2) RETURNING id",
        )
        .bind(slug)
        .bind(slug)
        .fetch_one(pool)
        .await
        .expect("seed company");
        let task_id: Uuid = sqlx::query_scalar(
            "INSERT INTO tasks(company_id,title,display_number) VALUES($1,'Event task',1) RETURNING id",
        )
        .bind(company_id)
        .fetch_one(pool)
        .await
        .expect("seed task");
        (company_id, task_id)
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn fork_inherits_delivery_history_without_claiming_new_delivery(pool: PgPool) {
        let (company_id, task_id) = seed_task(&pool, "forked-delivery").await;
        let source = append(
            &pool,
            task_id,
            company_id,
            "coding_worker_prompt_supplied",
            "host",
            json!({"delivery":{"identity":{"task_id":task_id}}}),
        )
        .await
        .unwrap();
        let mut tx = pool.begin().await.unwrap();
        let (forked, _) = fork_task_tx(&mut tx, task_id, source.seq, None, "forker")
            .await
            .unwrap();
        tx.commit().await.unwrap();
        let events: Vec<(String, SqlxJson<Value>)> = sqlx::query_as(
            "SELECT event_type,payload FROM task_events WHERE task_id=$1 ORDER BY seq",
        )
        .bind(forked)
        .fetch_all(&pool)
        .await
        .unwrap();
        assert!(!events
            .iter()
            .any(|(kind, _)| kind == "coding_worker_prompt_supplied"));
        let inherited = events
            .iter()
            .find(|(kind, _)| kind == "inherited_execution_event")
            .unwrap();
        assert_eq!(inherited.1 .0["source_task_id"], task_id.to_string());
        assert_eq!(inherited.1 .0["source_event_id"], source.id.to_string());
        assert_eq!(inherited.1 .0["source_payload"], source.payload.0);
        let lineage: (i32, Option<Uuid>, Option<Uuid>, Option<i64>) = sqlx::query_as(
            "SELECT display_number,parent_task_id,forked_from_task_id,forked_from_seq FROM tasks WHERE id=$1",
        )
        .bind(forked)
        .fetch_one(&pool)
        .await
        .unwrap();
        assert!(lineage.0 > 0);
        assert_eq!(lineage.1, Some(task_id));
        assert_eq!(lineage.2, Some(task_id));
        assert_eq!(lineage.3, Some(source.seq));
        assert!(events.iter().any(|(kind, _)| kind == "fork"));
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn concurrent_public_forks_receive_unique_display_numbers(pool: PgPool) {
        let (company_id, task_id) = seed_task(&pool, "concurrent-forks").await;
        let source = append(
            &pool,
            task_id,
            company_id,
            "operator_note",
            "owner",
            json!({"ok":true}),
        )
        .await
        .unwrap();
        let (left, right) = tokio::join!(
            fork_task(&pool, task_id, source.seq, Some("left"), "forker-left"),
            fork_task(&pool, task_id, source.seq, Some("right"), "forker-right"),
        );
        let left = left.unwrap().0;
        let right = right.unwrap().0;
        let numbers: Vec<(Uuid, i32)> = sqlx::query_as(
            "SELECT id,display_number FROM tasks WHERE id IN ($1,$2) ORDER BY display_number",
        )
        .bind(left)
        .bind(right)
        .fetch_all(&pool)
        .await
        .unwrap();
        assert_eq!(numbers.len(), 2);
        assert!(numbers[0].1 > 1);
        assert_ne!(numbers[0].1, numbers[1].1);
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn generic_event_append_cannot_forge_worker_prompt_delivery(pool: PgPool) {
        let (company_id, task_id) = seed_task(&pool, "forged-worker-delivery").await;
        let state = ConsoleState::new(std::env::temp_dir(), Some(pool.clone()));
        let admission = super::super::http_api::VerifiedMutationAdmission {
            company_id,
            actor: "test-caller".into(),
            platform_authority: false,
        };
        let (status, Json(refusal)) = post_append_execution_event(
            Path(task_id),
            State(state),
            HeaderMap::new(),
            Extension(admission),
            Json(AppendExecutionEventBody {
                event_type: "coding_worker_prompt_supplied".into(),
                actor: Some("host".into()),
                payload: json!({"delivery":{"stage":"manifest_written_handshake_verified"}}),
            }),
        )
        .await
        .unwrap_err();
        assert_eq!(status, StatusCode::FORBIDDEN);
        assert_eq!(refusal["error"], "host_only_execution_event");
        let events: Vec<(String, SqlxJson<Value>)> = sqlx::query_as(
            "SELECT event_type,payload FROM task_events WHERE company_id=$1 AND task_id=$2 ORDER BY seq",
        ).bind(company_id).bind(task_id).fetch_all(&pool).await.unwrap();
        assert!(!events
            .iter()
            .any(|(kind, _)| kind == "coding_worker_prompt_supplied"));
        assert!(events
            .iter()
            .any(|(kind, payload)| kind == "dispatch_refused"
                && payload.0["reason"] == "host_only_execution_event"));
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn generic_event_append_cannot_forge_a_scheduler_checkpoint(pool: PgPool) {
        let (company_id, task_id) = seed_task(&pool, "forged-scheduler-checkpoint").await;
        let state = ConsoleState::new(std::env::temp_dir(), Some(pool.clone()));
        let admission = super::super::http_api::VerifiedMutationAdmission {
            company_id,
            actor: "test-caller".into(),
            platform_authority: false,
        };
        let (status, Json(refusal)) = post_append_execution_event(
            Path(task_id),
            State(state),
            HeaderMap::new(),
            Extension(admission),
            Json(AppendExecutionEventBody {
                event_type: EXECUTABLE_PLAN_CHECKPOINT_EVENT.into(),
                actor: Some("worker:test".into()),
                payload: json!({"runId": Uuid::new_v4(), "planDigest": "sha256:forged"}),
            }),
        )
        .await
        .unwrap_err();
        assert_eq!(status, StatusCode::FORBIDDEN);
        assert_eq!(refusal["error"], "scheduler_execution_event_reserved");
        let events: Vec<(String, SqlxJson<Value>)> = sqlx::query_as(
            "SELECT event_type,payload FROM task_events WHERE company_id=$1 AND task_id=$2 ORDER BY seq",
        )
        .bind(company_id)
        .bind(task_id)
        .fetch_all(&pool)
        .await
        .unwrap();
        assert!(!events
            .iter()
            .any(|(kind, _)| kind == EXECUTABLE_PLAN_CHECKPOINT_EVENT));
        assert!(events.iter().any(|(kind, payload)| {
            kind == "dispatch_refused"
                && payload.0["reason"] == "scheduler_execution_event_reserved"
        }));
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn dispatch_receipt_uses_task_before_run_lock_order(pool: PgPool) {
        let (company_id, task_id) = seed_task(&pool, "dispatch-receipt-task-first").await;
        let run_id = Uuid::new_v4();
        let generation = Uuid::new_v4();
        sqlx::query(
            r#"INSERT INTO agent_runs(
                   id,company_id,task_id,external_system,status,meta,
                   worker_lease_generation,worker_lease_expires_at,worker_lease_heartbeat_at)
               VALUES($1,$2,$3,'hsm','running',
                      jsonb_build_object('dispatch_generation',$4::text),
                      $4,now()+interval '5 minutes',now())"#,
        )
        .bind(run_id)
        .bind(company_id)
        .bind(task_id)
        .bind(generation)
        .execute(&pool)
        .await
        .unwrap();

        // Model the telemetry writer that already follows the canonical
        // task -> run order and held the task half of the live proof deadlock.
        let mut telemetry = pool.begin().await.unwrap();
        sqlx::query("SELECT id FROM tasks WHERE id=$1 AND company_id=$2 FOR UPDATE")
            .bind(task_id)
            .bind(company_id)
            .execute(&mut *telemetry)
            .await
            .unwrap();

        let receipt_pool = pool.clone();
        let receipt = tokio::spawn(async move {
            append_for_running_dispatch(
                &receipt_pool,
                run_id,
                task_id,
                company_id,
                generation,
                "lock_order_proof",
                "test",
                json!({}),
            )
            .await
        });

        let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(3);
        loop {
            let waiting: bool = sqlx::query_scalar(
                r#"SELECT EXISTS(
                       SELECT 1 FROM pg_stat_activity
                       WHERE datname=current_database()
                         AND wait_event_type='Lock'
                         AND (query LIKE '%dispatch_receipt_task_lock%'
                              OR query LIKE '%next_event_seq = next_event_seq + 1%')
                   )"#,
            )
            .fetch_one(&pool)
            .await
            .unwrap();
            if waiting {
                break;
            }
            assert!(
                tokio::time::Instant::now() < deadline,
                "receipt writer must wait on the already-owned task row"
            );
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }

        let status: String = sqlx::query_scalar(
            "SELECT status FROM agent_runs WHERE company_id=$1 AND task_id=$2 AND id=$3 FOR SHARE",
        )
        .bind(company_id)
        .bind(task_id)
        .bind(run_id)
        .fetch_one(&mut *telemetry)
        .await
        .expect("task-first writer must never wait behind a run-first receipt writer");
        assert_eq!(status, "running");
        telemetry.commit().await.unwrap();

        tokio::time::timeout(std::time::Duration::from_secs(3), receipt)
            .await
            .expect("receipt writer must finish after the task lock releases")
            .expect("receipt task must join")
            .expect("receipt append must commit");
    }

    fn parent_sequence_migration() -> String {
        std::fs::read_to_string(
            std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("migrations/20260713220000__parent_owned_event_sequences.sql"),
        )
        .expect("read parent-owned event sequence migration")
    }

    async fn restore_pre_retention_agent_runs_table(pool: &PgPool) {
        sqlx::raw_sql(
            r#"DROP VIEW agent_runs;
               ALTER TABLE agent_runs_stored RENAME TO agent_runs;"#,
        )
        .execute(pool)
        .await
        .expect("restore the physical agent_runs table used by the historical migration");
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn parent_event_sequence_migration_backfills_and_verifies_exact_definitions(
        pool: PgPool,
    ) {
        restore_pre_retention_agent_runs_table(&pool).await;
        sqlx::raw_sql(
            r#"DROP TRIGGER IF EXISTS task_events_sync_parent_sequence_trg ON task_events;
               DROP TRIGGER IF EXISTS run_execution_events_sync_parent_sequence_trg
                   ON run_execution_events;
               DROP FUNCTION IF EXISTS public.sync_task_event_parent_sequence();
               DROP FUNCTION IF EXISTS public.sync_run_event_parent_sequence();
               ALTER TABLE tasks DROP COLUMN IF EXISTS next_event_seq;
               ALTER TABLE agent_runs DROP COLUMN IF EXISTS next_event_seq;"#,
        )
        .execute(&pool)
        .await
        .expect("simulate legacy parent schema");
        let (company_id, task_id) = seed_task(&pool, "event-seq-upgrade").await;
        let run_id: Uuid = sqlx::query_scalar(
            "INSERT INTO agent_runs(company_id,task_id,status) VALUES($1,$2,'running') RETURNING id",
        )
        .bind(company_id)
        .bind(task_id)
        .fetch_one(&pool)
        .await
        .expect("seed legacy run");
        sqlx::query(
            "INSERT INTO task_events(task_id,company_id,event_type,actor,payload,seq) VALUES($1,$2,'legacy','test','{}',7)",
        )
        .bind(task_id)
        .bind(company_id)
        .execute(&pool)
        .await
        .expect("seed legacy task event");
        sqlx::query(
            "INSERT INTO run_execution_events(run_id,company_id,task_id,event_seq,event_type) VALUES($1,$2,$3,11,'legacy')",
        )
        .bind(run_id)
        .bind(company_id)
        .bind(task_id)
        .execute(&pool)
        .await
        .expect("seed legacy run event");

        // This test replays a *historical* migration against a fully migrated
        // schema. On a real database `20260713220000` runs long before the run
        // lifecycle trigger's own migration exists, so its counter backfill
        // never meets that trigger; here it does, and the UPDATE is refused as
        // "run projection drift". Authorize a `run` projection rebuild for the
        // replay — the same `hsm.projection_rebuild_kind` route the
        // event-sourcing migrations use for their own backfills. One pinned
        // connection, because the setting has to outlive each statement.
        let migration = parent_sequence_migration();
        let mut replay = pool
            .acquire()
            .await
            .expect("acquire migration replay connection");
        sqlx::query("SET hsm.projection_rebuild_kind = 'run'")
            .execute(&mut *replay)
            .await
            .expect("authorize run projection rebuild");
        sqlx::raw_sql(&migration)
            .execute(&mut *replay)
            .await
            .expect("upgrade legacy parent counters");
        sqlx::raw_sql(&migration)
            .execute(&mut *replay)
            .await
            .expect("migration must be idempotent");
        drop(replay);

        let task_counter: i64 = sqlx::query_scalar("SELECT next_event_seq FROM tasks WHERE id=$1")
            .bind(task_id)
            .fetch_one(&pool)
            .await
            .unwrap();
        let run_counter: i64 =
            sqlx::query_scalar("SELECT next_event_seq FROM agent_runs WHERE id=$1")
                .bind(run_id)
                .fetch_one(&pool)
                .await
                .unwrap();
        assert_eq!(task_counter, 7, "task history must not be renumbered");
        assert_eq!(run_counter, 11, "run history must not be renumbered");

        let columns: Vec<(String, String, String, String, Option<String>)> = sqlx::query_as(
            r#"SELECT table_name,column_name,data_type,is_nullable,column_default
               FROM information_schema.columns
               WHERE table_schema='public'
                 AND (table_name,column_name) IN (
                     ('tasks','next_event_seq'),
                     ('agent_runs','next_event_seq')
                 )
               ORDER BY table_name"#,
        )
        .fetch_all(&pool)
        .await
        .unwrap();
        assert_eq!(
            columns,
            vec![
                (
                    "agent_runs".to_string(),
                    "next_event_seq".to_string(),
                    "bigint".to_string(),
                    "NO".to_string(),
                    Some("0".to_string()),
                ),
                (
                    "tasks".to_string(),
                    "next_event_seq".to_string(),
                    "bigint".to_string(),
                    "NO".to_string(),
                    Some("0".to_string()),
                ),
            ]
        );
        let constraints: Vec<(String, String)> = sqlx::query_as(
            r#"SELECT conname,pg_get_constraintdef(oid)
               FROM pg_constraint
               WHERE conrelid IN ('tasks'::regclass,'agent_runs'::regclass)
                 AND conname IN ('tasks_next_event_seq_nonnegative_chk',
                                 'agent_runs_next_event_seq_nonnegative_chk')
               ORDER BY conname"#,
        )
        .fetch_all(&pool)
        .await
        .unwrap();
        assert_eq!(
            constraints,
            vec![
                (
                    "agent_runs_next_event_seq_nonnegative_chk".to_string(),
                    "CHECK ((next_event_seq >= 0))".to_string(),
                ),
                (
                    "tasks_next_event_seq_nonnegative_chk".to_string(),
                    "CHECK ((next_event_seq >= 0))".to_string(),
                ),
            ]
        );

        let triggers: Vec<(String, i16, String, String)> = sqlx::query_as(
            r#"SELECT trigger_definition.tgname,
                      trigger_definition.tgtype,
                      function_definition.proname,
                      function_definition.prosrc
               FROM pg_trigger AS trigger_definition
               JOIN pg_proc AS function_definition
                 ON function_definition.oid = trigger_definition.tgfoid
               WHERE NOT trigger_definition.tgisinternal
                 AND trigger_definition.tgname IN (
                     'task_events_sync_parent_sequence_trg',
                     'run_execution_events_sync_parent_sequence_trg'
                 )
               ORDER BY trigger_definition.tgname"#,
        )
        .fetch_all(&pool)
        .await
        .unwrap();
        assert_eq!(triggers.len(), 2, "both compatibility triggers must exist");
        assert_eq!(
            triggers[0].0,
            "run_execution_events_sync_parent_sequence_trg"
        );
        assert_eq!(
            triggers[0].1, 5,
            "run trigger must be AFTER INSERT FOR EACH ROW"
        );
        assert_eq!(triggers[0].2, "sync_run_event_parent_sequence");
        assert!(triggers[0].3.contains("UPDATE public.agent_runs"));
        assert!(triggers[0].3.contains("GREATEST"));
        assert_eq!(triggers[1].0, "task_events_sync_parent_sequence_trg");
        assert_eq!(
            triggers[1].1, 5,
            "task trigger must be AFTER INSERT FOR EACH ROW"
        );
        assert_eq!(triggers[1].2, "sync_task_event_parent_sequence");
        assert!(triggers[1].3.contains("UPDATE public.tasks"));
        assert!(triggers[1].3.contains("GREATEST"));
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn parent_event_sequence_migration_rejects_same_named_wrong_constraints(pool: PgPool) {
        restore_pre_retention_agent_runs_table(&pool).await;
        sqlx::raw_sql(
            r#"ALTER TABLE tasks
                   DROP CONSTRAINT IF EXISTS tasks_next_event_seq_nonnegative_chk;
               ALTER TABLE agent_runs
                   DROP CONSTRAINT IF EXISTS agent_runs_next_event_seq_nonnegative_chk;
               ALTER TABLE tasks
                   ADD CONSTRAINT tasks_next_event_seq_nonnegative_chk CHECK (true);
               ALTER TABLE agent_runs
                   ADD CONSTRAINT agent_runs_next_event_seq_nonnegative_chk CHECK (true);"#,
        )
        .execute(&pool)
        .await
        .expect("seed drifted same-named constraints");

        let result = sqlx::raw_sql(&parent_sequence_migration())
            .execute(&pool)
            .await;
        assert!(
            result.is_err(),
            "same-named wrong constraints must not be certified"
        );
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn parent_event_sequence_migration_rejects_same_named_wrong_compatibility_triggers(
        pool: PgPool,
    ) {
        restore_pre_retention_agent_runs_table(&pool).await;
        sqlx::raw_sql(
            r#"DROP TRIGGER IF EXISTS task_events_sync_parent_sequence_trg ON task_events;
               DROP TRIGGER IF EXISTS run_execution_events_sync_parent_sequence_trg
                   ON run_execution_events;
               DROP FUNCTION IF EXISTS public.sync_task_event_parent_sequence();
               DROP FUNCTION IF EXISTS public.sync_run_event_parent_sequence();

               CREATE FUNCTION public.sync_task_event_parent_sequence()
               RETURNS trigger LANGUAGE plpgsql AS $$
               BEGIN
                   RETURN NEW;
               END
               $$;
               CREATE FUNCTION public.sync_run_event_parent_sequence()
               RETURNS trigger LANGUAGE plpgsql AS $$
               BEGIN
                   RETURN NEW;
               END
               $$;
               CREATE TRIGGER task_events_sync_parent_sequence_trg
                   BEFORE INSERT ON task_events
                   FOR EACH ROW EXECUTE FUNCTION public.sync_task_event_parent_sequence();
               CREATE TRIGGER run_execution_events_sync_parent_sequence_trg
                   BEFORE INSERT ON run_execution_events
                   FOR EACH ROW EXECUTE FUNCTION public.sync_run_event_parent_sequence();"#,
        )
        .execute(&pool)
        .await
        .expect("seed drifted same-named trigger mechanism");

        let result = sqlx::raw_sql(&parent_sequence_migration())
            .execute(&pool)
            .await;
        assert!(
            result.is_err(),
            "same-named wrong trigger functions/triggers must not be certified"
        );
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn old_task_event_writer_advances_parent_before_new_append(pool: PgPool) {
        let (company_id, task_id) = seed_task(&pool, "task-seq-old-writer").await;

        let old_writer_seq: i64 = sqlx::query_scalar(
            r#"INSERT INTO task_events(task_id,company_id,event_type,actor,payload,seq)
               SELECT $1,$2,'legacy_writer','old-binary','{}'::jsonb,
                      COALESCE(MAX(seq),0)+1
               FROM task_events
               WHERE task_id=$1
               RETURNING seq"#,
        )
        .bind(task_id)
        .bind(company_id)
        .fetch_one(&pool)
        .await
        .expect("old writer inserts directly from child maximum");
        assert_eq!(old_writer_seq, 1);
        let counter_after_old_write: i64 =
            sqlx::query_scalar("SELECT next_event_seq FROM tasks WHERE id=$1")
                .bind(task_id)
                .fetch_one(&pool)
                .await
                .unwrap();
        assert_eq!(
            counter_after_old_write, old_writer_seq,
            "compatibility trigger must advance the stable parent"
        );

        let new_writer = append(
            &pool,
            task_id,
            company_id,
            "new_writer",
            "new-binary",
            json!({}),
        )
        .await
        .expect("new writer must not wedge after an old writer");
        assert_eq!(new_writer.seq, 2);
        let sequences: Vec<i64> =
            sqlx::query_scalar("SELECT seq FROM task_events WHERE task_id=$1 ORDER BY seq")
                .bind(task_id)
                .fetch_all(&pool)
                .await
                .unwrap();
        assert_eq!(sequences, vec![1, 2]);
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn mixed_version_task_writers_use_parent_first_order_and_retry_unique_race(pool: PgPool) {
        let (company_id, task_id) = seed_task(&pool, "task-seq-mixed-lock-order").await;
        let trigger_type: i16 = sqlx::query_scalar(
            r#"SELECT tgtype FROM pg_trigger
               WHERE tgrelid='task_events'::regclass
                 AND tgname='task_events_sync_parent_sequence_trg'
                 AND NOT tgisinternal"#,
        )
        .fetch_one(&pool)
        .await
        .expect("load task compatibility trigger type");
        assert_eq!(
            trigger_type, 7,
            "task compatibility trigger must be BEFORE INSERT"
        );

        let mut new_writer = pool.begin().await.expect("begin new task writer");
        let reserved = next_seq_for_company_tx(&mut new_writer, task_id, company_id)
            .await
            .expect("reserve task parent sequence");
        assert_eq!(reserved, 1);

        let legacy_pool = pool.clone();
        let legacy_attempt = tokio::spawn(async move {
            sqlx::query_scalar::<_, i64>(
                r#"INSERT INTO task_events(task_id,company_id,event_type,actor,payload,seq)
                   SELECT $1,$2,'legacy_racing_writer','old-binary','{}'::jsonb,
                          COALESCE(MAX(seq),0)+1
                   FROM task_events
                   WHERE task_id=$1
                   RETURNING seq"#,
            )
            .bind(task_id)
            .bind(company_id)
            .fetch_one(&legacy_pool)
            .await
        });
        let wait_deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(2);
        loop {
            let waiter_count: i64 = sqlx::query_scalar(
                r#"SELECT count(*) FROM pg_stat_activity
                   WHERE datname=current_database()
                     AND wait_event_type='Lock'
                     AND query LIKE '%legacy_racing_writer%'"#,
            )
            .fetch_one(&pool)
            .await
            .expect("inspect legacy task writer lock wait");
            if waiter_count > 0 {
                break;
            }
            assert!(
                tokio::time::Instant::now() < wait_deadline,
                "legacy task writer must wait on the parent before child insert"
            );
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }

        sqlx::query(
            r#"INSERT INTO task_events(task_id,company_id,event_type,actor,payload,seq)
               VALUES($1,$2,'new_writer','new-binary','{}'::jsonb,$3)"#,
        )
        .bind(task_id)
        .bind(company_id)
        .bind(reserved)
        .execute(&mut *new_writer)
        .await
        .expect("new task writer inserts reserved child");
        new_writer.commit().await.expect("commit new task writer");

        let legacy_error = legacy_attempt
            .await
            .expect("legacy task writer must not panic")
            .expect_err("stale legacy sequence retries instead of deadlocking");
        let legacy_code = match legacy_error {
            sqlx::Error::Database(error) => error.code().map(|code| code.into_owned()),
            other => panic!("expected task uniqueness error, got {other}"),
        };
        assert_eq!(legacy_code.as_deref(), Some("23505"));

        let retried_seq: i64 = sqlx::query_scalar(
            r#"INSERT INTO task_events(task_id,company_id,event_type,actor,payload,seq)
               SELECT $1,$2,'legacy_retry','old-binary','{}'::jsonb,
                      COALESCE(MAX(seq),0)+1
               FROM task_events
               WHERE task_id=$1
               RETURNING seq"#,
        )
        .bind(task_id)
        .bind(company_id)
        .fetch_one(&pool)
        .await
        .expect("legacy task retry commits after parent-first race");
        assert_eq!(retried_seq, 2);
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn concurrent_task_event_sequence_is_unique_and_gap_free(pool: PgPool) {
        const WRITERS: usize = 24;
        let (company_id, task_id) = seed_task(&pool, "task-seq-concurrent").await;
        let barrier = Arc::new(Barrier::new(WRITERS));
        let mut handles = Vec::with_capacity(WRITERS);

        for writer in 0..WRITERS {
            let pool = pool.clone();
            let barrier = Arc::clone(&barrier);
            handles.push(tokio::spawn(async move {
                barrier.wait().await;
                append(
                    &pool,
                    task_id,
                    company_id,
                    "proof_event",
                    "test",
                    json!({ "writer": writer }),
                )
                .await
            }));
        }

        let mut committed = Vec::with_capacity(WRITERS);
        for handle in handles {
            committed.push(handle.await.expect("writer task must not panic"));
        }
        let failures: Vec<String> = committed
            .iter()
            .filter_map(|result| result.as_ref().err().map(ToString::to_string))
            .collect();
        assert!(
            failures.is_empty(),
            "every concurrent append must commit: {failures:?}"
        );

        let sequences: Vec<i64> =
            sqlx::query_scalar("SELECT seq FROM task_events WHERE task_id=$1 ORDER BY seq ASC")
                .bind(task_id)
                .fetch_all(&pool)
                .await
                .expect("load committed task sequences");
        assert_eq!(
            sequences,
            (1..=WRITERS as i64).collect::<Vec<_>>(),
            "committed task events must be unique, monotonic, and gap-free"
        );
        let parent_counter: i64 =
            sqlx::query_scalar("SELECT next_event_seq FROM tasks WHERE id=$1 AND company_id=$2")
                .bind(task_id)
                .bind(company_id)
                .fetch_one(&pool)
                .await
                .expect("task parent counter must exist");
        assert_eq!(parent_counter, WRITERS as i64);
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn task_event_sequence_rejects_wrong_tenant_without_consuming_sequence(pool: PgPool) {
        let (company_id, task_id) = seed_task(&pool, "task-seq-owner").await;
        let other_company_id: Uuid = sqlx::query_scalar(
            "INSERT INTO companies(slug,display_name) VALUES('task-seq-other','Other') RETURNING id",
        )
        .fetch_one(&pool)
        .await
        .expect("seed other company");

        let result = append(
            &pool,
            task_id,
            other_company_id,
            "proof_event",
            "test",
            json!({}),
        )
        .await;
        assert!(
            result.is_err(),
            "wrong-tenant append must propagate an error"
        );

        let owner_event_count: i64 =
            sqlx::query_scalar("SELECT count(*) FROM task_events WHERE task_id=$1")
                .bind(task_id)
                .fetch_one(&pool)
                .await
                .unwrap();
        let parent_counter: i64 =
            sqlx::query_scalar("SELECT next_event_seq FROM tasks WHERE id=$1 AND company_id=$2")
                .bind(task_id)
                .bind(company_id)
                .fetch_one(&pool)
                .await
                .expect("task parent counter must exist");
        assert_eq!(owner_event_count, 0);
        assert_eq!(parent_counter, 0);
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn company_event_read_is_tenant_scoped_and_monotonically_paginated(pool: PgPool) {
        let (company_id, task_id) = seed_task(&pool, "event-read-owner").await;
        let (other_company_id, other_task_id) = seed_task(&pool, "event-read-other").await;
        for index in 1..=3 {
            append(
                &pool,
                task_id,
                company_id,
                "proof_event",
                "test",
                json!({"index": index}),
            )
            .await
            .expect("append owner event");
        }
        append(
            &pool,
            other_task_id,
            other_company_id,
            "other_event",
            "test",
            json!({}),
        )
        .await
        .expect("append other event");
        let state = ConsoleState::new(
            std::path::PathBuf::from("/tmp/hsm-company-event-read"),
            Some(pool),
        );

        let first = get_company_execution_events_handler(
            Path((company_id, task_id)),
            Query(EventsQuery {
                after_seq: None,
                limit: 2,
            }),
            State(state.clone()),
        )
        .await
        .expect("first page")
        .0;
        assert_eq!(first["events"].as_array().map(Vec::len), Some(2));
        assert_eq!(first["events"][0]["seq"], 1);
        assert_eq!(first["events"][1]["seq"], 2);
        assert_eq!(first["has_more"], true);
        assert_eq!(first["next_after_seq"], 2);

        let second = get_company_execution_events_handler(
            Path((company_id, task_id)),
            Query(EventsQuery {
                after_seq: first["next_after_seq"].as_i64(),
                limit: 2,
            }),
            State(state.clone()),
        )
        .await
        .expect("second page")
        .0;
        assert_eq!(second["events"].as_array().map(Vec::len), Some(1));
        assert_eq!(second["events"][0]["seq"], 3);
        assert_eq!(second["has_more"], false);
        assert!(second["next_after_seq"].is_null());

        let cross_tenant = get_company_execution_events_handler(
            Path((other_company_id, task_id)),
            Query(EventsQuery {
                after_seq: None,
                limit: 10,
            }),
            State(state),
        )
        .await
        .expect_err("foreign task must not be readable through another company");
        assert_eq!(cross_tenant.0, StatusCode::NOT_FOUND);
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn append_tx_failure_rolls_back_the_callers_primary_mutation(pool: PgPool) {
        let (company_id, task_id) = seed_task(&pool, "append-tx-rollback").await;
        sqlx::raw_sql(
            r#"CREATE FUNCTION fail_append_tx_receipt() RETURNS trigger LANGUAGE plpgsql AS $$
               BEGIN
                   RAISE EXCEPTION 'forced append_tx receipt failure';
               END
               $$;
               CREATE TRIGGER fail_append_tx_receipt
                   BEFORE INSERT ON task_events
                   FOR EACH ROW EXECUTE FUNCTION fail_append_tx_receipt();"#,
        )
        .execute(&pool)
        .await
        .expect("install failing task-event trigger");

        let mut tx = pool.begin().await.expect("begin caller transaction");
        let updated =
            sqlx::query("UPDATE tasks SET title='must roll back' WHERE id=$1 AND company_id=$2")
                .bind(task_id)
                .bind(company_id)
                .execute(&mut *tx)
                .await
                .expect("mutate task in caller transaction");
        assert_eq!(updated.rows_affected(), 1);

        let result = append_tx(
            &mut tx,
            task_id,
            company_id,
            "proof_event",
            "test",
            json!({}),
        )
        .await;
        assert!(result.is_err(), "receipt failure must reach the caller");
        tx.rollback().await.expect("rollback aborted transaction");

        let (title, next_event_seq): (String, i64) =
            sqlx::query_as("SELECT title,next_event_seq FROM tasks WHERE id=$1 AND company_id=$2")
                .bind(task_id)
                .bind(company_id)
                .fetch_one(&pool)
                .await
                .expect("load rolled-back task");
        assert_eq!(title, "Event task");
        assert_eq!(next_event_seq, 0);
        let receipts: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM task_events WHERE task_id=$1 AND company_id=$2",
        )
        .bind(task_id)
        .bind(company_id)
        .fetch_one(&pool)
        .await
        .expect("count receipts");
        assert_eq!(receipts, 0);
    }
}
