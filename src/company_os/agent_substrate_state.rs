//! Durable Company OS authority for the optional Agent Substrate backend.
//!
//! Remote gRPC calls never become the system of record. This module persists
//! intent before effects, appends settlement events afterwards, blocks blind
//! replay after unknown outcomes, and owns the tracked-process projection.

use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use sqlx::{types::Json as SqlxJson, FromRow, PgPool};
use uuid::Uuid;

use super::tool_cycle_journal::ToolCycleJournalCallScope;

#[derive(Clone)]
pub(crate) struct AgentSubstrateScope {
    pool: PgPool,
    pub company_id: Uuid,
    pub task_id: Uuid,
    pub run_id: Uuid,
}

impl AgentSubstrateScope {
    pub fn from_tool_context(scope: &ToolCycleJournalCallScope) -> Result<Self, String> {
        let task_id = scope.task_id().ok_or_else(|| {
            "Agent Substrate requires an authenticated task-bound Company OS run".to_string()
        })?;
        Ok(Self {
            pool: scope.pool().clone(),
            company_id: scope.company_id(),
            task_id,
            run_id: scope.run_id(),
        })
    }
}

#[derive(Debug, Clone, FromRow)]
pub(crate) struct TrackedProcess {
    pub process_id: String,
}

#[derive(Debug, Clone, FromRow)]
pub(crate) struct UnresolvedOperation {
    pub id: Uuid,
    pub action: String,
    pub target: SqlxJson<Value>,
    pub detail: SqlxJson<Value>,
}

fn request_digest(value: &Value) -> Result<String, String> {
    let bytes = serde_json::to_vec(value)
        .map_err(|error| format!("serialize Agent Substrate intent: {error}"))?;
    Ok(format!("{:x}", Sha256::digest(bytes)))
}

pub(crate) async fn prepare_operation(
    scope: &AgentSubstrateScope,
    environment_id: &str,
    call_id: &str,
    action: &str,
    request: &Value,
    target: Value,
) -> Result<Uuid, String> {
    if call_id.trim().is_empty() {
        return Err("Agent Substrate call identity is missing".into());
    }
    let mut tx = company_os_core::database::begin_tenant_transaction(&scope.pool, scope.company_id)
        .await
        .map_err(|error| format!("begin Agent Substrate intent: {error}"))?;
    sqlx::query(
        "INSERT INTO company_agent_substrate_environments
           (company_id,task_id,run_id,environment_id)
         VALUES($1,$2,$3,$4)
         ON CONFLICT(company_id,task_id,run_id) DO NOTHING",
    )
    .bind(scope.company_id)
    .bind(scope.task_id)
    .bind(scope.run_id)
    .bind(environment_id)
    .execute(&mut *tx)
    .await
    .map_err(|error| format!("bind Agent Substrate environment: {error}"))?;

    let bound_environment: Option<String> = sqlx::query_scalar(
        "SELECT environment_id FROM company_agent_substrate_environments
         WHERE company_id=$1 AND task_id=$2 AND run_id=$3 FOR UPDATE",
    )
    .bind(scope.company_id)
    .bind(scope.task_id)
    .bind(scope.run_id)
    .fetch_optional(&mut *tx)
    .await
    .map_err(|error| format!("lock Agent Substrate environment: {error}"))?;
    if bound_environment.as_deref() != Some(environment_id) {
        return Err("Agent Substrate environment binding does not match the admitted run".into());
    }

    let unresolved: Option<Uuid> = sqlx::query_scalar(
        "SELECT operation.id
           FROM company_agent_substrate_operations operation
           JOIN LATERAL (
             SELECT state FROM company_agent_substrate_operation_events event
              WHERE event.company_id=operation.company_id
                AND event.operation_id=operation.id
              ORDER BY sequence DESC LIMIT 1
           ) latest ON TRUE
          WHERE operation.company_id=$1 AND operation.task_id=$2 AND operation.run_id=$3
            AND latest.state IN ('prepared','reconciliation_required')
          ORDER BY operation.created_at, operation.id LIMIT 1",
    )
    .bind(scope.company_id)
    .bind(scope.task_id)
    .bind(scope.run_id)
    .fetch_optional(&mut *tx)
    .await
    .map_err(|error| format!("check Agent Substrate reconciliation fence: {error}"))?;
    if let Some(operation_id) = unresolved {
        return Err(format!(
            "Agent Substrate replay blocked by unresolved operation {operation_id}; run action=reconcile first"
        ));
    }

    let operation_id = Uuid::new_v4();
    let inserted = sqlx::query(
        "INSERT INTO company_agent_substrate_operations
           (company_id,id,task_id,run_id,call_id,action,request_digest,target)
         VALUES($1,$2,$3,$4,$5,$6,$7,$8)
         ON CONFLICT(company_id,task_id,run_id,call_id) DO NOTHING",
    )
    .bind(scope.company_id)
    .bind(operation_id)
    .bind(scope.task_id)
    .bind(scope.run_id)
    .bind(call_id)
    .bind(action)
    .bind(request_digest(request)?)
    .bind(SqlxJson(target))
    .execute(&mut *tx)
    .await
    .map_err(|error| format!("persist Agent Substrate intent: {error}"))?;
    if inserted.rows_affected() != 1 {
        return Err(format!(
            "Agent Substrate call `{call_id}` was already recorded; blind replay is refused"
        ));
    }
    sqlx::query(
        "INSERT INTO company_agent_substrate_operation_events
           (company_id,operation_id,sequence,state,detail)
         VALUES($1,$2,1,'prepared',$3)",
    )
    .bind(scope.company_id)
    .bind(operation_id)
    .bind(SqlxJson(json!({"environment_id": environment_id})))
    .execute(&mut *tx)
    .await
    .map_err(|error| format!("persist Agent Substrate prepared event: {error}"))?;
    sqlx::query(
        "UPDATE company_agent_substrate_environments
            SET last_operation_id=$4, reconciliation_required=TRUE, updated_at=now()
          WHERE company_id=$1 AND task_id=$2 AND run_id=$3",
    )
    .bind(scope.company_id)
    .bind(scope.task_id)
    .bind(scope.run_id)
    .bind(operation_id)
    .execute(&mut *tx)
    .await
    .map_err(|error| format!("project Agent Substrate intent: {error}"))?;
    tx.commit()
        .await
        .map_err(|error| format!("commit Agent Substrate intent: {error}"))?;
    Ok(operation_id)
}

pub(crate) async fn append_operation_state(
    scope: &AgentSubstrateScope,
    operation_id: Uuid,
    state: &str,
    detail: Value,
    remote_status: Option<&str>,
) -> Result<(), String> {
    let mut tx = company_os_core::database::begin_tenant_transaction(&scope.pool, scope.company_id)
        .await
        .map_err(|error| format!("begin Agent Substrate settlement: {error}"))?;
    let exists: Option<Uuid> = sqlx::query_scalar(
        "SELECT operation.id FROM company_agent_substrate_operations operation
           JOIN company_agent_substrate_environments env USING(company_id,task_id,run_id)
          WHERE company_id=$1 AND operation.id=$2 AND task_id=$3 AND run_id=$4
          FOR UPDATE OF env",
    )
    .bind(scope.company_id)
    .bind(operation_id)
    .bind(scope.task_id)
    .bind(scope.run_id)
    .fetch_optional(&mut *tx)
    .await
    .map_err(|error| format!("lock Agent Substrate operation: {error}"))?;
    if exists.is_none() {
        return Err("Agent Substrate operation escaped its authenticated run".into());
    }
    let sequence: i64 = sqlx::query_scalar(
        "SELECT COALESCE(MAX(sequence),0)+1
           FROM company_agent_substrate_operation_events
          WHERE company_id=$1 AND operation_id=$2",
    )
    .bind(scope.company_id)
    .bind(operation_id)
    .fetch_one(&mut *tx)
    .await
    .map_err(|error| format!("sequence Agent Substrate settlement: {error}"))?;
    sqlx::query(
        "INSERT INTO company_agent_substrate_operation_events
           (company_id,operation_id,sequence,state,detail)
         VALUES($1,$2,$3,$4,$5)",
    )
    .bind(scope.company_id)
    .bind(operation_id)
    .bind(sequence)
    .bind(state)
    .bind(SqlxJson(detail))
    .execute(&mut *tx)
    .await
    .map_err(|error| format!("append Agent Substrate settlement: {error}"))?;
    sqlx::query(
        "UPDATE company_agent_substrate_environments
            SET reconciliation_required=$4,
                remote_status=COALESCE($5,remote_status),
                last_operation_id=$6,
                updated_at=now()
          WHERE company_id=$1 AND task_id=$2 AND run_id=$3",
    )
    .bind(scope.company_id)
    .bind(scope.task_id)
    .bind(scope.run_id)
    .bind(state == "reconciliation_required")
    .bind(remote_status)
    .bind(operation_id)
    .execute(&mut *tx)
    .await
    .map_err(|error| format!("project Agent Substrate settlement: {error}"))?;
    tx.commit()
        .await
        .map_err(|error| format!("commit Agent Substrate settlement: {error}"))
}

pub(crate) async fn unresolved_operation(
    scope: &AgentSubstrateScope,
) -> Result<Option<UnresolvedOperation>, String> {
    let mut tx = company_os_core::database::begin_tenant_transaction(&scope.pool, scope.company_id)
        .await
        .map_err(|error| format!("begin Agent Substrate transaction: {error}"))?;
    let result = sqlx::query_as::<_, UnresolvedOperation>(
        "SELECT operation.id, operation.action, operation.target, latest.detail
           FROM company_agent_substrate_operations operation
           JOIN LATERAL (
             SELECT state,detail FROM company_agent_substrate_operation_events event
              WHERE event.company_id=operation.company_id
                AND event.operation_id=operation.id
              ORDER BY sequence DESC LIMIT 1
           ) latest ON TRUE
          WHERE operation.company_id=$1 AND operation.task_id=$2 AND operation.run_id=$3
            AND latest.state IN ('prepared','reconciliation_required')
          ORDER BY operation.created_at, operation.id LIMIT 1",
    )
    .bind(scope.company_id)
    .bind(scope.task_id)
    .bind(scope.run_id)
    .fetch_optional(&mut *tx)
    .await
    .map_err(|error| format!("load Agent Substrate reconciliation state: {error}"))?;
    tx.commit()
        .await
        .map_err(|error| format!("commit Agent Substrate transaction: {error}"))?;
    Ok(result)
}

pub(crate) async fn track_process(
    scope: &AgentSubstrateScope,
    operation_id: Uuid,
    process_id: &str,
    status: &str,
    exit_code: Option<i32>,
) -> Result<(), String> {
    let mut tx = company_os_core::database::begin_tenant_transaction(&scope.pool, scope.company_id)
        .await
        .map_err(|error| format!("begin Agent Substrate transaction: {error}"))?;
    sqlx::query(
        "INSERT INTO company_agent_substrate_processes
           (company_id,task_id,run_id,process_id,launch_operation_id,remote_status,exit_code)
         VALUES($1,$2,$3,$4,$5,$6,$7)
         ON CONFLICT(company_id,task_id,run_id,process_id) DO UPDATE
           SET remote_status=EXCLUDED.remote_status,
               exit_code=EXCLUDED.exit_code,
               observed_at=now()",
    )
    .bind(scope.company_id)
    .bind(scope.task_id)
    .bind(scope.run_id)
    .bind(process_id)
    .bind(operation_id)
    .bind(status)
    .bind(exit_code)
    .execute(&mut *tx)
    .await
    .map(|_| ())
    .map_err(|error| format!("persist Agent Substrate process: {error}"))?;
    tx.commit()
        .await
        .map_err(|error| format!("commit Agent Substrate transaction: {error}"))?;
    Ok(())
}

pub(crate) async fn update_process(
    scope: &AgentSubstrateScope,
    process_id: &str,
    status: &str,
    exit_code: Option<i32>,
) -> Result<bool, String> {
    let mut tx = company_os_core::database::begin_tenant_transaction(&scope.pool, scope.company_id)
        .await
        .map_err(|error| format!("begin Agent Substrate transaction: {error}"))?;
    let result = sqlx::query(
        "UPDATE company_agent_substrate_processes
            SET remote_status=$5, exit_code=$6, observed_at=now()
          WHERE company_id=$1 AND task_id=$2 AND run_id=$3 AND process_id=$4",
    )
    .bind(scope.company_id)
    .bind(scope.task_id)
    .bind(scope.run_id)
    .bind(process_id)
    .bind(status)
    .bind(exit_code)
    .execute(&mut *tx)
    .await
    .map(|result| result.rows_affected() == 1)
    .map_err(|error| format!("update Agent Substrate process: {error}"))?;
    tx.commit()
        .await
        .map_err(|error| format!("commit Agent Substrate transaction: {error}"))?;
    Ok(result)
}

pub(crate) async fn tracked_processes(
    scope: &AgentSubstrateScope,
) -> Result<Vec<TrackedProcess>, String> {
    let mut tx = company_os_core::database::begin_tenant_transaction(&scope.pool, scope.company_id)
        .await
        .map_err(|error| format!("begin Agent Substrate transaction: {error}"))?;
    let result = sqlx::query_as::<_, TrackedProcess>(
        "SELECT process_id
           FROM company_agent_substrate_processes
          WHERE company_id=$1 AND task_id=$2 AND run_id=$3
          ORDER BY started_at,process_id",
    )
    .bind(scope.company_id)
    .bind(scope.task_id)
    .bind(scope.run_id)
    .fetch_all(&mut *tx)
    .await
    .map_err(|error| format!("load Agent Substrate tracked processes: {error}"))?;
    tx.commit()
        .await
        .map_err(|error| format!("commit Agent Substrate transaction: {error}"))?;
    Ok(result)
}

pub(crate) async fn record_refusal(
    scope: &AgentSubstrateScope,
    call_id: &str,
    action: &str,
    reason_code: &str,
    detail: Value,
) {
    if let Err(error) = super::execution_log::append(
        &scope.pool,
        scope.task_id,
        scope.company_id,
        "dispatch_refused",
        "company-agent-substrate",
        json!({
            "reason": reason_code,
            "code": reason_code,
            "tool_name": "company_agent_substrate",
            "call_id": call_id,
            "action": action,
            "run_id": scope.run_id,
            "detail": detail,
        }),
    )
    .await
    {
        tracing::warn!(%error, "Agent Substrate refusal receipt append failed");
    }
}
