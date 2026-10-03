//! Durable detached-result delivery through the existing run event journal.
//!
//! MemoryDetachHost owns live tasks only. A result is visible to a model only
//! after its landing has committed. A provider dispatch claims its inputs in
//! the transaction that writes the exact encrypted request; acknowledgement
//! is only projection cleanup and can never release that ownership.

use hsm_agent_transport::{DetachedWork, DetachedWorkHost, LandedResult, MemoryDetachHost};
use serde_json::{Value, json};
use sqlx::{PgPool, Postgres, Transaction, types::Json};
use std::{
    collections::HashMap,
    sync::{Arc, Mutex, OnceLock},
};
use tokio::sync::Notify;
use uuid::Uuid;

use super::super::run_execution_events::{self, AppendRunEventBody};

pub const LANDING_EVENT: &str = "tool_result_landed";
pub const DELIVERY_CLAIM_EVENT: &str = "tool_result_delivery_claimed";
pub const DELIVERY_ACK_EVENT: &str = "tool_result_delivery_acknowledged";
const MAX_PENDING_RESULTS: i64 = 64;

fn completion_notify() -> &'static Notify {
    static NOTIFY: OnceLock<Notify> = OnceLock::new();
    NOTIFY.get_or_init(Notify::new)
}

/// Wake hint only. Consumers must always query durable unclaimed landings on
/// startup and after wake, so a process restart cannot lose the notification.
pub async fn wait_for_durable_completion() {
    completion_notify().notified().await;
}

pub fn landing_idempotency_key(session_id: &str, call_id: &str) -> String {
    format!(
        "detached-result:{}",
        digest(&json!([session_id, call_id])).trim_start_matches("sha256:")
    )
}

fn digest(value: &Value) -> String {
    hsm_api_contract::canonical_input_digest(value)
}

fn event_body(event_type: &str, tool: Option<String>, payload: Value) -> AppendRunEventBody {
    AppendRunEventBody {
        event_type: event_type.into(),
        phase: Some("completed".into()),
        lane: Some("detached_tool".into()),
        backend: Some("company_os".into()),
        model: None,
        tool_name: tool,
        duration_ms: None,
        error_code: None,
        fallback_reason: None,
        payload: Some(payload),
    }
}

pub(crate) async fn persist_landing_tx(
    tx: &mut Transaction<'_, Postgres>,
    company_id: Uuid,
    run_id: Uuid,
    task_id: Option<Uuid>,
    landed: &LandedResult,
) -> Result<Uuid, sqlx::Error> {
    let result = serde_json::to_value(&landed.result)
        .map_err(|error| sqlx::Error::Protocol(error.to_string()))?;
    let mut body = event_body(
        LANDING_EVENT,
        Some(landed.tool_name.clone()),
        json!({
            "idempotency_key": landing_idempotency_key(&landed.session_id, &landed.call_id),
            "result_digest": digest(&result),
            "session_id": landed.session_id,
            "call_id": landed.call_id,
            "turn": landed.turn,
            "status": if landed.result.success() { "succeeded" } else { "failed" },
            "detached": true,
            "result": result,
        }),
    );
    if !landed.result.success() {
        body.error_code = Some("detached_tool_failed".into());
    }
    let (row, _) =
        run_execution_events::append_guarded_idempotent_tx(tx, run_id, company_id, task_id, &body)
            .await?;
    super::super::work_wake::wake_in_tx(tx, super::super::work_wake::AGENT_CHAT).await?;
    Ok(row.id)
}

/// Called in the same transaction as encrypted ProviderDispatchIntent. The
/// parent run lock serializes this against queue promotion by an idle worker.
pub(crate) async fn claim_provider_inputs_tx(
    tx: &mut Transaction<'_, Postgres>,
    company_id: Uuid,
    run_id: Uuid,
    task_id: Option<Uuid>,
    session_id: &str,
    turn: u64,
    operation_id: &str,
    provider_key: &str,
    request: &str,
    call_ids: &[String],
) -> Result<(), sqlx::Error> {
    if call_ids.is_empty() {
        return Ok(());
    }
    if call_ids.len() > MAX_PENDING_RESULTS as usize {
        return Err(sqlx::Error::Protocol(
            "too many detached dispatch inputs".into(),
        ));
    }
    run_execution_events::ensure_append_allowed_tx(tx, run_id, company_id, task_id).await?;
    let request_digest = digest(&json!(request));
    let key_digest = digest(&json!(provider_key));
    for call_id in call_ids {
        let landing_id: Uuid = sqlx::query_scalar(
            "SELECT id FROM run_execution_events WHERE company_id=$1 AND run_id=$2
             AND event_type=$3 AND payload->>'idempotency_key'=$4",
        )
        .bind(company_id)
        .bind(run_id)
        .bind(LANDING_EVENT)
        .bind(landing_idempotency_key(session_id, call_id))
        .fetch_one(&mut **tx)
        .await?;
        let existing: Option<Json<Value>> = sqlx::query_scalar(
            "SELECT payload FROM run_execution_events WHERE company_id=$1 AND run_id=$2
             AND event_type=$3 AND payload->>'landing_event_id'=$4",
        )
        .bind(company_id)
        .bind(run_id)
        .bind(DELIVERY_CLAIM_EVENT)
        .bind(landing_id.to_string())
        .fetch_optional(&mut **tx)
        .await?;
        if let Some(existing) = existing {
            let owned = &existing.0;
            if owned["delivery"] != "provider_dispatch"
                || owned["owner_run_id"] != json!(run_id)
                || owned["owner_turn"] != json!(turn)
                || owned["session_id"] != session_id
                || owned["call_id"] != *call_id
                || owned["request_digest"] != request_digest
                || owned["provider_idempotency_key_digest"] != key_digest
            {
                return Err(sqlx::Error::Protocol(
                    "detached landing already has a different delivery owner".into(),
                ));
            }
            // One logical provider cycle may make safe retries. The encrypted
            // journal retains each attempt; ownership never moves to a new turn.
            continue;
        }
        let body = event_body(
            DELIVERY_CLAIM_EVENT,
            None,
            json!({
                "idempotency_key": format!("detached-claim:{landing_id}"),
                "landing_event_id": landing_id,
                "delivery": "provider_dispatch",
                "session_id": session_id,
                "call_id": call_id,
                "owner_run_id": run_id,
                "owner_turn": turn,
                "request_digest": request_digest,
                "provider_idempotency_key_digest": key_digest,
                "operation_id_digest": digest(&json!(operation_id)),
            }),
        );
        run_execution_events::append_guarded_idempotent_tx(tx, run_id, company_id, task_id, &body)
            .await?;
    }
    Ok(())
}

/// Per admitted AgentChat run; tenant/run identity is constructor-owned.
#[derive(Clone)]
pub struct DurableDetachHost {
    pool: PgPool,
    company_id: Uuid,
    run_id: Uuid,
    task_id: Option<Uuid>,
    session_id: String,
    memory: MemoryDetachHost,
    completions: Arc<Mutex<HashMap<String, tokio::task::JoinHandle<Result<Uuid, String>>>>>,
}

impl DurableDetachHost {
    pub fn new(pool: PgPool, company_id: Uuid, run_id: Uuid, task_id: Option<Uuid>) -> Self {
        Self::with_memory(pool, company_id, run_id, task_id, super::host())
    }

    pub(crate) fn with_memory(
        pool: PgPool,
        company_id: Uuid,
        run_id: Uuid,
        task_id: Option<Uuid>,
        memory: MemoryDetachHost,
    ) -> Self {
        Self {
            pool,
            company_id,
            run_id,
            task_id,
            session_id: super::agent_chat_session_id(company_id, run_id),
            memory,
            completions: Arc::new(Mutex::new(HashMap::new())),
        }
    }

    async fn persist(&self, result: &LandedResult) -> Result<Uuid, String> {
        if result.session_id != self.session_id {
            return Err("detached landing session mismatch".into());
        }
        let mut tx =
            company_os_core::database::begin_tenant_transaction(&self.pool, self.company_id)
                .await
                .map_err(|error| error.to_string())?;
        let id = persist_landing_tx(&mut tx, self.company_id, self.run_id, self.task_id, result)
            .await
            .map_err(|error| error.to_string())?;
        tx.commit().await.map_err(|error| error.to_string())?;
        completion_notify().notify_one();
        Ok(id)
    }

    /// Awaitable completion seam for callers that own detached work. This
    /// joins the live tool and commits its exact result before returning.
    pub async fn persist_completed_call(&self, call_id: &str) -> Result<Uuid, String> {
        let completion = self
            .completions
            .lock()
            .expect("completion registry poisoned")
            .remove(call_id);
        if let Some(completion) = completion {
            return completion
                .await
                .map_err(|error| format!("detached persistence task failed: {error}"))?;
        }
        self.persist_live_call(call_id).await
    }

    async fn persist_live_call(&self, call_id: &str) -> Result<Uuid, String> {
        self.memory.await_landed(&self.session_id, call_id).await;
        let result = self
            .memory
            .landed_result(&self.session_id, call_id)
            .ok_or_else(|| "detached call was cancelled without a landing".to_owned())?;
        self.persist(&result).await
    }
}

#[async_trait::async_trait]
impl DetachedWorkHost for DurableDetachHost {
    async fn detach_requested(&self, session_id: &str, call_id: &str) -> String {
        if session_id != self.session_id {
            return std::future::pending().await;
        }
        self.memory.detach_requested(session_id, call_id).await
    }

    fn accept(&self, work: DetachedWork) {
        if work.session_id != self.session_id {
            work.handle.abort();
            return;
        }
        let call_id = work.call_id.clone();
        self.memory.accept(work);
        let host = self.clone();
        let observed_call_id = call_id.clone();
        let completion = tokio::spawn(async move {
            // Retry only the idempotent receipt append, never the tool. If the
            // database stays unavailable the exact result remains in memory,
            // and a later pending_landed call retries before exposing it.
            for attempt in 0..6 {
                match host.persist_live_call(&observed_call_id).await {
                    Ok(id) => return Ok(id),
                    Err(error) if attempt == 5 => {
                        tracing::error!(call_id=%observed_call_id, %error, "detached landing could not be made durable; reconciliation required");
                        return Err(error);
                    }
                    Err(_) => {
                        tokio::time::sleep(std::time::Duration::from_millis(50 << attempt)).await
                    }
                }
            }
            unreachable!("bounded completion receipt retries always return")
        });
        self.completions
            .lock()
            .expect("completion registry poisoned")
            .insert(call_id, completion);
    }

    async fn pending_landed(&self, session_id: &str) -> Result<Vec<LandedResult>, String> {
        if session_id != self.session_id {
            return Err("detached delivery session mismatch".into());
        }
        for landed in self.memory.pending_landed(session_id).await? {
            self.persist(&landed).await?;
        }
        let mut tx =
            company_os_core::database::begin_tenant_transaction(&self.pool, self.company_id)
                .await
                .map_err(|error| error.to_string())?;
        let rows: Vec<(Option<String>, Json<Value>)> = sqlx::query_as(
            "SELECT landing.tool_name,landing.payload FROM run_execution_events landing
             WHERE landing.company_id=$1 AND landing.run_id=$2 AND landing.event_type=$3
             AND landing.payload->>'session_id'=$4
             AND NOT EXISTS(SELECT 1 FROM run_execution_events owner
               WHERE owner.company_id=landing.company_id AND owner.run_id=landing.run_id
                 AND owner.event_type=$5 AND owner.payload->>'landing_event_id'=landing.id::text)
             ORDER BY landing.event_seq LIMIT $6",
        )
        .bind(self.company_id)
        .bind(self.run_id)
        .bind(LANDING_EVENT)
        .bind(session_id)
        .bind(DELIVERY_CLAIM_EVENT)
        .bind(MAX_PENDING_RESULTS)
        .fetch_all(&mut *tx)
        .await
        .map_err(|error| error.to_string())?;
        tx.commit().await.map_err(|error| error.to_string())?;
        rows.into_iter()
            .map(|(tool, Json(payload))| {
                let result = payload
                    .get("result")
                    .ok_or("detached landing has no exact result")?;
                if payload["result_digest"] != digest(result) {
                    return Err("detached landing result digest mismatch".into());
                }
                Ok(LandedResult {
                    session_id: session_id.into(),
                    call_id: payload["call_id"]
                        .as_str()
                        .ok_or("detached landing has no call id")?
                        .into(),
                    turn: payload["turn"]
                        .as_u64()
                        .ok_or("detached landing has no turn")?,
                    tool_name: tool.ok_or("detached landing has no tool name")?,
                    result: serde_json::from_value(result.clone())
                        .map_err(|error| error.to_string())?,
                })
            })
            .collect()
    }

    async fn acknowledge_landed(
        &self,
        session_id: &str,
        call_ids: &[String],
    ) -> Result<(), String> {
        if session_id != self.session_id {
            return Err("detached acknowledgement session mismatch".into());
        }
        let mut tx =
            company_os_core::database::begin_tenant_transaction(&self.pool, self.company_id)
                .await
                .map_err(|error| error.to_string())?;
        run_execution_events::ensure_append_allowed_tx(
            &mut tx,
            self.run_id,
            self.company_id,
            self.task_id,
        )
        .await
        .map_err(|error| error.to_string())?;
        for call_id in call_ids {
            let landing_id: Uuid = sqlx::query_scalar(
                "SELECT landing.id FROM run_execution_events landing
                 JOIN run_execution_events owner ON owner.company_id=landing.company_id
                   AND owner.run_id=landing.run_id AND owner.event_type=$5
                   AND owner.payload->>'landing_event_id'=landing.id::text
                   AND owner.payload->>'delivery'='provider_dispatch'
                 WHERE landing.company_id=$1 AND landing.run_id=$2
                   AND landing.event_type=$3 AND landing.payload->>'idempotency_key'=$4",
            )
            .bind(self.company_id)
            .bind(self.run_id)
            .bind(LANDING_EVENT)
            .bind(landing_idempotency_key(session_id, call_id))
            .bind(DELIVERY_CLAIM_EVENT)
            .fetch_one(&mut *tx)
            .await
            .map_err(|error| error.to_string())?;
            let body = event_body(
                DELIVERY_ACK_EVENT,
                None,
                json!({
                    "idempotency_key": format!("detached-ack:{landing_id}"),
                    "landing_event_id": landing_id,
                    "session_id": session_id,
                    "call_id": call_id,
                }),
            );
            run_execution_events::append_guarded_idempotent_tx(
                &mut tx,
                self.run_id,
                self.company_id,
                self.task_id,
                &body,
            )
            .await
            .map_err(|error| error.to_string())?;
        }
        tx.commit().await.map_err(|error| error.to_string())?;
        self.memory.acknowledge_landed(session_id, call_ids).await
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::company_os::{
        agent_transport_adapter::{DispatchIntentJournal, RunScopeDispatchJournal},
        tool_cycle_journal::ToolCycleJournalRunScope,
        workspace_catalog::credential_env_lock,
    };

    async fn fixture(pool: &PgPool) -> (Uuid, Uuid, LandedResult) {
        let company: Uuid = sqlx::query_scalar(
            "INSERT INTO companies(slug,display_name) VALUES('durable-detached','Durable detached') RETURNING id",
        ).fetch_one(pool).await.unwrap();
        let run: Uuid = sqlx::query_scalar(
            "INSERT INTO agent_runs(company_id,status) VALUES($1,'running') RETURNING id",
        )
        .bind(company)
        .fetch_one(pool)
        .await
        .unwrap();
        let landed = LandedResult {
            session_id: super::super::agent_chat_session_id(company, run),
            call_id: "detached-one".into(),
            turn: 1,
            tool_name: "read".into(),
            result: hsm_agent_tools::ToolExecution::text("exact completed output"),
        };
        (company, run, landed)
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn completed_result_survives_reconstruction_without_reexecution(pool: PgPool) {
        let (company, run, landed) = fixture(&pool).await;
        let host = DurableDetachHost::with_memory(
            pool.clone(),
            company,
            run,
            None,
            MemoryDetachHost::new(),
        );
        let output = landed.result.clone();
        host.accept(DetachedWork {
            session_id: landed.session_id.clone(),
            turn: landed.turn,
            call_id: landed.call_id.clone(),
            tool_name: landed.tool_name.clone(),
            reason: "test".into(),
            handle: tokio::spawn(async move { output }),
        });
        host.persist_completed_call(&landed.call_id).await.unwrap();
        let recovered =
            DurableDetachHost::with_memory(pool, company, run, None, MemoryDetachHost::new());
        let pending = recovered.pending_landed(&landed.session_id).await.unwrap();
        assert_eq!(pending.len(), 1);
        assert_eq!(pending[0].call_id, landed.call_id);
        assert_eq!(pending[0].result.output, "exact completed output");
        assert!(recovered.pending_landed("foreign-session").await.is_err());
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn dispatch_owns_landing_only_with_exact_encrypted_intent(pool: PgPool) {
        let _env = credential_env_lock().await;
        let (company, run, landed) = fixture(&pool).await;
        let host = DurableDetachHost::with_memory(
            pool.clone(),
            company,
            run,
            None,
            MemoryDetachHost::new(),
        );
        host.persist(&landed).await.unwrap();
        host.persist(&landed).await.unwrap();
        let scope =
            ToolCycleJournalRunScope::new(pool.clone(), company, None, run, &landed.session_id)
                .unwrap();
        let journal = RunScopeDispatchJournal::new(scope.clone());
        let call_ids = vec![landed.call_id.clone()];
        let persist = |operation: &'static str, request: &'static str| {
            journal.persist_intent(
                &landed.session_id,
                2,
                operation,
                "stable-provider-key",
                request,
                hsm_agent_transport::RecoveryCapability::ReconcileOnly,
                &call_ids,
            )
        };
        // Encryption failure must roll back the claim that preceded it.
        std::env::set_var("HSM_COMPANY_CREDENTIALS_KEY", "invalid-test-key");
        assert!(persist("attempt-1", "exact request").await.is_err());
        assert_eq!(
            host.pending_landed(&landed.session_id).await.unwrap().len(),
            1
        );
        std::env::set_var(
            "HSM_COMPANY_CREDENTIALS_KEY",
            "base64:AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA=",
        );
        std::env::set_var("HSM_COMPANY_CREDENTIALS_KEY_ID", "detached-delivery-test");
        persist("attempt-1", "exact request").await.unwrap();
        assert!(
            host.pending_landed(&landed.session_id)
                .await
                .unwrap()
                .is_empty()
        );
        assert!(persist("attempt-2", "changed request").await.is_err());
        persist("attempt-2", "exact request").await.unwrap();
        let records = scope.call(2).load().await.unwrap();
        assert_eq!(
            records.len(),
            2,
            "only the exact request retries are durable"
        );
        let claims: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM run_execution_events WHERE company_id=$1 AND run_id=$2 AND event_type=$3",
        ).bind(company).bind(run).bind(DELIVERY_CLAIM_EVENT).fetch_one(&pool).await.unwrap();
        assert_eq!(claims, 1, "a retry retains one delivery owner");
        host.acknowledge_landed(&landed.session_id, &call_ids)
            .await
            .unwrap();
        let recovered =
            DurableDetachHost::with_memory(pool, company, run, None, MemoryDetachHost::new());
        assert!(
            recovered
                .pending_landed(&landed.session_id)
                .await
                .unwrap()
                .is_empty()
        );
        std::env::remove_var("HSM_COMPANY_CREDENTIALS_KEY_ID");
        std::env::remove_var("HSM_COMPANY_CREDENTIALS_KEY");
    }
}
