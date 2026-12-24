//! Durable intent/outcome journal for non-atomic `br` claim/close operations.
//!
//! The executor lives outside Postgres, so an operation is never retried from
//! an ambiguous `prepared` state. It must be observed and settled as `applied`,
//! `refused`, or `reconciliation_required`.

use axum::{
    extract::{Extension, Path, Query, State},
    http::{HeaderMap, StatusCode},
    routing::{get, post},
    Json, Router,
};
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use sqlx::{PgPool, Postgres, Transaction};
use uuid::Uuid;

use super::bead_correlation::close_readiness_tx;
use super::{
    no_db,
    work_package_governance::{
        require_company_agent_principal_tx, resolve_principal_read_only_tx,
        AuthenticatedCompanyAgent,
    },
};
use crate::console::ConsoleState;

mod enrollment;
mod projection;

pub(crate) use enrollment::worker_is_enrolled_tx;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Operation {
    Claim,
    Close,
}
impl Operation {
    fn as_str(self) -> &'static str {
        match self {
            Self::Claim => "claim",
            Self::Close => "close",
        }
    }
}

#[derive(Clone, Debug)]
pub struct PrepareRequest<'a> {
    pub company_id: Uuid,
    pub bead_id: &'a str,
    pub task_id: Uuid,
    pub run_id: Option<Uuid>,
    pub operation: Operation,
    pub idempotency_key: &'a str,
    pub actor: &'a str,
}

#[derive(Clone, Debug, serde::Serialize, sqlx::FromRow)]
pub struct OutboxOperation {
    pub id: Uuid,
    pub company_id: Uuid,
    pub bead_id: String,
    pub task_id: Uuid,
    pub run_id: Option<Uuid>,
    pub operation: String,
    pub idempotency_key: String,
    pub request_hash: String,
    pub status: String,
    pub receipt_id: Uuid,
    pub created_by: String,
    pub external_observation: Option<sqlx::types::Json<Value>>,
    pub resolution_hash: Option<String>,
}

#[derive(Clone, Debug, Serialize, sqlx::FromRow)]
pub struct ExecutionAttempt {
    pub id: Uuid,
    pub operation_id: Uuid,
    pub attempt_number: i32,
    pub execution_key: String,
    pub executor_identity: String,
    pub executor_version: String,
    pub expected_before: String,
    pub expected_after: String,
    pub started_at: DateTime<Utc>,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct ExecutionObservation {
    pub classification: String,
    #[serde(default)]
    pub external_status: Option<String>,
    #[serde(default)]
    pub exit_code: Option<i32>,
    #[serde(default)]
    pub result_digest: Option<String>,
    #[serde(default)]
    pub gate_evidence_digest: Option<String>,
}

fn valid_key(value: &str) -> bool {
    !value.is_empty() && value.len() <= 256 && value.bytes().all(|b| b.is_ascii_graphic())
}
/// The shape `company_runtime_link_bead_to_task` accepts.
fn valid_bead_id(value: &str) -> bool {
    value.len() <= 128
        && value.starts_with(|first: char| first.is_ascii_alphanumeric())
        && value
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || b"_.:-".contains(&byte))
}
fn valid_identity(value: &str, max: usize) -> bool {
    !value.is_empty()
        && value.len() <= max
        && value
            .bytes()
            .all(|byte| byte.is_ascii_graphic() || byte == b' ')
}
fn valid_digest(value: &str) -> bool {
    value.len() == 64
        && value
            .bytes()
            .all(|byte| byte.is_ascii_hexdigit() && !byte.is_ascii_uppercase())
}
fn request_hash(request: &PrepareRequest<'_>) -> String {
    let canonical = format!(
        "company_os.bead_outbox.request.v2\u{1f}{}\u{1f}{}\u{1f}{}\u{1f}{}\u{1f}{}",
        request.bead_id.trim(),
        request.task_id,
        request.run_id.map(|id| id.to_string()).unwrap_or_default(),
        request.operation.as_str(),
        request.actor.trim(),
    );
    format!("{:x}", Sha256::digest(canonical.as_bytes()))
}

async fn lock_task_context_tx(
    tx: &mut Transaction<'_, Postgres>,
    company_id: Uuid,
    task_id: Uuid,
) -> Result<Option<(String, Option<Uuid>, i64)>, String> {
    sqlx::query_as(
        r#"SELECT state, terminal_run_id, terminal_generation
           FROM tasks
           WHERE company_id=$1 AND id=$2
           FOR UPDATE"#,
    )
    .bind(company_id)
    .bind(task_id)
    .fetch_optional(&mut **tx)
    .await
    .map_err(|error| error.to_string())
}

async fn exact_link_exists_tx(
    tx: &mut Transaction<'_, Postgres>,
    company_id: Uuid,
    bead_id: &str,
    task_id: Uuid,
) -> Result<bool, String> {
    sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM bead_task_correlations WHERE company_id=$1 AND bead_id=$2 AND task_id=$3 AND phase='linked')",
    )
    .bind(company_id)
    .bind(bead_id)
    .bind(task_id)
    .fetch_one(&mut **tx)
    .await
    .map_err(|error| error.to_string())
}

async fn ensure_tenant_context_tx(
    tx: &mut Transaction<'_, Postgres>,
    company_id: Uuid,
) -> Result<(), String> {
    sqlx::query("SELECT company_set_tenant_context($1)")
        .bind(company_id)
        .execute(&mut **tx)
        .await
        .map_err(|error| error.to_string())?;
    Ok(())
}

/// Atomically attach a Beads claim intent to another Company OS transaction.
/// This prepares external work only; the caller must still execute `br` and
/// settle the observation through the trusted executor endpoint.
pub(crate) async fn prepare_claim_tx(
    tx: &mut Transaction<'_, Postgres>,
    request: PrepareRequest<'_>,
    governed_request_hash: &str,
    not_after: Option<DateTime<Utc>>,
) -> Result<(OutboxOperation, bool), String> {
    if request.operation != Operation::Claim {
        return Err("embedded outbox preparation supports claims only".into());
    }
    ensure_tenant_context_tx(tx, request.company_id).await?;
    let bead_id = request.bead_id.trim();
    let actor = request.actor.trim();
    let key = request.idempotency_key.trim();
    if bead_id.is_empty() || bead_id.len() > 128 || actor.is_empty() || !valid_key(key) {
        return Err("invalid outbox identity".into());
    }
    // Take the canonical shared task lock before any outbox-specific row lock.
    // The outer transaction may already hold its own domain rows, but task
    // admission takes this same lock before deciding execution eligibility.
    let (task_state, _, _) = lock_task_context_tx(tx, request.company_id, request.task_id)
        .await?
        .ok_or_else(|| "task_not_found".to_string())?;
    let hash = request_hash(&request);
    sqlx::query("SELECT pg_advisory_xact_lock(hashtext($1),hashtext($2))")
        .bind(request.company_id.to_string())
        .bind(format!("bead_outbox:{key}"))
        .execute(&mut **tx)
        .await
        .map_err(|error| error.to_string())?;
    // The task row and tenant/key advisory lock already serialize preparation.
    // Keep this read compatible with the runtime lane's intentional SELECT-only
    // access to the outbox ledger; the unique key remains the final backstop.
    if let Some(existing) = sqlx::query_as::<_, OutboxOperation>(
        "SELECT id,company_id,bead_id,task_id,run_id,operation,idempotency_key,request_hash,status,receipt_id,created_by,external_observation,resolution_hash FROM company_bead_outbox_operations WHERE company_id=$1 AND idempotency_key=$2",
    )
    .bind(request.company_id).bind(key).fetch_optional(&mut **tx).await.map_err(|error| error.to_string())? {
        if existing.request_hash != hash {
            return Err("idempotency key is bound to a different Beads operation".into());
        }
        return Ok((existing, false));
    }
    if task_state != "open" {
        return Err("claim_task_not_open".into());
    }
    if !exact_link_exists_tx(tx, request.company_id, bead_id, request.task_id).await? {
        return Err("bead_task_not_linked".into());
    }
    let (operation_id, created): (Uuid, bool) = sqlx::query_as(
        r#"SELECT operation_id,created FROM company_runtime_prepare_outbox(
               $1,$2,$3,NULL,'claim',$4,$5,$6,$7
           )"#,
    )
    .bind(request.company_id)
    .bind(bead_id)
    .bind(request.task_id)
    .bind(key)
    .bind(actor)
    .bind(governed_request_hash)
    .bind(not_after)
    .fetch_optional(&mut **tx)
    .await
    .map_err(|error| error.to_string())?
    .ok_or_else(|| "claim_offer_expired".to_string())?;
    let row: OutboxOperation = sqlx::query_as(
        "SELECT id,company_id,bead_id,task_id,run_id,operation,idempotency_key,request_hash,status,receipt_id,created_by,external_observation,resolution_hash FROM company_bead_outbox_operations WHERE company_id=$1 AND id=$2",
    )
    .bind(request.company_id)
    .bind(operation_id)
    .fetch_one(&mut **tx)
    .await
    .map_err(|error| error.to_string())?;
    Ok((row, created))
}

async fn prepare_operation_tx(
    tx: &mut Transaction<'_, Postgres>,
    request: PrepareRequest<'_>,
    not_after: Option<DateTime<Utc>>,
) -> Result<(OutboxOperation, bool), String> {
    ensure_tenant_context_tx(tx, request.company_id).await?;
    let bead_id = request.bead_id.trim();
    let actor = request.actor.trim();
    let key = request.idempotency_key.trim();
    if bead_id.is_empty() || bead_id.len() > 128 || actor.is_empty() || !valid_key(key) {
        return Err("invalid outbox identity".into());
    }
    let hash = request_hash(&request);
    // Acquire the canonical shared task lock before any outbox-specific row.
    // Embedded callers may already hold this same lock; PostgreSQL row locks
    // are transaction-owned, so the ordering remains task -> outbox.
    let (task_state, terminal_run_id, _terminal_generation) =
        lock_task_context_tx(tx, request.company_id, request.task_id)
            .await?
            .ok_or_else(|| "task_not_found".to_string())?;

    if request.operation == Operation::Close {
        super::world_http::lock_repair_settlement_tx(tx, request.company_id, request.task_id)
            .await
            .map_err(|e| e.to_string())?;
        let valid:bool=sqlx::query_scalar("SELECT company_world_repair_closeable($1,$2,$3) AND company_world_repair_gates_current($1,$2,$3)").bind(request.company_id).bind(request.task_id).bind(request.run_id).fetch_one(&mut **tx).await.map_err(|e|e.to_string())?;
        if !valid {
            return Err("world_repair_verification_stale: close prepare/replay requires current immutable proof".into());
        }
    }
    sqlx::query("SELECT pg_advisory_xact_lock(hashtext($1),hashtext($2))")
        .bind(request.company_id.to_string())
        .bind(format!("bead_outbox:{key}"))
        .execute(&mut **tx)
        .await
        .map_err(|error| error.to_string())?;
    // The task row and tenant/key advisory lock already serialize preparation;
    // callers do not need raw UPDATE authority on the protected outbox ledger.
    if let Some(existing) = sqlx::query_as::<_, OutboxOperation>("SELECT id,company_id,bead_id,task_id,run_id,operation,idempotency_key,request_hash,status,receipt_id,created_by,external_observation,resolution_hash FROM company_bead_outbox_operations WHERE company_id=$1 AND idempotency_key=$2")
        .bind(request.company_id).bind(key).fetch_optional(&mut **tx).await.map_err(|e| e.to_string())? {
        if existing.request_hash != hash { return Err("idempotency key is bound to a different Beads operation".into()); }
        if request.operation == Operation::Close {
            let current:bool=sqlx::query_scalar("SELECT company_world_repair_operation_current($1,$2)").bind(request.company_id).bind(existing.id).fetch_one(&mut **tx).await.map_err(|e|e.to_string())?;
            if !current {return Err("world_repair_verification_stale: prepared operation proof is stale".into());}
        }
        return Ok((existing, false));
    }
    if request.operation == Operation::Close {
        super::world_http::lock_repair_settlement_tx(tx, request.company_id, request.task_id)
            .await
            .map_err(|e| e.to_string())?;
        let closeable: bool = sqlx::query_scalar("SELECT company_world_repair_closeable($1,$2,$3) AND company_world_repair_gates_current($1,$2,$3)")
            .bind(request.company_id)
            .bind(request.task_id)
            .bind(request.run_id)
            .fetch_one(&mut **tx)
            .await
            .map_err(|e| e.to_string())?;
        if !closeable {
            return Err("world_repair_verification_required: current accepted regression and canonical verifier receipt required".into());
        }
        let linked = exact_link_exists_tx(tx, request.company_id, bead_id, request.task_id).await?;
        if !linked {
            return Err("operation refused: bead is not linked to this Company OS task".into());
        }
        if task_state != "close_pending" {
            return Err("close refused: task is not awaiting external close settlement".into());
        }
        let run_id = request
            .run_id
            .ok_or_else(|| "close refused: correlated successful run_id is required".to_string())?;
        if terminal_run_id != Some(run_id) {
            return Err("close refused: run_id is not the task's current terminal run".into());
        }
        let ready = close_readiness_tx(tx, request.company_id, bead_id)
            .await
            .map_err(|e| e.to_string())?;
        if !ready.ready {
            return Err("close refused: no successful correlated run receipt".into());
        }
        let exact_run: bool = sqlx::query_scalar(
            "SELECT EXISTS(SELECT 1 FROM bead_task_correlations WHERE company_id=$1 AND bead_id=$2 AND task_id=$3 AND run_id=$4 AND phase='completed' AND outcome='success' AND receipt_id IS NOT NULL)",
        )
        .bind(request.company_id)
        .bind(bead_id)
        .bind(request.task_id)
        .bind(run_id)
        .fetch_one(&mut **tx)
        .await
        .map_err(|error| error.to_string())?;
        if !exact_run {
            return Err(
                "close refused: run_id is not the successful correlated run receipt".into(),
            );
        }
    }
    if request.operation == Operation::Claim {
        if task_state != "open" {
            return Err("claim_task_not_open".into());
        }
        if !exact_link_exists_tx(tx, request.company_id, bead_id, request.task_id).await? {
            return Err("bead_task_not_linked".into());
        }
    }
    let (operation_id, created): (Uuid, bool) = sqlx::query_as(
        r#"SELECT operation_id,created FROM company_runtime_prepare_outbox(
               $1,$2,$3,$4,$5,$6,$7,NULL,$8
           )"#,
    )
    .bind(request.company_id)
    .bind(bead_id)
    .bind(request.task_id)
    .bind(request.run_id)
    .bind(request.operation.as_str())
    .bind(key)
    .bind(actor)
    .bind(not_after)
    .fetch_optional(&mut **tx)
    .await
    .map_err(|error| error.to_string())?
    .ok_or_else(|| format!("{}_offer_expired", request.operation.as_str()))?;
    let row: OutboxOperation = sqlx::query_as(
        "SELECT id,company_id,bead_id,task_id,run_id,operation,idempotency_key,request_hash,status,receipt_id,created_by,external_observation,resolution_hash FROM company_bead_outbox_operations WHERE company_id=$1 AND id=$2",
    )
    .bind(request.company_id)
    .bind(operation_id)
    .fetch_one(&mut **tx)
    .await
    .map_err(|error| error.to_string())?;
    if request.operation == Operation::Close {
        sqlx::query("INSERT INTO company_world_repair_close_bindings(company_id,operation_id,episode_id,generation,verification_id,report_sha256,run_id) SELECT e.company_id,$2,e.id,e.generation,e.verification_id,v.report_sha256,e.verifier_run_id FROM company_world_repair_episodes e JOIN company_world_repair_verifications v ON v.company_id=e.company_id AND v.id=e.verification_id WHERE e.company_id=$1 AND e.task_id=$3 AND e.verifier_run_id=$4 ON CONFLICT DO NOTHING").bind(request.company_id).bind(operation_id).bind(request.task_id).bind(request.run_id).execute(&mut **tx).await.map_err(|e|e.to_string())?;
    }
    Ok((row, created))
}

#[cfg(test)]
async fn prepare_operation(
    pool: &PgPool,
    request: PrepareRequest<'_>,
) -> Result<(OutboxOperation, bool), String> {
    let mut tx = company_os_core::database::begin_tenant_transaction(pool, request.company_id)
        .await
        .map_err(|error| error.to_string())?;
    let result = prepare_operation_tx(&mut tx, request, None).await?;
    tx.commit().await.map_err(|error| error.to_string())?;
    Ok(result)
}

pub(crate) async fn prepare_close_tx(
    tx: &mut Transaction<'_, Postgres>,
    request: PrepareRequest<'_>,
    not_after: Option<DateTime<Utc>>,
) -> Result<(OutboxOperation, bool), String> {
    if request.operation != Operation::Close {
        return Err("embedded close preparation supports close only".into());
    }
    prepare_operation_tx(tx, request, not_after).await
}

#[cfg(test)]
pub(crate) async fn prepare(
    pool: &PgPool,
    request: PrepareRequest<'_>,
) -> Result<(OutboxOperation, bool), String> {
    prepare_operation(pool, request).await
}

pub async fn begin_execution(
    pool: &PgPool,
    company_id: Uuid,
    operation_id: Uuid,
    execution_key: &str,
    executor_identity: &str,
    executor_version: &str,
) -> Result<(ExecutionAttempt, bool), String> {
    let execution_key = execution_key.trim();
    let executor_identity = executor_identity.trim();
    let executor_version = executor_version.trim();
    if !valid_key(execution_key)
        || !valid_identity(executor_identity, 128)
        || !valid_identity(executor_version, 64)
    {
        return Err("invalid execution identity".into());
    }
    let mut tx = company_os_core::database::begin_tenant_transaction(pool, company_id)
        .await
        .map_err(|error| error.to_string())?;
    let operation:Option<(Uuid,String)>=sqlx::query_as("SELECT task_id,operation FROM company_bead_outbox_operations WHERE company_id=$1 AND id=$2").bind(company_id).bind(operation_id).fetch_optional(&mut *tx).await.map_err(|e|e.to_string())?;
    if let Some((task, kind)) = operation {
        lock_task_context_tx(&mut tx, company_id, task).await?;
        if kind == "claim" {
            super::world_http::lock_repair_settlement_tx(&mut tx, company_id, task)
                .await
                .map_err(|e| e.to_string())?;
            let current: bool =
                sqlx::query_scalar("SELECT company_world_repair_claim_current($1,$2)")
                    .bind(company_id)
                    .bind(operation_id)
                    .fetch_one(&mut *tx)
                    .await
                    .map_err(|e| e.to_string())?;
            if !current {
                return Err(
                    "world_repair_claim_stale: current reviewed builder/policy binding required"
                        .into(),
                );
            }
        }
        if kind == "close" {
            super::world_http::lock_repair_settlement_tx(&mut tx, company_id, task)
                .await
                .map_err(|e| e.to_string())?;
            let valid: bool =
                sqlx::query_scalar("SELECT company_world_repair_operation_current($1,$2)")
                    .bind(company_id)
                    .bind(operation_id)
                    .fetch_one(&mut *tx)
                    .await
                    .map_err(|e| e.to_string())?;
            if !valid {
                return Err(
                    "world_repair_verification_stale: external execution/replay refused".into(),
                );
            }
        }
    }
    let (attempt_id, created): (Option<Uuid>, bool) = sqlx::query_as(
        r#"SELECT attempt_id,created
           FROM company_executor_begin_outbox($1,$2,$3,$4,$5)"#,
    )
    .bind(company_id)
    .bind(operation_id)
    .bind(execution_key)
    .bind(executor_identity)
    .bind(executor_version)
    .fetch_one(&mut *tx)
    .await
    .map_err(|error| error.to_string())?;
    let Some(attempt_id) = attempt_id else {
        tx.commit()
            .await
            .map_err(|error| format!("commit executor refusal transaction failed: {error}"))?;
        return Err(
            "randomized canary claim execution was refused because an exploration kill control is active"
                .into(),
        );
    };
    let attempt: ExecutionAttempt = sqlx::query_as(
        "SELECT id,operation_id,attempt_number,execution_key,executor_identity,executor_version,expected_before,expected_after,started_at FROM company_bead_outbox_attempts WHERE id=$1 AND operation_id=$2",
    )
    .bind(attempt_id)
    .bind(operation_id)
    .fetch_one(&mut *tx)
    .await
    .map_err(|error| error.to_string())?;
    tx.commit().await.map_err(|error| error.to_string())?;
    Ok((attempt, created))
}

fn validate_observation(observation: &ExecutionObservation) -> Result<(), String> {
    const CLASSIFICATIONS: &[&str] = &[
        "applied",
        "refused",
        "ambiguous",
        "command_failed",
        "gate_failed",
        "stale_claim",
        "revoked_claim",
        "lost_success",
    ];
    const EXTERNAL_STATUSES: &[&str] = &[
        "open",
        "in_progress",
        "blocked",
        "closed",
        "missing",
        "unknown",
    ];
    if !CLASSIFICATIONS.contains(&observation.classification.as_str()) {
        return Err("invalid execution classification".into());
    }
    if observation
        .external_status
        .as_deref()
        .is_some_and(|status| !EXTERNAL_STATUSES.contains(&status))
    {
        return Err("invalid external Bead status".into());
    }
    if observation.result_digest.is_none() {
        return Err("execution observation requires a result digest".into());
    }
    if observation.classification == "gate_failed" && observation.gate_evidence_digest.is_none() {
        return Err("gate failure requires a gate evidence digest".into());
    }
    for digest in [
        observation.result_digest.as_deref(),
        observation.gate_evidence_digest.as_deref(),
    ]
    .into_iter()
    .flatten()
    {
        if !valid_digest(digest) {
            return Err("execution evidence digest must be lowercase SHA-256".into());
        }
    }
    Ok(())
}

pub async fn settle_execution(
    pool: &PgPool,
    company_id: Uuid,
    operation_id: Uuid,
    observation: ExecutionObservation,
) -> Result<(OutboxOperation, bool), String> {
    validate_observation(&observation)?;
    let mut tx = company_os_core::database::begin_tenant_transaction(pool, company_id)
        .await
        .map_err(|error| error.to_string())?;
    let context: Option<(Uuid,Option<Uuid>,String)> = sqlx::query_as("SELECT task_id,run_id,operation FROM company_bead_outbox_operations WHERE company_id=$1 AND id=$2").bind(company_id).bind(operation_id).fetch_optional(&mut *tx).await.map_err(|e|e.to_string())?;
    if let Some((task, run, operation)) = context {
        lock_task_context_tx(&mut tx, company_id, task).await?;
        if operation == "claim" {
            super::world_http::lock_repair_settlement_tx(&mut tx, company_id, task)
                .await
                .map_err(|e| e.to_string())?;
            if matches!(
                observation.classification.as_str(),
                "applied" | "lost_success"
            ) {
                let current: bool =
                    sqlx::query_scalar("SELECT company_world_repair_claim_current($1,$2)")
                        .bind(company_id)
                        .bind(operation_id)
                        .fetch_one(&mut *tx)
                        .await
                        .map_err(|e| e.to_string())?;
                if !current {
                    return Err("world_repair_claim_stale: external readback cannot settle stale builder authority".into());
                }
            }
        }
        if operation == "close" {
            super::world_http::lock_repair_settlement_tx(&mut tx, company_id, task)
                .await
                .map_err(|e| e.to_string())?;
        }
        if operation == "close"
            && matches!(
                observation.classification.as_str(),
                "applied" | "lost_success"
            )
        {
            let valid: bool =
                sqlx::query_scalar("SELECT company_world_repair_operation_current($1,$2)")
                    .bind(company_id)
                    .bind(operation_id)
                    .fetch_one(&mut *tx)
                    .await
                    .map_err(|e| e.to_string())?;
            if !valid {
                return Err(
                    "world_repair_verification_stale: immutable close binding changed".into(),
                );
            }
        }
        if operation == "close"
            && matches!(
                observation.classification.as_str(),
                "applied" | "lost_success"
            )
        {
            let valid: bool = sqlx::query_scalar("SELECT company_world_repair_closeable($1,$2,$3) AND company_world_repair_gates_current($1,$2,$3)")
                .bind(company_id)
                .bind(task)
                .bind(run)
                .fetch_one(&mut *tx)
                .await
                .map_err(|e| e.to_string())?;
            if !valid {
                return Err("world_repair_verification_stale: external close requires reconciliation and governed reopen".into());
            }
        }
    }
    let (status, recorded): (String, bool) = sqlx::query_as(
        r#"SELECT status,recorded FROM company_executor_settle_outbox(
               $1,$2,$3,$4,$5,$6,$7
           )"#,
    )
    .bind(company_id)
    .bind(operation_id)
    .bind(&observation.classification)
    .bind(&observation.external_status)
    .bind(observation.exit_code)
    .bind(&observation.result_digest)
    .bind(&observation.gate_evidence_digest)
    .fetch_one(&mut *tx)
    .await
    .map_err(|error| error.to_string())?;
    let row: OutboxOperation = sqlx::query_as(
        "SELECT id,company_id,bead_id,task_id,run_id,operation,idempotency_key,request_hash,status,receipt_id,created_by,external_observation,resolution_hash FROM company_bead_outbox_operations WHERE id=$1 AND company_id=$2",
    )
    .bind(operation_id)
    .bind(company_id)
    .fetch_one(&mut *tx)
    .await
    .map_err(|error| error.to_string())?;
    if row.status != status {
        return Err("settlement procedure returned a stale operation status".into());
    }
    if recorded && row.operation == "close" && row.status == "applied" {
        let run_id = row
            .run_id
            .ok_or_else(|| "applied close is missing its terminal run".to_string())?;
        super::agent_runs::feedback_learning::derive_for_published_run_tx(
            &mut tx, company_id, run_id,
        )
        .await
        .map_err(|error| error.to_string())?;
    }
    tx.commit().await.map_err(|error| error.to_string())?;
    Ok((row, recorded))
}

#[derive(Deserialize)]
struct PrepareBody {
    bead_id: String,
    task_id: Uuid,
    #[serde(default)]
    run_id: Option<Uuid>,
    operation: String,
    idempotency_key: String,
    // Retained for wire compatibility; attribution comes only from verified admission.
    #[serde(default, rename = "actor")]
    _actor: Option<String>,
}
#[derive(Deserialize)]
struct BeginBody {
    execution_key: String,
    executor_version: String,
}
#[derive(Deserialize)]
struct ExecutorHeartbeatBody {
    instance_id: String,
    #[serde(default)]
    error: Option<String>,
}
#[derive(Deserialize)]
struct OutboxQuery {
    #[serde(default)]
    status: Option<String>,
    #[serde(default)]
    operation: Option<String>,
    #[serde(default)]
    limit: Option<i64>,
}

#[derive(Clone, Debug, Serialize, sqlx::FromRow)]
struct OutboxEvent {
    sequence: i64,
    kind: String,
    detail: sqlx::types::Json<Value>,
    created_at: DateTime<Utc>,
}

#[derive(Clone, Debug, Serialize, sqlx::FromRow)]
struct AttemptResult {
    attempt_id: Uuid,
    classification: String,
    external_status: Option<String>,
    exit_code: Option<i32>,
    result_digest: Option<String>,
    gate_evidence_digest: Option<String>,
    detail: sqlx::types::Json<Value>,
    recorded_at: DateTime<Utc>,
}

fn operation(value: &str) -> Option<Operation> {
    match value.trim() {
        "claim" => Some(Operation::Claim),
        "close" => Some(Operation::Close),
        _ => None,
    }
}
fn api_error(status: StatusCode, error: impl Into<String>) -> (StatusCode, Json<Value>) {
    (status, Json(json!({"error":error.into()})))
}

/// Only the server-side Console adapter may attest an observed `br` outcome.
/// A principal can request intent, but must never be able to forge settlement.
pub(crate) fn trusted_executor(headers: &HeaderMap) -> bool {
    #[cfg(test)]
    if headers
        .get("x-hsm-beads-outbox-executor")
        .and_then(|value| value.to_str().ok())
        == Some("test-beads-executor")
    {
        return true;
    }
    let Ok(expected) = std::env::var("HSM_BEADS_OUTBOX_EXECUTOR_TOKEN") else {
        return false;
    };
    let actual = headers
        .get("x-hsm-beads-outbox-executor")
        .and_then(|v| v.to_str().ok())
        .unwrap_or("");
    !expected.is_empty()
        && actual.len() == expected.len()
        && actual
            .as_bytes()
            .iter()
            .zip(expected.as_bytes())
            .fold(0u8, |acc, (a, b)| acc | (a ^ b))
            == 0
}

/// Bind the server-only executor credential to exactly one configured tenant.
/// The principal token is independently resolved against that tenant below;
/// the shared executor bearer alone is never mutation authority.
pub(crate) fn trusted_executor_for_company(headers: &HeaderMap, company_id: Uuid) -> bool {
    if !trusted_executor(headers) {
        return false;
    }
    #[cfg(test)]
    if headers
        .get("x-hsm-beads-outbox-executor")
        .and_then(|value| value.to_str().ok())
        == Some("test-beads-executor")
    {
        return true;
    }
    std::env::var("HSM_BEADS_OUTBOX_EXECUTOR_COMPANY_ID")
        .ok()
        .and_then(|value| Uuid::parse_str(value.trim()).ok())
        == Some(company_id)
}

/// Read-only credential precheck before contending on a canonical task scope.
/// Mutation callers must still authenticate_executor_tx after taking that scope.
pub(crate) async fn precheck_executor_tx(
    tx: &mut Transaction<'_, Postgres>,
    company_id: Uuid,
    headers: &HeaderMap,
) -> Result<(), (StatusCode, Json<Value>)> {
    if !trusted_executor_for_company(headers, company_id) {
        return Err(api_error(
            StatusCode::UNAUTHORIZED,
            "company-bound Beads executor credential required",
        ));
    }
    super::work_package_governance::precheck_company_agent_principal_tx(tx, company_id, headers)
        .await
}

pub(crate) async fn authenticate_executor_tx(
    tx: &mut Transaction<'_, Postgres>,
    company_id: Uuid,
    headers: &HeaderMap,
) -> Result<AuthenticatedCompanyAgent, (StatusCode, Json<Value>)> {
    if !trusted_executor_for_company(headers, company_id) {
        return Err(api_error(
            StatusCode::UNAUTHORIZED,
            "company-bound Beads executor credential required",
        ));
    }
    require_company_agent_principal_tx(tx, company_id, headers).await
}

/// Whether `principal` may operate the outbox: a human-run owner/admin agent,
/// or the enrolled worker. The worker counts only on the executor lane: its
/// token alone, without the host executor credential, is worth nothing.
async fn holds_outbox_authority_tx(
    tx: &mut Transaction<'_, Postgres>,
    company_id: Uuid,
    principal: &str,
    executor_lane: bool,
) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar(
        r#"SELECT EXISTS(SELECT 1 FROM company_agents WHERE company_id=$1 AND name=$2 AND status='active'
             AND ((lower(role) IN ('owner','admin') AND adapter_type IS NULL)
                  OR ($3 AND role='worker' AND adapter_type=$4)))"#,
    )
    .bind(company_id)
    .bind(principal)
    .bind(executor_lane)
    .bind(enrollment::WORKER_ADAPTER)
    .fetch_one(&mut **tx)
    .await
}

/// The only guarded mutations the enrolled worker may send without a
/// delegation. Each handler authenticates the executor again in its own
/// transaction. Everything else stays refused, so a stolen worker token is
/// still useless for ordinary company work.
const WORKER_ROUTES: [&str; 3] = [
    "beads/projection/apply",
    "flywheel/bead-evidence",
    "flywheel/projection-reconciliation-events",
];

/// Central-guard exemption from the delegation requirement, for the enrolled
/// worker on the executor lane and exactly [`WORKER_ROUTES`].
pub(crate) async fn worker_needs_no_delegation_tx(
    tx: &mut Transaction<'_, Postgres>,
    company_id: Uuid,
    principal: &str,
    headers: &HeaderMap,
    path: &str,
) -> Result<bool, sqlx::Error> {
    let listed = path
        .strip_prefix(&format!("/api/company/companies/{company_id}/"))
        .is_some_and(|route| WORKER_ROUTES.contains(&route));
    if !listed || !trusted_executor_for_company(headers, company_id) {
        return Ok(false);
    }
    enrollment::is_active_worker_tx(tx, company_id, principal).await
}

async fn authenticate_executor(
    st: &ConsoleState,
    company_id: Uuid,
    headers: &HeaderMap,
) -> Result<AuthenticatedCompanyAgent, (StatusCode, Json<Value>)> {
    let Some(pool) = st.company_db.as_ref() else {
        return Err(no_db());
    };
    let mut tx = company_os_core::database::begin_tenant_transaction(pool, company_id)
        .await
        .map_err(|error| api_error(StatusCode::INTERNAL_SERVER_ERROR, error.to_string()))?;
    let executor = authenticate_executor_tx(&mut tx, company_id, headers).await?;
    tx.commit()
        .await
        .map_err(|error| api_error(StatusCode::INTERNAL_SERVER_ERROR, error.to_string()))?;
    Ok(executor)
}

async fn post_prepare(
    State(st): State<ConsoleState>,
    Path(company_id): Path<Uuid>,
    headers: HeaderMap,
    Extension(admission): Extension<super::http_api::VerifiedMutationAdmission>,
    Json(body): Json<PrepareBody>,
) -> Result<(StatusCode, Json<Value>), (StatusCode, Json<Value>)> {
    let Some(pool) = st.company_db.as_ref() else {
        return Err(no_db());
    };
    let kind = operation(&body.operation)
        .ok_or_else(|| api_error(StatusCode::BAD_REQUEST, "operation must be claim or close"))?;
    let mut tx = company_os_core::database::begin_tenant_transaction(pool, company_id)
        .await
        .map_err(|e| api_error(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;
    admission.require_company(company_id)?;
    super::http_api::lock_mutation_authority_tx(
        &mut tx,
        company_id,
        super::work_package_governance::SCOPE_TASKS,
    )
    .await?;
    let (actor, _) = super::http_api::revalidate_mutation_admission_tx(
        &mut tx,
        &headers,
        &admission,
        super::work_package_governance::SCOPE_TASKS,
    )
    .await?;
    if kind == Operation::Claim {
        return Err(api_error(
            StatusCode::CONFLICT,
            "claim preparation requires the governed /flywheel/claim-offers endpoint",
        ));
    }
    let (row, created) = prepare_close_tx(
        &mut tx,
        PrepareRequest {
            company_id,
            bead_id: &body.bead_id,
            task_id: body.task_id,
            run_id: body.run_id,
            operation: kind,
            idempotency_key: &body.idempotency_key,
            actor: &actor,
        },
        None,
    )
    .await
    .map_err(|e| api_error(StatusCode::CONFLICT, e))?;
    tx.commit()
        .await
        .map_err(|e| api_error(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;
    Ok((
        if created {
            StatusCode::CREATED
        } else {
            StatusCode::OK
        },
        Json(json!({"operation":row,"created":created})),
    ))
}

// Called only after the effect transaction has returned and rolled back.
async fn record_operation_refusal(
    st: &ConsoleState,
    pool: &PgPool,
    company_id: Uuid,
    operation_id: Uuid,
    error: String,
) -> (StatusCode, Json<Value>) {
    let refusal = api_error(StatusCode::CONFLICT, error);
    if let Ok(mut tx) = company_os_core::database::begin_tenant_transaction(pool, company_id).await
    {
        let task: Option<Uuid> = sqlx::query_scalar(
            "SELECT task_id FROM company_bead_outbox_operations WHERE company_id=$1 AND id=$2",
        )
        .bind(company_id)
        .bind(operation_id)
        .fetch_optional(&mut *tx)
        .await
        .ok()
        .flatten();
        drop(tx);
        if let Some(task_id) = task {
            super::http_worker::record_dispatch_refusal(
                st,
                company_id,
                task_id,
                None,
                hsm_agent_runtime::RuntimeSurface::Console,
                refusal.0,
                &refusal.1 .0,
                Some(json!({"operation_id":operation_id,"boundary":"beads_outbox"})),
            )
            .await;
        }
    }
    refusal
}

async fn post_observe(
    State(st): State<ConsoleState>,
    Path((company_id, operation_id)): Path<(Uuid, Uuid)>,
    headers: HeaderMap,
    Json(body): Json<ExecutionObservation>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let executor = authenticate_executor(&st, company_id, &headers).await?;
    let Some(pool) = st.company_db_executor.as_ref() else {
        return Err(no_db());
    };
    let (row, recorded) = match settle_execution(pool, company_id, operation_id, body).await {
        Ok(result) => result,
        Err(error) => {
            return Err(record_operation_refusal(&st, pool, company_id, operation_id, error).await)
        }
    };
    Ok(Json(
        json!({"operation":row,"recorded":recorded,"executor":executor.actor}),
    ))
}

async fn post_reconcile(
    State(st): State<ConsoleState>,
    Path((company_id, operation_id)): Path<(Uuid, Uuid)>,
    headers: HeaderMap,
    Json(body): Json<ExecutionObservation>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let executor = authenticate_executor(&st, company_id, &headers).await?;
    if !matches!(
        body.classification.as_str(),
        "lost_success" | "refused" | "gate_failed" | "stale_claim" | "revoked_claim"
    ) {
        return Err(api_error(
            StatusCode::BAD_REQUEST,
            "reconciliation requires a definitive observed outcome",
        ));
    }
    let Some(pool) = st.company_db_reconciliation.as_ref() else {
        return Err(no_db());
    };
    let (row, recorded) = match settle_execution(pool, company_id, operation_id, body).await {
        Ok(result) => result,
        Err(error) => {
            return Err(record_operation_refusal(&st, pool, company_id, operation_id, error).await)
        }
    };
    Ok(Json(
        json!({"operation":row,"recorded":recorded,"reconciled":true,"executor":executor.actor}),
    ))
}

async fn post_begin(
    State(st): State<ConsoleState>,
    Path((company_id, operation_id)): Path<(Uuid, Uuid)>,
    headers: HeaderMap,
    Json(body): Json<BeginBody>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let executor = authenticate_executor(&st, company_id, &headers).await?;
    let Some(pool) = st.company_db_executor.as_ref() else {
        return Err(no_db());
    };
    let (attempt, created) = match begin_execution(
        pool,
        company_id,
        operation_id,
        &body.execution_key,
        &executor.actor,
        &body.executor_version,
    )
    .await
    {
        Ok(result) => result,
        Err(error) => {
            return Err(record_operation_refusal(&st, pool, company_id, operation_id, error).await)
        }
    };
    let mut status_tx = company_os_core::database::begin_tenant_transaction(pool, company_id)
        .await
        .map_err(|error| api_error(StatusCode::INTERNAL_SERVER_ERROR, error.to_string()))?;
    let operation_status: String = sqlx::query_scalar(
        "SELECT status FROM company_bead_outbox_operations WHERE company_id=$1 AND id=$2",
    )
    .bind(company_id)
    .bind(operation_id)
    .fetch_one(&mut *status_tx)
    .await
    .map_err(|error| api_error(StatusCode::INTERNAL_SERVER_ERROR, error.to_string()))?;
    status_tx
        .commit()
        .await
        .map_err(|error| api_error(StatusCode::INTERNAL_SERVER_ERROR, error.to_string()))?;
    Ok(Json(
        json!({"attempt":attempt,"created":created,"operation_status":operation_status,"executor":executor.actor}),
    ))
}

async fn post_executor_heartbeat(
    State(st): State<ConsoleState>,
    Path(company_id): Path<Uuid>,
    headers: HeaderMap,
    Json(body): Json<ExecutorHeartbeatBody>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let executor = authenticate_executor(&st, company_id, &headers).await?;
    let instance_id = body.instance_id.trim();
    let error = body
        .error
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty());
    if !valid_key(instance_id)
        || error.is_some_and(|value| value.len() > 512 || value.chars().any(char::is_control))
    {
        return Err(api_error(
            StatusCode::BAD_REQUEST,
            "bounded Beads executor heartbeat required",
        ));
    }
    super::worker_supervisor::external_heartbeat("beads-outbox-executor", instance_id, error);
    Ok(Json(json!({
        "schema":"company_os.beads_executor_heartbeat.v1",
        "company_id":company_id,
        "executor":executor.actor,
        "accepted":true,
    })))
}

async fn require_operator(
    st: &ConsoleState,
    pool: &PgPool,
    company_id: Uuid,
    headers: &HeaderMap,
) -> Result<String, (StatusCode, Json<Value>)> {
    let mut tx = company_os_core::database::begin_tenant_transaction(pool, company_id)
        .await
        .map_err(|error| api_error(StatusCode::INTERNAL_SERVER_ERROR, error.to_string()))?;
    let (principal, auth) =
        resolve_principal_read_only_tx(&mut tx, company_id, headers, "", "operator").await?;
    if auth.is_none() {
        return Err(api_error(
            StatusCode::UNAUTHORIZED,
            "authenticated owner/admin principal required",
        ));
    }
    let executor_lane = trusted_executor_for_company(headers, company_id);
    let authorized = holds_outbox_authority_tx(&mut tx, company_id, &principal, executor_lane)
        .await
        .map_err(|error| api_error(StatusCode::INTERNAL_SERVER_ERROR, error.to_string()))?;
    if !authorized {
        let refusal = (
            StatusCode::FORBIDDEN,
            Json(json!({
                "error": "active owner/admin principal required",
                "code": "owner_admin_principal_required",
            })),
        );
        if let Err(error) = tx.rollback().await {
            tracing::warn!(%company_id, %error, "bead outbox operator refusal rollback failed");
        }
        super::http_worker::record_governance_refusal(
            st,
            company_id,
            &principal,
            "bead_outbox_operator_refused",
            "company",
            company_id.to_string(),
            refusal.0,
            &refusal.1 .0,
        )
        .await;
        return Err(refusal);
    }
    tx.commit()
        .await
        .map_err(|error| api_error(StatusCode::INTERNAL_SERVER_ERROR, error.to_string()))?;
    Ok(principal)
}

async fn get_operations(
    State(st): State<ConsoleState>,
    Path(company_id): Path<Uuid>,
    headers: HeaderMap,
    Query(query): Query<OutboxQuery>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let Some(pool) = st.company_db_read_only.as_ref() else {
        return Err(no_db());
    };
    let principal = require_operator(&st, pool, company_id, &headers).await?;
    let mut tx = company_os_core::database::begin_tenant_transaction(pool, company_id)
        .await
        .map_err(|error| api_error(StatusCode::INTERNAL_SERVER_ERROR, error.to_string()))?;
    let status = query.status.as_deref().map(str::trim).filter(|value| {
        matches!(
            *value,
            "prepared" | "executing" | "applied" | "reconciliation_required" | "refused"
        )
    });
    if query.status.is_some() && status.is_none() {
        return Err(api_error(StatusCode::BAD_REQUEST, "invalid status filter"));
    }
    let operation = query
        .operation
        .as_deref()
        .map(str::trim)
        .filter(|value| matches!(*value, "claim" | "close"));
    if query.operation.is_some() && operation.is_none() {
        return Err(api_error(
            StatusCode::BAD_REQUEST,
            "invalid operation filter",
        ));
    }
    let rows: Vec<OutboxOperation> = sqlx::query_as(
        r#"SELECT id,company_id,bead_id,task_id,run_id,operation,idempotency_key,request_hash,status,receipt_id,created_by,external_observation,resolution_hash
           FROM company_bead_outbox_operations
           WHERE company_id=$1 AND ($2::text IS NULL OR status=$2) AND ($3::text IS NULL OR operation=$3) AND (status NOT IN ('prepared','executing') OR operation<>'close' OR company_world_repair_operation_current(company_id,id))
           ORDER BY created_at DESC,id DESC LIMIT $4"#,
    )
    .bind(company_id)
    .bind(status)
    .bind(operation)
    .bind(query.limit.unwrap_or(50).clamp(1, 100))
    .fetch_all(&mut *tx)
    .await
    .map_err(|error| api_error(StatusCode::INTERNAL_SERVER_ERROR, error.to_string()))?;
    tx.commit()
        .await
        .map_err(|error| api_error(StatusCode::INTERNAL_SERVER_ERROR, error.to_string()))?;
    Ok(Json(json!({
        "schema":"company_os.bead_outbox_list.v1",
        "company_id":company_id,
        "principal":principal,
        "operations":rows,
        "bounded":true,
    })))
}

async fn get_operation_detail(
    State(st): State<ConsoleState>,
    Path((company_id, operation_id)): Path<(Uuid, Uuid)>,
    headers: HeaderMap,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let Some(pool) = st.company_db_read_only.as_ref() else {
        return Err(no_db());
    };
    let principal = require_operator(&st, pool, company_id, &headers).await?;
    let mut tx = company_os_core::database::begin_tenant_transaction(pool, company_id)
        .await
        .map_err(|error| api_error(StatusCode::INTERNAL_SERVER_ERROR, error.to_string()))?;
    let operation: OutboxOperation = sqlx::query_as(
        "SELECT id,company_id,bead_id,task_id,run_id,operation,idempotency_key,request_hash,status,receipt_id,created_by,external_observation,resolution_hash FROM company_bead_outbox_operations WHERE company_id=$1 AND id=$2",
    )
    .bind(company_id)
    .bind(operation_id)
    .fetch_optional(&mut *tx)
    .await
    .map_err(|error| api_error(StatusCode::INTERNAL_SERVER_ERROR, error.to_string()))?
    .ok_or_else(|| api_error(StatusCode::NOT_FOUND, "operation not found"))?;
    let attempts: Vec<ExecutionAttempt> = sqlx::query_as(
        "SELECT id,operation_id,attempt_number,execution_key,executor_identity,executor_version,expected_before,expected_after,started_at FROM company_bead_outbox_attempts WHERE operation_id=$1 ORDER BY attempt_number LIMIT 20",
    )
    .bind(operation_id)
    .fetch_all(&mut *tx)
    .await
    .map_err(|error| api_error(StatusCode::INTERNAL_SERVER_ERROR, error.to_string()))?;
    let results: Vec<AttemptResult> = sqlx::query_as(
        "SELECT attempt_id,classification,external_status,exit_code,result_digest,gate_evidence_digest,detail,recorded_at FROM company_bead_outbox_attempt_results WHERE attempt_id IN (SELECT id FROM company_bead_outbox_attempts WHERE operation_id=$1) ORDER BY recorded_at LIMIT 20",
    )
    .bind(operation_id)
    .fetch_all(&mut *tx)
    .await
    .map_err(|error| api_error(StatusCode::INTERNAL_SERVER_ERROR, error.to_string()))?;
    let events: Vec<OutboxEvent> = sqlx::query_as(
        "SELECT sequence,kind,detail,created_at FROM company_bead_outbox_events WHERE operation_id=$1 ORDER BY sequence LIMIT 100",
    )
    .bind(operation_id)
    .fetch_all(&mut *tx)
    .await
    .map_err(|error| api_error(StatusCode::INTERNAL_SERVER_ERROR, error.to_string()))?;
    tx.commit()
        .await
        .map_err(|error| api_error(StatusCode::INTERNAL_SERVER_ERROR, error.to_string()))?;
    // The shared acknowledgement-ladder reading of this operation's status.
    // `null` for `reconciliation_required`: the outcome is unknown until
    // reconciliation runs, and the ladder refuses to guess.
    let ack = company_os_core::ack::AckLevel::from_outbox_status(&operation.status)
        .map(company_os_core::ack::AckLevel::slug);
    Ok(Json(json!({
        "schema":"company_os.bead_outbox_detail.v1",
        "principal":principal,
        "operation":operation,
        "ack":ack,
        "attempts":attempts,
        "results":results,
        "events":events,
        "bounded":true,
    })))
}

pub fn router() -> Router<ConsoleState> {
    Router::new()
        .merge(enrollment::router())
        .merge(projection::router())
        .route(
            "/api/company/companies/:company_id/beads/outbox",
            get(get_operations),
        )
        .route(
            "/api/company/companies/:company_id/beads/outbox/prepare",
            post(post_prepare),
        )
        .route(
            "/api/company/companies/:company_id/beads/outbox/heartbeat",
            post(post_executor_heartbeat),
        )
        .route(
            "/api/company/companies/:company_id/beads/outbox/:operation_id",
            get(get_operation_detail),
        )
        .route(
            "/api/company/companies/:company_id/beads/outbox/:operation_id/begin",
            post(post_begin),
        )
        .route(
            "/api/company/companies/:company_id/beads/outbox/:operation_id/observe",
            post(post_observe),
        )
        .route(
            "/api/company/companies/:company_id/beads/outbox/:operation_id/reconcile",
            post(post_reconcile),
        )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::company_os::bead_correlation::{link_bead_to_task, stamp_completion};

    async fn seed(pool: &PgPool, slug: &str) -> (Uuid, Uuid) {
        let company_id: Uuid = sqlx::query_scalar(
            "INSERT INTO companies(slug,display_name) VALUES($1,$1) RETURNING id",
        )
        .bind(slug)
        .fetch_one(pool)
        .await
        .unwrap();
        let task_id: Uuid = sqlx::query_scalar(
            "INSERT INTO tasks(company_id,title,display_number) VALUES($1,'outbox task',1) RETURNING id",
        )
        .bind(company_id)
        .fetch_one(pool)
        .await
        .unwrap();
        (company_id, task_id)
    }

    async fn stage_close_pending(pool: &PgPool, task_id: Uuid, run_id: Uuid) {
        sqlx::query("UPDATE tasks SET state='close_pending',terminal_run_id=$2 WHERE id=$1")
            .bind(task_id)
            .bind(run_id)
            .execute(pool)
            .await
            .unwrap();
    }

    async fn stage_linked_close_run(
        pool: &PgPool,
        company_id: Uuid,
        task_id: Uuid,
        bead_ids: &[&str],
        with_snapshot: bool,
    ) -> Uuid {
        let run_id: Uuid = sqlx::query_scalar(
            "INSERT INTO agent_runs(company_id,task_id,status,external_system) VALUES($1,$2,'settlement_pending','test') RETURNING id",
        )
        .bind(company_id)
        .bind(task_id)
        .fetch_one(pool)
        .await
        .unwrap();
        for bead_id in bead_ids {
            link_bead_to_task(pool, company_id, bead_id, task_id, "test", "owner")
                .await
                .unwrap();
            stamp_completion(pool, company_id, bead_id, run_id, "owner")
                .await
                .unwrap();
        }
        if with_snapshot {
            sqlx::query(
                r#"INSERT INTO task_run_snapshots(
                       task_id,company_id,run_status,finished_at,run_id
                   ) VALUES($1,$2,'settlement_pending',NULL,$3)"#,
            )
            .bind(task_id)
            .bind(company_id)
            .bind(run_id)
            .execute(pool)
            .await
            .unwrap();
        }
        stage_close_pending(pool, task_id, run_id).await;
        run_id
    }

    async fn prepare_started_close(
        pool: &PgPool,
        company_id: Uuid,
        task_id: Uuid,
        bead_id: &str,
        run_id: Uuid,
        suffix: &str,
    ) -> OutboxOperation {
        let (operation, created) = prepare(
            pool,
            PrepareRequest {
                company_id,
                bead_id,
                task_id,
                run_id: Some(run_id),
                operation: Operation::Close,
                idempotency_key: &format!("close-{suffix}"),
                actor: "owner",
            },
        )
        .await
        .unwrap();
        assert!(created);
        let (_, started) = begin_execution(
            pool,
            company_id,
            operation.id,
            &format!("execute-{suffix}"),
            "console",
            "v1",
        )
        .await
        .unwrap();
        assert!(started);
        operation
    }

    fn applied_close_observation() -> ExecutionObservation {
        ExecutionObservation {
            classification: "applied".into(),
            external_status: Some("closed".into()),
            exit_code: Some(0),
            result_digest: Some("a".repeat(64)),
            gate_evidence_digest: Some("b".repeat(64)),
        }
    }

    #[path = "preparation_integrity_tests.rs"]
    mod preparation_integrity_tests;

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn claim_replay_survives_active_task_but_new_claim_is_refused(pool: PgPool) {
        let (company_id, task_id) = seed(&pool, "bead-outbox-active-claim").await;
        for bead_id in ["hsm-claim-replay", "hsm-claim-new"] {
            link_bead_to_task(&pool, company_id, bead_id, task_id, "test", "owner")
                .await
                .unwrap();
        }

        let replay_request = PrepareRequest {
            company_id,
            bead_id: "hsm-claim-replay",
            task_id,
            run_id: None,
            operation: Operation::Claim,
            idempotency_key: "claim-replay-active",
            actor: "owner",
        };
        let (original, created) = prepare(&pool, replay_request.clone()).await.unwrap();
        assert!(created);

        sqlx::query("UPDATE tasks SET state='in_progress' WHERE company_id=$1 AND id=$2")
            .bind(company_id)
            .bind(task_id)
            .execute(&pool)
            .await
            .unwrap();

        let (replay, replay_created) = prepare(&pool, replay_request).await.unwrap();
        assert!(!replay_created);
        assert_eq!(replay.id, original.id);

        let error = prepare(
            &pool,
            PrepareRequest {
                company_id,
                bead_id: "hsm-claim-new",
                task_id,
                run_id: None,
                operation: Operation::Claim,
                idempotency_key: "claim-new-active",
                actor: "owner",
            },
        )
        .await
        .unwrap_err();
        assert_eq!(error, "claim_task_not_open");

        let operation_count: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM company_bead_outbox_operations WHERE company_id=$1",
        )
        .bind(company_id)
        .fetch_one(&pool)
        .await
        .unwrap();
        let receipt_count: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM governance_events WHERE company_id=$1 AND action='authored_bead_outbox_prepared'",
        )
        .bind(company_id)
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(operation_count, 1, "refusal must not write an operation");
        assert_eq!(receipt_count, 1, "replay and refusal must mint no receipt");
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn embedded_claim_replay_survives_active_task_without_a_receipt(pool: PgPool) {
        let (company_id, task_id) = seed(&pool, "bead-outbox-embedded-replay").await;
        link_bead_to_task(
            &pool,
            company_id,
            "hsm-embedded-replay",
            task_id,
            "test",
            "owner",
        )
        .await
        .unwrap();
        let request = PrepareRequest {
            company_id,
            bead_id: "hsm-embedded-replay",
            task_id,
            run_id: None,
            operation: Operation::Claim,
            idempotency_key: "embedded-replay-active",
            actor: "owner",
        };
        let governed_hash = "a".repeat(64);

        let mut create_tx = pool.begin().await.unwrap();
        let (original, created) =
            prepare_claim_tx(&mut create_tx, request.clone(), &governed_hash, None)
                .await
                .unwrap();
        assert!(created);
        create_tx.commit().await.unwrap();
        sqlx::query("UPDATE tasks SET state='in_progress' WHERE company_id=$1 AND id=$2")
            .bind(company_id)
            .bind(task_id)
            .execute(&pool)
            .await
            .unwrap();

        let mut replay_tx = pool.begin().await.unwrap();
        let (replay, replay_created) =
            prepare_claim_tx(&mut replay_tx, request, &governed_hash, None)
                .await
                .unwrap();
        replay_tx.commit().await.unwrap();
        assert!(!replay_created);
        assert_eq!(replay.id, original.id);

        let receipts: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM governance_events WHERE company_id=$1 AND action='authored_bead_outbox_prepared'",
        )
        .bind(company_id)
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(receipts, 1);
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn execution_boundaries_lost_success_and_duplicates_converge(pool: PgPool) {
        let (company_id, task_id) = seed(&pool, "bead-outbox-execution").await;
        link_bead_to_task(
            &pool,
            company_id,
            "hsm-outbox-execution",
            task_id,
            "test",
            "owner",
        )
        .await
        .unwrap();
        let (prepared, _) = prepare(
            &pool,
            PrepareRequest {
                company_id,
                bead_id: "hsm-outbox-execution",
                task_id,
                run_id: None,
                operation: Operation::Claim,
                idempotency_key: "claim-execution",
                actor: "owner",
            },
        )
        .await
        .unwrap();
        assert_eq!(prepared.status, "prepared");
        let before_attempts: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM company_bead_outbox_attempts WHERE operation_id=$1",
        )
        .bind(prepared.id)
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(before_attempts, 0);

        let pool_a = pool.clone();
        let pool_b = pool.clone();
        let (left, right) = tokio::join!(
            begin_execution(
                &pool_a,
                company_id,
                prepared.id,
                "execution-1",
                "console",
                "v1"
            ),
            begin_execution(
                &pool_b,
                company_id,
                prepared.id,
                "execution-1",
                "console",
                "v1"
            )
        );
        let (attempt, left_created) = left.unwrap();
        let (same_attempt, right_created) = right.unwrap();
        assert_ne!(left_created, right_created);
        assert_eq!(attempt.id, same_attempt.id);
        let different_attempt = begin_execution(
            &pool,
            company_id,
            prepared.id,
            "execution-2",
            "console",
            "v1",
        )
        .await
        .unwrap_err();
        assert!(different_attempt.contains("requires reconciliation"));

        let observation = ExecutionObservation {
            classification: "lost_success".into(),
            external_status: Some("in_progress".into()),
            exit_code: None,
            result_digest: Some("a".repeat(64)),
            gate_evidence_digest: None,
        };
        let (applied, recorded) =
            settle_execution(&pool, company_id, prepared.id, observation.clone())
                .await
                .unwrap();
        assert!(recorded);
        assert_eq!(applied.status, "applied");
        let (duplicate, duplicate_recorded) =
            settle_execution(&pool, company_id, prepared.id, observation.clone())
                .await
                .unwrap();
        assert!(!duplicate_recorded);
        assert_eq!(duplicate.id, applied.id);
        let (terminal_attempt, terminal_created) = begin_execution(
            &pool,
            company_id,
            prepared.id,
            "execution-1",
            "console",
            "v1",
        )
        .await
        .unwrap();
        assert!(!terminal_created);
        assert_eq!(terminal_attempt.id, attempt.id);
        let (_, foreign_task) = seed(&pool, "bead-outbox-foreign").await;
        let foreign_company: Uuid = sqlx::query_scalar("SELECT company_id FROM tasks WHERE id=$1")
            .bind(foreign_task)
            .fetch_one(&pool)
            .await
            .unwrap();
        assert!(
            settle_execution(&pool, foreign_company, prepared.id, observation)
                .await
                .unwrap_err()
                .contains("not found")
        );

        let attempts: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM company_bead_outbox_attempts WHERE operation_id=$1",
        )
        .bind(prepared.id)
        .fetch_one(&pool)
        .await
        .unwrap();
        let results: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM company_bead_outbox_attempt_results WHERE attempt_id=$1",
        )
        .bind(attempt.id)
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!((attempts, results), (1, 1));
        assert!(sqlx::query(
            "UPDATE company_bead_outbox_attempts SET executor_version='v2' WHERE id=$1"
        )
        .bind(attempt.id)
        .execute(&pool)
        .await
        .is_err());
        assert!(
            sqlx::query("DELETE FROM company_bead_outbox_attempt_results WHERE attempt_id=$1")
                .bind(attempt.id)
                .execute(&pool)
                .await
                .is_err()
        );
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn typed_failures_are_refused_and_audited(pool: PgPool) {
        let (company_id, task_id) = seed(&pool, "bead-outbox-refusals").await;
        for (index, classification) in [
            "command_failed",
            "gate_failed",
            "stale_claim",
            "revoked_claim",
        ]
        .into_iter()
        .enumerate()
        {
            let bead_id = format!("hsm-outbox-refusal-{index}");
            link_bead_to_task(&pool, company_id, &bead_id, task_id, "test", "owner")
                .await
                .unwrap();
            let (prepared, _) = prepare(
                &pool,
                PrepareRequest {
                    company_id,
                    bead_id: &bead_id,
                    task_id,
                    run_id: None,
                    operation: Operation::Claim,
                    idempotency_key: &format!("refusal-{index}"),
                    actor: "owner",
                },
            )
            .await
            .unwrap();
            begin_execution(
                &pool,
                company_id,
                prepared.id,
                &format!("execute-{index}"),
                "console",
                "v1",
            )
            .await
            .unwrap();
            let (refused, _) = settle_execution(
                &pool,
                company_id,
                prepared.id,
                ExecutionObservation {
                    classification: classification.into(),
                    external_status: Some("unknown".into()),
                    exit_code: Some(1),
                    result_digest: Some(format!("{:064x}", index + 1)),
                    gate_evidence_digest: (classification == "gate_failed").then(|| "b".repeat(64)),
                },
            )
            .await
            .unwrap();
            assert_eq!(refused.status, "refused");
        }
        let classes: Vec<String> = sqlx::query_scalar(
            "SELECT classification FROM company_bead_outbox_attempt_results ORDER BY classification",
        )
        .fetch_all(&pool)
        .await
        .unwrap();
        assert_eq!(classes.len(), 4);
        let events: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM company_bead_outbox_events WHERE kind='refused'",
        )
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(events, 4);
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn operator_queries_are_authenticated_bounded_and_tenant_scoped(pool: PgPool) {
        use crate::company_os::work_package_api::bootstrap_owner_principal;
        use crate::company_os::work_package_governance::PRINCIPAL_TOKEN_HEADER;

        let (company_id, task_id) = seed(&pool, "bead-outbox-operator-query").await;
        link_bead_to_task(
            &pool,
            company_id,
            "hsm-outbox-visible",
            task_id,
            "test",
            "owner",
        )
        .await
        .unwrap();
        let (prepared, _) = prepare(
            &pool,
            PrepareRequest {
                company_id,
                bead_id: "hsm-outbox-visible",
                task_id,
                run_id: None,
                operation: Operation::Claim,
                idempotency_key: "visible-claim",
                actor: "owner",
            },
        )
        .await
        .unwrap();
        let bootstrap = bootstrap_owner_principal(&pool, company_id, true)
            .await
            .unwrap();
        let token = bootstrap["principal_token"].as_str().unwrap();
        let mut headers = HeaderMap::new();
        headers.insert(PRINCIPAL_TOKEN_HEADER, token.parse().unwrap());
        let state = ConsoleState::new("/tmp/hsm-outbox-query".into(), Some(pool.clone()));

        let legacy_claim = post_prepare(
            State(state.clone()),
            Path(company_id),
            headers.clone(),
            Extension(crate::company_os::http_api::VerifiedMutationAdmission {
                company_id,
                actor: "owner".into(),
                platform_authority: false,
            }),
            Json(PrepareBody {
                bead_id: "hsm-outbox-visible".into(),
                task_id,
                run_id: None,
                operation: "claim".into(),
                idempotency_key: "legacy-public-claim".into(),
                _actor: None,
            }),
        )
        .await
        .unwrap_err();
        assert_eq!(legacy_claim.0, StatusCode::CONFLICT);
        assert_eq!(
            legacy_claim.1 .0["error"],
            "claim preparation requires the governed /flywheel/claim-offers endpoint"
        );

        let unauthenticated = get_operations(
            State(state.clone()),
            Path(company_id),
            HeaderMap::new(),
            Query(OutboxQuery {
                status: None,
                operation: None,
                limit: None,
            }),
        )
        .await
        .unwrap_err();
        assert_eq!(unauthenticated.0, StatusCode::UNAUTHORIZED);

        let listed = get_operations(
            State(state.clone()),
            Path(company_id),
            headers.clone(),
            Query(OutboxQuery {
                status: Some("prepared".into()),
                operation: Some("claim".into()),
                limit: Some(1_000),
            }),
        )
        .await
        .unwrap()
        .0;
        assert_eq!(listed["principal"], "owner");
        assert_eq!(listed["bounded"], true);
        assert_eq!(listed["operations"].as_array().unwrap().len(), 1);

        let detail = get_operation_detail(State(state), Path((company_id, prepared.id)), headers)
            .await
            .unwrap()
            .0;
        assert_eq!(detail["operation"]["id"], prepared.id.to_string());
        assert_eq!(detail["events"].as_array().unwrap().len(), 1);
        assert_eq!(detail["attempts"].as_array().unwrap().len(), 0);
    }

    /// AG-3: `role` on a model-backed agent is a job title, not authority.
    /// An authenticated `admin`-titled agent wired to a model adapter is
    /// refused by `require_operator` exactly like a worker would be, even
    /// though the identical token setup for a human admin succeeds (see
    /// `operator_queries_are_authenticated_bounded_and_tenant_scoped`).
    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn a_model_backed_admin_cannot_query_operator_endpoints(pool: PgPool) {
        use crate::company_os::work_package_governance::{
            hash_principal_token, PRINCIPAL_TOKEN_HEADER,
        };

        let (company_id, _task_id) = seed(&pool, "bead-outbox-model-admin-query").await;
        let admin_id: Uuid = sqlx::query_scalar(
            "INSERT INTO company_agents (company_id,name,role,status) VALUES ($1,'model-admin','admin','active') RETURNING id",
        )
        .bind(company_id)
        .fetch_one(&pool)
        .await
        .unwrap();
        sqlx::query(
            "INSERT INTO company_principal_tokens (company_id,principal,token_hash,created_by,principal_kind,principal_id)
             VALUES ($1,'model-admin',$2,'test','company_agent',$3)",
        )
        .bind(company_id)
        .bind(hash_principal_token("hsm_pt_outbox_model_admin"))
        .bind(admin_id)
        .execute(&pool)
        .await
        .unwrap();
        sqlx::query("UPDATE company_agents SET adapter_type='claude_code' WHERE id=$1")
            .bind(admin_id)
            .execute(&pool)
            .await
            .unwrap();

        let mut headers = HeaderMap::new();
        headers.insert(
            PRINCIPAL_TOKEN_HEADER,
            "hsm_pt_outbox_model_admin".parse().unwrap(),
        );
        let state = ConsoleState::new("/tmp/hsm-outbox-model-admin".into(), Some(pool.clone()));

        let refused = get_operations(
            State(state.clone()),
            Path(company_id),
            headers.clone(),
            Query(OutboxQuery {
                status: None,
                operation: None,
                limit: None,
            }),
        )
        .await
        .unwrap_err();
        assert_eq!(refused.0, StatusCode::FORBIDDEN);
        assert_eq!(
            refused.1 .0["error"],
            "active owner/admin principal required"
        );
        let reason: String = sqlx::query_scalar(
            "SELECT payload->>'reason' FROM governance_events
             WHERE company_id=$1 AND action='bead_outbox_operator_refused'
               AND subject_id=$2 ORDER BY created_at DESC LIMIT 1",
        )
        .bind(company_id)
        .bind(company_id.to_string())
        .fetch_one(&pool)
        .await
        .expect("bead outbox operator refusal receipt");
        assert_eq!(reason, "owner_admin_principal_required");

        // Positive control: stripping the adapter binding restores the same
        // human-admin identity's access to the identical query, so the
        // refusal above is caused by `adapter_type`, not by some other gap
        // in this setup.
        sqlx::query("UPDATE company_agents SET adapter_type=NULL WHERE id=$1")
            .bind(admin_id)
            .execute(&pool)
            .await
            .unwrap();
        let allowed = get_operations(
            State(state),
            Path(company_id),
            headers,
            Query(OutboxQuery {
                status: None,
                operation: None,
                limit: None,
            }),
        )
        .await
        .unwrap()
        .0;
        assert_eq!(allowed["principal"], "model-admin");
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn executor_header_requires_company_principal_and_derives_attempt_identity(pool: PgPool) {
        use crate::company_os::work_package_api::bootstrap_owner_principal;
        use crate::company_os::work_package_governance::PRINCIPAL_TOKEN_HEADER;

        let (company_id, task_id) = seed(&pool, "bead-outbox-executor-principal").await;
        link_bead_to_task(
            &pool,
            company_id,
            "hsm-outbox-executor-principal",
            task_id,
            "test",
            "owner",
        )
        .await
        .unwrap();
        let (prepared, _) = prepare(
            &pool,
            PrepareRequest {
                company_id,
                bead_id: "hsm-outbox-executor-principal",
                task_id,
                run_id: None,
                operation: Operation::Claim,
                idempotency_key: "executor-principal-claim",
                actor: "owner",
            },
        )
        .await
        .unwrap();
        let state = ConsoleState::new("/tmp/hsm-outbox-executor-principal".into(), Some(pool));
        let mut executor_only = HeaderMap::new();
        executor_only.insert(
            "x-hsm-beads-outbox-executor",
            "test-beads-executor".parse().unwrap(),
        );
        let refused = post_begin(
            State(state.clone()),
            Path((company_id, prepared.id)),
            executor_only.clone(),
            Json(BeginBody {
                execution_key: "executor-principal-attempt".into(),
                executor_version: "test-v1".into(),
            }),
        )
        .await
        .unwrap_err();
        assert_eq!(refused.0, StatusCode::UNAUTHORIZED);

        let bootstrap = bootstrap_owner_principal(
            state.company_db.as_ref().expect("test database"),
            company_id,
            true,
        )
        .await
        .unwrap();
        executor_only.insert(
            PRINCIPAL_TOKEN_HEADER,
            bootstrap["principal_token"]
                .as_str()
                .unwrap()
                .parse()
                .unwrap(),
        );
        let begun = post_begin(
            State(state),
            Path((company_id, prepared.id)),
            executor_only,
            Json(BeginBody {
                execution_key: "executor-principal-attempt".into(),
                executor_version: "test-v1".into(),
            }),
        )
        .await
        .unwrap()
        .0;
        assert_eq!(begun["executor"], "owner");
        assert_eq!(begun["attempt"]["executor_identity"], "owner");
    }

    /// Sets up an operation plus an authenticated executor whose identity the server derives.
    async fn executor_lane(pool: &PgPool, slug: &str) -> (ConsoleState, Uuid, Uuid, HeaderMap) {
        use crate::company_os::work_package_api::bootstrap_owner_principal;
        use crate::company_os::work_package_governance::PRINCIPAL_TOKEN_HEADER;

        let (company_id, task_id) = seed(pool, slug).await;
        let bead = format!("hsm-{slug}");
        link_bead_to_task(pool, company_id, &bead, task_id, "test", "owner")
            .await
            .unwrap();
        let (prepared, _) = prepare(
            pool,
            PrepareRequest {
                company_id,
                bead_id: &bead,
                task_id,
                run_id: None,
                operation: Operation::Claim,
                idempotency_key: "identity-binding-claim",
                actor: "owner",
            },
        )
        .await
        .unwrap();
        let state = ConsoleState::new(format!("/tmp/{slug}").into(), Some(pool.clone()));
        let bootstrap = bootstrap_owner_principal(pool, company_id, true)
            .await
            .unwrap();
        let mut headers = HeaderMap::new();
        headers.insert(
            "x-hsm-beads-outbox-executor",
            "test-beads-executor".parse().unwrap(),
        );
        headers.insert(
            PRINCIPAL_TOKEN_HEADER,
            bootstrap["principal_token"]
                .as_str()
                .unwrap()
                .parse()
                .unwrap(),
        );
        (state, company_id, prepared.id, headers)
    }

    /// `executor_version` is the one field on this request the caller controls. The acceptance
    /// calls such fields untrusted display hints, which means they must not be able to rebind an
    /// execution key already bound to a derived identity — otherwise a caller could reuse another
    /// executor's key by varying its own label.
    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn caller_version_label_cannot_rebind_a_bound_execution_key(pool: PgPool) {
        let (state, company_id, operation_id, headers) =
            executor_lane(&pool, "bead-outbox-label-rebind").await;
        let first = post_begin(
            State(state.clone()),
            Path((company_id, operation_id)),
            headers.clone(),
            Json(BeginBody {
                execution_key: "identity-binding-attempt".into(),
                executor_version: "v1".into(),
            }),
        )
        .await
        .unwrap()
        .0;
        assert_eq!(first["attempt"]["executor_identity"], "owner");

        let rebind = post_begin(
            State(state),
            Path((company_id, operation_id)),
            headers,
            Json(BeginBody {
                execution_key: "identity-binding-attempt".into(),
                executor_version: "v2-forged".into(),
            }),
        )
        .await
        .unwrap_err();
        assert_eq!(rebind.0, StatusCode::CONFLICT);
        assert!(
            rebind.1 .0["error"]
                .as_str()
                .unwrap_or_default()
                .contains("bound to another executor identity"),
            "unexpected refusal: {:?}",
            rebind.1 .0
        );
        let identities: Vec<String> = sqlx::query_scalar(
            "SELECT executor_identity FROM company_bead_outbox_attempts WHERE operation_id=$1",
        )
        .bind(operation_id)
        .fetch_all(&pool)
        .await
        .unwrap();
        assert_eq!(
            identities,
            vec!["owner".to_string()],
            "a refused rebind must not leave a second identity behind"
        );
    }

    /// The acceptance covers the durable EVENT identity as well as the attempt's. Neither
    /// `BeginBody` nor `ExecutionObservation` carries an identity field, and the event records
    /// `attempt_id` rather than an identity string — so event identity is a server-side reference
    /// to the derived one. This pins that binding, which a reading of the SQL alone would not.
    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn durable_event_identity_resolves_to_the_derived_executor(pool: PgPool) {
        let (state, company_id, operation_id, headers) =
            executor_lane(&pool, "bead-outbox-event-identity").await;
        let _ = post_begin(
            State(state.clone()),
            Path((company_id, operation_id)),
            headers.clone(),
            Json(BeginBody {
                execution_key: "event-identity-attempt".into(),
                executor_version: "v1".into(),
            }),
        )
        .await
        .unwrap();
        let _ = post_observe(
            State(state),
            Path((company_id, operation_id)),
            headers,
            Json(ExecutionObservation {
                classification: "refused".into(),
                external_status: Some("open".into()),
                exit_code: Some(1),
                result_digest: Some(
                    "1111111111111111111111111111111111111111111111111111111111111111".into(),
                ),
                gate_evidence_digest: None,
            }),
        )
        .await
        .unwrap();

        // Resolve the event's attempt reference back to the identity the server derived.
        let identity: String = sqlx::query_scalar(
            r#"SELECT attempt.executor_identity
                 FROM company_bead_outbox_events event
                 JOIN company_bead_outbox_attempts attempt
                   ON attempt.id = (event.detail->>'attempt_id')::uuid
                WHERE event.operation_id = $1
                ORDER BY event.sequence DESC
                LIMIT 1"#,
        )
        .bind(operation_id)
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(identity, "owner");

        // The caller-supplied observation must not smuggle an identity into the event.
        let observation: serde_json::Value = sqlx::query_scalar(
            "SELECT detail->'observation' FROM company_bead_outbox_events WHERE operation_id=$1 ORDER BY sequence DESC LIMIT 1",
        )
        .bind(operation_id)
        .fetch_one(&pool)
        .await
        .unwrap();
        for key in ["executor_identity", "executor", "actor", "principal"] {
            assert!(
                observation.get(key).is_none(),
                "caller observation must not carry {key}: {observation}"
            );
        }
    }

    /// A legitimate retry — same credential, same key, same label — must converge on the one
    /// registered identity rather than minting a second attempt.
    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn legitimate_retry_preserves_exactly_one_registered_identity(pool: PgPool) {
        let (state, company_id, operation_id, headers) =
            executor_lane(&pool, "bead-outbox-retry-identity").await;
        let body = || BeginBody {
            execution_key: "identity-retry-attempt".into(),
            executor_version: "v1".into(),
        };
        let first = post_begin(
            State(state.clone()),
            Path((company_id, operation_id)),
            headers.clone(),
            Json(body()),
        )
        .await
        .unwrap()
        .0;
        let replay = post_begin(
            State(state),
            Path((company_id, operation_id)),
            headers,
            Json(body()),
        )
        .await
        .unwrap()
        .0;
        assert_eq!(first["attempt"]["id"], replay["attempt"]["id"]);
        assert_eq!(replay["attempt"]["executor_identity"], "owner");
        let attempts: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM company_bead_outbox_attempts WHERE operation_id=$1",
        )
        .bind(operation_id)
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(attempts, 1, "a retry must not mint a second attempt");
    }

    /// The executor header alone is not authority: identity comes from a registered principal, so
    /// revoking or expiring that principal must close the lane even though the executor credential
    /// still verifies. Both are checked, because they fail through different columns.
    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn revoked_principal_cannot_begin_an_attempt(pool: PgPool) {
        for (slug, invalidate) in [
            (
                "bead-outbox-revoked-principal",
                "UPDATE company_principal_tokens SET status='revoked', revoked_at=now() WHERE company_id=$1",
            ),
            (
                "bead-outbox-expired-principal",
                "UPDATE company_principal_tokens SET expires_at=now() - interval '1 hour' WHERE company_id=$1",
            ),
        ] {
            revoked_or_expired_principal_is_refused(&pool, slug, invalidate).await;
        }
    }

    async fn revoked_or_expired_principal_is_refused(pool: &PgPool, slug: &str, invalidate: &str) {
        let (state, company_id, operation_id, headers) = executor_lane(pool, slug).await;
        sqlx::query(invalidate)
            .bind(company_id)
            .execute(pool)
            .await
            .unwrap();
        let refused = post_begin(
            State(state),
            Path((company_id, operation_id)),
            headers,
            Json(BeginBody {
                execution_key: "revoked-attempt".into(),
                executor_version: "v1".into(),
            }),
        )
        .await
        .unwrap_err();
        assert_eq!(
            refused.0,
            StatusCode::UNAUTHORIZED,
            "{slug} must be refused"
        );
        let attempts: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM company_bead_outbox_attempts WHERE operation_id=$1",
        )
        .bind(operation_id)
        .fetch_one(pool)
        .await
        .unwrap();
        assert_eq!(attempts, 0, "{slug} must leave no attempt");
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn close_lifecycle_completes_with_a_single_connection_pool(pool: PgPool) {
        use std::time::Duration;

        let (company_id, task_id) = seed(&pool, "bead-outbox-close-single-connection").await;
        let run_id: Uuid = sqlx::query_scalar(
            "INSERT INTO agent_runs(company_id,task_id,status,external_system) VALUES($1,$2,'settlement_pending','test') RETURNING id",
        )
        .bind(company_id)
        .bind(task_id)
        .fetch_one(&pool)
        .await
        .unwrap();
        link_bead_to_task(
            &pool,
            company_id,
            "hsm-outbox-close-single",
            task_id,
            "test",
            "owner",
        )
        .await
        .unwrap();
        stamp_completion(
            &pool,
            company_id,
            "hsm-outbox-close-single",
            run_id,
            "owner",
        )
        .await
        .unwrap();
        stage_close_pending(&pool, task_id, run_id).await;

        let single_connection_pool = sqlx::postgres::PgPoolOptions::new()
            .max_connections(1)
            .acquire_timeout(Duration::from_secs(1))
            .connect_with(pool.connect_options().as_ref().clone())
            .await
            .expect("single-connection pool");
        let (prepared, created) = tokio::time::timeout(
            Duration::from_secs(3),
            prepare(
                &single_connection_pool,
                PrepareRequest {
                    company_id,
                    bead_id: "hsm-outbox-close-single",
                    task_id,
                    run_id: Some(run_id),
                    operation: Operation::Close,
                    idempotency_key: "close-single-connection",
                    actor: "owner",
                },
            ),
        )
        .await
        .expect("close preparation must not wait for a second connection")
        .unwrap();
        assert!(created);

        begin_execution(
            &single_connection_pool,
            company_id,
            prepared.id,
            "close-single-execution",
            "console",
            "v1",
        )
        .await
        .unwrap();
        let (settled, recorded) = tokio::time::timeout(
            Duration::from_secs(3),
            settle_execution(
                &single_connection_pool,
                company_id,
                prepared.id,
                ExecutionObservation {
                    classification: "applied".into(),
                    external_status: Some("closed".into()),
                    exit_code: Some(0),
                    result_digest: Some("a".repeat(64)),
                    gate_evidence_digest: Some("b".repeat(64)),
                },
            ),
        )
        .await
        .expect("close settlement must not wait for a second connection")
        .unwrap();
        assert!(recorded);
        assert_eq!(settled.status, "applied");
        single_connection_pool.close().await;
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn close_settlement_rechecks_the_exact_link(pool: PgPool) {
        let (company_id, task_id) = seed(&pool, "bead-outbox-close-link-recheck").await;
        let bead_id = "hsm-outbox-close-link-recheck";
        let run_id: Uuid = sqlx::query_scalar(
            "INSERT INTO agent_runs(company_id,task_id,status,external_system) VALUES($1,$2,'settlement_pending','test') RETURNING id",
        )
        .bind(company_id)
        .bind(task_id)
        .fetch_one(&pool)
        .await
        .unwrap();
        link_bead_to_task(&pool, company_id, bead_id, task_id, "test", "owner")
            .await
            .unwrap();
        stamp_completion(&pool, company_id, bead_id, run_id, "owner")
            .await
            .unwrap();
        stage_close_pending(&pool, task_id, run_id).await;
        let (prepared, _) = prepare(
            &pool,
            PrepareRequest {
                company_id,
                bead_id,
                task_id,
                run_id: Some(run_id),
                operation: Operation::Close,
                idempotency_key: "close-link-recheck",
                actor: "owner",
            },
        )
        .await
        .unwrap();
        begin_execution(
            &pool,
            company_id,
            prepared.id,
            "close-link-recheck-execution",
            "console",
            "v1",
        )
        .await
        .unwrap();

        // Simulate corruption beneath the database guard to prove settlement
        // independently revalidates the exact link instead of trusting only
        // the surviving aggregate completion row.
        sqlx::query(
            "ALTER TABLE bead_task_correlations DISABLE TRIGGER bead_task_correlations_append_only",
        )
        .execute(&pool)
        .await
        .unwrap();
        sqlx::query(
            "DELETE FROM bead_task_correlations WHERE company_id=$1 AND bead_id=$2 AND task_id=$3 AND phase='linked'",
        )
        .bind(company_id)
        .bind(bead_id)
        .bind(task_id)
        .execute(&pool)
        .await
        .unwrap();
        sqlx::query(
            "ALTER TABLE bead_task_correlations ENABLE TRIGGER bead_task_correlations_append_only",
        )
        .execute(&pool)
        .await
        .unwrap();

        let error = settle_execution(
            &pool,
            company_id,
            prepared.id,
            ExecutionObservation {
                classification: "applied".into(),
                external_status: Some("closed".into()),
                exit_code: Some(0),
                result_digest: Some("a".repeat(64)),
                gate_evidence_digest: Some("b".repeat(64)),
            },
        )
        .await
        .expect_err("settlement must refuse a missing exact link");
        assert!(error.contains("exact bead/task link"));
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn applied_close_replay_survives_an_unresolved_sibling_close(pool: PgPool) {
        let (company_id, task_id) = seed(&pool, "bead-outbox-sibling-close-replay").await;
        let bead_a = "hsm-outbox-sibling-close-a";
        let bead_b = "hsm-outbox-sibling-close-b";
        let run_id =
            stage_linked_close_run(&pool, company_id, task_id, &[bead_a, bead_b], false).await;
        let close_a =
            prepare_started_close(&pool, company_id, task_id, bead_a, run_id, "sibling-a").await;
        let close_b =
            prepare_started_close(&pool, company_id, task_id, bead_b, run_id, "sibling-b").await;

        let observation = applied_close_observation();
        let (applied, recorded) =
            settle_execution(&pool, company_id, close_a.id, observation.clone())
                .await
                .unwrap();
        assert!(recorded);
        assert_eq!(applied.status, "applied");

        let (replayed, replay_recorded) =
            settle_execution(&pool, company_id, close_a.id, observation)
                .await
                .expect(
                    "an exact applied close remains replayable while its sibling is unresolved",
                );
        assert!(!replay_recorded);
        assert_eq!(replayed.id, close_a.id);

        let projection: (String, String, String) = sqlx::query_as(
            r#"SELECT task.state,run.status,sibling.status
               FROM tasks task
               JOIN agent_runs run ON run.id=$2
               JOIN company_bead_outbox_operations sibling ON sibling.id=$3
               WHERE task.id=$1"#,
        )
        .bind(task_id)
        .bind(run_id)
        .bind(close_b.id)
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(
            projection,
            (
                "close_pending".into(),
                "settlement_pending".into(),
                "executing".into()
            )
        );
        let (results, applied_events, receipts): (i64, i64, i64) = sqlx::query_as(
            r#"SELECT
                   (SELECT count(*) FROM company_bead_outbox_attempt_results result
                    JOIN company_bead_outbox_attempts attempt ON attempt.id=result.attempt_id
                    WHERE attempt.operation_id=$1),
                   (SELECT count(*) FROM company_bead_outbox_events
                    WHERE operation_id=$1 AND kind='applied'),
                   (SELECT count(*) FROM governance_events
                    WHERE company_id=$2 AND subject_id=$3
                      AND action='task_completed_after_external_close')"#,
        )
        .bind(close_a.id)
        .bind(company_id)
        .bind(task_id.to_string())
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!((results, applied_events, receipts), (1, 1, 0));
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn terminal_receipt_failure_rolls_back_close_and_all_projections(pool: PgPool) {
        let (company_id, task_id) = seed(&pool, "bead-outbox-terminal-receipt-rollback").await;
        let bead_id = "hsm-outbox-terminal-receipt-rollback";
        let run_id = stage_linked_close_run(&pool, company_id, task_id, &[bead_id], true).await;
        let close = prepare_started_close(
            &pool,
            company_id,
            task_id,
            bead_id,
            run_id,
            "terminal-receipt-rollback",
        )
        .await;

        sqlx::query(
            r#"CREATE FUNCTION reject_terminal_receipt_for_test()
               RETURNS trigger AS $$
               BEGIN
                   IF NEW.action='task_completed_after_external_close' THEN
                       RAISE EXCEPTION 'injected terminal receipt failure';
                   END IF;
                   RETURN NEW;
               END $$ LANGUAGE plpgsql"#,
        )
        .execute(&pool)
        .await
        .unwrap();
        sqlx::query(
            r#"CREATE TRIGGER reject_terminal_receipt_for_test
               BEFORE INSERT ON governance_events_stored
               FOR EACH ROW EXECUTE FUNCTION reject_terminal_receipt_for_test()"#,
        )
        .execute(&pool)
        .await
        .unwrap();

        let error = settle_execution(&pool, company_id, close.id, applied_close_observation())
            .await
            .expect_err("receipt failure must abort the entire close settlement transaction");
        assert!(error.contains("injected terminal receipt failure"));

        let projection: (String, bool, bool, String, String, String) = sqlx::query_as(
            r#"SELECT operation.status,
                      operation.external_observation IS NULL,
                      operation.resolution_hash IS NULL,
                      task.state,
                      run.status,
                      snapshot.run_status
               FROM company_bead_outbox_operations operation
               JOIN tasks task ON task.id=operation.task_id
               JOIN agent_runs run ON run.id=$2
               JOIN task_run_snapshots snapshot ON snapshot.task_id=task.id
               WHERE operation.id=$1"#,
        )
        .bind(close.id)
        .bind(run_id)
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(
            projection,
            (
                "executing".into(),
                true,
                true,
                "close_pending".into(),
                "settlement_pending".into(),
                "settlement_pending".into(),
            )
        );
        let (results, terminal_events, receipts): (i64, i64, i64) = sqlx::query_as(
            r#"SELECT
                   (SELECT count(*) FROM company_bead_outbox_attempt_results result
                    JOIN company_bead_outbox_attempts attempt ON attempt.id=result.attempt_id
                    WHERE attempt.operation_id=$1),
                   (SELECT count(*) FROM company_bead_outbox_events
                    WHERE operation_id=$1 AND kind IN ('applied','reconciled_applied')),
                   (SELECT count(*) FROM governance_events
                    WHERE company_id=$2 AND subject_id=$3
                      AND action='task_completed_after_external_close')"#,
        )
        .bind(close.id)
        .bind(company_id)
        .bind(task_id.to_string())
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!((results, terminal_events, receipts), (0, 0, 0));
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn concurrent_identical_final_close_records_once_and_replays_once(pool: PgPool) {
        use std::time::Duration;

        let (company_id, task_id) = seed(&pool, "bead-outbox-concurrent-final-close").await;
        let bead_id = "hsm-outbox-concurrent-final-close";
        let run_id = stage_linked_close_run(&pool, company_id, task_id, &[bead_id], true).await;
        let close = prepare_started_close(
            &pool,
            company_id,
            task_id,
            bead_id,
            run_id,
            "concurrent-final-close",
        )
        .await;

        let left_pool = pool.clone();
        let right_pool = pool.clone();
        let left = settle_execution(
            &left_pool,
            company_id,
            close.id,
            applied_close_observation(),
        );
        let right = settle_execution(
            &right_pool,
            company_id,
            close.id,
            applied_close_observation(),
        );
        let (left, right) =
            tokio::time::timeout(Duration::from_secs(5), async { tokio::join!(left, right) })
                .await
                .expect("concurrent exact settlement must not deadlock");
        let (_, left_recorded) = left.unwrap();
        let (_, right_recorded) = right.unwrap();
        assert_ne!(left_recorded, right_recorded);

        let projection: (String, String, String) = sqlx::query_as(
            r#"SELECT task.state,run.status,snapshot.run_status
               FROM tasks task
               JOIN agent_runs run ON run.id=$2
               JOIN task_run_snapshots snapshot ON snapshot.task_id=task.id
               WHERE task.id=$1"#,
        )
        .bind(task_id)
        .bind(run_id)
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(
            projection,
            ("done".into(), "success".into(), "success".into())
        );
        let (results, applied_events, receipts): (i64, i64, i64) = sqlx::query_as(
            r#"SELECT
                   (SELECT count(*) FROM company_bead_outbox_attempt_results result
                    JOIN company_bead_outbox_attempts attempt ON attempt.id=result.attempt_id
                    WHERE attempt.operation_id=$1),
                   (SELECT count(*) FROM company_bead_outbox_events
                    WHERE operation_id=$1 AND kind='applied'),
                   (SELECT count(*) FROM governance_events
                    WHERE company_id=$2 AND subject_id=$3
                      AND action='task_completed_after_external_close')"#,
        )
        .bind(close.id)
        .bind(company_id)
        .bind(task_id.to_string())
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!((results, applied_events, receipts), (1, 1, 1));
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn close_requires_exact_successful_run_gates_and_supports_reconciliation(pool: PgPool) {
        let (company_id, task_id) = seed(&pool, "bead-outbox-close").await;
        let missing = prepare(
            &pool,
            PrepareRequest {
                company_id,
                bead_id: "hsm-outbox-close",
                task_id,
                run_id: None,
                operation: Operation::Close,
                idempotency_key: "close-missing",
                actor: "owner",
            },
        )
        .await;
        assert!(missing.unwrap_err().contains("not linked"));

        let run_id: Uuid = sqlx::query_scalar("INSERT INTO agent_runs(company_id,task_id,status,external_system) VALUES($1,$2,'settlement_pending','test') RETURNING id")
            .bind(company_id).bind(task_id).fetch_one(&pool).await.unwrap();
        link_bead_to_task(
            &pool,
            company_id,
            "hsm-outbox-close",
            task_id,
            "test",
            "owner",
        )
        .await
        .unwrap();
        stage_close_pending(&pool, task_id, run_id).await;
        let no_run = prepare(
            &pool,
            PrepareRequest {
                company_id,
                bead_id: "hsm-outbox-close",
                task_id,
                run_id: None,
                operation: Operation::Close,
                idempotency_key: "close-no-run",
                actor: "owner",
            },
        )
        .await
        .unwrap_err();
        assert!(no_run.contains("run_id is required"));
        stamp_completion(&pool, company_id, "hsm-outbox-close", run_id, "owner")
            .await
            .unwrap();
        let (prepared, _) = prepare(
            &pool,
            PrepareRequest {
                company_id,
                bead_id: "hsm-outbox-close",
                task_id,
                run_id: Some(run_id),
                operation: Operation::Close,
                idempotency_key: "close-1",
                actor: "owner",
            },
        )
        .await
        .unwrap();
        begin_execution(
            &pool,
            company_id,
            prepared.id,
            "close-execution",
            "console",
            "v1",
        )
        .await
        .unwrap();
        let (ambiguous, _) = settle_execution(
            &pool,
            company_id,
            prepared.id,
            ExecutionObservation {
                classification: "ambiguous".into(),
                external_status: Some("unknown".into()),
                exit_code: None,
                result_digest: Some("c".repeat(64)),
                gate_evidence_digest: Some("d".repeat(64)),
            },
        )
        .await
        .unwrap();
        assert_eq!(ambiguous.status, "reconciliation_required");
        let missing_gate = settle_execution(
            &pool,
            company_id,
            prepared.id,
            ExecutionObservation {
                classification: "lost_success".into(),
                external_status: Some("closed".into()),
                exit_code: None,
                result_digest: Some("e".repeat(64)),
                gate_evidence_digest: None,
            },
        )
        .await
        .unwrap_err();
        assert!(missing_gate.contains("gate evidence"));
        let (reconciled, recorded) = settle_execution(
            &pool,
            company_id,
            prepared.id,
            ExecutionObservation {
                classification: "lost_success".into(),
                external_status: Some("closed".into()),
                exit_code: None,
                result_digest: Some("e".repeat(64)),
                gate_evidence_digest: Some("f".repeat(64)),
            },
        )
        .await
        .unwrap();
        assert!(recorded);
        assert_eq!(reconciled.status, "applied");
        let event_kinds: Vec<String> = sqlx::query_scalar(
            "SELECT kind FROM company_bead_outbox_events WHERE operation_id=$1 ORDER BY sequence",
        )
        .bind(prepared.id)
        .fetch_all(&pool)
        .await
        .unwrap();
        assert_eq!(
            event_kinds,
            vec![
                "prepared",
                "executing",
                "reconciliation_required",
                "reconciled_applied"
            ]
        );
        let task_state: String = sqlx::query_scalar("SELECT state FROM tasks WHERE id=$1")
            .bind(task_id)
            .fetch_one(&pool)
            .await
            .unwrap();
        assert_eq!(task_state, "done");
        let terminal_receipts: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM governance_events WHERE company_id=$1 AND subject_id=$2 AND action='task_completed_after_external_close'",
        )
        .bind(company_id)
        .bind(task_id.to_string())
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(terminal_receipts, 1);

        let (_, replay_recorded) = settle_execution(
            &pool,
            company_id,
            prepared.id,
            ExecutionObservation {
                classification: "lost_success".into(),
                external_status: Some("closed".into()),
                exit_code: None,
                result_digest: Some("e".repeat(64)),
                gate_evidence_digest: Some("f".repeat(64)),
            },
        )
        .await
        .unwrap();
        assert!(!replay_recorded);
        let replay_receipts: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM governance_events WHERE company_id=$1 AND subject_id=$2 AND action='task_completed_after_external_close'",
        )
        .bind(company_id)
        .bind(task_id.to_string())
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(replay_receipts, 1);

        sqlx::query("UPDATE tasks SET state='open' WHERE id=$1")
            .bind(task_id)
            .execute(&pool)
            .await
            .unwrap();
        sqlx::query("UPDATE tasks SET state='in_progress' WHERE id=$1")
            .bind(task_id)
            .execute(&pool)
            .await
            .unwrap();
        let run_b: Uuid = sqlx::query_scalar(
            "INSERT INTO agent_runs(company_id,task_id,status,external_system) VALUES($1,$2,'settlement_pending','test') RETURNING id",
        )
        .bind(company_id)
        .bind(task_id)
        .fetch_one(&pool)
        .await
        .unwrap();
        stamp_completion(&pool, company_id, "hsm-outbox-close", run_b, "owner")
            .await
            .unwrap();
        stage_close_pending(&pool, task_id, run_b).await;
        let stale_replay = settle_execution(
            &pool,
            company_id,
            prepared.id,
            ExecutionObservation {
                classification: "lost_success".into(),
                external_status: Some("closed".into()),
                exit_code: None,
                result_digest: Some("e".repeat(64)),
                gate_evidence_digest: Some("f".repeat(64)),
            },
        )
        .await
        .unwrap_err();
        assert!(stale_replay.contains("stale") || stale_replay.contains("incomplete"));
        let context: (String, Option<Uuid>) =
            sqlx::query_as("SELECT state,terminal_run_id FROM tasks WHERE id=$1")
                .bind(task_id)
                .fetch_one(&pool)
                .await
                .unwrap();
        assert_eq!(context, ("close_pending".into(), Some(run_b)));
    }
}
