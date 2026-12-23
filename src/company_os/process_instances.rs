//! Durable process instances for long-running, multi-day company work.
//!
//! A process definition is an immutable, versioned list of steps. Starting a
//! definition for a subject (an obligation `external_ref`, a month to close, a
//! candidate) records one `company_process_instances` row: which step it is
//! at, who owns it, which task carries the current step and when that step is
//! due. The row is a replay cache of `company_process_instance_events`
//! (migration 20261001090000), so every transition is history, not an
//! overwrite.
//!
//! Instances advance on the automation tick, not on whichever live run happens
//! to call a route. [`advance_due_instances`] claims each instance that needs
//! work with `FOR UPDATE SKIP LOCKED` (two hosts never advance one instance
//! twice) and, in that one transaction:
//!
//! * creates the current step's task when the step has none, owned by the step
//!   owner (an agent name, or `dri:<domain>` resolved through
//!   `dri_assignments`; an unresolved DRI leaves the task for a person). The
//!   canonical auto-dispatcher then runs agent-owned tasks like any other;
//! * advances to the next step, or completes the instance, when the step task
//!   is done; fails the instance when the step task was cancelled or removed;
//! * marks the instance `waiting` while the step task awaits a person, and
//!   `running` again once it does not;
//! * raises one `process_step_overdue` alert per step once its due time passes
//!   with the task still open.
//!
//! Every transition writes a `governance_events` receipt in the same
//! transaction.
//!
//! Routes (mutations take the canonical `SCOPE_TASKS` authority lock and
//! revalidate admission in their own transaction):
//!
//! * `POST /api/company/companies/:company_id/process-definitions`
//! * `POST /api/company/companies/:company_id/process-instances`
//! * `POST /api/company/companies/:company_id/process-instances/:instance_id/cancel`
//! * `GET  /api/company/companies/:company_id/process-instances?state=&definition_key=`
//! * `GET  /api/company/companies/:company_id/process-instances/:instance_id`

use std::collections::HashMap;

use axum::{
    extract::{Extension, Path, Query, State},
    http::{HeaderMap, StatusCode},
    routing::{get, post},
    Json, Router,
};
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sqlx::{postgres::PgRow, types::Json as SqlxJson, PgPool, Postgres, Row, Transaction};
use uuid::Uuid;

use super::work_package_governance::{redact_secret_text, SCOPE_TASKS};
use crate::console::ConsoleState;

type ApiError = (StatusCode, Json<Value>);

const DEFINITION_SCHEMA: &str = "hsm.company_os.process_definition.v1";
const INSTANCE_SCHEMA: &str = "hsm.company_os.process_instance.v1";
const STEP_RECEIPT_SCHEMA: &str = "hsm.company_os.process_step.v1";
const OVERDUE_SCHEMA: &str = "hsm.company_os.process_step_overdue.v1";
/// Actor recorded on transitions made by the automation tick.
pub(crate) const PROCESS_RUNTIME_ACTOR: &str = "system:process_runtime";
const MAX_STEPS: usize = 50;
const MAX_KEY_CHARS: usize = 48;
const MAX_DUE_AFTER_HOURS: i64 = 8_760;
const MAX_SUBJECT_REF_CHARS: usize = 512;
const MAX_OWNER_CHARS: usize = 256;
const MAX_STEP_OWNER_CHARS: usize = 128;
const MAX_REASON_CHARS: usize = 1_024;
/// Instances one company may advance per tick; the rest wait for the next.
const MAX_INSTANCES_PER_COMPANY_TICK: usize = 25;
const DEFAULT_LIST_LIMIT: i64 = 50;
const MAX_LIST_LIMIT: i64 = 200;
const INSTANCE_STATES: [&str; 5] = ["running", "waiting", "completed", "cancelled", "failed"];

/// One step of a process definition. Stored verbatim (all seven fields) in
/// `company_process_definitions.steps`; the database re-validates the shape.
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct ProcessStep {
    pub key: String,
    pub title: String,
    pub task_title: String,
    #[serde(default)]
    pub task_specification: String,
    /// An agent name, or `dri:<domain>` resolved through `dri_assignments`.
    pub owner: String,
    pub due_after_hours: i64,
    #[serde(default)]
    pub requires_human: bool,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct DefinitionBody {
    key: String,
    title: String,
    steps: Vec<ProcessStep>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct StartBody {
    definition_key: String,
    subject_ref: String,
    owner: String,
}

#[derive(Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
struct CancelBody {
    #[serde(default)]
    reason: Option<String>,
}

#[derive(Debug, Default, Deserialize)]
struct ListQuery {
    #[serde(default)]
    state: Option<String>,
    #[serde(default)]
    definition_key: Option<String>,
    #[serde(default)]
    limit: Option<i64>,
}

fn error(status: StatusCode, code: &str, message: impl Into<String>) -> ApiError {
    (
        status,
        Json(json!({ "error": code, "message": message.into() })),
    )
}

fn db_error(code: &'static str) -> impl Fn(sqlx::Error) -> ApiError {
    move |error_value| {
        error(
            StatusCode::INTERNAL_SERVER_ERROR,
            code,
            error_value.to_string(),
        )
    }
}

// ---------------------------------------------------------------------------
// Validation
// ---------------------------------------------------------------------------

/// `^[a-z0-9][a-z0-9_-]{0,47}$`, the same rule the database enforces. Both
/// keys are bounded so `process.<definition>.<step>` fits the task-type key.
fn is_valid_key(key: &str) -> bool {
    let bytes = key.as_bytes();
    !bytes.is_empty()
        && bytes.len() <= MAX_KEY_CHARS
        && (bytes[0].is_ascii_lowercase() || bytes[0].is_ascii_digit())
        && bytes
            .iter()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || *b == b'_' || *b == b'-')
}

/// `^[A-Za-z0-9][A-Za-z0-9_.-]{0,63}$`.
fn is_valid_dri_domain(domain: &str) -> bool {
    let bytes = domain.as_bytes();
    !bytes.is_empty()
        && bytes.len() <= 64
        && bytes[0].is_ascii_alphanumeric()
        && bytes
            .iter()
            .all(|b| b.is_ascii_alphanumeric() || matches!(*b, b'_' | b'.' | b'-'))
}

fn bounded_line(text: &str, max_chars: usize) -> bool {
    !text.trim().is_empty()
        && text.chars().count() <= max_chars
        && !text.chars().any(char::is_control)
}

/// Validate a definition before it reaches the database check constraint, so
/// the caller gets a specific message instead of a constraint name.
pub fn validate_definition(key: &str, title: &str, steps: &[ProcessStep]) -> Result<(), String> {
    if !is_valid_key(key) {
        return Err(
            "key must be 1-48 characters of a-z, 0-9, '_' or '-', starting with a letter or digit"
                .into(),
        );
    }
    if !bounded_line(title, 200) {
        return Err("title must be 1-200 characters without control characters".into());
    }
    if steps.is_empty() || steps.len() > MAX_STEPS {
        return Err(format!("a process needs 1-{MAX_STEPS} steps"));
    }
    let mut seen = Vec::with_capacity(steps.len());
    for (index, step) in steps.iter().enumerate() {
        let number = index + 1;
        if !is_valid_key(&step.key) {
            return Err(format!(
                "step {number}: key must be 1-48 characters of a-z, 0-9, '_' or '-'"
            ));
        }
        if seen.contains(&step.key.as_str()) {
            return Err(format!("step {number}: key '{}' is used twice", step.key));
        }
        seen.push(step.key.as_str());
        if !bounded_line(&step.title, 200) {
            return Err(format!("step {number}: title must be 1-200 characters"));
        }
        if !bounded_line(&step.task_title, 300) {
            return Err(format!(
                "step {number}: task_title must be 1-300 characters"
            ));
        }
        if step.task_specification.chars().count() > 20_000 {
            return Err(format!(
                "step {number}: task_specification exceeds 20000 characters"
            ));
        }
        if step.owner.trim() != step.owner || !bounded_line(&step.owner, MAX_STEP_OWNER_CHARS) {
            return Err(format!(
                "step {number}: owner must be an agent name or dri:<domain> without surrounding spaces"
            ));
        }
        if let Some(domain) = step.owner.strip_prefix("dri:") {
            if !is_valid_dri_domain(domain) {
                return Err(format!(
                    "step {number}: dri owner must be dri:<domain> with a 1-64 character domain"
                ));
            }
        }
        if !(1..=MAX_DUE_AFTER_HOURS).contains(&step.due_after_hours) {
            return Err(format!(
                "step {number}: due_after_hours must be between 1 and {MAX_DUE_AFTER_HOURS}"
            ));
        }
    }
    Ok(())
}

// ---------------------------------------------------------------------------
// Shared transaction helpers
// ---------------------------------------------------------------------------

/// Attribute every event appended in this transaction (the process-instance
/// stream and any task ledgers the step task touches) to `actor`.
async fn set_event_context_tx(
    tx: &mut Transaction<'_, Postgres>,
    actor: &str,
    reason: &str,
) -> Result<(), sqlx::Error> {
    sqlx::query(
        "SELECT set_config('hsm.process_instance_event_actor',$1,true), \
                set_config('hsm.event_actor',$1,true), \
                set_config('hsm.process_instance_event_reason',$2,true)",
    )
    .bind(actor)
    .bind(reason)
    .execute(&mut **tx)
    .await?;
    Ok(())
}

/// Receipt for a transition made by the automation tick. There is no admitted
/// principal on this path, so the receipt names the runtime actor.
async fn record_runtime_receipt_tx(
    tx: &mut Transaction<'_, Postgres>,
    company_id: Uuid,
    action: &str,
    instance_id: Uuid,
    severity: &str,
    payload: Value,
) -> Result<Uuid, sqlx::Error> {
    sqlx::query_scalar(
        "INSERT INTO governance_events(company_id,actor,action,subject_type,subject_id,payload,severity,origin) \
         VALUES($1,$2,$3,'process_instance',$4,$5,$6,'system') RETURNING id",
    )
    .bind(company_id)
    .bind(PROCESS_RUNTIME_ACTOR)
    .bind(action)
    .bind(instance_id.to_string())
    .bind(SqlxJson(payload))
    .bind(severity)
    .fetch_one(&mut **tx)
    .await
}

const INSTANCE_SELECT: &str = r#"
    SELECT i.id, i.definition_id, d.key AS definition_key, d.version AS definition_version,
           d.title AS definition_title, i.subject_ref, i.owner, i.state, i.current_step,
           jsonb_array_length(d.steps) AS step_count,
           d.steps -> (i.current_step - 1) AS current_step_definition,
           i.current_task_id, i.next_due_at, i.overdue_alerted_step, i.status_reason,
           i.started_by, i.created_at, i.updated_at, i.completed_at,
           (i.state IN ('running','waiting') AND i.next_due_at IS NOT NULL
               AND i.next_due_at <= clock_timestamp()) AS overdue
      FROM company_process_instances i
      JOIN company_process_definitions d
        ON d.company_id = i.company_id AND d.id = i.definition_id
"#;

fn instance_json(row: &PgRow) -> Result<Value, sqlx::Error> {
    let current_step: i32 = row.try_get("current_step")?;
    let current_step_definition: Option<SqlxJson<Value>> =
        row.try_get("current_step_definition")?;
    Ok(json!({
        "schema": INSTANCE_SCHEMA,
        "id": row.try_get::<Uuid, _>("id")?,
        "definition_id": row.try_get::<Uuid, _>("definition_id")?,
        "definition_key": row.try_get::<String, _>("definition_key")?,
        "definition_version": row.try_get::<i32, _>("definition_version")?,
        "definition_title": row.try_get::<String, _>("definition_title")?,
        "subject_ref": row.try_get::<String, _>("subject_ref")?,
        "owner": row.try_get::<String, _>("owner")?,
        "state": row.try_get::<String, _>("state")?,
        "current_step": current_step,
        "step_count": row.try_get::<i32, _>("step_count")?,
        "current_step_key": current_step_definition
            .as_ref()
            .and_then(|step| step.0.get("key").cloned()),
        "current_step_title": current_step_definition
            .as_ref()
            .and_then(|step| step.0.get("title").cloned()),
        "current_task_id": row.try_get::<Option<Uuid>, _>("current_task_id")?,
        "next_due_at": row.try_get::<Option<DateTime<Utc>>, _>("next_due_at")?,
        "overdue": row.try_get::<bool, _>("overdue")?,
        "overdue_alerted_step": row.try_get::<Option<i32>, _>("overdue_alerted_step")?,
        "status_reason": row.try_get::<Option<String>, _>("status_reason")?,
        "started_by": row.try_get::<String, _>("started_by")?,
        "created_at": row.try_get::<DateTime<Utc>, _>("created_at")?,
        "updated_at": row.try_get::<DateTime<Utc>, _>("updated_at")?,
        "completed_at": row.try_get::<Option<DateTime<Utc>>, _>("completed_at")?,
    }))
}

async fn load_instance_tx(
    tx: &mut Transaction<'_, Postgres>,
    company_id: Uuid,
    instance_id: Uuid,
) -> Result<Option<Value>, sqlx::Error> {
    let sql = format!("{INSTANCE_SELECT} WHERE i.company_id=$1 AND i.id=$2");
    let row = sqlx::query(&sql)
        .bind(company_id)
        .bind(instance_id)
        .fetch_optional(&mut **tx)
        .await?;
    row.as_ref().map(instance_json).transpose()
}

// ---------------------------------------------------------------------------
// Definitions
// ---------------------------------------------------------------------------

/// Record a new version of a process definition. Definitions are immutable;
/// the same key gets the next version number.
pub(crate) async fn create_definition_tx(
    tx: &mut Transaction<'_, Postgres>,
    company_id: Uuid,
    actor: &str,
    key: &str,
    title: &str,
    steps: &[ProcessStep],
    governance: &Value,
) -> Result<Value, ApiError> {
    let title = title.trim();
    validate_definition(key, title, steps).map_err(|message| {
        error(
            StatusCode::BAD_REQUEST,
            "process_definition_invalid",
            message,
        )
    })?;
    sqlx::query("SELECT pg_advisory_xact_lock(hashtextextended($1,0))")
        .bind(format!("process-definition:{company_id}:{key}"))
        .execute(&mut **tx)
        .await
        .map_err(db_error("process_definition_lock_failed"))?;
    let version: i32 = sqlx::query_scalar(
        "SELECT COALESCE(MAX(version),0)+1 FROM company_process_definitions WHERE company_id=$1 AND key=$2",
    )
    .bind(company_id)
    .bind(key)
    .fetch_one(&mut **tx)
    .await
    .map_err(db_error("process_definition_version_failed"))?;
    let steps_json = serde_json::to_value(steps).map_err(|encode| {
        error(
            StatusCode::INTERNAL_SERVER_ERROR,
            "process_definition_encode_failed",
            encode.to_string(),
        )
    })?;
    let (definition_id, created_at): (Uuid, DateTime<Utc>) = sqlx::query_as(
        r#"INSERT INTO company_process_definitions(company_id,key,title,version,steps,created_by)
           VALUES($1,$2,$3,$4,$5,$6)
           RETURNING id, created_at"#,
    )
    .bind(company_id)
    .bind(key)
    .bind(title)
    .bind(version)
    .bind(SqlxJson(steps_json.clone()))
    .bind(actor)
    .fetch_one(&mut **tx)
    .await
    .map_err(db_error("process_definition_insert_failed"))?;
    let receipt_id = super::tool_catalog::record_governed_receipt_returning_id_tx(
        tx,
        company_id,
        actor,
        "process_definition_created",
        "process_definition",
        &definition_id.to_string(),
        json!({
            "schema": DEFINITION_SCHEMA,
            "definition_id": definition_id,
            "key": key,
            "version": version,
            "title": title,
            "step_count": steps.len(),
            "step_keys": steps.iter().map(|step| step.key.as_str()).collect::<Vec<_>>(),
        }),
        governance,
    )
    .await?;
    Ok(json!({
        "schema": DEFINITION_SCHEMA,
        "id": definition_id,
        "key": key,
        "version": version,
        "title": title,
        "steps": steps_json,
        "created_by": actor,
        "created_at": created_at,
        "receipt_event_id": receipt_id,
    }))
}

// ---------------------------------------------------------------------------
// Instances: start and cancel
// ---------------------------------------------------------------------------

/// Start the latest version of `definition_key` for `subject_ref`. The step-1
/// task is created by the next automation tick, on the same path as every
/// later step. A second live instance of the same key for the same subject is
/// refused.
pub(crate) async fn start_instance_tx(
    tx: &mut Transaction<'_, Postgres>,
    company_id: Uuid,
    actor: &str,
    definition_key: &str,
    subject_ref: &str,
    owner: &str,
    governance: &Value,
) -> Result<Value, ApiError> {
    let definition_key = definition_key.trim();
    let subject_ref = subject_ref.trim();
    let owner = owner.trim();
    if !is_valid_key(definition_key) {
        return Err(error(
            StatusCode::BAD_REQUEST,
            "process_definition_key_invalid",
            "definition_key must be a process definition key",
        ));
    }
    if !bounded_line(subject_ref, MAX_SUBJECT_REF_CHARS) {
        return Err(error(
            StatusCode::BAD_REQUEST,
            "process_subject_ref_invalid",
            "subject_ref must be 1-512 characters without control characters",
        ));
    }
    if !bounded_line(owner, MAX_OWNER_CHARS) {
        return Err(error(
            StatusCode::BAD_REQUEST,
            "process_owner_invalid",
            "owner must be 1-256 characters without control characters",
        ));
    }
    let definition: Option<(Uuid, i32)> = sqlx::query_as(
        r#"SELECT id, version FROM company_process_definitions
           WHERE company_id=$1 AND key=$2
           ORDER BY version DESC
           LIMIT 1"#,
    )
    .bind(company_id)
    .bind(definition_key)
    .fetch_optional(&mut **tx)
    .await
    .map_err(db_error("process_definition_lookup_failed"))?;
    let Some((definition_id, definition_version)) = definition else {
        return Err(error(
            StatusCode::NOT_FOUND,
            "process_definition_not_found",
            format!("no process definition '{definition_key}'"),
        ));
    };
    sqlx::query("SELECT pg_advisory_xact_lock(hashtextextended($1,0))")
        .bind(format!(
            "process-instance-subject:{company_id}:{definition_key}:{subject_ref}"
        ))
        .execute(&mut **tx)
        .await
        .map_err(db_error("process_instance_lock_failed"))?;
    let live: Option<Uuid> = sqlx::query_scalar(
        r#"SELECT i.id
             FROM company_process_instances i
             JOIN company_process_definitions d
               ON d.company_id = i.company_id AND d.id = i.definition_id
            WHERE i.company_id=$1 AND d.key=$2 AND i.subject_ref=$3
              AND i.state IN ('running','waiting')
            LIMIT 1"#,
    )
    .bind(company_id)
    .bind(definition_key)
    .bind(subject_ref)
    .fetch_optional(&mut **tx)
    .await
    .map_err(db_error("process_instance_lookup_failed"))?;
    if let Some(existing) = live {
        return Err((
            StatusCode::CONFLICT,
            Json(json!({
                "error": "process_instance_already_active",
                "message": "this process is already running for this subject",
                "instance_id": existing,
            })),
        ));
    }
    set_event_context_tx(tx, actor, "process_instance_started")
        .await
        .map_err(db_error("process_event_context_failed"))?;
    let instance_id: Uuid = sqlx::query_scalar(
        r#"INSERT INTO company_process_instances(company_id,definition_id,subject_ref,owner,started_by)
           VALUES($1,$2,$3,$4,$5)
           RETURNING id"#,
    )
    .bind(company_id)
    .bind(definition_id)
    .bind(subject_ref)
    .bind(owner)
    .bind(actor)
    .fetch_one(&mut **tx)
    .await
    .map_err(db_error("process_instance_insert_failed"))?;
    let receipt_id = super::tool_catalog::record_governed_receipt_returning_id_tx(
        tx,
        company_id,
        actor,
        "process_instance_started",
        "process_instance",
        &instance_id.to_string(),
        json!({
            "schema": INSTANCE_SCHEMA,
            "instance_id": instance_id,
            "definition_id": definition_id,
            "definition_key": definition_key,
            "definition_version": definition_version,
            "subject_ref": subject_ref,
            "owner": owner,
        }),
        governance,
    )
    .await?;
    let mut instance = load_instance_tx(tx, company_id, instance_id)
        .await
        .map_err(db_error("process_instance_load_failed"))?
        .unwrap_or_else(|| json!({ "id": instance_id }));
    instance["receipt_event_id"] = json!(receipt_id);
    Ok(instance)
}

/// Cancel a live instance. Its open step task (not yet picked up by a run) is
/// cancelled with it; a task already in progress is left to its run, and the
/// tick never creates another task for a cancelled instance.
pub(crate) async fn cancel_instance_tx(
    tx: &mut Transaction<'_, Postgres>,
    company_id: Uuid,
    actor: &str,
    instance_id: Uuid,
    reason: Option<&str>,
    governance: &Value,
) -> Result<Value, ApiError> {
    let reason = reason.map(str::trim).filter(|text| !text.is_empty());
    if reason.is_some_and(|text| !bounded_line(text, MAX_REASON_CHARS)) {
        return Err(error(
            StatusCode::BAD_REQUEST,
            "process_cancel_reason_invalid",
            "reason must be at most 1024 characters without control characters",
        ));
    }
    let row: Option<(String, i32, Option<Uuid>)> = sqlx::query_as(
        r#"SELECT state, current_step, current_task_id
             FROM company_process_instances
            WHERE company_id=$1 AND id=$2
            FOR UPDATE"#,
    )
    .bind(company_id)
    .bind(instance_id)
    .fetch_optional(&mut **tx)
    .await
    .map_err(db_error("process_instance_lookup_failed"))?;
    let Some((state, current_step, current_task_id)) = row else {
        return Err(error(
            StatusCode::NOT_FOUND,
            "process_instance_not_found",
            "no such process instance",
        ));
    };
    if !matches!(state.as_str(), "running" | "waiting") {
        return Err(error(
            StatusCode::CONFLICT,
            "process_instance_not_live",
            format!("process instance is already {state}"),
        ));
    }
    set_event_context_tx(tx, actor, "process_instance_cancelled")
        .await
        .map_err(db_error("process_event_context_failed"))?;
    sqlx::query(
        r#"UPDATE company_process_instances
              SET state='cancelled', completed_at=clock_timestamp(), next_due_at=NULL,
                  status_reason=$3
            WHERE company_id=$1 AND id=$2"#,
    )
    .bind(company_id)
    .bind(instance_id)
    .bind(reason.unwrap_or("cancelled"))
    .execute(&mut **tx)
    .await
    .map_err(db_error("process_instance_cancel_failed"))?;
    let mut task_cancelled = false;
    if let Some(task_id) = current_task_id {
        task_cancelled = super::task_state::apply_change_tx(
            tx,
            task_id,
            company_id,
            super::task_state::TaskChange::CancelUnclaimedStep(instance_id),
            actor,
            "process_instance_cancelled",
        )
        .await
        .map_err(sqlx::Error::from)
        .map_err(db_error("process_step_task_cancel_failed"))?
        .is_some();
    }
    let receipt_id = super::tool_catalog::record_governed_receipt_returning_id_tx(
        tx,
        company_id,
        actor,
        "process_instance_cancelled",
        "process_instance",
        &instance_id.to_string(),
        json!({
            "schema": INSTANCE_SCHEMA,
            "instance_id": instance_id,
            "previous_state": state,
            "current_step": current_step,
            "current_task_id": current_task_id,
            "task_cancelled": task_cancelled,
            "reason": reason,
        }),
        governance,
    )
    .await?;
    let mut instance = load_instance_tx(tx, company_id, instance_id)
        .await
        .map_err(db_error("process_instance_load_failed"))?
        .unwrap_or_else(|| json!({ "id": instance_id }));
    instance["task_cancelled"] = json!(task_cancelled);
    instance["receipt_event_id"] = json!(receipt_id);
    Ok(instance)
}

// ---------------------------------------------------------------------------
// Automation tick
// ---------------------------------------------------------------------------

/// Advance every process instance that needs work, across all companies.
/// Returns the number of transitions recorded (each has a receipt). Per-company
/// and per-instance failures are logged and retried on the next tick; only a
/// failure to list companies is returned.
pub async fn advance_due_instances(pool: &PgPool) -> Result<usize, sqlx::Error> {
    let companies: Vec<Uuid> = sqlx::query_scalar("SELECT id FROM companies ORDER BY id")
        .fetch_all(pool)
        .await?;
    let mut transitions = 0;
    for company_id in companies {
        transitions += advance_company_instances(pool, company_id).await;
    }
    Ok(transitions)
}

async fn advance_company_instances(pool: &PgPool, company_id: Uuid) -> usize {
    let mut visited: Vec<Uuid> = Vec::new();
    let mut transitions = 0;
    while visited.len() < MAX_INSTANCES_PER_COMPANY_TICK {
        let mut tx =
            match company_os_core::database::begin_tenant_transaction(pool, company_id).await {
                Ok(tx) => tx,
                Err(error_value) => {
                    tracing::warn!(
                        target: "hsm.process_instances",
                        %company_id,
                        "process tick could not open a tenant transaction: {error_value}"
                    );
                    return transitions;
                }
            };
        let claimed = match claim_next_due_instance_tx(&mut tx, company_id, &visited).await {
            Ok(Some(instance_id)) => instance_id,
            Ok(None) => {
                let _ = tx.rollback().await;
                break;
            }
            Err(error_value) => {
                tracing::warn!(
                    target: "hsm.process_instances",
                    %company_id,
                    "process tick could not claim an instance: {error_value}"
                );
                let _ = tx.rollback().await;
                break;
            }
        };
        visited.push(claimed);
        match advance_instance_tx(&mut tx, company_id, claimed).await {
            Ok(changed) => match tx.commit().await {
                Ok(()) => transitions += changed,
                Err(error_value) => tracing::warn!(
                    target: "hsm.process_instances",
                    %company_id,
                    instance_id = %claimed,
                    "process transition commit failed: {error_value}"
                ),
            },
            Err(error_value) => {
                tracing::warn!(
                    target: "hsm.process_instances",
                    %company_id,
                    instance_id = %claimed,
                    "process transition failed: {error_value}"
                );
                let _ = tx.rollback().await;
            }
        }
    }
    transitions
}

/// Lock the next live instance of `company_id` that needs work: no step task
/// yet, a step task that finished, vanished or changed between needing a
/// person and not, or a due time that passed without an alert for this step.
/// `SKIP LOCKED` means a concurrent tick on another host passes over it.
async fn claim_next_due_instance_tx(
    tx: &mut Transaction<'_, Postgres>,
    company_id: Uuid,
    exclude: &[Uuid],
) -> Result<Option<Uuid>, sqlx::Error> {
    sqlx::query_scalar(
        r#"SELECT i.id
             FROM company_process_instances i
            WHERE i.company_id = $1
              AND i.state IN ('running','waiting')
              AND NOT (i.id = ANY($2))
              AND (
                    i.current_task_id IS NULL
                 OR NOT EXISTS (
                        SELECT 1 FROM tasks t
                         WHERE t.company_id = i.company_id AND t.id = i.current_task_id
                    )
                 OR EXISTS (
                        SELECT 1 FROM tasks t
                         WHERE t.company_id = i.company_id AND t.id = i.current_task_id
                           AND (
                                t.state IN ('done','closed','cancelled')
                             OR (i.state = 'running')
                                = (t.requires_human OR t.state = 'waiting_admin')
                           )
                    )
                 OR (
                        i.next_due_at IS NOT NULL
                    AND i.next_due_at <= clock_timestamp()
                    AND i.overdue_alerted_step IS DISTINCT FROM i.current_step
                    )
              )
            ORDER BY i.updated_at, i.id
            LIMIT 1
            FOR UPDATE OF i SKIP LOCKED"#,
    )
    .bind(company_id)
    .bind(exclude)
    .fetch_optional(&mut **tx)
    .await
}

/// Facts about the locked instance that every transition receipt carries.
struct LockedInstance {
    id: Uuid,
    state: String,
    current_step: i32,
    owner: String,
    subject_ref: String,
    definition_key: String,
    definition_version: i32,
    definition_title: String,
}

impl LockedInstance {
    fn receipt(&self, step_number: i32, step: Option<&ProcessStep>, extra: Value) -> Value {
        let mut payload = json!({
            "schema": STEP_RECEIPT_SCHEMA,
            "instance_id": self.id,
            "definition_key": self.definition_key,
            "definition_version": self.definition_version,
            "subject_ref": self.subject_ref,
            "owner": self.owner,
            "step": step_number,
            "step_key": step.map(|step| step.key.as_str()),
        });
        if let (Some(target), Value::Object(fields)) = (payload.as_object_mut(), extra) {
            target.extend(fields);
        }
        payload
    }
}

fn step_at(steps: &[ProcessStep], step_number: i32) -> Option<&ProcessStep> {
    usize::try_from(step_number - 1)
        .ok()
        .and_then(|index| steps.get(index))
}

/// Perform every transition the locked instance needs. Returns the number of
/// transitions recorded. The caller owns the transaction and commits it.
async fn advance_instance_tx(
    tx: &mut Transaction<'_, Postgres>,
    company_id: Uuid,
    instance_id: Uuid,
) -> Result<usize, sqlx::Error> {
    let row = sqlx::query(
        r#"SELECT i.state, i.current_step, i.current_task_id, i.owner, i.subject_ref,
                  i.overdue_alerted_step, i.next_due_at,
                  (i.next_due_at IS NOT NULL AND i.next_due_at <= clock_timestamp()) AS overdue,
                  d.key AS definition_key, d.version AS definition_version,
                  d.title AS definition_title, d.steps
             FROM company_process_instances i
             JOIN company_process_definitions d
               ON d.company_id = i.company_id AND d.id = i.definition_id
            WHERE i.company_id=$1 AND i.id=$2
            FOR UPDATE OF i"#,
    )
    .bind(company_id)
    .bind(instance_id)
    .fetch_optional(&mut **tx)
    .await?;
    let Some(row) = row else {
        return Ok(0);
    };
    let instance = LockedInstance {
        id: instance_id,
        state: row.try_get("state")?,
        current_step: row.try_get("current_step")?,
        owner: row.try_get("owner")?,
        subject_ref: row.try_get("subject_ref")?,
        definition_key: row.try_get("definition_key")?,
        definition_version: row.try_get("definition_version")?,
        definition_title: row.try_get("definition_title")?,
    };
    if !matches!(instance.state.as_str(), "running" | "waiting") {
        return Ok(0);
    }
    let current_task_id: Option<Uuid> = row.try_get("current_task_id")?;
    let overdue_alerted_step: Option<i32> = row.try_get("overdue_alerted_step")?;
    let next_due_at: Option<DateTime<Utc>> = row.try_get("next_due_at")?;
    let overdue: bool = row.try_get("overdue")?;
    let steps_json: SqlxJson<Value> = row.try_get("steps")?;
    set_event_context_tx(tx, PROCESS_RUNTIME_ACTOR, "process_runtime_tick").await?;

    let steps: Vec<ProcessStep> = match serde_json::from_value(steps_json.0) {
        Ok(steps) => steps,
        Err(_) => {
            fail_instance_tx(
                tx,
                company_id,
                &instance,
                None,
                "definition_steps_unreadable",
                current_task_id,
            )
            .await?;
            return Ok(1);
        }
    };
    let mut transitions = 0;
    let mut step_number = instance.current_step;

    if let Some(task_id) = current_task_id {
        let task: Option<(String, bool)> =
            sqlx::query_as("SELECT state, requires_human FROM tasks WHERE company_id=$1 AND id=$2")
                .bind(company_id)
                .bind(task_id)
                .fetch_optional(&mut **tx)
                .await?;
        let step = step_at(&steps, step_number);
        match task {
            None => {
                fail_instance_tx(
                    tx,
                    company_id,
                    &instance,
                    step,
                    "step_task_missing",
                    Some(task_id),
                )
                .await?;
                return Ok(1);
            }
            Some((task_state, _)) if task_state == "cancelled" => {
                fail_instance_tx(
                    tx,
                    company_id,
                    &instance,
                    step,
                    "step_task_cancelled",
                    Some(task_id),
                )
                .await?;
                return Ok(1);
            }
            Some((task_state, _)) if matches!(task_state.as_str(), "done" | "closed") => {
                record_runtime_receipt_tx(
                    tx,
                    company_id,
                    "process_step_completed",
                    instance.id,
                    "info",
                    instance.receipt(
                        step_number,
                        step,
                        json!({ "task_id": task_id, "task_state": task_state }),
                    ),
                )
                .await?;
                transitions += 1;
                if usize::try_from(step_number).map_or(true, |number| number >= steps.len()) {
                    sqlx::query(
                        r#"UPDATE company_process_instances
                              SET state='completed', completed_at=clock_timestamp(),
                                  next_due_at=NULL, status_reason=NULL
                            WHERE company_id=$1 AND id=$2"#,
                    )
                    .bind(company_id)
                    .bind(instance.id)
                    .execute(&mut **tx)
                    .await?;
                    record_runtime_receipt_tx(
                        tx,
                        company_id,
                        "process_instance_completed",
                        instance.id,
                        "info",
                        instance.receipt(
                            step_number,
                            step,
                            json!({ "final_task_id": task_id, "step_count": steps.len() }),
                        ),
                    )
                    .await?;
                    return Ok(transitions + 1);
                }
                step_number += 1;
                sqlx::query(
                    r#"UPDATE company_process_instances
                          SET current_step=$3, current_task_id=NULL, next_due_at=NULL,
                              state='running'
                        WHERE company_id=$1 AND id=$2"#,
                )
                .bind(company_id)
                .bind(instance.id)
                .bind(step_number)
                .execute(&mut **tx)
                .await?;
                // Fall through: the next step's task is created below.
            }
            Some((task_state, requires_human)) => {
                let awaiting_person = requires_human || task_state == "waiting_admin";
                let desired = if awaiting_person {
                    "waiting"
                } else {
                    "running"
                };
                if desired != instance.state {
                    sqlx::query(
                        "UPDATE company_process_instances SET state=$3 WHERE company_id=$1 AND id=$2",
                    )
                    .bind(company_id)
                    .bind(instance.id)
                    .bind(desired)
                    .execute(&mut **tx)
                    .await?;
                    record_runtime_receipt_tx(
                        tx,
                        company_id,
                        if awaiting_person {
                            "process_instance_waiting"
                        } else {
                            "process_instance_resumed"
                        },
                        instance.id,
                        "info",
                        instance.receipt(
                            step_number,
                            step,
                            json!({ "task_id": task_id, "task_state": task_state }),
                        ),
                    )
                    .await?;
                    transitions += 1;
                }
                if overdue && overdue_alerted_step != Some(step_number) {
                    sqlx::query(
                        "UPDATE company_process_instances SET overdue_alerted_step=$3 WHERE company_id=$1 AND id=$2",
                    )
                    .bind(company_id)
                    .bind(instance.id)
                    .bind(step_number)
                    .execute(&mut **tx)
                    .await?;
                    let mut payload = instance.receipt(
                        step_number,
                        step,
                        json!({
                            "task_id": task_id,
                            "task_state": task_state,
                            "due_at": next_due_at,
                            "step_owner": step.map(|step| step.owner.as_str()),
                        }),
                    );
                    payload["schema"] = json!(OVERDUE_SCHEMA);
                    record_runtime_receipt_tx(
                        tx,
                        company_id,
                        "process_step_overdue",
                        instance.id,
                        "warning",
                        payload,
                    )
                    .await?;
                    transitions += 1;
                }
                return Ok(transitions);
            }
        }
    }

    let Some(step) = step_at(&steps, step_number) else {
        fail_instance_tx(tx, company_id, &instance, None, "step_out_of_range", None).await?;
        return Ok(transitions + 1);
    };
    create_step_task_tx(tx, company_id, &instance, step_number, steps.len(), step).await?;
    Ok(transitions + 1)
}

async fn fail_instance_tx(
    tx: &mut Transaction<'_, Postgres>,
    company_id: Uuid,
    instance: &LockedInstance,
    step: Option<&ProcessStep>,
    reason: &str,
    task_id: Option<Uuid>,
) -> Result<(), sqlx::Error> {
    sqlx::query(
        r#"UPDATE company_process_instances
              SET state='failed', completed_at=clock_timestamp(), next_due_at=NULL,
                  status_reason=$3
            WHERE company_id=$1 AND id=$2"#,
    )
    .bind(company_id)
    .bind(instance.id)
    .bind(reason)
    .execute(&mut **tx)
    .await?;
    record_runtime_receipt_tx(
        tx,
        company_id,
        "process_instance_failed",
        instance.id,
        "warning",
        instance.receipt(
            instance.current_step,
            step,
            json!({ "reason": reason, "task_id": task_id }),
        ),
    )
    .await?;
    Ok(())
}

/// Resolve a step owner to a task owner. `dri:<domain>` resolves to the agent
/// of the currently valid DRI assignment whose key or domains name the domain;
/// when none does, the task goes to a person (`requires_human`).
/// Returns `(owner_persona, owner_source, needs_person)`.
async fn resolve_step_owner_tx(
    tx: &mut Transaction<'_, Postgres>,
    company_id: Uuid,
    owner: &str,
) -> Result<(Option<String>, &'static str, bool), sqlx::Error> {
    let Some(domain) = owner.strip_prefix("dri:") else {
        return Ok((Some(owner.to_string()), "agent", false));
    };
    let has_dri_table: bool =
        sqlx::query_scalar("SELECT to_regclass('public.dri_assignments') IS NOT NULL")
            .fetch_one(&mut **tx)
            .await?;
    if !has_dri_table {
        return Ok((None, "dri_unavailable", true));
    }
    let agent: Option<String> = sqlx::query_scalar(
        r#"SELECT btrim(agent_ref)
             FROM dri_assignments
            WHERE company_id=$1
              AND (dri_key=$2 OR $2 = ANY(domains))
              AND (valid_from IS NULL OR valid_from <= clock_timestamp())
              AND (valid_until IS NULL OR valid_until > clock_timestamp())
              AND btrim(agent_ref) <> ''
            ORDER BY (dri_key=$2) DESC, created_at ASC, id ASC
            LIMIT 1"#,
    )
    .bind(company_id)
    .bind(domain)
    .fetch_optional(&mut **tx)
    .await?;
    Ok(match agent {
        Some(agent) => (Some(agent), "dri", false),
        None => (None, "dri_unresolved", true),
    })
}

async fn create_step_task_tx(
    tx: &mut Transaction<'_, Postgres>,
    company_id: Uuid,
    instance: &LockedInstance,
    step_number: i32,
    step_count: usize,
    step: &ProcessStep,
) -> Result<Uuid, sqlx::Error> {
    let (owner_persona, owner_source, unresolved) =
        resolve_step_owner_tx(tx, company_id, &step.owner).await?;
    let requires_human = step.requires_human || unresolved;
    let display_number = super::next_task_display_number_tx(tx, company_id).await?;
    let mut specification = step.task_specification.trim().to_string();
    if !specification.is_empty() {
        specification.push_str("\n\n");
    }
    specification.push_str(&format!(
        "## Process\n- Process: {} ({} v{})\n- Instance: {}\n- Subject: {}\n- Step {} of {}: {} ({})\n- Process owner: {}\n- Step owner: {}{}\n",
        instance.definition_title,
        instance.definition_key,
        instance.definition_version,
        instance.id,
        instance.subject_ref,
        step_number,
        step_count,
        step.title,
        step.key,
        instance.owner,
        step.owner,
        if unresolved {
            " (no current DRI assignment; a person must pick this up)"
        } else {
            ""
        },
    ));
    let title = redact_secret_text(step.task_title.trim());
    let specification = redact_secret_text(&specification);
    let task_type_key = format!("process.{}.{}", instance.definition_key, step.key);
    let due_after_hours = i32::try_from(step.due_after_hours).unwrap_or(1);
    let (task_id, due_at): (Uuid, DateTime<Utc>) = sqlx::query_as(
        r#"INSERT INTO tasks (company_id, primary_goal_id, project_id, goal_ancestry, title,
              specification, workspace_attachment_paths, capability_refs,
              owner_persona, checked_out_by, parent_task_id, spawned_by_rule_id,
              blocked_by_task_id, due_at, display_number, priority, requires_human,
              task_type_key)
           VALUES ($1, NULL, NULL, '[]'::jsonb, $2, $3, '[]'::jsonb, '[]'::jsonb, $4, NULL,
                   NULL, NULL, NULL, clock_timestamp() + make_interval(hours => $5), $6, 0,
                   $7, $8)
           RETURNING id, due_at"#,
    )
    .bind(company_id)
    .bind(&title)
    .bind(&specification)
    .bind(&owner_persona)
    .bind(due_after_hours)
    .bind(display_number)
    .bind(requires_human)
    .bind(&task_type_key)
    .fetch_one(&mut **tx)
    .await?;
    let state = if requires_human { "waiting" } else { "running" };
    sqlx::query(
        r#"UPDATE company_process_instances
              SET current_task_id=$3, next_due_at=$4, state=$5
            WHERE company_id=$1 AND id=$2"#,
    )
    .bind(company_id)
    .bind(instance.id)
    .bind(task_id)
    .bind(due_at)
    .bind(state)
    .execute(&mut **tx)
    .await?;
    record_runtime_receipt_tx(
        tx,
        company_id,
        "process_step_task_created",
        instance.id,
        "info",
        instance.receipt(
            step_number,
            Some(step),
            json!({
                "task_id": task_id,
                "task_title": title,
                "task_type_key": task_type_key,
                "step_owner": step.owner,
                "owner_persona": owner_persona,
                "owner_source": owner_source,
                "requires_human": requires_human,
                "due_at": due_at,
                "instance_state": state,
            }),
        ),
    )
    .await?;
    Ok(task_id)
}

// ---------------------------------------------------------------------------
// Reads
// ---------------------------------------------------------------------------

async fn list_instances_tx(
    tx: &mut Transaction<'_, Postgres>,
    company_id: Uuid,
    state: Option<&str>,
    definition_key: Option<&str>,
    limit: i64,
) -> Result<Vec<Value>, sqlx::Error> {
    let sql = format!(
        "{INSTANCE_SELECT} WHERE i.company_id=$1 AND ($2::text IS NULL OR i.state=$2) \
         AND ($3::text IS NULL OR d.key=$3) ORDER BY i.created_at DESC, i.id DESC LIMIT $4"
    );
    let rows = sqlx::query(&sql)
        .bind(company_id)
        .bind(state)
        .bind(definition_key)
        .bind(limit)
        .fetch_all(&mut **tx)
        .await?;
    rows.iter().map(instance_json).collect()
}

/// The instance, its definition's steps with the task(s) each step produced,
/// and the raw transition history from the event stream.
async fn instance_detail_tx(
    tx: &mut Transaction<'_, Postgres>,
    company_id: Uuid,
    instance_id: Uuid,
) -> Result<Option<Value>, sqlx::Error> {
    let Some(mut instance) = load_instance_tx(tx, company_id, instance_id).await? else {
        return Ok(None);
    };
    let steps_json: SqlxJson<Value> = sqlx::query_scalar(
        r#"SELECT d.steps
             FROM company_process_instances i
             JOIN company_process_definitions d
               ON d.company_id = i.company_id AND d.id = i.definition_id
            WHERE i.company_id=$1 AND i.id=$2"#,
    )
    .bind(company_id)
    .bind(instance_id)
    .fetch_one(&mut **tx)
    .await?;
    let steps: Vec<ProcessStep> = serde_json::from_value(steps_json.0).unwrap_or_default();
    let events: Vec<(
        i64,
        String,
        String,
        Option<String>,
        DateTime<Utc>,
        Option<SqlxJson<Value>>,
    )> = sqlx::query_as(
        r#"SELECT aggregate_version, event_type, actor, reason, created_at, snapshot
                 FROM company_process_instance_events
                WHERE company_id=$1 AND process_instance_id=$2
                ORDER BY aggregate_version"#,
    )
    .bind(company_id)
    .bind(instance_id)
    .fetch_all(&mut **tx)
    .await?;

    let mut step_tasks: HashMap<i64, Vec<Uuid>> = HashMap::new();
    let mut all_tasks: Vec<Uuid> = Vec::new();
    let mut history = Vec::with_capacity(events.len());
    for (version, event_type, actor, reason, created_at, snapshot) in &events {
        let snapshot = snapshot.as_ref().map(|value| &value.0);
        let step_number = snapshot
            .and_then(|value| value.get("current_step"))
            .and_then(Value::as_i64);
        let task_id = snapshot
            .and_then(|value| value.get("current_task_id"))
            .and_then(Value::as_str)
            .and_then(|text| Uuid::parse_str(text).ok());
        if let (Some(step_number), Some(task_id)) = (step_number, task_id) {
            let tasks = step_tasks.entry(step_number).or_default();
            if !tasks.contains(&task_id) {
                tasks.push(task_id);
                all_tasks.push(task_id);
            }
        }
        history.push(json!({
            "version": version,
            "event_type": event_type,
            "actor": actor,
            "reason": reason,
            "at": created_at,
            "state": snapshot.and_then(|value| value.get("state")).cloned(),
            "current_step": step_number,
            "current_task_id": task_id,
            "next_due_at": snapshot.and_then(|value| value.get("next_due_at")).cloned(),
        }));
    }

    let task_rows: Vec<(
        Uuid,
        String,
        String,
        Option<String>,
        bool,
        Option<DateTime<Utc>>,
        i32,
    )> = sqlx::query_as(
        r#"SELECT id, state, title, owner_persona, requires_human, due_at, display_number
                 FROM tasks
                WHERE company_id=$1 AND id = ANY($2)"#,
    )
    .bind(company_id)
    .bind(all_tasks.as_slice())
    .fetch_all(&mut **tx)
    .await?;
    let tasks_by_id: HashMap<Uuid, Value> = task_rows
        .into_iter()
        .map(
            |(id, state, title, owner_persona, requires_human, due_at, display_number)| {
                (
                    id,
                    json!({
                        "task_id": id,
                        "state": state,
                        "title": title,
                        "owner_persona": owner_persona,
                        "requires_human": requires_human,
                        "due_at": due_at,
                        "display_number": display_number,
                    }),
                )
            },
        )
        .collect();

    let instance_state = instance["state"].as_str().unwrap_or_default().to_string();
    let current_step = instance["current_step"].as_i64().unwrap_or(1);
    let step_views: Vec<Value> = steps
        .iter()
        .enumerate()
        .map(|(index, step)| {
            let number = index as i64 + 1;
            let status = if number < current_step {
                "completed"
            } else if number > current_step {
                "pending"
            } else {
                match instance_state.as_str() {
                    "completed" => "completed",
                    "cancelled" => "cancelled",
                    "failed" => "failed",
                    _ => "current",
                }
            };
            let tasks: Vec<Value> = step_tasks
                .get(&number)
                .map(|ids| {
                    ids.iter()
                        .map(|id| {
                            tasks_by_id
                                .get(id)
                                .cloned()
                                .unwrap_or_else(|| json!({ "task_id": id, "state": "missing" }))
                        })
                        .collect()
                })
                .unwrap_or_default();
            json!({
                "number": number,
                "key": step.key,
                "title": step.title,
                "owner": step.owner,
                "requires_human": step.requires_human,
                "due_after_hours": step.due_after_hours,
                "status": status,
                "tasks": tasks,
            })
        })
        .collect();
    instance["steps"] = json!(step_views);
    instance["history"] = json!(history);
    Ok(Some(instance))
}

// ---------------------------------------------------------------------------
// HTTP handlers
// ---------------------------------------------------------------------------

async fn admitted_transaction<'a>(
    state: &'a ConsoleState,
    company_id: Uuid,
    headers: &HeaderMap,
    admission: &super::http_api::VerifiedMutationAdmission,
) -> Result<(Transaction<'a, Postgres>, String, Value), ApiError> {
    admission.require_company(company_id)?;
    let pool = state.company_db.as_ref().ok_or_else(super::no_db)?;
    let mut tx = company_os_core::database::begin_tenant_transaction(pool, company_id)
        .await
        .map_err(db_error("process_transaction_failed"))?;
    super::http_api::lock_mutation_authority_tx(&mut tx, company_id, SCOPE_TASKS).await?;
    let (actor, governance) =
        super::http_api::revalidate_mutation_admission_tx(&mut tx, headers, admission, SCOPE_TASKS)
            .await?;
    Ok((tx, actor, governance))
}

async fn create_definition(
    State(state): State<ConsoleState>,
    Path(company_id): Path<Uuid>,
    headers: HeaderMap,
    Extension(admission): Extension<super::http_api::VerifiedMutationAdmission>,
    Json(body): Json<DefinitionBody>,
) -> Result<(StatusCode, Json<Value>), ApiError> {
    let (mut tx, actor, governance) =
        admitted_transaction(&state, company_id, &headers, &admission).await?;
    let receipt = create_definition_tx(
        &mut tx,
        company_id,
        &actor,
        body.key.trim(),
        &body.title,
        &body.steps,
        &governance,
    )
    .await?;
    tx.commit()
        .await
        .map_err(db_error("process_definition_commit_failed"))?;
    Ok((StatusCode::CREATED, Json(receipt)))
}

async fn start_instance(
    State(state): State<ConsoleState>,
    Path(company_id): Path<Uuid>,
    headers: HeaderMap,
    Extension(admission): Extension<super::http_api::VerifiedMutationAdmission>,
    Json(body): Json<StartBody>,
) -> Result<(StatusCode, Json<Value>), ApiError> {
    let (mut tx, actor, governance) =
        admitted_transaction(&state, company_id, &headers, &admission).await?;
    let instance = start_instance_tx(
        &mut tx,
        company_id,
        &actor,
        &body.definition_key,
        &body.subject_ref,
        &body.owner,
        &governance,
    )
    .await?;
    tx.commit()
        .await
        .map_err(db_error("process_instance_commit_failed"))?;
    Ok((StatusCode::CREATED, Json(instance)))
}

async fn cancel_instance(
    State(state): State<ConsoleState>,
    Path((company_id, instance_id)): Path<(Uuid, Uuid)>,
    headers: HeaderMap,
    Extension(admission): Extension<super::http_api::VerifiedMutationAdmission>,
    Json(body): Json<CancelBody>,
) -> Result<Json<Value>, ApiError> {
    let (mut tx, actor, governance) =
        admitted_transaction(&state, company_id, &headers, &admission).await?;
    let instance = cancel_instance_tx(
        &mut tx,
        company_id,
        &actor,
        instance_id,
        body.reason.as_deref(),
        &governance,
    )
    .await?;
    tx.commit()
        .await
        .map_err(db_error("process_instance_commit_failed"))?;
    Ok(Json(instance))
}

async fn read_transaction<'a>(
    state: &'a ConsoleState,
    company_id: Uuid,
    headers: &HeaderMap,
) -> Result<Transaction<'a, Postgres>, ApiError> {
    let pool = state.company_db.as_ref().ok_or_else(super::no_db)?;
    let mut tx = company_os_core::database::begin_tenant_transaction(pool, company_id)
        .await
        .map_err(db_error("process_transaction_failed"))?;
    super::http_ops::require_company_read_principal_tx(&mut tx, company_id, headers).await?;
    Ok(tx)
}

async fn list_instances(
    State(state): State<ConsoleState>,
    Path(company_id): Path<Uuid>,
    headers: HeaderMap,
    Query(query): Query<ListQuery>,
) -> Result<Json<Value>, ApiError> {
    let state_filter = query
        .state
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty());
    if state_filter.is_some_and(|value| !INSTANCE_STATES.contains(&value)) {
        return Err(error(
            StatusCode::BAD_REQUEST,
            "process_state_invalid",
            "state must be running, waiting, completed, cancelled or failed",
        ));
    }
    let key_filter = query
        .definition_key
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty());
    if key_filter.is_some_and(|value| !is_valid_key(value)) {
        return Err(error(
            StatusCode::BAD_REQUEST,
            "process_definition_key_invalid",
            "definition_key must be a process definition key",
        ));
    }
    let limit = query
        .limit
        .unwrap_or(DEFAULT_LIST_LIMIT)
        .clamp(1, MAX_LIST_LIMIT);
    let mut tx = read_transaction(&state, company_id, &headers).await?;
    let instances = list_instances_tx(&mut tx, company_id, state_filter, key_filter, limit)
        .await
        .map_err(db_error("process_instance_list_failed"))?;
    tx.commit()
        .await
        .map_err(db_error("process_instance_read_commit_failed"))?;
    Ok(Json(json!({ "instances": instances })))
}

async fn get_instance(
    State(state): State<ConsoleState>,
    Path((company_id, instance_id)): Path<(Uuid, Uuid)>,
    headers: HeaderMap,
) -> Result<Json<Value>, ApiError> {
    let mut tx = read_transaction(&state, company_id, &headers).await?;
    let detail = instance_detail_tx(&mut tx, company_id, instance_id)
        .await
        .map_err(db_error("process_instance_read_failed"))?;
    tx.commit()
        .await
        .map_err(db_error("process_instance_read_commit_failed"))?;
    detail.map(Json).ok_or_else(|| {
        error(
            StatusCode::NOT_FOUND,
            "process_instance_not_found",
            "no such process instance",
        )
    })
}

/// Process definition and instance routes. Mutations are handler-owned
/// admission routes (canonical lock + revalidation in their own transaction);
/// reads require a company read principal.
pub fn router() -> Router<ConsoleState> {
    Router::new()
        .route(
            "/api/company/companies/:company_id/process-definitions",
            post(create_definition),
        )
        .route(
            "/api/company/companies/:company_id/process-instances",
            post(start_instance).get(list_instances),
        )
        .route(
            "/api/company/companies/:company_id/process-instances/:instance_id",
            get(get_instance),
        )
        .route(
            "/api/company/companies/:company_id/process-instances/:instance_id/cancel",
            post(cancel_instance),
        )
}

#[cfg(test)]
mod tests {
    use super::*;

    const OPERATOR: &str = "operator:alice";

    async fn seed_company(pool: &PgPool, slug: &str) -> Uuid {
        sqlx::query_scalar("INSERT INTO companies (slug, display_name) VALUES ($1,$1) RETURNING id")
            .bind(slug)
            .fetch_one(pool)
            .await
            .expect("seed company")
    }

    fn step(key: &str, owner: &str, requires_human: bool) -> ProcessStep {
        ProcessStep {
            key: key.to_string(),
            title: format!("Step {key}"),
            task_title: format!("Do {key}"),
            task_specification: format!("Complete {key}."),
            owner: owner.to_string(),
            due_after_hours: 24,
            requires_human,
        }
    }

    async fn define(
        pool: &PgPool,
        company_id: Uuid,
        key: &str,
        steps: &[ProcessStep],
    ) -> Result<Value, StatusCode> {
        let mut tx = company_os_core::database::begin_tenant_transaction(pool, company_id)
            .await
            .expect("begin");
        let result = create_definition_tx(
            &mut tx,
            company_id,
            OPERATOR,
            key,
            "Monthly close",
            steps,
            &json!({}),
        )
        .await
        .map_err(|(status, _)| status);
        if result.is_ok() {
            tx.commit().await.expect("commit");
        }
        result
    }

    async fn start(
        pool: &PgPool,
        company_id: Uuid,
        key: &str,
        subject_ref: &str,
    ) -> Result<Value, StatusCode> {
        let mut tx = company_os_core::database::begin_tenant_transaction(pool, company_id)
            .await
            .expect("begin");
        let result = start_instance_tx(
            &mut tx,
            company_id,
            OPERATOR,
            key,
            subject_ref,
            "controller:bob",
            &json!({}),
        )
        .await
        .map_err(|(status, _)| status);
        if result.is_ok() {
            tx.commit().await.expect("commit");
        }
        result
    }

    async fn cancel(
        pool: &PgPool,
        company_id: Uuid,
        instance_id: Uuid,
    ) -> Result<Value, StatusCode> {
        let mut tx = company_os_core::database::begin_tenant_transaction(pool, company_id)
            .await
            .expect("begin");
        let result = cancel_instance_tx(
            &mut tx,
            company_id,
            OPERATOR,
            instance_id,
            Some("vendor paid early"),
            &json!({}),
        )
        .await
        .map_err(|(status, _)| status);
        if result.is_ok() {
            tx.commit().await.expect("commit");
        }
        result
    }

    /// (state, current_step, current_task_id, next_due_at is set)
    async fn instance_row(pool: &PgPool, instance_id: Uuid) -> (String, i32, Option<Uuid>, bool) {
        sqlx::query_as(
            "SELECT state, current_step, current_task_id, next_due_at IS NOT NULL FROM company_process_instances WHERE id=$1",
        )
        .bind(instance_id)
        .fetch_one(pool)
        .await
        .expect("instance row")
    }

    async fn task_count(pool: &PgPool, company_id: Uuid) -> i64 {
        sqlx::query_scalar(
            "SELECT count(*) FROM tasks WHERE company_id=$1 AND task_type_key LIKE 'process.%'",
        )
        .bind(company_id)
        .fetch_one(pool)
        .await
        .expect("task count")
    }

    async fn receipts(pool: &PgPool, company_id: Uuid, action: &str) -> i64 {
        sqlx::query_scalar(
            "SELECT count(*) FROM governance_events WHERE company_id=$1 AND action=$2",
        )
        .bind(company_id)
        .bind(action)
        .fetch_one(pool)
        .await
        .expect("receipt count")
    }

    async fn finish_task(pool: &PgPool, company_id: Uuid, task_id: Uuid) {
        use super::super::task_state::{transition_tx, TaskState};
        let mut tx = pool.begin().await.expect("begin step completion");
        for (from, to) in [
            (TaskState::Open, TaskState::InProgress),
            (TaskState::InProgress, TaskState::Done),
        ] {
            transition_tx(
                &mut tx,
                task_id,
                company_id,
                Some(from),
                to,
                "step-worker",
                "complete process step",
            )
            .await
            .expect("advance step task");
        }
        tx.commit().await.expect("finish task");
    }

    async fn assert_no_drift(pool: &PgPool, company_id: Uuid, instance_id: Uuid) {
        let (has_drift, kind): (bool, String) = sqlx::query_as(
            "SELECT has_drift, drift_kind FROM company_process_instance_projection_drift($1,$2)",
        )
        .bind(company_id)
        .bind(instance_id)
        .fetch_one(pool)
        .await
        .expect("drift check");
        assert!(!has_drift, "projection must replay from its events: {kind}");
    }

    fn id_of(value: &Value) -> Uuid {
        value["id"]
            .as_str()
            .and_then(|text| Uuid::parse_str(text).ok())
            .expect("id")
    }

    #[test]
    fn definition_validation_names_the_broken_step() {
        assert!(validate_definition("close", "Close", &[step("a", "ledger-bot", false)]).is_ok());
        assert!(validate_definition("Close", "Close", &[step("a", "x", false)]).is_err());
        assert!(validate_definition("close", "Close", &[]).is_err());
        let duplicate = validate_definition(
            "close",
            "Close",
            &[step("a", "x", false), step("a", "y", false)],
        )
        .expect_err("duplicate step keys");
        assert!(duplicate.contains("step 2"), "{duplicate}");
        let mut late = step("a", "x", false);
        late.due_after_hours = 0;
        assert!(validate_definition("close", "Close", &[late]).is_err());
        assert!(validate_definition("close", "Close", &[step("a", "dri:", false)]).is_err());
        assert!(validate_definition("close", "Close", &[step("a", " bot", false)]).is_err());
        assert!(validate_definition("close", "Close", &[step("a", "dri:finance", false)]).is_ok());
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn definitions_are_versioned_and_immutable(pool: PgPool) {
        let company_id = seed_company(&pool, "process-definitions").await;
        assert_eq!(
            define(&pool, company_id, "close", &[])
                .await
                .expect_err("no steps"),
            StatusCode::BAD_REQUEST
        );
        let first = define(
            &pool,
            company_id,
            "close",
            &[step("a", "ledger-bot", false)],
        )
        .await
        .expect("v1");
        let second = define(
            &pool,
            company_id,
            "close",
            &[step("b", "ledger-bot", false)],
        )
        .await
        .expect("v2");
        assert_eq!(first["version"], 1);
        assert_eq!(second["version"], 2);
        assert_eq!(
            receipts(&pool, company_id, "process_definition_created").await,
            2
        );
        assert!(
            sqlx::query("UPDATE company_process_definitions SET title='x' WHERE company_id=$1")
                .bind(company_id)
                .execute(&pool)
                .await
                .is_err(),
            "a definition is never rewritten"
        );
        assert!(
            sqlx::query(
                "INSERT INTO company_process_definitions(company_id,key,title,version,steps,created_by) VALUES($1,'raw','Raw',1,'[{\"key\":\"a\"}]'::jsonb,'x')",
            )
            .bind(company_id)
            .execute(&pool)
            .await
            .is_err(),
            "the database refuses a malformed step list"
        );
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn starting_a_process_records_a_running_instance(pool: PgPool) {
        let company_id = seed_company(&pool, "process-start").await;
        define(
            &pool,
            company_id,
            "chase",
            &[step("remind", "collector-bot", false)],
        )
        .await
        .expect("define");
        assert_eq!(
            start(&pool, company_id, "missing", "obl-1")
                .await
                .expect_err("unknown key"),
            StatusCode::NOT_FOUND
        );
        let instance = start(&pool, company_id, "chase", "obl-1")
            .await
            .expect("start");
        let instance_id = id_of(&instance);
        assert_eq!(
            instance_row(&pool, instance_id).await,
            ("running".to_string(), 1, None, false)
        );
        assert_eq!(instance["definition_version"], 1);
        assert_eq!(
            receipts(&pool, company_id, "process_instance_started").await,
            1
        );
        let baseline: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM company_process_instance_events WHERE process_instance_id=$1 AND event_type='process_instance_baseline.v1'",
        )
        .bind(instance_id)
        .fetch_one(&pool)
        .await
        .expect("baseline");
        assert_eq!(baseline, 1);
        assert_eq!(
            start(&pool, company_id, "chase", "obl-1")
                .await
                .expect_err("duplicate"),
            StatusCode::CONFLICT
        );
        assert_eq!(
            task_count(&pool, company_id).await,
            0,
            "start creates no task"
        );
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn the_tick_creates_the_first_step_task_once(pool: PgPool) {
        let company_id = seed_company(&pool, "process-step-one").await;
        define(
            &pool,
            company_id,
            "chase",
            &[step("remind", "collector-bot", false)],
        )
        .await
        .expect("define");
        let instance_id = id_of(
            &start(&pool, company_id, "chase", "obl-2")
                .await
                .expect("start"),
        );
        advance_due_instances(&pool).await.expect("tick");
        let (state, step_number, task_id, has_due) = instance_row(&pool, instance_id).await;
        assert_eq!((state.as_str(), step_number, has_due), ("running", 1, true));
        let task_id = task_id.expect("step task recorded");
        let (owner, type_key, requires_human, due_set): (Option<String>, String, bool, bool) =
            sqlx::query_as(
                "SELECT owner_persona, task_type_key, requires_human, due_at IS NOT NULL FROM tasks WHERE id=$1",
            )
            .bind(task_id)
            .fetch_one(&pool)
            .await
            .expect("task");
        assert_eq!(owner.as_deref(), Some("collector-bot"));
        assert_eq!(type_key, "process.chase.remind");
        assert!(!requires_human && due_set);
        advance_due_instances(&pool).await.expect("second tick");
        assert_eq!(
            task_count(&pool, company_id).await,
            1,
            "an open step is not re-created"
        );
        assert_eq!(
            receipts(&pool, company_id, "process_step_task_created").await,
            1
        );
        assert_no_drift(&pool, company_id, instance_id).await;
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn finishing_each_step_advances_and_the_last_completes(pool: PgPool) {
        let company_id = seed_company(&pool, "process-advance").await;
        define(
            &pool,
            company_id,
            "close",
            &[
                step("reconcile", "ledger-bot", false),
                step("report", "ledger-bot", false),
            ],
        )
        .await
        .expect("define");
        let instance_id = id_of(
            &start(&pool, company_id, "close", "2026-09")
                .await
                .expect("start"),
        );
        advance_due_instances(&pool).await.expect("tick 1");
        let first_task = instance_row(&pool, instance_id)
            .await
            .2
            .expect("step 1 task");
        finish_task(&pool, company_id, first_task).await;
        advance_due_instances(&pool).await.expect("tick 2");
        let (state, step_number, second_task, _) = instance_row(&pool, instance_id).await;
        assert_eq!((state.as_str(), step_number), ("running", 2));
        let second_task = second_task.expect("step 2 task created on the same tick");
        assert_ne!(second_task, first_task);
        finish_task(&pool, company_id, second_task).await;
        advance_due_instances(&pool).await.expect("tick 3");
        let (state, step_number, _, has_due) = instance_row(&pool, instance_id).await;
        assert_eq!(
            (state.as_str(), step_number, has_due),
            ("completed", 2, false)
        );
        let completed: bool = sqlx::query_scalar(
            "SELECT completed_at IS NOT NULL FROM company_process_instances WHERE id=$1",
        )
        .bind(instance_id)
        .fetch_one(&pool)
        .await
        .expect("completed_at");
        assert!(completed);
        assert_eq!(
            receipts(&pool, company_id, "process_step_completed").await,
            2
        );
        assert_eq!(
            receipts(&pool, company_id, "process_instance_completed").await,
            1
        );
        assert_eq!(task_count(&pool, company_id).await, 2);
        assert_no_drift(&pool, company_id, instance_id).await;

        let mut tx = company_os_core::database::begin_tenant_transaction(&pool, company_id)
            .await
            .expect("begin");
        let detail = instance_detail_tx(&mut tx, company_id, instance_id)
            .await
            .expect("detail")
            .expect("instance");
        tx.rollback().await.expect("rollback");
        assert_eq!(detail["steps"][0]["status"], "completed");
        assert_eq!(detail["steps"][1]["tasks"][0]["state"], "done");
        assert!(detail["history"]
            .as_array()
            .is_some_and(|history| history.len() >= 5));
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn cancelling_stops_the_process(pool: PgPool) {
        let company_id = seed_company(&pool, "process-cancel").await;
        define(
            &pool,
            company_id,
            "chase",
            &[
                step("remind", "collector-bot", false),
                step("escalate", "collector-bot", false),
            ],
        )
        .await
        .expect("define");
        let instance_id = id_of(
            &start(&pool, company_id, "chase", "obl-3")
                .await
                .expect("start"),
        );
        advance_due_instances(&pool).await.expect("tick");
        let task_id = instance_row(&pool, instance_id).await.2.expect("task");
        let cancelled = cancel(&pool, company_id, instance_id)
            .await
            .expect("cancel");
        assert_eq!(cancelled["state"], "cancelled");
        assert_eq!(cancelled["task_cancelled"], true);
        let task_state: String = sqlx::query_scalar("SELECT state FROM tasks WHERE id=$1")
            .bind(task_id)
            .fetch_one(&pool)
            .await
            .expect("task state");
        assert_eq!(task_state, "cancelled");
        advance_due_instances(&pool)
            .await
            .expect("tick after cancel");
        assert_eq!(
            task_count(&pool, company_id).await,
            1,
            "no task after cancel"
        );
        assert_eq!(instance_row(&pool, instance_id).await.0, "cancelled");
        assert_eq!(
            cancel(&pool, company_id, instance_id)
                .await
                .expect_err("twice"),
            StatusCode::CONFLICT
        );
        assert_eq!(
            receipts(&pool, company_id, "process_instance_cancelled").await,
            1
        );
        assert_no_drift(&pool, company_id, instance_id).await;
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn concurrent_ticks_create_one_step_task(pool: PgPool) {
        let company_id = seed_company(&pool, "process-concurrent").await;
        define(
            &pool,
            company_id,
            "chase",
            &[step("remind", "collector-bot", false)],
        )
        .await
        .expect("define");
        let instance_id = id_of(
            &start(&pool, company_id, "chase", "obl-4")
                .await
                .expect("start"),
        );

        let mut first = company_os_core::database::begin_tenant_transaction(&pool, company_id)
            .await
            .expect("first");
        let mut second = company_os_core::database::begin_tenant_transaction(&pool, company_id)
            .await
            .expect("second");
        let claimed = claim_next_due_instance_tx(&mut first, company_id, &[])
            .await
            .expect("first claim");
        assert_eq!(claimed, Some(instance_id));
        let skipped = claim_next_due_instance_tx(&mut second, company_id, &[])
            .await
            .expect("second claim");
        assert_eq!(skipped, None, "a locked instance is skipped, not waited on");
        assert_eq!(
            advance_instance_tx(&mut first, company_id, instance_id)
                .await
                .expect("advance"),
            1
        );
        first.commit().await.expect("commit first");
        second.rollback().await.expect("rollback second");

        let mut third = company_os_core::database::begin_tenant_transaction(&pool, company_id)
            .await
            .expect("third");
        assert_eq!(
            claim_next_due_instance_tx(&mut third, company_id, &[])
                .await
                .expect("third claim"),
            None,
            "after the commit the instance needs no work"
        );
        third.rollback().await.expect("rollback third");

        let other = id_of(
            &start(&pool, company_id, "chase", "obl-5")
                .await
                .expect("start"),
        );
        let (left, right) =
            tokio::join!(advance_due_instances(&pool), advance_due_instances(&pool));
        left.expect("left tick");
        right.expect("right tick");
        assert!(instance_row(&pool, other).await.2.is_some());
        assert_eq!(
            task_count(&pool, company_id).await,
            2,
            "one task per instance"
        );
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn an_overdue_step_alerts_once(pool: PgPool) {
        let company_id = seed_company(&pool, "process-overdue").await;
        define(
            &pool,
            company_id,
            "chase",
            &[step("remind", "collector-bot", false)],
        )
        .await
        .expect("define");
        let instance_id = id_of(
            &start(&pool, company_id, "chase", "obl-6")
                .await
                .expect("start"),
        );
        advance_due_instances(&pool).await.expect("tick");
        sqlx::query(
            "UPDATE company_process_instances SET next_due_at=clock_timestamp() - interval '1 hour' WHERE id=$1",
        )
        .bind(instance_id)
        .execute(&pool)
        .await
        .expect("make overdue");
        advance_due_instances(&pool).await.expect("overdue tick");
        advance_due_instances(&pool).await.expect("repeat tick");
        assert_eq!(receipts(&pool, company_id, "process_step_overdue").await, 1);
        let severity: String = sqlx::query_scalar(
            "SELECT severity FROM governance_events WHERE company_id=$1 AND action='process_step_overdue'",
        )
        .bind(company_id)
        .fetch_one(&pool)
        .await
        .expect("alert");
        assert_eq!(severity, "warning");
        assert_no_drift(&pool, company_id, instance_id).await;
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn a_person_step_waits_and_an_unassigned_dri_goes_to_a_person(pool: PgPool) {
        let company_id = seed_company(&pool, "process-waiting").await;
        define(
            &pool,
            company_id,
            "hire",
            &[
                step("approve", "cfo", true),
                step("offer", "dri:hiring", false),
            ],
        )
        .await
        .expect("define");
        let instance_id = id_of(
            &start(&pool, company_id, "hire", "cand-7")
                .await
                .expect("start"),
        );
        advance_due_instances(&pool).await.expect("tick");
        let (state, _, task_id, _) = instance_row(&pool, instance_id).await;
        assert_eq!(state, "waiting");
        finish_task(&pool, company_id, task_id.expect("approval task")).await;
        advance_due_instances(&pool).await.expect("tick 2");
        let (state, step_number, offer_task, _) = instance_row(&pool, instance_id).await;
        assert_eq!((state.as_str(), step_number), ("waiting", 2));
        let (owner, requires_human): (Option<String>, bool) =
            sqlx::query_as("SELECT owner_persona, requires_human FROM tasks WHERE id=$1")
                .bind(offer_task.expect("offer task"))
                .fetch_one(&pool)
                .await
                .expect("offer task row");
        assert_eq!(owner, None, "no DRI holds the hiring domain");
        assert!(requires_human);
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn a_dri_step_is_owned_by_the_assigned_agent(pool: PgPool) {
        let company_id = seed_company(&pool, "process-dri").await;
        sqlx::query(
            "INSERT INTO dri_assignments(company_id,dri_key,display_name,agent_ref,domains) VALUES($1,'finance-dri','Finance','ledger-bot',ARRAY['finance'])",
        )
        .bind(company_id)
        .execute(&pool)
        .await
        .expect("seed dri");
        define(
            &pool,
            company_id,
            "close",
            &[step("reconcile", "dri:finance", false)],
        )
        .await
        .expect("define");
        let instance_id = id_of(
            &start(&pool, company_id, "close", "2026-10")
                .await
                .expect("start"),
        );
        advance_due_instances(&pool).await.expect("tick");
        let task_id = instance_row(&pool, instance_id).await.2.expect("task");
        let (owner, requires_human): (Option<String>, bool) =
            sqlx::query_as("SELECT owner_persona, requires_human FROM tasks WHERE id=$1")
                .bind(task_id)
                .fetch_one(&pool)
                .await
                .expect("task row");
        assert_eq!(owner.as_deref(), Some("ledger-bot"));
        assert!(!requires_human);
        assert_eq!(instance_row(&pool, instance_id).await.0, "running");
    }
}
