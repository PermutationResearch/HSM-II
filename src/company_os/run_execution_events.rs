//! Monotonic per-`run_id` execution trace for agent-chat / harness (TurnPlan v1 grammar).

use axum::{
    extract::{Extension, Path, Query, State},
    http::{HeaderMap, StatusCode},
    Json, Router,
};
use serde::{Deserialize, Serialize};
use serde_json::{json, Map, Value};
use sqlx::types::Json as SqlxJson;
use sqlx::{PgPool, Postgres, Transaction};
use uuid::Uuid;

use crate::console::ConsoleState;

use super::host_model_binding::HostModelBinding;
use super::no_db;
use super::runtime_control_protocol::TaskProgressProjection;
use super::runtime_event::RuntimeEventV2;

const RUN_EVENTS_SETTLEMENT_PENDING_CODE: &str = "run_events_settlement_pending";
const RUN_EVENT_IDEMPOTENCY_CONFLICT_CODE: &str = "run_event_idempotency_conflict";

/// Additive receipt columns were introduced after the original execution
/// event ledger.  The JSON receipt is the compatibility source of truth until
/// that migration is deployed; these names are kept in one place so writers,
/// readers, and operator utilities agree on the readiness check.
pub(crate) const MODEL_RECEIPT_COLUMNS: [&str; 9] = [
    "provider",
    "requested_model",
    "effective_model",
    "model_source",
    "host_model_binding",
    "prompt_tokens",
    "completion_tokens",
    "total_tokens",
    "cost_usd",
];

pub(crate) async fn model_receipt_columns_available(pool: &PgPool) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar(
        r#"SELECT count(*) = 9
             FROM information_schema.columns
            WHERE table_schema='public'
              AND table_name='run_execution_events'
              AND column_name = ANY($1::text[])"#,
    )
    .bind(MODEL_RECEIPT_COLUMNS.as_slice())
    .fetch_one(pool)
    .await
}

async fn model_receipt_columns_available_tx(
    tx: &mut Transaction<'_, Postgres>,
) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar(
        r#"SELECT count(*) = 9
             FROM information_schema.columns
            WHERE table_schema='public'
              AND table_name='run_execution_events'
              AND column_name = ANY($1::text[])"#,
    )
    .bind(MODEL_RECEIPT_COLUMNS.as_slice())
    .fetch_one(&mut **tx)
    .await
}

pub const COMPANY_ACTION_EVENT_SCHEMA_V1: &str = "hsm.company_os.action_event.v1";

#[derive(Debug, Deserialize)]
pub struct RunEventsQuery {
    #[serde(default)]
    pub after_seq: Option<i64>,
    /// Inclusive upper bound for replaying one captured report range.
    #[serde(default)]
    pub through_seq: Option<i64>,
    #[serde(default = "default_limit")]
    pub limit: i64,
}

fn default_limit() -> i64 {
    500
}

#[derive(Debug, Deserialize)]
pub struct AppendRunEventBody {
    pub event_type: String,
    #[serde(default)]
    pub phase: Option<String>,
    #[serde(default)]
    pub lane: Option<String>,
    #[serde(default)]
    pub backend: Option<String>,
    #[serde(default)]
    pub model: Option<String>,
    #[serde(default)]
    pub tool_name: Option<String>,
    #[serde(default)]
    pub duration_ms: Option<i32>,
    #[serde(default)]
    pub error_code: Option<String>,
    #[serde(default)]
    pub fallback_reason: Option<String>,
    #[serde(default)]
    pub payload: Option<Value>,
}

/// Convert a rich provider-neutral event into the legacy append body while
/// preserving the model/usage/cost receipt as structured JSON.  The SQL append
/// path projects those receipt keys into typed columns for analytics and keeps
/// the complete binding in `host_model_binding`.
pub fn append_body_from_runtime_event(
    event: &RuntimeEventV2,
) -> Result<AppendRunEventBody, String> {
    event.validate()?;
    if company_os_api::worker_events::is_host_only_execution_event(&event.event_kind) {
        return Err("host_only_execution_event".into());
    }
    let mut payload = match event.payload.clone() {
        Value::Object(map) => map,
        other => {
            let mut map = Map::new();
            map.insert("value".into(), other);
            map
        }
    };
    let binding = event.model_binding.as_ref();
    let receipt = json!({
        "provider": event
            .provider
            .clone()
            .or_else(|| binding.map(|value| value.provider.clone())),
        "requested_model": binding.and_then(|value| value.requested_model.clone()),
        "effective_model": event
            .effective_model
            .clone()
            .or_else(|| event.model.clone())
            .or_else(|| binding.map(|value| value.effective_model.clone())),
        "model_source": binding.map(|value| value.source.clone()),
        "fallback_reason": binding.and_then(|value| value.fallback_reason.clone()),
        "host_model_binding": binding,
        "prompt_tokens": event.usage.as_ref().and_then(|value| value.prompt_tokens),
        "completion_tokens": event.usage.as_ref().and_then(|value| value.completion_tokens),
        "total_tokens": event.usage.as_ref().and_then(|value| value.total_tokens),
        "cost_usd": event.cost_usd,
    });
    payload.insert("receipt".into(), receipt);
    payload.insert(
        "runtime_event".into(),
        json!({
            "schema": event.schema,
            "event_id": event.event_id,
            "run_id": event.run_id,
            "task_id": event.task_id,
            "attempt_id": event.attempt_id,
            "sequence": event.sequence,
            "parent_event_id": event.parent_event_id,
            "status": event.status,
            "provider": event.provider,
            "model": event.model,
            "requested_model": event.requested_model,
            "effective_model": event.effective_model,
            "model_source": event.model_source,
            "fallback_reason": event.fallback_reason,
            "host_model_binding": binding,
            "usage": event.usage,
            "cost_usd": event.cost_usd,
            "retry": event.retry,
            "compaction": event.compaction,
            "requires_action": event.requires_action,
            "hooks": event.hooks,
            "task_progress": event.task_progress,
            "context": event.context,
            "permission": event.permission,
            "mcp": event.mcp,
        }),
    );
    Ok(AppendRunEventBody {
        event_type: event.event_kind.clone(),
        phase: Some(event.status.clone()),
        lane: Some("runtime_event_v2".into()),
        backend: Some("provider_neutral".into()),
        model: event
            .model
            .clone()
            .or_else(|| binding.map(|value| value.effective_model.clone())),
        tool_name: None,
        duration_ms: None,
        error_code: None,
        fallback_reason: binding.and_then(|value| value.fallback_reason.clone()),
        payload: Some(Value::Object(payload)),
    })
}

pub async fn append_runtime_event(
    pool: &PgPool,
    run_id: Uuid,
    company_id: Uuid,
    task_id: Option<Uuid>,
    event: &RuntimeEventV2,
) -> Result<RunExecutionEventRow, sqlx::Error> {
    if event.run_id != run_id
        || event
            .task_id
            .is_some_and(|event_task_id| Some(event_task_id) != task_id)
    {
        return Err(sqlx::Error::Protocol(
            "runtime event identity contradicts the receipt target".into(),
        ));
    }
    let body = append_body_from_runtime_event(event).map_err(sqlx::Error::Protocol)?;
    append(pool, run_id, company_id, task_id, &body).await
}

// Both callers already hold the parent run lock via ensure_append_allowed_tx.
// The event ledger is append-only. FOR UPDATE would require UPDATE privileges
// even for the first read of an empty history.
async fn runtime_tail_tx(
    tx: &mut Transaction<'_, Postgres>,
    company_id: Uuid,
    run_id: Uuid,
) -> Result<Option<SqlxJson<Value>>, sqlx::Error> {
    sqlx::query_scalar(
        r#"SELECT payload
             FROM run_execution_events
            WHERE company_id=$1 AND run_id=$2 AND lane='runtime_event_v2'
            ORDER BY event_seq DESC
            LIMIT 1"#,
    )
    .bind(company_id)
    .bind(run_id)
    .fetch_optional(&mut **tx)
    .await
}

/// Append a runtime event using the next durable v2 sequence and parent. Live
/// broadcast consumers do not own a durable sequence, so native workers use
/// this helper instead of repeatedly submitting sequence `0` (which would be
/// rejected after the first model call). The run/task fence and tail lookup
/// share one transaction, making concurrent producers fail closed rather than
/// manufacturing duplicate lineage.
pub async fn append_next_runtime_event(
    pool: &PgPool,
    run_id: Uuid,
    company_id: Uuid,
    task_id: Option<Uuid>,
    event: &RuntimeEventV2,
) -> Result<RunExecutionEventRow, sqlx::Error> {
    if event.run_id != run_id
        || event
            .task_id
            .is_some_and(|event_task_id| Some(event_task_id) != task_id)
    {
        return Err(sqlx::Error::Protocol(
            "runtime event identity contradicts the receipt target".into(),
        ));
    }
    let mut tx = pool.begin().await?;
    ensure_append_allowed_tx(&mut tx, run_id, company_id, task_id).await?;
    let previous = runtime_tail_tx(&mut tx, company_id, run_id).await?;
    let mut event = event.clone();
    if let Some(payload) = previous {
        let previous_event = payload.0.get("runtime_event").ok_or_else(|| {
            sqlx::Error::Protocol(
                "runtime event v2 history is missing its canonical envelope".into(),
            )
        })?;
        let previous_sequence = previous_event
            .get("sequence")
            .and_then(Value::as_i64)
            .ok_or_else(|| {
                sqlx::Error::Protocol("runtime event v2 history has an invalid sequence".into())
            })?;
        // The parent must be the previous runtime event's own logical `event_id` (what
        // `validate_runtime_event_sequence_and_lineage_tx` looks up via
        // `payload->'runtime_event'->>'event_id'`), not the `run_execution_events` row's
        // DB-generated primary key -- those are independent UUIDs that never match, which
        // made every chained append after the first fail lineage validation.
        let previous_event_id = previous_event
            .get("event_id")
            .and_then(Value::as_str)
            .and_then(|raw| Uuid::parse_str(raw).ok())
            .ok_or_else(|| {
                sqlx::Error::Protocol("runtime event v2 history has an invalid event_id".into())
            })?;
        event.sequence = previous_sequence.saturating_add(1);
        event.parent_event_id = Some(previous_event_id);
    } else {
        event.sequence = 0;
        event.parent_event_id = None;
    }
    let body = append_body_from_runtime_event(&event).map_err(sqlx::Error::Protocol)?;
    let row = append_guarded_tx(&mut tx, run_id, company_id, task_id, &body).await?;
    tx.commit().await?;
    Ok(row)
}

#[derive(sqlx::FromRow)]
struct RunTaskBinding {
    task_id: Option<Uuid>,
    status: String,
}

#[derive(sqlx::FromRow)]
struct ListedRunExecutionEventRow {
    run_status: String,
    run_high_water_seq: i64,
    id: Option<Uuid>,
    event_seq: Option<i64>,
    event_type: Option<String>,
    phase: Option<String>,
    ts: Option<chrono::DateTime<chrono::Utc>>,
    lane: Option<String>,
    backend: Option<String>,
    model: Option<String>,
    provider: Option<String>,
    requested_model: Option<String>,
    effective_model: Option<String>,
    model_source: Option<String>,
    host_model_binding: Option<SqlxJson<Value>>,
    prompt_tokens: Option<i64>,
    completion_tokens: Option<i64>,
    total_tokens: Option<i64>,
    cost_usd: Option<f64>,
    tool_name: Option<String>,
    duration_ms: Option<i32>,
    error_code: Option<String>,
    fallback_reason: Option<String>,
    payload: Option<SqlxJson<Value>>,
    workflow_frame_id: Option<Uuid>,
    workflow_definition_version_id: Option<Uuid>,
    workflow_node_id: Option<String>,
    workflow_attempt: Option<i32>,
}

impl ListedRunExecutionEventRow {
    fn into_event(self, run_id: Uuid) -> Result<Option<RunExecutionEventRow>, sqlx::Error> {
        let Some(id) = self.id else {
            return Ok(None);
        };
        let missing = || sqlx::Error::Protocol("joined execution event is incomplete".into());
        let mut row = RunExecutionEventRow {
            id,
            run_id,
            event_seq: self.event_seq.ok_or_else(missing)?,
            event_type: self.event_type.ok_or_else(missing)?,
            phase: self.phase,
            ts: self.ts.ok_or_else(missing)?,
            lane: self.lane,
            backend: self.backend,
            model: self.model,
            provider: self.provider,
            requested_model: self.requested_model,
            effective_model: self.effective_model,
            model_source: self.model_source,
            host_model_binding: self.host_model_binding,
            prompt_tokens: self.prompt_tokens,
            completion_tokens: self.completion_tokens,
            total_tokens: self.total_tokens,
            cost_usd: self.cost_usd,
            tool_name: self.tool_name,
            duration_ms: self.duration_ms,
            error_code: self.error_code,
            fallback_reason: self.fallback_reason,
            payload: self.payload.ok_or_else(missing)?,
            workflow_frame_id: self.workflow_frame_id,
            workflow_definition_version_id: self.workflow_definition_version_id,
            workflow_node_id: self.workflow_node_id,
            workflow_attempt: self.workflow_attempt,
        };
        apply_embedded_receipt_projection(&mut row);
        Ok(Some(row))
    }
}

#[derive(sqlx::FromRow, Serialize)]
pub struct RunExecutionEventRow {
    pub id: Uuid,
    pub run_id: Uuid,
    pub event_seq: i64,
    pub event_type: String,
    pub phase: Option<String>,
    pub ts: chrono::DateTime<chrono::Utc>,
    pub lane: Option<String>,
    pub backend: Option<String>,
    pub model: Option<String>,
    pub provider: Option<String>,
    pub requested_model: Option<String>,
    pub effective_model: Option<String>,
    pub model_source: Option<String>,
    pub host_model_binding: Option<SqlxJson<Value>>,
    pub prompt_tokens: Option<i64>,
    pub completion_tokens: Option<i64>,
    pub total_tokens: Option<i64>,
    pub cost_usd: Option<f64>,
    pub tool_name: Option<String>,
    pub duration_ms: Option<i32>,
    pub error_code: Option<String>,
    pub fallback_reason: Option<String>,
    pub payload: SqlxJson<Value>,
    pub workflow_frame_id: Option<Uuid>,
    pub workflow_definition_version_id: Option<Uuid>,
    pub workflow_node_id: Option<String>,
    pub workflow_attempt: Option<i32>,
}

/// Populate the typed receipt projection from the embedded JSON receipt when
/// the additive columns are not present yet (or when reading a historical row
/// written before those columns existed).  This keeps the public event shape
/// stable without pretending the database migration has already run.
pub(super) fn apply_embedded_receipt_projection(row: &mut RunExecutionEventRow) {
    let Some(receipt) = row.payload.0.get("receipt").and_then(Value::as_object) else {
        return;
    };
    let string = |key: &str| {
        receipt
            .get(key)
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .map(ToOwned::to_owned)
    };
    if row.provider.is_none() {
        row.provider = string("provider");
    }
    if row.requested_model.is_none() {
        row.requested_model = string("requested_model");
    }
    if row.effective_model.is_none() {
        row.effective_model = string("effective_model").or_else(|| row.model.clone());
    }
    if row.model_source.is_none() {
        row.model_source = string("model_source");
    }
    if row.host_model_binding.is_none() {
        row.host_model_binding = receipt
            .get("host_model_binding")
            .filter(|value| !value.is_null())
            .cloned()
            .map(SqlxJson);
    }
    if row.prompt_tokens.is_none() {
        row.prompt_tokens = receipt.get("prompt_tokens").and_then(Value::as_i64);
    }
    if row.completion_tokens.is_none() {
        row.completion_tokens = receipt.get("completion_tokens").and_then(Value::as_i64);
    }
    if row.total_tokens.is_none() {
        row.total_tokens = receipt.get("total_tokens").and_then(Value::as_i64);
    }
    if row.cost_usd.is_none() {
        row.cost_usd = receipt.get("cost_usd").and_then(Value::as_f64);
    }
    if row.fallback_reason.is_none() {
        row.fallback_reason = string("fallback_reason");
    }
}

/// Public name for the immutable receipt projection. The storage row remains
/// the canonical event type; this alias makes the receipt contract explicit to
/// harness adapters without introducing a second mutable projection.
pub type RunReceipt = RunExecutionEventRow;

#[derive(Clone, Debug)]
pub(crate) struct WorkflowEventIdentity {
    pub(crate) frame_id: Uuid,
    pub(crate) definition_version_id: Uuid,
    pub(crate) node_id: String,
    pub(crate) attempt: i32,
}

pub async fn next_run_seq_tx(
    tx: &mut Transaction<'_, Postgres>,
    run_id: Uuid,
) -> Result<i64, sqlx::Error> {
    sqlx::query_scalar(
        r#"UPDATE agent_runs
           SET next_event_seq = next_event_seq + 1
           WHERE id = $1
           RETURNING next_event_seq"#,
    )
    .bind(run_id)
    .fetch_one(&mut **tx)
    .await
}

async fn next_run_seq_for_parent_tx(
    tx: &mut Transaction<'_, Postgres>,
    run_id: Uuid,
    company_id: Uuid,
    task_id: Option<Uuid>,
) -> Result<i64, sqlx::Error> {
    sqlx::query_scalar(
        r#"UPDATE agent_runs
           SET next_event_seq = next_event_seq + 1
           WHERE id = $1
             AND company_id = $2
             AND task_id IS NOT DISTINCT FROM $3
           RETURNING next_event_seq"#,
    )
    .bind(run_id)
    .bind(company_id)
    .bind(task_id)
    .fetch_one(&mut **tx)
    .await
}

/// Check the task-first/run-second settlement fence shared by every producer.
pub(crate) async fn ensure_append_allowed_tx(
    tx: &mut Transaction<'_, Postgres>,
    run_id: Uuid,
    company_id: Uuid,
    task_id: Option<Uuid>,
) -> Result<(), sqlx::Error> {
    if let Some(task_id) = task_id {
        let locked_task: Option<Uuid> =
            sqlx::query_scalar("SELECT id FROM tasks WHERE id=$1 AND company_id=$2 FOR UPDATE")
                .bind(task_id)
                .bind(company_id)
                .fetch_optional(&mut **tx)
                .await?;
        if locked_task != Some(task_id) {
            return Err(sqlx::Error::RowNotFound);
        }
    }
    let status: Option<String> = sqlx::query_scalar(
        r#"SELECT status FROM agent_runs
           WHERE id=$1 AND company_id=$2 AND task_id IS NOT DISTINCT FROM $3
           FOR UPDATE"#,
    )
    .bind(run_id)
    .bind(company_id)
    .bind(task_id)
    .fetch_optional(&mut **tx)
    .await?;
    let Some(status) = status else {
        return Err(sqlx::Error::RowNotFound);
    };
    if status == "settlement_pending" {
        return Err(sqlx::Error::Protocol(
            RUN_EVENTS_SETTLEMENT_PENDING_CODE.into(),
        ));
    }
    Ok(())
}

/// Transaction-bound append including the settlement guard. It takes the task
/// row `FOR UPDATE` first, then the run row, before allocating a sequence or
/// inserting the event. Every production producer must use this API.
pub(crate) async fn append_guarded_tx(
    tx: &mut Transaction<'_, Postgres>,
    run_id: Uuid,
    company_id: Uuid,
    task_id: Option<Uuid>,
    body: &AppendRunEventBody,
) -> Result<RunExecutionEventRow, sqlx::Error> {
    ensure_append_allowed_tx(tx, run_id, company_id, task_id).await?;
    // The v2 route is the provider-neutral, per-turn contract.  Unlike the
    // legacy append route it may not be downgraded to a model-free event:
    // every durable v2 turn must carry the exact immutable binding admitted
    // on its run.  The settlement guard above already locked the task/run in
    // the canonical parent-first order, so this comparison is race-safe and
    // does not introduce a second lock ordering.
    if body.lane.as_deref() == Some("runtime_event_v2") {
        validate_runtime_event_binding_tx(tx, run_id, company_id, task_id, body).await?;
    }
    append_insert_tx(
        tx,
        run_id,
        company_id,
        task_id,
        body,
        None,
        InsertAuthority::Generic,
    )
    .await
}

/// Opaque host-authored detached delivery observation. Callers can only obtain
/// one through semantic constructors below; labels, lane, backend, keys, and
/// digests are never caller supplied.
pub(crate) struct TrustedDetachedEvent {
    body: AppendRunEventBody,
    kind: TrustedDetachedEventKind,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum TrustedDetachedEventKind {
    Landing,
    ProviderClaim,
    QueuedClaim,
    Acknowledgement,
}

fn detached_digest(value: &Value) -> String {
    hsm_api_contract::canonical_input_digest(value)
}

fn detached_body(
    kind: TrustedDetachedEventKind,
    tool_name: Option<String>,
    payload: Value,
) -> TrustedDetachedEvent {
    let (event_type, error_code) = match kind {
        TrustedDetachedEventKind::Landing => (
            "tool_result_landed",
            (payload["status"] == "failed").then_some("detached_tool_failed"),
        ),
        TrustedDetachedEventKind::ProviderClaim | TrustedDetachedEventKind::QueuedClaim => {
            ("tool_result_delivery_claimed", None)
        }
        TrustedDetachedEventKind::Acknowledgement => ("tool_result_delivery_acknowledged", None),
    };
    TrustedDetachedEvent {
        kind,
        body: AppendRunEventBody {
            event_type: event_type.into(),
            phase: Some("completed".into()),
            lane: Some("detached_tool".into()),
            backend: Some("company_os".into()),
            model: None,
            tool_name,
            duration_ms: None,
            error_code: error_code.map(str::to_owned),
            fallback_reason: None,
            payload: Some(payload),
        },
    }
}

impl TrustedDetachedEvent {
    pub(crate) fn landing(
        company_id: Uuid,
        run_id: Uuid,
        tool_name: String,
        session_id: String,
        call_id: String,
        turn: u64,
        result: Value,
        succeeded: bool,
    ) -> Result<Self, sqlx::Error> {
        if tool_name.trim().is_empty() || call_id.trim().is_empty() {
            return Err(sqlx::Error::Protocol(
                "detached landing identity is empty".into(),
            ));
        }
        let canonical_session = super::detached_work::agent_chat_session_id(company_id, run_id);
        if session_id != canonical_session {
            return Err(sqlx::Error::Protocol(
                "detached landing session mismatch".into(),
            ));
        }
        let key = format!(
            "detached-result:{}",
            detached_digest(&serde_json::json!([session_id, call_id]))
                .trim_start_matches("sha256:")
        );
        Ok(detached_body(
            TrustedDetachedEventKind::Landing,
            Some(tool_name),
            serde_json::json!({
                "idempotency_key": key,
                "result_digest": detached_digest(&result),
                "session_id": session_id,
                "call_id": call_id,
                "turn": turn,
                "status": if succeeded { "succeeded" } else { "failed" },
                "detached": true,
                "result": result,
            }),
        ))
    }

    pub(crate) fn provider_claim(
        landing_event_id: Uuid,
        session_id: &str,
        call_id: &str,
        owner_run_id: Uuid,
        owner_turn: u64,
        request: &str,
        provider_key: &str,
        operation_id: &str,
    ) -> Self {
        detached_body(
            TrustedDetachedEventKind::ProviderClaim,
            None,
            serde_json::json!({
                "idempotency_key": format!("detached-claim:{landing_event_id}"),
                "landing_event_id": landing_event_id,
                "delivery": "provider_dispatch",
                "session_id": session_id,
                "call_id": call_id,
                "owner_run_id": owner_run_id,
                "owner_turn": owner_turn,
                "request_digest": detached_digest(&serde_json::json!(request)),
                "provider_idempotency_key_digest": detached_digest(&serde_json::json!(provider_key)),
                "operation_id_digest": detached_digest(&serde_json::json!(operation_id)),
            }),
        )
    }

    pub(crate) fn queued_claim(
        landing_event_id: Uuid,
        input_id: Uuid,
        tool_name: Option<String>,
    ) -> Self {
        detached_body(
            TrustedDetachedEventKind::QueuedClaim,
            tool_name,
            serde_json::json!({
                "idempotency_key": format!("detached-claim:{landing_event_id}"),
                "landing_event_id": landing_event_id,
                "delivery": "queued_input",
                "input_id": input_id,
            }),
        )
    }

    pub(crate) fn acknowledgement(landing_event_id: Uuid, session_id: &str, call_id: &str) -> Self {
        detached_body(
            TrustedDetachedEventKind::Acknowledgement,
            None,
            serde_json::json!({
                "idempotency_key": format!("detached-ack:{landing_event_id}"),
                "landing_event_id": landing_event_id,
                "session_id": session_id,
                "call_id": call_id,
            }),
        )
    }
}

async fn validate_trusted_detached_references_tx(
    tx: &mut Transaction<'_, Postgres>,
    run_id: Uuid,
    company_id: Uuid,
    event: &TrustedDetachedEvent,
) -> Result<(), sqlx::Error> {
    let payload = event.body.payload.as_ref().expect("semantic event payload");
    match event.kind {
        TrustedDetachedEventKind::Landing => {
            let expected = super::detached_work::agent_chat_session_id(company_id, run_id);
            if payload["session_id"].as_str() != Some(expected.as_str()) {
                return Err(sqlx::Error::Protocol(
                    "detached landing authority mismatch".into(),
                ));
            }
            Ok(())
        }
        TrustedDetachedEventKind::ProviderClaim => {
            let landing_id = payload["landing_event_id"]
                .as_str()
                .and_then(|value| Uuid::parse_str(value).ok())
                .ok_or_else(|| {
                    sqlx::Error::Protocol("provider claim landing reference is invalid".into())
                })?;
            let landing: Option<(String, String)> = sqlx::query_as(
                "SELECT payload->>'session_id',payload->>'call_id' FROM run_execution_events
                 WHERE company_id=$1 AND run_id=$2 AND id=$3 AND event_type='tool_result_landed'",
            )
            .bind(company_id)
            .bind(run_id)
            .bind(landing_id)
            .fetch_optional(&mut **tx)
            .await?;
            if landing.as_ref().is_none_or(|(session, call)| {
                payload["session_id"].as_str() != Some(session)
                    || payload["call_id"].as_str() != Some(call)
            }) {
                return Err(sqlx::Error::Protocol(
                    "provider claim landing reference is invalid".into(),
                ));
            }
            if payload["owner_run_id"]
                .as_str()
                .and_then(|value| Uuid::parse_str(value).ok())
                != Some(run_id)
                || payload["request_digest"].as_str().is_none()
                || payload["provider_idempotency_key_digest"]
                    .as_str()
                    .is_none()
                || payload["operation_id_digest"].as_str().is_none()
            {
                return Err(sqlx::Error::Protocol(
                    "provider claim authority is invalid".into(),
                ));
            }
            Ok(())
        }
        TrustedDetachedEventKind::QueuedClaim => {
            let landing_id = payload["landing_event_id"]
                .as_str()
                .and_then(|value| Uuid::parse_str(value).ok())
                .ok_or_else(|| {
                    sqlx::Error::Protocol("queued claim landing reference is invalid".into())
                })?;
            let landing_exists: bool = sqlx::query_scalar(
                "SELECT EXISTS(SELECT 1 FROM run_execution_events WHERE company_id=$1 AND run_id=$2 AND id=$3 AND event_type='tool_result_landed')",
            ).bind(company_id).bind(run_id).bind(landing_id).fetch_one(&mut **tx).await?;
            let input_id = payload["input_id"]
                .as_str()
                .and_then(|value| Uuid::parse_str(value).ok());
            let input_exists: bool = sqlx::query_scalar(
                "SELECT EXISTS(SELECT 1 FROM agent_chat_inputs
                 WHERE company_id=$1 AND id=$2 AND actor='agent_chat_completion'
                   AND kind='tool' AND idempotency_key=$3)",
            )
            .bind(company_id)
            .bind(input_id)
            .bind(format!("detached-landing:{landing_id}"))
            .fetch_one(&mut **tx)
            .await?;
            if !landing_exists || !input_exists {
                return Err(sqlx::Error::Protocol(
                    "queued claim reference is invalid".into(),
                ));
            }
            Ok(())
        }
        TrustedDetachedEventKind::Acknowledgement => {
            let landing_id = payload["landing_event_id"]
                .as_str()
                .and_then(|value| Uuid::parse_str(value).ok())
                .ok_or_else(|| {
                    sqlx::Error::Protocol("acknowledgement landing reference is invalid".into())
                })?;
            let session = payload["session_id"].as_str().ok_or_else(|| {
                sqlx::Error::Protocol("acknowledgement session is invalid".into())
            })?;
            let call = payload["call_id"]
                .as_str()
                .ok_or_else(|| sqlx::Error::Protocol("acknowledgement call is invalid".into()))?;
            let valid: bool = sqlx::query_scalar(
                "SELECT EXISTS(SELECT 1 FROM run_execution_events landing JOIN run_execution_events claim
                 ON claim.company_id=landing.company_id AND claim.run_id=landing.run_id
                 AND claim.event_type='tool_result_delivery_claimed' AND claim.payload->>'landing_event_id'=landing.id::text
                 AND claim.payload->>'delivery'='provider_dispatch'
                 WHERE landing.company_id=$1 AND landing.run_id=$2 AND landing.id=$3
                   AND landing.event_type='tool_result_landed' AND landing.payload->>'session_id'=$4 AND landing.payload->>'call_id'=$5)",
            ).bind(company_id).bind(run_id).bind(landing_id).bind(session).bind(call).fetch_one(&mut **tx).await?;
            if !valid {
                return Err(sqlx::Error::Protocol(
                    "acknowledgement claim reference is invalid".into(),
                ));
            }
            Ok(())
        }
    }
}

#[derive(Clone, Copy)]
enum InsertAuthority {
    Generic,
    TrustedDetached,
}

pub(crate) async fn append_trusted_detached_idempotent_tx(
    tx: &mut Transaction<'_, Postgres>,
    run_id: Uuid,
    company_id: Uuid,
    task_id: Option<Uuid>,
    event: &TrustedDetachedEvent,
) -> Result<(RunExecutionEventRow, bool), sqlx::Error> {
    ensure_append_allowed_tx(tx, run_id, company_id, task_id).await?;
    let body = &event.body;
    validate_trusted_detached_references_tx(tx, run_id, company_id, event).await?;
    if let Some(key) = event_idempotency_key(body)? {
        let existing_id: Option<Uuid> = sqlx::query_scalar(
            r#"SELECT id FROM run_execution_events
                WHERE company_id=$1 AND run_id=$2
                  AND payload->>'idempotency_key'=$3"#,
        )
        .bind(company_id)
        .bind(run_id)
        .bind(key)
        .fetch_optional(&mut **tx)
        .await?;
        if let Some(existing_id) = existing_id {
            let row = fetch_run_event_by_id_tx(tx, existing_id).await?;
            if !run_event_matches_body(&row, body) {
                return Err(sqlx::Error::Protocol(
                    RUN_EVENT_IDEMPOTENCY_CONFLICT_CODE.into(),
                ));
            }
            return Ok((row, false));
        }
    }
    let row = append_insert_tx(
        tx,
        run_id,
        company_id,
        task_id,
        body,
        None,
        InsertAuthority::TrustedDetached,
    )
    .await?;
    Ok((row, true))
}

fn event_idempotency_key(body: &AppendRunEventBody) -> Result<Option<&str>, sqlx::Error> {
    let Some(value) = body
        .payload
        .as_ref()
        .and_then(|payload| payload.get("idempotency_key"))
    else {
        return Ok(None);
    };
    let Some(key) = value.as_str() else {
        return Err(sqlx::Error::Protocol(
            "run event idempotency_key must be a string".into(),
        ));
    };
    let mut chars = key.chars();
    if key.len() > 256
        || !chars
            .next()
            .is_some_and(|value| value.is_ascii_alphanumeric())
        || !chars
            .all(|value| value.is_ascii_alphanumeric() || matches!(value, '.' | '_' | ':' | '-'))
    {
        return Err(sqlx::Error::Protocol(
            "run event idempotency_key is invalid".into(),
        ));
    }
    Ok(Some(key))
}

async fn fetch_run_event_by_id_tx(
    tx: &mut Transaction<'_, Postgres>,
    id: Uuid,
) -> Result<RunExecutionEventRow, sqlx::Error> {
    let receipt_columns_available = model_receipt_columns_available_tx(tx).await?;
    let select_sql = if receipt_columns_available {
        r#"SELECT id, run_id, event_seq, event_type, phase, ts, lane, backend, model,
                  provider, requested_model, effective_model, model_source,
                  host_model_binding, prompt_tokens, completion_tokens, total_tokens, cost_usd,
                  tool_name, duration_ms, error_code, fallback_reason, payload,
                  workflow_frame_id, workflow_definition_version_id,
                  workflow_node_id, workflow_attempt
             FROM run_execution_events WHERE id=$1"#
    } else {
        r#"SELECT id, run_id, event_seq, event_type, phase, ts, lane, backend, model,
                  NULL::text AS provider, NULL::text AS requested_model,
                  NULL::text AS effective_model, NULL::text AS model_source,
                  NULL::jsonb AS host_model_binding, NULL::bigint AS prompt_tokens,
                  NULL::bigint AS completion_tokens, NULL::bigint AS total_tokens,
                  NULL::double precision AS cost_usd,
                  tool_name, duration_ms, error_code, fallback_reason, payload,
                  workflow_frame_id, workflow_definition_version_id,
                  workflow_node_id, workflow_attempt
             FROM run_execution_events WHERE id=$1"#
    };
    let mut row = sqlx::query_as::<_, RunExecutionEventRow>(select_sql)
        .bind(id)
        .fetch_one(&mut **tx)
        .await?;
    apply_embedded_receipt_projection(&mut row);
    Ok(row)
}

fn run_event_matches_body(row: &RunExecutionEventRow, body: &AppendRunEventBody) -> bool {
    row.event_type == body.event_type
        && row.phase == body.phase
        && row.lane == body.lane
        && row.backend == body.backend
        && row.model == body.model
        && row.tool_name == body.tool_name
        && row.duration_ms == body.duration_ms
        && row.error_code == body.error_code
        && row.fallback_reason == body.fallback_reason
        && row.payload.0
            == normalize_payload_for_raw_output_contract(
                body.tool_name.as_deref(),
                body.payload.clone(),
            )
}

pub(crate) async fn append_guarded_idempotent_tx(
    tx: &mut Transaction<'_, Postgres>,
    run_id: Uuid,
    company_id: Uuid,
    task_id: Option<Uuid>,
    body: &AppendRunEventBody,
) -> Result<(RunExecutionEventRow, bool), sqlx::Error> {
    ensure_append_allowed_tx(tx, run_id, company_id, task_id).await?;
    if company_os_api::worker_events::is_host_only_execution_event(&body.event_type) {
        return Err(sqlx::Error::Protocol("host_only_execution_event".into()));
    }
    if let Some(key) = event_idempotency_key(body)? {
        let existing_id: Option<Uuid> = sqlx::query_scalar(
            r#"SELECT id FROM run_execution_events
                WHERE company_id=$1 AND run_id=$2
                  AND payload->>'idempotency_key'=$3"#,
        )
        .bind(company_id)
        .bind(run_id)
        .bind(key)
        .fetch_optional(&mut **tx)
        .await?;
        if let Some(existing_id) = existing_id {
            let row = fetch_run_event_by_id_tx(tx, existing_id).await?;
            if !run_event_matches_body(&row, body) {
                return Err(sqlx::Error::Protocol(
                    RUN_EVENT_IDEMPOTENCY_CONFLICT_CODE.into(),
                ));
            }
            return Ok((row, false));
        }
    }
    let row = append_insert_tx(
        tx,
        run_id,
        company_id,
        task_id,
        body,
        None,
        InsertAuthority::Generic,
    )
    .await?;
    Ok((row, true))
}

async fn validate_runtime_event_binding_tx(
    tx: &mut Transaction<'_, Postgres>,
    run_id: Uuid,
    company_id: Uuid,
    task_id: Option<Uuid>,
    body: &AppendRunEventBody,
) -> Result<(), sqlx::Error> {
    let runtime_event = body
        .payload
        .as_ref()
        .and_then(|payload| payload.get("runtime_event"))
        .ok_or_else(|| {
            sqlx::Error::Protocol(
                "runtime event v2 receipt is missing its canonical runtime_event envelope".into(),
            )
        })?;
    validate_runtime_event_sequence_and_lineage_tx(tx, run_id, company_id, runtime_event).await?;
    let supplied = runtime_event
        .get("host_model_binding")
        .filter(|value| !value.is_null())
        .ok_or_else(|| {
            sqlx::Error::Protocol(
                "runtime event v2 requires an immutable host_model_binding".into(),
            )
        })?;
    let supplied: HostModelBinding = serde_json::from_value(supplied.clone()).map_err(|error| {
        sqlx::Error::Protocol(format!(
            "runtime event host_model_binding is malformed: {error}"
        ))
    })?;
    supplied
        .validate_for_event()
        .map_err(sqlx::Error::Protocol)?;

    let admitted: Option<SqlxJson<Value>> = sqlx::query_scalar(
        r#"SELECT meta
             FROM agent_runs
            WHERE id=$1 AND company_id=$2 AND task_id IS NOT DISTINCT FROM $3
            FOR UPDATE"#,
    )
    .bind(run_id)
    .bind(company_id)
    .bind(task_id)
    .fetch_optional(&mut **tx)
    .await?;
    let Some(admitted) = admitted else {
        return Err(sqlx::Error::RowNotFound);
    };
    let Some(value) = admitted
        .0
        .get(super::host_model_binding::HOST_MODEL_BINDING_META_KEY)
    else {
        return Err(sqlx::Error::Protocol(
            "runtime event target run has no immutable host_model_binding".into(),
        ));
    };
    let admitted: HostModelBinding = serde_json::from_value(value.clone()).map_err(|error| {
        sqlx::Error::Protocol(format!(
            "target run host_model_binding is malformed: {error}"
        ))
    })?;
    admitted
        .validate_for_event()
        .map_err(sqlx::Error::Protocol)?;
    if supplied != admitted {
        return Err(sqlx::Error::Protocol(
            "runtime event host_model_binding contradicts the immutable run authority".into(),
        ));
    }
    Ok(())
}

/// Verify the provider-neutral sequence and parent chain against durable
/// events before allocating the storage sequence.  The harness sequence is a
/// per-run logical sequence (it may start at zero); the database event_seq is
/// the storage sequence and is intentionally kept separate.  Comparing with
/// the persisted v2 envelope makes restarts and concurrent producers fail
/// closed instead of silently accepting duplicate or orphaned events.
async fn validate_runtime_event_sequence_and_lineage_tx(
    tx: &mut Transaction<'_, Postgres>,
    run_id: Uuid,
    company_id: Uuid,
    runtime_event: &Value,
) -> Result<(), sqlx::Error> {
    let event_id = runtime_event
        .get("event_id")
        .and_then(Value::as_str)
        .and_then(|value| Uuid::parse_str(value).ok())
        .ok_or_else(|| sqlx::Error::Protocol("runtime event event_id is invalid".into()))?;
    if event_id.is_nil() {
        return Err(sqlx::Error::Protocol(
            "runtime event event_id must be non-nil".into(),
        ));
    }
    let sequence = runtime_event
        .get("sequence")
        .and_then(Value::as_i64)
        .ok_or_else(|| sqlx::Error::Protocol("runtime event sequence is invalid".into()))?;
    if sequence < 0 {
        return Err(sqlx::Error::Protocol(
            "runtime event sequence must be non-negative".into(),
        ));
    }
    let parent_event_id = runtime_event
        .get("parent_event_id")
        .filter(|value| !value.is_null())
        .and_then(Value::as_str)
        .map(Uuid::parse_str)
        .transpose()
        .map_err(|_| sqlx::Error::Protocol("runtime event parent_event_id is invalid".into()))?;
    if parent_event_id == Some(event_id) {
        return Err(sqlx::Error::Protocol(
            "runtime event cannot parent itself".into(),
        ));
    }

    let previous = runtime_tail_tx(tx, company_id, run_id).await?;
    if let Some(previous_payload) = previous {
        let previous_event = previous_payload.0.get("runtime_event").ok_or_else(|| {
            sqlx::Error::Protocol(
                "runtime event v2 history is missing its canonical envelope".into(),
            )
        })?;
        let previous_sequence = previous_event
            .get("sequence")
            .and_then(Value::as_i64)
            .ok_or_else(|| {
                sqlx::Error::Protocol("runtime event v2 history has an invalid sequence".into())
            })?;
        if sequence <= previous_sequence {
            return Err(sqlx::Error::Protocol(format!(
                "runtime event sequence {sequence} is not greater than persisted sequence {previous_sequence}"
            )));
        }
        if parent_event_id.is_none() {
            return Err(sqlx::Error::Protocol(
                "runtime event after the first v2 event requires parent_event_id".into(),
            ));
        }
        // A producer may branch from an earlier event, but it must prove that
        // the parent belongs to this run and precedes the child.
        let parent_id = parent_event_id.expect("checked above");
        let parent_payload: Option<SqlxJson<Value>> = sqlx::query_scalar(
            r#"SELECT payload
                 FROM run_execution_events
                WHERE company_id=$1 AND run_id=$2 AND lane='runtime_event_v2'
                  AND payload->'runtime_event'->>'event_id'=$3"#,
        )
        .bind(company_id)
        .bind(run_id)
        .bind(parent_id.to_string())
        .fetch_optional(&mut **tx)
        .await?;
        let Some(parent_payload) = parent_payload else {
            return Err(sqlx::Error::Protocol(
                "runtime event parent_event_id is not an event in the target run".into(),
            ));
        };
        let parent_event = parent_payload.0.get("runtime_event").ok_or_else(|| {
            sqlx::Error::Protocol("runtime event parent is not a v2 envelope".into())
        })?;
        let parent_sequence = parent_event
            .get("sequence")
            .and_then(Value::as_i64)
            .ok_or_else(|| {
                sqlx::Error::Protocol("runtime event parent has an invalid sequence".into())
            })?;
        if parent_sequence >= sequence {
            return Err(sqlx::Error::Protocol(
                "runtime event parent sequence must precede child sequence".into(),
            ));
        }
    } else if parent_event_id.is_some() {
        return Err(sqlx::Error::Protocol(
            "first runtime event cannot reference a parent".into(),
        ));
    }
    Ok(())
}

/// Model, provider, usage, and cost are receipt metadata rather than caller
/// assertions.  Once any of them is present, the append must carry the exact
/// immutable host authority that admitted the run.  Model-free legacy events
/// remain compatible and continue through the existing append path.
fn validate_model_receipt_authority(
    body: &AppendRunEventBody,
    receipt: &Value,
) -> Result<(), String> {
    let binding_value = receipt
        .get("host_model_binding")
        .filter(|value| !value.is_null());
    let model_metadata_present = body.model.is_some()
        || body.fallback_reason.is_some()
        || [
            "provider",
            "requested_model",
            "effective_model",
            "model_source",
            "fallback_reason",
            "prompt_tokens",
            "completion_tokens",
            "total_tokens",
            "cost_usd",
        ]
        .iter()
        .any(|key| receipt.get(*key).is_some_and(|value| !value.is_null()))
        || binding_value.is_some();
    if !model_metadata_present {
        return Ok(());
    }
    let Some(binding_value) = binding_value else {
        return Err("model-aware run receipt requires an immutable host_model_binding".to_string());
    };
    let binding: HostModelBinding = serde_json::from_value(binding_value.clone())
        .map_err(|error| format!("host_model_binding is malformed: {error}"))?;
    binding.validate_for_event()?;

    let receipt_string = |key: &str| {
        receipt
            .get(key)
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|value| !value.is_empty())
    };
    if body
        .model
        .as_deref()
        .is_some_and(|model| model != binding.effective_model)
    {
        return Err("run receipt model contradicts host_model_binding".to_string());
    }
    if receipt_string("provider").is_some_and(|provider| provider != binding.provider) {
        return Err("run receipt provider contradicts host_model_binding".to_string());
    }
    if receipt_string("requested_model") != binding.requested_model.as_deref()
        && receipt
            .get("requested_model")
            .is_some_and(|value| !value.is_null())
    {
        return Err("run receipt requested_model contradicts host_model_binding".to_string());
    }
    if receipt_string("effective_model").is_some_and(|model| model != binding.effective_model) {
        return Err("run receipt effective_model contradicts host_model_binding".to_string());
    }
    if receipt_string("model_source").is_some_and(|source| source != binding.source) {
        return Err("run receipt model_source contradicts host_model_binding".to_string());
    }
    if receipt_string("fallback_reason") != binding.fallback_reason.as_deref()
        && receipt
            .get("fallback_reason")
            .is_some_and(|value| !value.is_null())
    {
        return Err("run receipt fallback_reason contradicts host_model_binding".to_string());
    }
    Ok(())
}

/// Validate model-aware receipt metadata against the immutable authority
/// captured on the target run.  Shape validation alone is insufficient: a
/// caller could otherwise attach a valid binding from a different host/run.
/// `ensure_append_allowed_tx` locks the same run row before this helper is
/// called, so the comparison and append share one transaction snapshot.
async fn validate_model_receipt_authority_tx(
    tx: &mut Transaction<'_, Postgres>,
    run_id: Uuid,
    company_id: Uuid,
    task_id: Option<Uuid>,
    body: &AppendRunEventBody,
    receipt: &Value,
) -> Result<(), sqlx::Error> {
    validate_model_receipt_authority(body, receipt).map_err(sqlx::Error::Protocol)?;

    let binding_value = receipt
        .get("host_model_binding")
        .filter(|value| !value.is_null());
    let model_metadata_present = body.model.is_some()
        || body.fallback_reason.is_some()
        || [
            "provider",
            "requested_model",
            "effective_model",
            "model_source",
            "fallback_reason",
            "prompt_tokens",
            "completion_tokens",
            "total_tokens",
            "cost_usd",
        ]
        .iter()
        .any(|key| receipt.get(*key).is_some_and(|value| !value.is_null()))
        || binding_value.is_some();
    if !model_metadata_present {
        return Ok(());
    }

    let Some(binding_value) = binding_value else {
        // The pure validator above returns this too; retain an explicit guard
        // here so this helper remains fail-closed if its metadata predicate is
        // ever changed independently.
        return Err(sqlx::Error::Protocol(
            "model-aware run receipt requires an immutable host_model_binding".into(),
        ));
    };
    let supplied: HostModelBinding =
        serde_json::from_value(binding_value.clone()).map_err(|error| {
            sqlx::Error::Protocol(format!("host_model_binding is malformed: {error}"))
        })?;

    let run_meta: Option<SqlxJson<Value>> = sqlx::query_scalar(
        r#"SELECT meta
             FROM agent_runs
            WHERE id = $1
              AND company_id = $2
              AND task_id IS NOT DISTINCT FROM $3
            FOR UPDATE"#,
    )
    .bind(run_id)
    .bind(company_id)
    .bind(task_id)
    .fetch_optional(&mut **tx)
    .await?;
    let Some(run_meta) = run_meta else {
        return Err(sqlx::Error::RowNotFound);
    };
    let Some(admitted_value) = run_meta.0.get("host_model_binding") else {
        return Err(sqlx::Error::Protocol(
            "model-aware receipt target run has no immutable host_model_binding".into(),
        ));
    };
    let admitted: HostModelBinding =
        serde_json::from_value(admitted_value.clone()).map_err(|error| {
            sqlx::Error::Protocol(format!(
                "target run host_model_binding is malformed: {error}"
            ))
        })?;
    admitted
        .validate_for_event()
        .map_err(sqlx::Error::Protocol)?;
    if supplied != admitted {
        return Err(sqlx::Error::Protocol(
            "run receipt host_model_binding contradicts the immutable run authority".into(),
        ));
    }
    Ok(())
}

pub async fn append(
    pool: &PgPool,
    run_id: Uuid,
    company_id: Uuid,
    task_id: Option<Uuid>,
    body: &AppendRunEventBody,
) -> Result<RunExecutionEventRow, sqlx::Error> {
    let mut tx = pool.begin().await?;
    let row = append_guarded_tx(&mut tx, run_id, company_id, task_id, body).await?;
    tx.commit().await?;
    Ok(row)
}

pub(crate) async fn append_workflow_tx(
    tx: &mut Transaction<'_, Postgres>,
    run_id: Uuid,
    company_id: Uuid,
    task_id: Option<Uuid>,
    body: &AppendRunEventBody,
    workflow: &WorkflowEventIdentity,
) -> Result<RunExecutionEventRow, sqlx::Error> {
    ensure_append_allowed_tx(tx, run_id, company_id, task_id).await?;
    append_insert_tx(
        tx,
        run_id,
        company_id,
        task_id,
        body,
        Some(workflow),
        InsertAuthority::Generic,
    )
    .await
}

/// Raw sequence allocation and insert. This deliberately has no public or
/// crate-visible API: only this module's tests may construct an event without
/// the settlement fence for snapshot/race fixtures.
async fn append_insert_tx(
    tx: &mut Transaction<'_, Postgres>,
    run_id: Uuid,
    company_id: Uuid,
    task_id: Option<Uuid>,
    body: &AppendRunEventBody,
    workflow: Option<&WorkflowEventIdentity>,
    authority: InsertAuthority,
) -> Result<RunExecutionEventRow, sqlx::Error> {
    // This host observation belongs to task_events at the transport boundary;
    // no generic or runtime-v2 run-event producer may impersonate it.
    if !matches!(authority, InsertAuthority::TrustedDetached)
        && company_os_api::worker_events::is_host_only_execution_event(&body.event_type)
    {
        return Err(sqlx::Error::Protocol("host_only_execution_event".into()));
    }
    let seq = next_run_seq_for_parent_tx(tx, run_id, company_id, task_id).await?;
    let payload =
        normalize_payload_for_raw_output_contract(body.tool_name.as_deref(), body.payload.clone());
    // Observability, not refusal: the payload is already a committed fact,
    // and a gap in the ledger would be worse than an unregistered label. The
    // registry's scan test is the fail-closed layer for known producers.
    if let Some(schema) = super::event_schema_registry::unregistered_embedded_schema(&payload) {
        tracing::warn!(
            target: "hsm.company_os.event_schema_registry",
            %run_id,
            event_type = %body.event_type,
            schema,
            "run event payload declares an unregistered schema string"
        );
    }
    let receipt = payload
        .get("receipt")
        .filter(|value| value.is_object())
        .unwrap_or(&payload);
    let receipt_string = |key: &str| {
        receipt
            .get(key)
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .map(ToOwned::to_owned)
    };
    let receipt_i64 = |key: &str| receipt.get(key).and_then(Value::as_i64);
    let receipt_f64 = |key: &str| receipt.get(key).and_then(Value::as_f64);
    validate_model_receipt_authority_tx(tx, run_id, company_id, task_id, body, receipt).await?;
    let provider = receipt_string("provider");
    let requested_model = receipt_string("requested_model");
    let effective_model = receipt_string("effective_model");
    let model_source = receipt_string("model_source");
    let host_model_binding = receipt
        .get("host_model_binding")
        .filter(|value| !value.is_null())
        .cloned()
        .map(SqlxJson);
    let prompt_tokens = receipt_i64("prompt_tokens");
    let completion_tokens = receipt_i64("completion_tokens");
    let total_tokens = receipt_i64("total_tokens");
    let cost_usd = receipt_f64("cost_usd");
    let receipt_columns_available = model_receipt_columns_available_tx(tx).await?;
    let insert_sql = if receipt_columns_available {
        r#"INSERT INTO run_execution_events (
               run_id, company_id, task_id, event_seq, event_type, phase,
               lane, backend, model, provider, requested_model, effective_model, model_source,
               host_model_binding, prompt_tokens, completion_tokens, total_tokens, cost_usd,
               tool_name, duration_ms, error_code, fallback_reason, payload,
               workflow_frame_id, workflow_definition_version_id,
               workflow_node_id, workflow_attempt
           ) VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, $13,
                     $14, $15, $16, $17, $18, $19, $20, $21, $22, $23, $24,
                     $25, $26, $27)
           RETURNING id, run_id, event_seq, event_type, phase, ts, lane, backend, model,
                     provider, requested_model, effective_model, model_source,
                     host_model_binding, prompt_tokens, completion_tokens, total_tokens, cost_usd,
                     tool_name, duration_ms, error_code, fallback_reason, payload,
                     workflow_frame_id, workflow_definition_version_id,
                     workflow_node_id, workflow_attempt"#
    } else {
        // Before the additive migration is deployed, keep the complete
        // receipt in JSON and project the absent typed columns as NULL.  The
        // read path fills them back from payload.receipt, so no model/usage/
        // cost fact is lost and callers do not need a second protocol.
        r#"INSERT INTO run_execution_events (
               run_id, company_id, task_id, event_seq, event_type, phase,
               lane, backend, model, tool_name, duration_ms, error_code,
               fallback_reason, payload, workflow_frame_id,
               workflow_definition_version_id, workflow_node_id, workflow_attempt
           ) VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12,
                     $13, $14, $15, $16, $17, $18)
           RETURNING id, run_id, event_seq, event_type, phase, ts, lane, backend, model,
                     NULL::text AS provider, NULL::text AS requested_model,
                     NULL::text AS effective_model, NULL::text AS model_source,
                     NULL::jsonb AS host_model_binding, NULL::bigint AS prompt_tokens,
                     NULL::bigint AS completion_tokens, NULL::bigint AS total_tokens,
                     NULL::double precision AS cost_usd,
                     tool_name, duration_ms, error_code, fallback_reason, payload,
                     workflow_frame_id, workflow_definition_version_id,
                     workflow_node_id, workflow_attempt"#
    };
    // Keep a copy for the same-transaction progress projection below.  The
    // receipt insert consumes the JSON value by bind, so this must be cloned
    // before the query is built.
    let progress_payload = payload.clone();
    let mut query = sqlx::query_as::<_, RunExecutionEventRow>(insert_sql)
        .bind(run_id)
        .bind(company_id)
        .bind(task_id)
        .bind(seq)
        .bind(&body.event_type)
        .bind(body.phase.as_deref())
        .bind(body.lane.as_deref())
        .bind(body.backend.as_deref())
        .bind(body.model.as_deref());
    if receipt_columns_available {
        query = query
            .bind(provider)
            .bind(requested_model)
            .bind(effective_model)
            .bind(model_source)
            .bind(host_model_binding)
            .bind(prompt_tokens)
            .bind(completion_tokens)
            .bind(total_tokens)
            .bind(cost_usd)
            .bind(body.tool_name.as_deref())
            .bind(body.duration_ms)
            .bind(body.error_code.as_deref())
            .bind(body.fallback_reason.as_deref())
            .bind(SqlxJson(payload))
            .bind(workflow.map(|identity| identity.frame_id))
            .bind(workflow.map(|identity| identity.definition_version_id))
            .bind(workflow.map(|identity| identity.node_id.as_str()))
            .bind(workflow.map(|identity| identity.attempt));
    } else {
        query = query
            .bind(body.tool_name.as_deref())
            .bind(body.duration_ms)
            .bind(body.error_code.as_deref())
            .bind(body.fallback_reason.as_deref())
            .bind(SqlxJson(payload))
            .bind(workflow.map(|identity| identity.frame_id))
            .bind(workflow.map(|identity| identity.definition_version_id))
            .bind(workflow.map(|identity| identity.node_id.as_str()))
            .bind(workflow.map(|identity| identity.attempt));
    }
    let mut row = query.fetch_one(&mut **tx).await?;
    project_task_progress_meta_tx(tx, run_id, company_id, task_id, body, &progress_payload).await?;
    apply_embedded_receipt_projection(&mut row);
    Ok(row)
}

/// Persist the latest validated task/subagent progress alongside the immutable
/// receipt.  This is deliberately JSON metadata on `agent_runs`, not a second
/// mutable ledger: the event remains the source of truth and the metadata is a
/// same-transaction read projection for session/UI callers.
async fn project_task_progress_meta_tx(
    tx: &mut Transaction<'_, Postgres>,
    run_id: Uuid,
    company_id: Uuid,
    task_id: Option<Uuid>,
    body: &AppendRunEventBody,
    payload: &Value,
) -> Result<(), sqlx::Error> {
    if body.lane.as_deref() != Some("runtime_event_v2") {
        return Ok(());
    }
    let Some(value) = payload
        .get("runtime_event")
        .and_then(|event| event.get("task_progress"))
        .filter(|value| !value.is_null())
        .cloned()
    else {
        return Ok(());
    };
    let progress: TaskProgressProjection =
        serde_json::from_value(value.clone()).map_err(|error| {
            sqlx::Error::Protocol(format!("runtime event task progress is malformed: {error}"))
        })?;
    progress.validate().map_err(sqlx::Error::Protocol)?;
    if progress.run_id != run_id || Some(progress.task_id) != task_id {
        return Err(sqlx::Error::Protocol(
            "runtime event task progress identity contradicts the target run".into(),
        ));
    }
    if let Some(parent_run_id) = progress.parent_run_id {
        // A parent id is meaningful only when Company OS has already admitted
        // this run as a direct subagent child of that parent. Do not trust a
        // provider-supplied lineage string (or a merely existing run id) as
        // proof of ancestry; bind it to the durable spawn ledger in the same
        // transaction as the progress projection.
        let linked: bool = sqlx::query_scalar(
            r#"SELECT EXISTS(
                   SELECT 1
                     FROM company_os_subagent_spawns
                    WHERE company_id=$1
                      AND child_run_id=$2
                      AND parent_run_id=$3
               )"#,
        )
        .bind(company_id)
        .bind(run_id)
        .bind(parent_run_id)
        .fetch_one(&mut **tx)
        .await?;
        if !linked {
            return Err(sqlx::Error::Protocol(
                "runtime event task progress parent_run_id is not linked in the subagent spawn ledger".into(),
            ));
        }
    }
    sqlx::query(
        r#"UPDATE agent_runs
              SET meta = jsonb_set(COALESCE(meta, '{}'::jsonb), '{task_progress}', $4::jsonb, true)
            WHERE id=$1 AND company_id=$2 AND task_id IS NOT DISTINCT FROM $3"#,
    )
    .bind(run_id)
    .bind(company_id)
    .bind(task_id)
    .bind(SqlxJson(value))
    .execute(&mut **tx)
    .await?;
    Ok(())
}

pub async fn record_reputation_after_commit(
    _pool: &PgPool,
    _run_id: Uuid,
    _company_id: Uuid,
    _task_id: Option<Uuid>,
    _body: &AppendRunEventBody,
) {
    // Deliberate compatibility no-op for the reputation write itself: run
    // event labels are self-asserted and must never become reputation
    // evidence. The event stream still carries the verified event kind so
    // projections can mirror approval/rejection/correction/rollback without
    // treating it as a score.
    let _reputation_event_kind = _body
        .payload
        .as_ref()
        .and_then(|payload| payload.get("reputation_event_kind"))
        .and_then(Value::as_str)
        .filter(|kind| matches!(*kind, "approval" | "rejection" | "correction" | "rollback"));
}

/// Canonical event-kind vocabulary shared by run projections and the
/// reputation outbox. Unknown values are intentionally rejected by callers.
pub fn reputation_event_kind(value: &str) -> Option<&'static str> {
    match value {
        "approval" => Some("approval"),
        "rejection" => Some("rejection"),
        "correction" => Some("correction"),
        "rollback" => Some("rollback"),
        _ => None,
    }
}

fn string_field(payload: &Map<String, Value>, key: &str) -> Option<String> {
    payload
        .get(key)
        .and_then(|value| value.as_str())
        .filter(|value| !value.is_empty())
        .map(ToString::to_string)
}

fn join_raw_output(stdout: Option<String>, stderr: Option<String>) -> Option<String> {
    match (stdout, stderr) {
        (Some(out), Some(err)) => Some(format!("{out}{err}")),
        (Some(out), None) => Some(out),
        (None, Some(err)) => Some(err),
        (None, None) => None,
    }
}

fn normalize_payload_for_raw_output_contract(
    tool_name: Option<&str>,
    payload: Option<Value>,
) -> Value {
    let mut object = match payload.unwrap_or_else(|| json!({})) {
        Value::Object(map) => map,
        other => {
            let mut map = Map::new();
            map.insert("value".to_string(), other);
            map
        }
    };

    let raw_output = string_field(&object, "raw_output")
        .or_else(|| string_field(&object, "rawOutput"))
        .or_else(|| {
            join_raw_output(
                string_field(&object, "stdout"),
                string_field(&object, "stderr"),
            )
        });

    let raw_available = raw_output.is_some();
    if let Some(raw) = raw_output {
        object.insert("raw_output".to_string(), Value::String(raw));
    }

    object.insert(
        "raw_output_contract".to_string(),
        json!({
            "raw_available": raw_available,
            "display_preference": "compact_timeline",
            "raw_field": if raw_available { "raw_output" } else { "" },
            "tool_name": tool_name,
        }),
    );

    Value::Object(object)
}

pub async fn append_fire_and_forget(
    pool: &PgPool,
    run_id: Uuid,
    company_id: Uuid,
    task_id: Option<Uuid>,
    body: AppendRunEventBody,
) {
    let _ = append(pool, run_id, company_id, task_id, &body).await;
}

pub async fn list_after_seq(
    pool: &PgPool,
    run_id: Uuid,
    after_seq: i64,
    limit: i64,
) -> Result<Vec<RunExecutionEventRow>, sqlx::Error> {
    let limit = limit.clamp(1, 2000);
    let receipt_columns_available = model_receipt_columns_available(pool).await?;
    let select_sql = if receipt_columns_available {
        r#"SELECT id, run_id, event_seq, event_type, phase, ts, lane, backend, model,
                  provider, requested_model, effective_model, model_source,
                  host_model_binding, prompt_tokens, completion_tokens, total_tokens, cost_usd,
                  tool_name, duration_ms, error_code, fallback_reason, payload,
                  workflow_frame_id, workflow_definition_version_id,
                  workflow_node_id, workflow_attempt
           FROM run_execution_events
           WHERE run_id = $1 AND event_seq > $2
           ORDER BY event_seq ASC
           LIMIT $3"#
    } else {
        r#"SELECT id, run_id, event_seq, event_type, phase, ts, lane, backend, model,
                  NULL::text AS provider, NULL::text AS requested_model,
                  NULL::text AS effective_model, NULL::text AS model_source,
                  NULL::jsonb AS host_model_binding, NULL::bigint AS prompt_tokens,
                  NULL::bigint AS completion_tokens, NULL::bigint AS total_tokens,
                  NULL::double precision AS cost_usd,
                  tool_name, duration_ms, error_code, fallback_reason, payload,
                  workflow_frame_id, workflow_definition_version_id,
                  workflow_node_id, workflow_attempt
           FROM run_execution_events
           WHERE run_id = $1 AND event_seq > $2
           ORDER BY event_seq ASC
           LIMIT $3"#
    };
    let mut rows = sqlx::query_as::<_, RunExecutionEventRow>(select_sql)
        .bind(run_id)
        .bind(after_seq)
        .bind(limit)
        .fetch_all(pool)
        .await?;
    for row in &mut rows {
        apply_embedded_receipt_projection(row);
    }
    Ok(rows)
}

pub fn row_to_json(row: &RunExecutionEventRow) -> Value {
    json!({
        "schema": COMPANY_ACTION_EVENT_SCHEMA_V1,
        "grammar": "operator_stream_v1",
        "id": row.id,
        "run_id": row.run_id,
        "event_seq": row.event_seq,
        "event_type": row.event_type,
        "phase": row.phase,
        "ts": row.ts,
        "lane": row.lane,
        "backend": row.backend,
        "model": row.model,
        "provider": row.provider,
        "requested_model": row.requested_model,
        "effective_model": row.effective_model,
        "model_source": row.model_source,
        "host_model_binding": row.host_model_binding.as_ref().map(|value| &value.0),
        "usage": {
            "prompt_tokens": row.prompt_tokens,
            "completion_tokens": row.completion_tokens,
            "total_tokens": row.total_tokens,
        },
        "cost_usd": row.cost_usd,
        "tool_name": row.tool_name,
        "duration_ms": row.duration_ms,
        "error_code": row.error_code,
        "fallback_reason": row.fallback_reason,
        "payload": row.payload.0,
        "workflow_frame_id": row.workflow_frame_id,
        "workflow_definition_version_id": row.workflow_definition_version_id,
        "workflow_node_id": row.workflow_node_id,
        "workflow_attempt": row.workflow_attempt,
    })
}

fn row_to_pending_json(row: &RunExecutionEventRow) -> Value {
    let terminal = matches!(
        row.event_type.as_str(),
        "external_adapter_runner_completed" | "execution_complete" | "assistant_message"
    );
    json!({
        "schema": COMPANY_ACTION_EVENT_SCHEMA_V1,
        "grammar": "operator_stream_v1",
        "id": row.id,
        "run_id": row.run_id,
        "event_seq": row.event_seq,
        "event_type": if terminal { "execution_settlement_pending" } else { row.event_type.as_str() },
        "phase": if terminal { Value::String("settlement_pending".into()) } else { row.phase.clone().map(Value::String).unwrap_or(Value::Null) },
        "ts": row.ts,
        "lane": row.lane,
        "backend": row.backend,
        "workflow_frame_id": row.workflow_frame_id,
        "workflow_definition_version_id": row.workflow_definition_version_id,
        "workflow_node_id": row.workflow_node_id,
        "workflow_attempt": row.workflow_attempt,
        "payload": {
            "external_close_required": true,
            "result_withheld_until_settlement": true,
        },
    })
}

pub fn router() -> Router<ConsoleState> {
    Router::new()
        .route(
            "/api/company/companies/:company_id/agent-runs/:run_id/execution-events",
            axum::routing::get(list_run_events).post(append_run_event),
        )
        .route(
            "/api/company/companies/:company_id/agent-runs/:run_id/execution-events/v2",
            axum::routing::post(append_runtime_event_http),
        )
}

async fn lookup_run_task_binding(
    pool: &PgPool,
    run_id: Uuid,
    company_id: Uuid,
) -> Result<Option<RunTaskBinding>, sqlx::Error> {
    sqlx::query_as::<_, RunTaskBinding>(
        "SELECT task_id,status FROM agent_runs WHERE id = $1 AND company_id = $2",
    )
    .bind(run_id)
    .bind(company_id)
    .fetch_optional(pool)
    .await
}

async fn append_run_event(
    State(st): State<ConsoleState>,
    Path((company_id, run_id)): Path<(Uuid, Uuid)>,
    headers: HeaderMap,
    Extension(admission): Extension<super::http_api::VerifiedMutationAdmission>,
    Json(body): Json<AppendRunEventBody>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let Some(ref pool) = st.company_db else {
        return Err(no_db());
    };
    let Some(binding) = lookup_run_task_binding(pool, run_id, company_id)
        .await
        .map_err(internal)?
    else {
        return Err((
            StatusCode::NOT_FOUND,
            Json(json!({ "error": "run not found" })),
        ));
    };
    admission.require_company(company_id)?;
    if company_os_api::worker_events::is_host_only_execution_event(&body.event_type) {
        return Err(super::execution_log::host_only_event_refusal(
            &st,
            company_id,
            binding.task_id,
            Some(run_id),
            Some(admission.actor.clone()),
        )
        .await);
    }
    if binding.status == "settlement_pending" {
        return Err((
            StatusCode::CONFLICT,
            Json(json!({
                "error":"execution events are immutable while external close is pending",
                "code":"run_events_settlement_pending",
            })),
        ));
    }
    if let Some(phase) = body.phase.as_deref() {
        super::vcs_rewind::checkpoint_run_phase_boundary(pool, company_id, run_id, phase)
            .await
            .map_err(|error| {
                (
                    StatusCode::SERVICE_UNAVAILABLE,
                    Json(json!({
                        "error": "phase-boundary VCS rewind checkpoint failed",
                        "detail": error,
                    })),
                )
            })?;
    }
    // The phase-boundary VCS checkpoint above dispatches to the broker; the transaction opens
    // only afterwards so no pool connection is held across that request.
    let mut tx = pool.begin().await.map_err(internal)?;
    admission.require_company(company_id)?;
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
    let (row, inserted) = append_guarded_idempotent_tx(
        &mut tx,
        run_id,
        company_id,
        binding.task_id,
        &body,
    )
        .await
        .map_err(|error| {
            if matches!(&error, sqlx::Error::Protocol(message) if message == RUN_EVENTS_SETTLEMENT_PENDING_CODE)
            {
                (
                    StatusCode::CONFLICT,
                    Json(json!({
                        "error":"execution events are immutable while external close is pending",
                        "code":RUN_EVENTS_SETTLEMENT_PENDING_CODE,
                    })),
                )
            } else if matches!(&error, sqlx::Error::Protocol(message) if message == RUN_EVENT_IDEMPOTENCY_CONFLICT_CODE) {
                (
                    StatusCode::CONFLICT,
                    Json(json!({
                        "error":"run event idempotency key is already bound to a different event",
                        "code":RUN_EVENT_IDEMPOTENCY_CONFLICT_CODE,
                    })),
                )
            } else {
                internal(error)
            }
        })?;
    super::tool_catalog::record_governed_receipt_tx(
        &mut tx,
        company_id,
        &actor,
        if inserted {
            "run_execution_event_appended"
        } else {
            "run_execution_event_replayed"
        },
        "agent_run",
        &run_id.to_string(),
        json!({
            "event_id": row.id,
            "event_seq": row.event_seq,
            "event_type": row.event_type,
            "inserted": inserted,
        }),
        &governance,
    )
    .await?;
    tx.commit().await.map_err(internal)?;
    Ok(Json(row_to_json(&row)))
}

/// Append the versioned provider-neutral envelope without forcing callers to
/// first downgrade it to the legacy `AppendRunEventBody` projection.  The
/// same tenant, admission, and settlement fences as the legacy endpoint apply.
async fn append_runtime_event_http(
    State(st): State<ConsoleState>,
    Path((company_id, run_id)): Path<(Uuid, Uuid)>,
    headers: HeaderMap,
    Extension(admission): Extension<super::http_api::VerifiedMutationAdmission>,
    Json(event): Json<RuntimeEventV2>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let Some(ref pool) = st.company_db else {
        return Err(no_db());
    };
    if event.run_id != run_id {
        return Err((
            StatusCode::BAD_REQUEST,
            Json(
                json!({"error":"runtime_event_target_mismatch","message":"event run_id must match the route target"}),
            ),
        ));
    }
    let Some(binding) = lookup_run_task_binding(pool, run_id, company_id)
        .await
        .map_err(internal)?
    else {
        return Err((
            StatusCode::NOT_FOUND,
            Json(json!({ "error": "run not found" })),
        ));
    };
    admission.require_company(company_id)?;
    if company_os_api::worker_events::is_host_only_execution_event(&event.event_kind) {
        return Err(super::execution_log::host_only_event_refusal(
            &st,
            company_id,
            binding.task_id,
            Some(run_id),
            Some(admission.actor.clone()),
        )
        .await);
    }
    if event
        .task_id
        .is_some_and(|task_id| Some(task_id) != binding.task_id)
    {
        return Err((
            StatusCode::BAD_REQUEST,
            Json(
                json!({"error":"runtime_event_task_mismatch","message":"event task_id contradicts the run task"}),
            ),
        ));
    }
    if event.model_binding.is_none() {
        return Err((
            StatusCode::BAD_REQUEST,
            Json(json!({
                "error":"runtime_event_host_model_binding_required",
                "message":"runtime_event.v2 requires the immutable host_model_binding admitted on the target run",
            })),
        ));
    }
    let body = append_body_from_runtime_event(&event).map_err(|error| {
        (
            StatusCode::BAD_REQUEST,
            Json(json!({"error":"runtime_event_invalid","message":error})),
        )
    })?;
    let mut tx = pool.begin().await.map_err(internal)?;
    admission.require_company(company_id)?;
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
    let row = append_guarded_tx(&mut tx, run_id, company_id, binding.task_id, &body)
        .await
        .map_err(|error| {
            if matches!(&error, sqlx::Error::Protocol(message) if message == RUN_EVENTS_SETTLEMENT_PENDING_CODE)
            {
                (
                    StatusCode::CONFLICT,
                    Json(json!({
                        "error":"execution events are immutable while external close is pending",
                        "code":RUN_EVENTS_SETTLEMENT_PENDING_CODE,
                    })),
                )
            } else if matches!(&error, sqlx::Error::Protocol(message) if message.contains("runtime event"))
            {
                (
                    StatusCode::CONFLICT,
                    Json(json!({
                        "error":"runtime_event_host_model_binding_conflict",
                        "message":error.to_string(),
                    })),
                )
            } else {
                internal(error)
            }
        })?;
    super::tool_catalog::record_governed_receipt_tx(
        &mut tx,
        company_id,
        &actor,
        "runtime_event_v2_appended",
        "agent_run",
        &run_id.to_string(),
        json!({
            "event_id": row.id,
            "event_seq": row.event_seq,
            "event_type": row.event_type,
            "schema": event.schema,
        }),
        &governance,
    )
    .await?;
    tx.commit().await.map_err(internal)?;
    Ok(Json(row_to_json(&row)))
}

async fn list_run_events(
    State(st): State<ConsoleState>,
    Path((company_id, run_id)): Path<(Uuid, Uuid)>,
    Query(q): Query<RunEventsQuery>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let Some(ref pool) = st.company_db else {
        return Err(no_db());
    };
    let after = q.after_seq.unwrap_or(0);
    let limit = q.limit.clamp(0, 2000);
    if after < 0 || q.limit < 0 || q.through_seq.is_some_and(|through| through < after) {
        return Err((
            StatusCode::BAD_REQUEST,
            Json(json!({"error":"invalid run event sequence range"})),
        ));
    }
    // Status and events must share one MVCC snapshot. Reading status first and
    // events second can expose a terminal payload committed between statements
    // while applying the stale pre-settlement status.
    let receipt_columns_available = model_receipt_columns_available(pool)
        .await
        .map_err(internal)?;
    let joined_sql = if receipt_columns_available {
        r#"SELECT run.status AS run_status, run.next_event_seq AS run_high_water_seq,
                  event.id, event.event_seq, event.event_type, event.phase, event.ts,
                  event.lane, event.backend, event.model, event.provider,
                  event.requested_model, event.effective_model, event.model_source,
                  event.host_model_binding, event.prompt_tokens, event.completion_tokens,
                  event.total_tokens, event.cost_usd, event.tool_name,
                  event.duration_ms, event.error_code, event.fallback_reason, event.payload,
                  event.workflow_frame_id, event.workflow_definition_version_id,
                  event.workflow_node_id, event.workflow_attempt
           FROM agent_runs run
           LEFT JOIN LATERAL (
               SELECT id, event_seq, event_type, phase, ts, lane, backend, model,
                      provider, requested_model, effective_model, model_source,
                      host_model_binding, prompt_tokens, completion_tokens, total_tokens, cost_usd,
                      tool_name, duration_ms, error_code, fallback_reason, payload,
                      workflow_frame_id, workflow_definition_version_id,
                      workflow_node_id, workflow_attempt
               FROM run_execution_events
               WHERE run_id=run.id AND event_seq>$3
                 AND ($4::bigint IS NULL OR event_seq <= $4)
               ORDER BY event_seq ASC
               LIMIT $5
           ) event ON TRUE
           WHERE run.id=$1 AND run.company_id=$2
           ORDER BY event.event_seq ASC NULLS LAST"#
    } else {
        r#"SELECT run.status AS run_status, run.next_event_seq AS run_high_water_seq,
                  event.id, event.event_seq, event.event_type, event.phase, event.ts,
                  event.lane, event.backend, event.model,
                  event.provider, event.requested_model, event.effective_model, event.model_source,
                  event.host_model_binding, event.prompt_tokens, event.completion_tokens,
                  event.total_tokens, event.cost_usd, event.tool_name,
                  event.duration_ms, event.error_code, event.fallback_reason, event.payload,
                  event.workflow_frame_id, event.workflow_definition_version_id,
                  event.workflow_node_id, event.workflow_attempt
           FROM agent_runs run
           LEFT JOIN LATERAL (
               SELECT id, event_seq, event_type, phase, ts, lane, backend, model,
                      NULL::text AS provider, NULL::text AS requested_model,
                      NULL::text AS effective_model, NULL::text AS model_source,
                      NULL::jsonb AS host_model_binding, NULL::bigint AS prompt_tokens,
                      NULL::bigint AS completion_tokens, NULL::bigint AS total_tokens,
                      NULL::double precision AS cost_usd,
                      tool_name, duration_ms, error_code, fallback_reason, payload,
                      workflow_frame_id, workflow_definition_version_id,
                      workflow_node_id, workflow_attempt
               FROM run_execution_events
               WHERE run_id=run.id AND event_seq>$3
                 AND ($4::bigint IS NULL OR event_seq <= $4)
               ORDER BY event_seq ASC
               LIMIT $5
           ) event ON TRUE
           WHERE run.id=$1 AND run.company_id=$2
           ORDER BY event.event_seq ASC NULLS LAST"#
    };
    let joined = sqlx::query_as::<_, ListedRunExecutionEventRow>(joined_sql)
        .bind(run_id)
        .bind(company_id)
        .bind(after)
        .bind(q.through_seq)
        .bind(limit)
        .fetch_all(pool)
        .await
        .map_err(internal)?;
    let Some(first) = joined.first() else {
        return Err((
            StatusCode::NOT_FOUND,
            Json(json!({ "error": "run not found" })),
        ));
    };
    let run_status = first.run_status.clone();
    let high_water_seq = first.run_high_water_seq;
    let rows = joined
        .into_iter()
        .map(|row| row.into_event(run_id))
        .collect::<Result<Vec<_>, _>>()
        .map_err(internal)?
        .into_iter()
        .flatten()
        .collect::<Vec<_>>();
    let events: Vec<Value> = if run_status == "settlement_pending" {
        rows.iter().map(row_to_pending_json).collect()
    } else {
        rows.iter().map(row_to_json).collect()
    };
    let last_seq = rows.last().map(|r| r.event_seq);
    Ok(Json(json!({
        "run_id": run_id,
        "events": events,
        "last_seq": last_seq,
        "high_water_seq": high_water_seq,
    })))
}

fn internal(e: sqlx::Error) -> (StatusCode, Json<Value>) {
    (
        StatusCode::INTERNAL_SERVER_ERROR,
        Json(json!({ "error": e.to_string() })),
    )
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    mod worker_prompt_delivery;

    /// Seed an owner principal and the admission the middleware would have inserted, so a handler
    /// that now revalidates still reaches the behaviour these tests assert.
    async fn seed_event_admission(
        pool: &PgPool,
        company_id: Uuid,
        name: &str,
    ) -> (HeaderMap, super::super::http_api::VerifiedMutationAdmission) {
        let principal_id: Uuid = sqlx::query_scalar(
            "INSERT INTO company_agents(company_id,name,role,status) VALUES($1,$2,'owner','active') ON CONFLICT(company_id,name) DO UPDATE SET status='active' RETURNING id",
        )
        .bind(company_id)
        .bind(name)
        .fetch_one(pool)
        .await
        .unwrap();
        let raw = format!("hsmp_rev_{name}_{company_id}");
        sqlx::query(
            "INSERT INTO company_principal_tokens(company_id,principal,token_hash,created_by,principal_kind,principal_id) VALUES($1,$2,$3,'test','company_agent',$4) ON CONFLICT (token_hash) DO NOTHING",
        )
        .bind(company_id)
        .bind(name)
        .bind(super::super::work_package_governance::hash_principal_token(&raw))
        .bind(principal_id)
        .execute(pool)
        .await
        .unwrap();
        // tbh.1 fail-closed default: delegate the tasks scope so appends reach
        // the settlement lock they must queue behind.
        let grantor_id: Uuid = sqlx::query_scalar(
            "INSERT INTO company_agents(company_id,name,role,status) VALUES($1,'delegation-root','owner','active') ON CONFLICT(company_id,name) DO UPDATE SET status='active' RETURNING id",
        )
        .bind(company_id)
        .fetch_one(pool)
        .await
        .unwrap();
        sqlx::query(
            r#"INSERT INTO company_delegations
               (company_id,grantor,grantee,action_scope,expires_at,
                grantor_kind,grantor_id,grantee_kind,grantee_id)
               VALUES ($1,'delegation-root',$2,$3,now()+interval '1 hour',
                       'company_agent',$4,'company_agent',$5)
               ON CONFLICT DO NOTHING"#,
        )
        .bind(company_id)
        .bind(name)
        .bind(crate::company_os::work_package_governance::SCOPE_TASKS)
        .bind(grantor_id)
        .bind(principal_id)
        .execute(pool)
        .await
        .unwrap();
        let mut headers = HeaderMap::new();
        headers.insert(
            super::super::work_package_governance::PRINCIPAL_TOKEN_HEADER,
            raw.parse().unwrap(),
        );
        (
            headers,
            super::super::http_api::VerifiedMutationAdmission {
                company_id,
                actor: name.to_string(),
                platform_authority: false,
            },
        )
    }

    use super::*;
    use tokio::sync::Barrier;

    async fn seed_run(pool: &PgPool, slug: &str) -> (Uuid, Uuid, Uuid) {
        let company_id: Uuid = sqlx::query_scalar(
            "INSERT INTO companies(slug,display_name) VALUES($1,$2) RETURNING id",
        )
        .bind(slug)
        .bind(slug)
        .fetch_one(pool)
        .await
        .expect("seed company");
        let task_id: Uuid = sqlx::query_scalar(
            "INSERT INTO tasks(company_id,title,display_number) VALUES($1,'Run task',1) RETURNING id",
        )
        .bind(company_id)
        .fetch_one(pool)
        .await
        .expect("seed task");
        let run_id: Uuid = sqlx::query_scalar(
            "INSERT INTO agent_runs(company_id,task_id,status) VALUES($1,$2,'running') RETURNING id",
        )
        .bind(company_id)
        .bind(task_id)
        .fetch_one(pool)
        .await
        .expect("seed run");
        (company_id, task_id, run_id)
    }

    async fn seed_detached_claim_ref_runs(
        pool: &PgPool,
        slug: &str,
    ) -> (Uuid, Uuid, Uuid, Uuid, Uuid) {
        let (company_id, task_id, run_id) = seed_run(pool, slug).await;
        let foreign_task: Uuid = sqlx::query_scalar(
            "INSERT INTO tasks(company_id,title,display_number) VALUES($1,'Other run task',2) RETURNING id",
        )
        .bind(company_id)
        .fetch_one(pool)
        .await
        .unwrap();
        let foreign_run: Uuid = sqlx::query_scalar(
            "INSERT INTO agent_runs(company_id,task_id,status) VALUES($1,$2,'running') RETURNING id",
        )
        .bind(company_id)
        .bind(foreign_task)
        .fetch_one(pool)
        .await
        .unwrap();
        (company_id, task_id, run_id, foreign_task, foreign_run)
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn generic_host_only_exact_replay_is_refused_after_trusted_seed(pool: PgPool) {
        let (company_id, task_id, run_id) = seed_run(&pool, "detached-generic-replay").await;
        let event = TrustedDetachedEvent::landing(
            company_id,
            run_id,
            "read".into(),
            super::super::detached_work::agent_chat_session_id(company_id, run_id),
            "call-1".into(),
            1,
            json!({"output":"exact"}),
            true,
        )
        .unwrap();
        let mut tx = pool.begin().await.unwrap();
        let (seeded, inserted) = append_trusted_detached_idempotent_tx(
            &mut tx,
            run_id,
            company_id,
            Some(task_id),
            &event,
        )
        .await
        .unwrap();
        assert!(inserted);
        let replay =
            append_guarded_idempotent_tx(&mut tx, run_id, company_id, Some(task_id), &event.body)
                .await;
        assert!(
            matches!(replay, Err(sqlx::Error::Protocol(ref message)) if message == "host_only_execution_event")
        );
        assert_eq!(seeded.event_type, "tool_result_landed");
        tx.rollback().await.unwrap();
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn trusted_detached_landing_append_rejects_target_mismatch(pool: PgPool) {
        let (company_id, task_id, run_id, _foreign_task, foreign_run) =
            seed_detached_claim_ref_runs(&pool, "detached-landing-target-mismatch").await;
        let mut tx = pool.begin().await.unwrap();
        let landing_b = TrustedDetachedEvent::landing(
            company_id,
            foreign_run,
            "read".into(),
            super::super::detached_work::agent_chat_session_id(company_id, foreign_run),
            "call-b".into(),
            1,
            json!({"output":"b"}),
            true,
        )
        .unwrap();
        let landing_b_result = append_trusted_detached_idempotent_tx(
            &mut tx,
            run_id,
            company_id,
            Some(task_id),
            &landing_b,
        )
        .await;
        assert!(
            matches!(landing_b_result, Err(sqlx::Error::Protocol(ref message)) if message == "detached landing authority mismatch")
        );
        let inserted: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM run_execution_events WHERE company_id=$1 AND run_id=$2",
        )
        .bind(company_id)
        .bind(run_id)
        .fetch_one(&mut *tx)
        .await
        .unwrap();
        assert_eq!(inserted, 0);
        tx.rollback().await.unwrap();
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn trusted_detached_provider_claim_rejects_cross_run_landing(pool: PgPool) {
        let (company_id, task_id, run_id, foreign_task, foreign_run) =
            seed_detached_claim_ref_runs(&pool, "detached-provider-cross-run").await;
        let landing = TrustedDetachedEvent::landing(
            company_id,
            run_id,
            "read".into(),
            super::super::detached_work::agent_chat_session_id(company_id, run_id),
            "call-refs".into(),
            1,
            json!({"output":"x"}),
            true,
        )
        .unwrap();
        let mut tx = pool.begin().await.unwrap();
        let (landing_row, _) = append_trusted_detached_idempotent_tx(
            &mut tx,
            run_id,
            company_id,
            Some(task_id),
            &landing,
        )
        .await
        .unwrap();
        let foreign_claim = TrustedDetachedEvent::provider_claim(
            landing_row.id,
            &super::super::detached_work::agent_chat_session_id(company_id, run_id),
            "call-refs",
            foreign_run,
            1,
            "request",
            "provider",
            "operation",
        );
        let result = append_trusted_detached_idempotent_tx(
            &mut tx,
            foreign_run,
            company_id,
            Some(foreign_task),
            &foreign_claim,
        )
        .await;
        assert!(
            matches!(result, Err(sqlx::Error::Protocol(ref message)) if message == "provider claim landing reference is invalid")
        );
        let inserted: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM run_execution_events WHERE company_id=$1 AND run_id=$2",
        )
        .bind(company_id)
        .bind(foreign_run)
        .fetch_one(&mut *tx)
        .await
        .unwrap();
        assert_eq!(inserted, 0);
        tx.rollback().await.unwrap();
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn trusted_detached_provider_claim_rejects_missing_landing(pool: PgPool) {
        let (company_id, task_id, run_id, _foreign_task, _foreign_run) =
            seed_detached_claim_ref_runs(&pool, "detached-provider-missing-landing").await;
        let mut tx = pool.begin().await.unwrap();
        let missing_claim = TrustedDetachedEvent::provider_claim(
            Uuid::new_v4(),
            &super::super::detached_work::agent_chat_session_id(company_id, run_id),
            "call-refs",
            run_id,
            1,
            "request",
            "provider",
            "operation",
        );
        let missing = append_trusted_detached_idempotent_tx(
            &mut tx,
            run_id,
            company_id,
            Some(task_id),
            &missing_claim,
        )
        .await;
        assert!(
            matches!(missing, Err(sqlx::Error::Protocol(ref message)) if message == "provider claim landing reference is invalid")
        );
        let inserted: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM run_execution_events WHERE company_id=$1 AND run_id=$2",
        )
        .bind(company_id)
        .bind(run_id)
        .fetch_one(&mut *tx)
        .await
        .unwrap();
        assert_eq!(inserted, 0);
        tx.rollback().await.unwrap();
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn trusted_detached_queued_claim_rejects_unrelated_input(pool: PgPool) {
        let (company_id, task_id, run_id, _foreign_task, _foreign_run) =
            seed_detached_claim_ref_runs(&pool, "detached-queued-unrelated-input").await;
        let landing = TrustedDetachedEvent::landing(
            company_id,
            run_id,
            "read".into(),
            super::super::detached_work::agent_chat_session_id(company_id, run_id),
            "call-refs".into(),
            1,
            json!({"output":"x"}),
            true,
        )
        .unwrap();
        let mut tx = pool.begin().await.unwrap();
        let (landing_row, _) = append_trusted_detached_idempotent_tx(
            &mut tx,
            run_id,
            company_id,
            Some(task_id),
            &landing,
        )
        .await
        .unwrap();
        let thread_id: Uuid = sqlx::query_scalar(
            "INSERT INTO chat_threads(company_id,actor) VALUES($1,'owner') RETURNING id",
        )
        .bind(company_id)
        .fetch_one(&mut *tx)
        .await
        .unwrap();
        let unrelated = super::super::agent_chat_queue::enqueue_tx(
            &mut tx,
            company_id,
            thread_id,
            "other_actor",
            "tool",
            "unrelated",
            "other-input",
        )
        .await
        .unwrap();
        let queued = TrustedDetachedEvent::queued_claim(
            landing_row.id,
            unrelated.input_id,
            Some("read".into()),
        );
        let queued_result = append_trusted_detached_idempotent_tx(
            &mut tx,
            run_id,
            company_id,
            Some(task_id),
            &queued,
        )
        .await;
        assert!(
            matches!(queued_result, Err(sqlx::Error::Protocol(ref message)) if message == "queued claim reference is invalid")
        );
        let inserted: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM run_execution_events WHERE company_id=$1 AND run_id=$2",
        )
        .bind(company_id)
        .bind(run_id)
        .fetch_one(&mut *tx)
        .await
        .unwrap();
        assert_eq!(inserted, 1);
        tx.rollback().await.unwrap();
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn public_turn_event_retries_are_idempotent_and_conflicts_fail_closed(pool: PgPool) {
        let (company_id, _task_id, run_id) = seed_run(&pool, "turn-idempotency").await;
        let state = ConsoleState::new(
            std::path::PathBuf::from("/tmp/hsm-turn-idempotency"),
            Some(pool.clone()),
        );
        let key = format!("zeron-desktop-turn:{run_id}:0");
        let event_body = |summary: &str| AppendRunEventBody {
            event_type: "runtime_turn_completed".into(),
            phase: Some("completed".into()),
            lane: Some("zeron_desktop".into()),
            backend: Some("company_os_provider_broker".into()),
            model: None,
            tool_name: None,
            duration_ms: None,
            error_code: None,
            fallback_reason: None,
            payload: Some(json!({
                "schema":"hsm.company_os.turn_receipt.v1",
                "idempotency_key":key.clone(),
                "summary":summary,
            })),
        };

        let (headers, admission) = seed_event_admission(&pool, company_id, "turn-operator").await;
        let first = append_run_event(
            State(state.clone()),
            Path((company_id, run_id)),
            headers,
            Extension(admission),
            Json(event_body("complete")),
        )
        .await
        .expect("first append");
        let (headers, admission) = seed_event_admission(&pool, company_id, "turn-operator").await;
        let replay = append_run_event(
            State(state.clone()),
            Path((company_id, run_id)),
            headers,
            Extension(admission),
            Json(event_body("complete")),
        )
        .await
        .expect("exact replay");
        assert_eq!(replay.0["id"], first.0["id"]);
        assert_eq!(replay.0["event_seq"], first.0["event_seq"]);

        let (headers, admission) = seed_event_admission(&pool, company_id, "turn-operator").await;
        let conflict = append_run_event(
            State(state),
            Path((company_id, run_id)),
            headers,
            Extension(admission),
            Json(event_body("different")),
        )
        .await
        .expect_err("same key cannot identify a different event");
        assert_eq!(conflict.0, StatusCode::CONFLICT);
        assert_eq!(conflict.1 .0["code"], RUN_EVENT_IDEMPOTENCY_CONFLICT_CODE);

        let (event_count, next_seq, append_receipts, replay_receipts): (i64, i64, i64, i64) =
            sqlx::query_as(
                r#"SELECT
                      (SELECT count(*) FROM run_execution_events WHERE run_id=$1),
                      (SELECT next_event_seq FROM agent_runs WHERE id=$1),
                      (SELECT count(*) FROM governance_events
                        WHERE company_id=$2 AND action='run_execution_event_appended'
                          AND subject_id=$3),
                      (SELECT count(*) FROM governance_events
                        WHERE company_id=$2 AND action='run_execution_event_replayed'
                          AND subject_id=$3)"#,
            )
            .bind(run_id)
            .bind(company_id)
            .bind(run_id.to_string())
            .fetch_one(&pool)
            .await
            .expect("idempotency evidence");
        assert_eq!(
            (event_count, next_seq, append_receipts, replay_receipts),
            (1, 1, 1, 1)
        );
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn runtime_role_can_idempotently_append_without_update_privilege(pool: PgPool) {
        let (company_id, task_id, run_id) = seed_run(&pool, "runtime-turn-idempotency").await;
        let key = format!("zeron-desktop-turn:{run_id}:0");
        let body = AppendRunEventBody {
            event_type: "runtime_turn_completed".into(),
            phase: Some("completed".into()),
            lane: Some("zeron_desktop".into()),
            backend: Some("company_os_provider_broker".into()),
            model: None,
            tool_name: None,
            duration_ms: None,
            error_code: None,
            fallback_reason: None,
            payload: Some(json!({
                "schema":"hsm.company_os.turn_receipt.v1",
                "idempotency_key":key,
                "summary":"complete",
            })),
        };

        let mut tx = pool.begin().await.expect("runtime append transaction");
        sqlx::query("SET LOCAL ROLE hsm_company_runtime")
            .execute(&mut *tx)
            .await
            .expect("assume runtime role");
        sqlx::query("SELECT company_set_tenant_context($1)")
            .bind(company_id)
            .execute(&mut *tx)
            .await
            .expect("bind runtime tenant");
        let can_update: bool = sqlx::query_scalar(
            "SELECT has_table_privilege(current_user,'public.run_execution_events','UPDATE')",
        )
        .fetch_one(&mut *tx)
        .await
        .expect("inspect append-only privilege");
        assert!(
            !can_update,
            "runtime receipt writer must remain append-only"
        );

        let (event, inserted) =
            append_guarded_idempotent_tx(&mut tx, run_id, company_id, Some(task_id), &body)
                .await
                .expect("append-only runtime role can record an idempotent turn receipt");
        assert!(inserted);

        let (replayed, inserted) =
            append_guarded_idempotent_tx(&mut tx, run_id, company_id, Some(task_id), &body)
                .await
                .expect("append-only runtime role can replay an idempotent turn receipt");
        assert!(!inserted);
        assert_eq!(replayed.id, event.id);
        tx.commit().await.expect("commit runtime receipt proof");
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn desktop_turn_event_accepts_taskless_run_with_exact_model_receipt(pool: PgPool) {
        let (company_id, _task_id, _seed_run_id) = seed_run(&pool, "desktop-turn-taskless").await;
        let binding = HostModelBinding::host_selected(
            super::super::host_model_binding::SOURCE_ZERON_SELECTED,
            "omp",
            "openrouter/stealth/ox-alpha",
            "zeron-desktop:test-taskless-turn",
        )
        .expect("valid Zeron binding");
        let run_id: Uuid = sqlx::query_scalar(
            r#"INSERT INTO agent_runs(company_id,external_system,status,meta)
               VALUES($1,'zeron-desktop','running',$2) RETURNING id"#,
        )
        .bind(company_id)
        .bind(SqlxJson(json!({
            "runtime_surface":"zeron_desktop",
            "provider":"omp",
            "model":"openrouter/stealth/ox-alpha",
            "host_model_binding":binding,
        })))
        .fetch_one(&pool)
        .await
        .expect("taskless desktop run");
        let body = AppendRunEventBody {
            event_type: "runtime_turn_completed".into(),
            phase: Some("completed".into()),
            lane: Some("zeron_desktop".into()),
            backend: Some("company_os_provider_broker".into()),
            model: Some("openrouter/stealth/ox-alpha".into()),
            tool_name: None,
            duration_ms: None,
            error_code: None,
            fallback_reason: None,
            payload: Some(json!({
                "schema":"hsm.company_os.turn_receipt.v1",
                "receipt_kind":"turn_nonterminal",
                "run_id":run_id,
                "turn_sequence":0,
                "outcome":"completed",
                "idempotency_key":format!("zeron-desktop-turn:{run_id}:0"),
                "summary":"ACP turn completed",
                "error":null,
                "receipt":{
                    "provider":"omp",
                    "requested_model":"openrouter/stealth/ox-alpha",
                    "effective_model":"openrouter/stealth/ox-alpha",
                    "model_source":"zeron_selected",
                    "fallback_reason":null,
                    "host_model_binding":binding,
                }
            })),
        };
        let state = ConsoleState::new(
            std::path::PathBuf::from("/tmp/hsm-desktop-turn-taskless"),
            Some(pool.clone()),
        );
        let (headers, admission) =
            seed_event_admission(&pool, company_id, "desktop-turn-operator").await;
        let event = append_run_event(
            State(state),
            Path((company_id, run_id)),
            headers,
            Extension(admission),
            Json(body),
        )
        .await
        .expect("taskless desktop turn receipt");
        assert_eq!(event.0["event_type"], "runtime_turn_completed");
        assert_eq!(event.0["provider"], "omp");
        assert_eq!(event.0["effective_model"], "openrouter/stealth/ox-alpha");
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn pending_run_events_withhold_payload_and_refuse_new_appends(pool: PgPool) {
        let (company_id, task_id, run_id) = seed_run(&pool, "pending-run-events").await;
        append(
            &pool,
            run_id,
            company_id,
            Some(task_id),
            &AppendRunEventBody {
                event_type: "external_adapter_runner_completed".into(),
                phase: Some("complete".into()),
                lane: Some("external".into()),
                backend: Some("external_adapter".into()),
                model: None,
                tool_name: None,
                duration_ms: None,
                error_code: None,
                fallback_reason: None,
                payload: Some(json!({"summary":"secret result","message":"secret"})),
            },
        )
        .await
        .unwrap();
        sqlx::query("UPDATE agent_runs SET status='settlement_pending' WHERE id=$1")
            .bind(run_id)
            .execute(&pool)
            .await
            .unwrap();
        let state = ConsoleState::new(
            std::path::PathBuf::from("/tmp/hsm-pending-run-events"),
            Some(pool.clone()),
        );

        let listed = list_run_events(
            State(state.clone()),
            Path((company_id, run_id)),
            Query(RunEventsQuery {
                after_seq: None,
                through_seq: None,
                limit: 10,
            }),
        )
        .await
        .unwrap();
        let event = &listed.0["events"][0];
        assert_eq!(event["event_type"], "execution_settlement_pending");
        assert_eq!(event["phase"], "settlement_pending");
        assert_eq!(event["payload"]["result_withheld_until_settlement"], true);
        assert!(event["payload"].get("summary").is_none());
        assert!(event.get("model").is_none());
        assert!(event.get("tool_name").is_none());

        let (evt_headers, evt_admission) =
            seed_event_admission(&pool, company_id, "event-operator").await;
        let refused = append_run_event(
            State(state),
            Path((company_id, run_id)),
            evt_headers,
            Extension(evt_admission),
            Json(AppendRunEventBody {
                event_type: "assistant_message".into(),
                phase: Some("complete".into()),
                lane: None,
                backend: None,
                model: None,
                tool_name: None,
                duration_ms: None,
                error_code: None,
                fallback_reason: None,
                payload: Some(json!({"text":"forged result"})),
            }),
        )
        .await
        .unwrap_err();
        assert_eq!(refused.0, StatusCode::CONFLICT);
        assert_eq!(refused.1 .0["code"], "run_events_settlement_pending");
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn run_event_reads_stop_at_the_inclusive_report_boundary(pool: PgPool) {
        let (company_id, task_id, run_id) = seed_run(&pool, "run-event-report-range").await;
        for event_type in ["child_step_one", "child_step_two"] {
            append(
                &pool,
                run_id,
                company_id,
                Some(task_id),
                &AppendRunEventBody {
                    event_type: event_type.into(),
                    phase: None,
                    lane: None,
                    backend: None,
                    model: None,
                    tool_name: None,
                    duration_ms: None,
                    error_code: None,
                    fallback_reason: None,
                    payload: Some(json!({"step":event_type})),
                },
            )
            .await
            .unwrap();
        }

        let state = ConsoleState::new(
            std::path::PathBuf::from("/tmp/hsm-run-event-report-range"),
            Some(pool),
        );
        let bounded = list_run_events(
            State(state.clone()),
            Path((company_id, run_id)),
            Query(RunEventsQuery {
                after_seq: Some(0),
                through_seq: Some(1),
                limit: 10,
            }),
        )
        .await
        .unwrap();
        assert_eq!(bounded.0["high_water_seq"], 2);
        assert_eq!(bounded.0["events"].as_array().unwrap().len(), 1);
        assert_eq!(bounded.0["events"][0]["event_seq"], 1);
        assert_eq!(bounded.0["events"][0]["event_type"], "child_step_one");

        let boundary_only = list_run_events(
            State(state),
            Path((company_id, run_id)),
            Query(RunEventsQuery {
                after_seq: Some(0),
                through_seq: None,
                limit: 0,
            }),
        )
        .await
        .unwrap();
        assert_eq!(boundary_only.0["high_water_seq"], 2);
        assert!(boundary_only.0["events"].as_array().unwrap().is_empty());
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn transaction_append_helper_rejects_settlement_pending_without_side_effect(
        pool: PgPool,
    ) {
        let (company_id, task_id, run_id) = seed_run(&pool, "guarded-helper-settlement").await;
        sqlx::query("UPDATE agent_runs SET status='settlement_pending' WHERE id=$1")
            .bind(run_id)
            .execute(&pool)
            .await
            .expect("mark run settlement pending");

        let mut tx = pool
            .begin()
            .await
            .expect("begin guarded append transaction");
        let result =
            append_guarded_tx(&mut tx, run_id, company_id, Some(task_id), &test_body(9)).await;
        assert!(matches!(
            result,
            Err(sqlx::Error::Protocol(ref code))
                if code == RUN_EVENTS_SETTLEMENT_PENDING_CODE
        ));
        tx.commit()
            .await
            .expect("commit rejected append transaction");

        let (event_count, next_seq): (i64, i64) = sqlx::query_as(
            r#"SELECT (SELECT count(*) FROM run_execution_events WHERE run_id=$1),
                      (SELECT next_event_seq FROM agent_runs WHERE id=$1)"#,
        )
        .bind(run_id)
        .fetch_one(&pool)
        .await
        .expect("inspect guarded append side effects");
        assert_eq!((event_count, next_seq), (0, 0));
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn transaction_workflow_append_rejects_settlement_pending_without_side_effect(
        pool: PgPool,
    ) {
        let (company_id, task_id, run_id) = seed_run(&pool, "guarded-workflow-settlement").await;
        sqlx::query("UPDATE agent_runs SET status='settlement_pending' WHERE id=$1")
            .bind(run_id)
            .execute(&pool)
            .await
            .expect("mark workflow run settlement pending");

        let workflow = WorkflowEventIdentity {
            frame_id: Uuid::new_v4(),
            definition_version_id: Uuid::new_v4(),
            node_id: "settlement-probe".into(),
            attempt: 1,
        };
        let mut tx = pool
            .begin()
            .await
            .expect("begin guarded workflow transaction");
        let result = append_workflow_tx(
            &mut tx,
            run_id,
            company_id,
            Some(task_id),
            &test_body(10),
            &workflow,
        )
        .await;
        assert!(matches!(
            result,
            Err(sqlx::Error::Protocol(ref code))
                if code == RUN_EVENTS_SETTLEMENT_PENDING_CODE
        ));
        tx.commit()
            .await
            .expect("commit rejected workflow append transaction");

        let (event_count, next_seq): (i64, i64) = sqlx::query_as(
            r#"SELECT (SELECT count(*) FROM run_execution_events WHERE run_id=$1),
                      (SELECT next_event_seq FROM agent_runs WHERE id=$1)"#,
        )
        .bind(run_id)
        .fetch_one(&pool)
        .await
        .expect("inspect guarded workflow append side effects");
        assert_eq!((event_count, next_seq), (0, 0));
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn settlement_wins_over_a_concurrent_public_event_append(pool: PgPool) {
        let (company_id, task_id, run_id) = seed_run(&pool, "pending-run-event-race").await;
        let mut settlement = pool.begin().await.unwrap();
        sqlx::query("SELECT id FROM tasks WHERE id=$1 AND company_id=$2 FOR UPDATE")
            .bind(task_id)
            .bind(company_id)
            .execute(&mut *settlement)
            .await
            .unwrap();
        sqlx::query("UPDATE agent_runs SET status='settlement_pending' WHERE id=$1")
            .bind(run_id)
            .execute(&mut *settlement)
            .await
            .unwrap();

        let state = ConsoleState::new(
            std::path::PathBuf::from("/tmp/hsm-pending-run-event-race"),
            Some(pool.clone()),
        );
        let seed_pool = pool.clone();
        let append = tokio::spawn(async move {
            let (evt_headers, evt_admission) =
                seed_event_admission(&seed_pool, company_id, "event-operator").await;
            append_run_event(
                State(state),
                Path((company_id, run_id)),
                evt_headers,
                Extension(evt_admission),
                Json(AppendRunEventBody {
                    event_type: "assistant_message".into(),
                    phase: Some("complete".into()),
                    lane: None,
                    backend: None,
                    model: None,
                    tool_name: None,
                    duration_ms: None,
                    error_code: None,
                    fallback_reason: None,
                    payload: Some(json!({"text":"forged after settlement"})),
                }),
            )
            .await
        });
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
        assert!(
            !append.is_finished(),
            "event append must wait behind the task-first settlement lock"
        );
        settlement.commit().await.unwrap();

        let refused = append.await.unwrap().unwrap_err();
        assert_eq!(refused.0, StatusCode::CONFLICT);
        assert_eq!(refused.1 .0["code"], RUN_EVENTS_SETTLEMENT_PENDING_CODE);
        let (events, next_seq): (i64, i64) = sqlx::query_as(
            r#"SELECT (SELECT count(*) FROM run_execution_events WHERE run_id=$1),
                      (SELECT next_event_seq FROM agent_runs WHERE id=$1)"#,
        )
        .bind(run_id)
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!((events, next_seq), (0, 0));
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn event_listing_uses_one_snapshot_across_terminal_settlement(pool: PgPool) {
        let (company_id, task_id, run_id) = seed_run(&pool, "pending-run-event-read-race").await;
        append(
            &pool,
            run_id,
            company_id,
            Some(task_id),
            &AppendRunEventBody {
                event_type: "tool_start".into(),
                phase: Some("execute".into()),
                lane: None,
                backend: None,
                model: None,
                tool_name: Some("safe_tool".into()),
                duration_ms: None,
                error_code: None,
                fallback_reason: None,
                payload: Some(json!({"input":"already public"})),
            },
        )
        .await
        .unwrap();

        let mut settlement = pool.begin().await.unwrap();
        sqlx::query("SELECT id FROM tasks WHERE id=$1 AND company_id=$2 FOR UPDATE")
            .bind(task_id)
            .bind(company_id)
            .execute(&mut *settlement)
            .await
            .unwrap();
        sqlx::query("UPDATE agent_runs SET status='settlement_pending' WHERE id=$1")
            .bind(run_id)
            .execute(&mut *settlement)
            .await
            .unwrap();
        append_insert_tx(
            &mut settlement,
            run_id,
            company_id,
            Some(task_id),
            &AppendRunEventBody {
                event_type: "assistant_message".into(),
                phase: Some("complete".into()),
                lane: None,
                backend: None,
                model: None,
                tool_name: None,
                duration_ms: None,
                error_code: None,
                fallback_reason: None,
                payload: Some(json!({"text":"terminal secret"})),
            },
            None,
            InsertAuthority::Generic,
        )
        .await
        .unwrap();

        let state = ConsoleState::new(
            std::path::PathBuf::from("/tmp/hsm-pending-run-event-read-race"),
            Some(pool.clone()),
        );
        let before_commit = tokio::time::timeout(
            std::time::Duration::from_secs(2),
            list_run_events(
                State(state.clone()),
                Path((company_id, run_id)),
                Query(RunEventsQuery {
                    after_seq: None,
                    through_seq: None,
                    limit: 10,
                }),
            ),
        )
        .await
        .expect("single-snapshot read must not wait on the uncommitted settlement")
        .unwrap();
        assert_eq!(before_commit.0["events"].as_array().unwrap().len(), 1);
        assert_eq!(before_commit.0["events"][0]["event_type"], "tool_start");

        settlement.commit().await.unwrap();
        let after_commit = list_run_events(
            State(state),
            Path((company_id, run_id)),
            Query(RunEventsQuery {
                after_seq: None,
                through_seq: None,
                limit: 10,
            }),
        )
        .await
        .unwrap();
        assert_eq!(after_commit.0["events"].as_array().unwrap().len(), 2);
        let terminal = &after_commit.0["events"][1];
        assert_eq!(terminal["event_type"], "execution_settlement_pending");
        assert_eq!(
            terminal["payload"]["result_withheld_until_settlement"],
            true
        );
        assert!(terminal["payload"].get("text").is_none());
        assert!(terminal.get("model").is_none());
    }

    fn test_body(writer: usize) -> AppendRunEventBody {
        AppendRunEventBody {
            event_type: "proof_event".to_string(),
            phase: Some("test".to_string()),
            lane: Some("test".to_string()),
            backend: None,
            model: None,
            tool_name: None,
            duration_ms: None,
            error_code: None,
            fallback_reason: None,
            payload: Some(json!({ "writer": writer })),
        }
    }

    #[test]
    fn model_aware_receipt_without_host_binding_is_rejected() {
        let body = AppendRunEventBody {
            event_type: "model_call_completed".into(),
            phase: Some("ok".into()),
            lane: Some("runtime_event_v2".into()),
            backend: Some("provider_neutral".into()),
            model: Some("ollama/qwen2.5:1.5b".into()),
            tool_name: None,
            duration_ms: None,
            error_code: None,
            fallback_reason: None,
            payload: Some(json!({
                "receipt": {
                    "provider": "ollama",
                    "effective_model": "ollama/qwen2.5:1.5b",
                    "prompt_tokens": 1,
                    "completion_tokens": 1,
                    "total_tokens": 2,
                    "cost_usd": 0.0
                }
            })),
        };
        let receipt = body.payload.as_ref().unwrap().get("receipt").unwrap();
        let error = validate_model_receipt_authority(&body, receipt)
            .expect_err("model-aware receipts must not be accepted without authority");
        assert!(error.contains("host_model_binding"));
    }

    #[test]
    fn row_to_json_includes_action_event_schema() {
        let row = RunExecutionEventRow {
            id: Uuid::nil(),
            run_id: Uuid::nil(),
            event_seq: 1,
            event_type: "tool_complete".to_string(),
            phase: Some("done".to_string()),
            ts: chrono::Utc::now(),
            lane: Some("default".to_string()),
            backend: Some("native".to_string()),
            model: None,
            provider: None,
            requested_model: None,
            effective_model: None,
            model_source: None,
            host_model_binding: None,
            prompt_tokens: None,
            completion_tokens: None,
            total_tokens: None,
            cost_usd: None,
            tool_name: Some("company_retrieval_program_run".to_string()),
            duration_ms: Some(12),
            error_code: None,
            fallback_reason: None,
            payload: SqlxJson(json!({"ok": true})),
            workflow_frame_id: Some(Uuid::nil()),
            workflow_definition_version_id: Some(Uuid::nil()),
            workflow_node_id: Some("review".to_string()),
            workflow_attempt: Some(2),
        };
        let v = row_to_json(&row);
        assert_eq!(
            v.get("schema").and_then(|s| s.as_str()),
            Some(COMPANY_ACTION_EVENT_SCHEMA_V1)
        );
        assert_eq!(
            v.get("grammar").and_then(|s| s.as_str()),
            Some("operator_stream_v1")
        );
        assert_eq!(v["workflow_node_id"], "review");
        assert_eq!(v["workflow_attempt"], 2);
    }

    #[test]
    fn rich_runtime_event_projects_model_usage_and_cost_into_receipt_payload() {
        let run_id = Uuid::new_v4();
        let task_id = Uuid::new_v4();
        let event = super::super::runtime_event::RuntimeEventV2 {
            schema: super::super::runtime_event::RUNTIME_EVENT_SCHEMA_V2.into(),
            event_id: Uuid::new_v4(),
            run_id,
            task_id: Some(task_id),
            attempt_id: None,
            sequence: 1,
            parent_event_id: None,
            ts_ms: 1,
            provider: Some("claude".into()),
            model: Some("claude-opus-5".into()),
            requested_model: Some("claude-opus-5".into()),
            effective_model: Some("claude-opus-5".into()),
            model_source: Some(super::super::host_model_binding::SOURCE_CLAUDE_HOST.into()),
            fallback_reason: None,
            model_binding: Some(super::super::host_model_binding::HostModelBinding {
                schema: super::super::host_model_binding::HOST_MODEL_BINDING_SCHEMA_V1.into(),
                provider: "claude".into(),
                model: "claude-opus-5".into(),
                source: super::super::host_model_binding::SOURCE_CLAUDE_HOST.into(),
                attestation: super::super::host_model_binding::HostModelAttestation {
                    authority: "claude".into(),
                    reference: "sha256:test".into(),
                },
                fallback_policy: "deny".into(),
                fallback_reason: None,
                requested_model: Some("claude-opus-5".into()),
                effective_model: "claude-opus-5".into(),
            }),
            event_kind: "completion".into(),
            status: "ok".into(),
            usage: Some(super::super::runtime_event::RuntimeUsage {
                prompt_tokens: Some(4),
                completion_tokens: Some(6),
                total_tokens: Some(10),
            }),
            cost_usd: Some(0.02),
            retry: None,
            compaction: None,
            requires_action: None,
            hooks: None,
            task_progress: Some(json!({
                "schema": "hsm.company_os.task_progress.v1",
                "task_id": task_id,
                "run_id": run_id,
                "parent_run_id": null,
                "status": "running",
                "completed_steps": 1,
                "total_steps": 2,
                "output_refs": ["receipt:1"],
                "stop_state": null,
                "dependency_notifications": []
            })),
            context: None,
            permission: None,
            mcp: None,
            payload: json!({"answer":"done"}),
        };
        let body = append_body_from_runtime_event(&event).unwrap();
        let payload = body.payload.unwrap();
        assert_eq!(payload["receipt"]["effective_model"], "claude-opus-5");
        assert_eq!(payload["receipt"]["total_tokens"], 10);
        assert_eq!(payload["receipt"]["cost_usd"], 0.02);
        assert_eq!(
            payload["runtime_event"]["task_progress"]["completed_steps"],
            1
        );
    }

    #[test]
    fn embedded_receipt_projection_backfills_pre_migration_rows() {
        let binding = super::super::host_model_binding::HostModelBinding::company_adopted_fallback(
            "ollama/qwen2.5:1.5b",
        )
        .unwrap();
        let mut row = RunExecutionEventRow {
            id: Uuid::new_v4(),
            run_id: Uuid::new_v4(),
            event_seq: 1,
            event_type: "completion".into(),
            phase: Some("ok".into()),
            ts: chrono::Utc::now(),
            lane: Some("runtime_event_v2".into()),
            backend: Some("provider_neutral".into()),
            model: Some(binding.effective_model.clone()),
            provider: None,
            requested_model: None,
            effective_model: None,
            model_source: None,
            host_model_binding: None,
            prompt_tokens: None,
            completion_tokens: None,
            total_tokens: None,
            cost_usd: None,
            tool_name: None,
            duration_ms: None,
            error_code: None,
            fallback_reason: None,
            payload: SqlxJson(json!({
                "receipt": {
                    "provider": binding.provider,
                    "effective_model": binding.effective_model,
                    "model_source": binding.source,
                    "fallback_reason": binding.fallback_reason,
                    "host_model_binding": binding,
                    "prompt_tokens": 2,
                    "completion_tokens": 3,
                    "total_tokens": 5,
                    "cost_usd": 0.0
                }
            })),
            workflow_frame_id: None,
            workflow_definition_version_id: None,
            workflow_node_id: None,
            workflow_attempt: None,
        };
        apply_embedded_receipt_projection(&mut row);
        assert_eq!(row.provider.as_deref(), Some("ollama"));
        assert_eq!(row.effective_model.as_deref(), Some("ollama/qwen2.5:1.5b"));
        assert_eq!(row.total_tokens, Some(5));
        assert_eq!(
            row.host_model_binding
                .as_ref()
                .and_then(|value| value.0.get("source"))
                .and_then(Value::as_str),
            Some("company_adopted_fallback")
        );
    }

    #[test]
    fn normalizes_command_output_payload_with_raw_contract() {
        let payload = normalize_payload_for_raw_output_contract(
            Some("bash"),
            Some(json!({
                "command": "git status --short",
                "stdout": " M src/lib.rs\n",
                "stderr": "warning: noisy\n"
            })),
        );

        assert_eq!(
            payload.get("raw_output").and_then(|v| v.as_str()),
            Some(" M src/lib.rs\nwarning: noisy\n")
        );
        assert_eq!(
            payload
                .get("raw_output_contract")
                .and_then(|v| v.get("raw_available"))
                .and_then(|v| v.as_bool()),
            Some(true)
        );
        assert_eq!(
            payload
                .get("raw_output_contract")
                .and_then(|v| v.get("display_preference"))
                .and_then(|v| v.as_str()),
            Some("compact_timeline")
        );
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn concurrent_run_event_sequence_is_unique_and_gap_free(pool: PgPool) {
        const WRITERS: usize = 24;
        let (company_id, task_id, run_id) = seed_run(&pool, "run-seq-concurrent").await;
        let barrier = Arc::new(Barrier::new(WRITERS));
        let mut handles = Vec::with_capacity(WRITERS);

        for writer in 0..WRITERS {
            let pool = pool.clone();
            let barrier = Arc::clone(&barrier);
            handles.push(tokio::spawn(async move {
                barrier.wait().await;
                append(&pool, run_id, company_id, Some(task_id), &test_body(writer)).await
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

        let sequences: Vec<i64> = sqlx::query_scalar(
            "SELECT event_seq FROM run_execution_events WHERE run_id=$1 ORDER BY event_seq ASC",
        )
        .bind(run_id)
        .fetch_all(&pool)
        .await
        .expect("load committed run sequences");
        assert_eq!(
            sequences,
            (1..=WRITERS as i64).collect::<Vec<_>>(),
            "committed run events must be unique, monotonic, and gap-free"
        );
        let parent_counter: i64 = sqlx::query_scalar(
            "SELECT next_event_seq FROM agent_runs WHERE id=$1 AND company_id=$2 AND task_id=$3",
        )
        .bind(run_id)
        .bind(company_id)
        .bind(task_id)
        .fetch_one(&pool)
        .await
        .expect("run parent counter must exist");
        assert_eq!(parent_counter, WRITERS as i64);
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn old_run_event_writer_advances_parent_before_new_append(pool: PgPool) {
        let (company_id, task_id, run_id) = seed_run(&pool, "run-seq-old-writer").await;

        let old_writer_seq: i64 = sqlx::query_scalar(
            r#"INSERT INTO run_execution_events(
                   run_id,company_id,task_id,event_seq,event_type,payload
               )
               SELECT $1,$2,$3,COALESCE(MAX(event_seq),0)+1,
                      'legacy_writer','{}'::jsonb
               FROM run_execution_events
               WHERE run_id=$1
               RETURNING event_seq"#,
        )
        .bind(run_id)
        .bind(company_id)
        .bind(task_id)
        .fetch_one(&pool)
        .await
        .expect("old writer inserts directly from child maximum");
        assert_eq!(old_writer_seq, 1);
        let counter_after_old_write: i64 =
            sqlx::query_scalar("SELECT next_event_seq FROM agent_runs WHERE id=$1")
                .bind(run_id)
                .fetch_one(&pool)
                .await
                .unwrap();
        assert_eq!(
            counter_after_old_write, old_writer_seq,
            "compatibility trigger must advance the stable parent"
        );

        let new_writer = append(&pool, run_id, company_id, Some(task_id), &test_body(1))
            .await
            .expect("new writer must not wedge after an old writer");
        assert_eq!(new_writer.event_seq, 2);
        let sequences: Vec<i64> = sqlx::query_scalar(
            "SELECT event_seq FROM run_execution_events WHERE run_id=$1 ORDER BY event_seq",
        )
        .bind(run_id)
        .fetch_all(&pool)
        .await
        .unwrap();
        assert_eq!(sequences, vec![1, 2]);
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn nullable_run_task_binding_distinguishes_present_run_from_missing_run(pool: PgPool) {
        let company_id: Uuid = sqlx::query_scalar(
            "INSERT INTO companies(slug,display_name) VALUES('run-seq-unbound','Unbound') RETURNING id",
        )
        .fetch_one(&pool)
        .await
        .expect("seed company");
        let run_id: Uuid = sqlx::query_scalar(
            "INSERT INTO agent_runs(company_id,task_id,status) VALUES($1,NULL,'running') RETURNING id",
        )
        .bind(company_id)
        .fetch_one(&pool)
        .await
        .expect("seed unbound run");

        let present = lookup_run_task_binding(&pool, run_id, company_id)
            .await
            .expect("lookup present run")
            .expect("run row must be present");
        assert_eq!(present.task_id, None, "task binding itself is nullable");
        let missing = lookup_run_task_binding(&pool, Uuid::new_v4(), company_id)
            .await
            .expect("lookup absent run");
        assert!(
            missing.is_none(),
            "absent run remains a distinct outer None"
        );

        let event = append(&pool, run_id, company_id, present.task_id, &test_body(2))
            .await
            .expect("present unbound run accepts a run event");
        assert_eq!(event.run_id, run_id);
        let stored_task_id: Option<Uuid> =
            sqlx::query_scalar("SELECT task_id FROM run_execution_events WHERE id=$1")
                .bind(event.id)
                .fetch_one(&pool)
                .await
                .expect("stored event task binding remains null");
        assert_eq!(stored_task_id, None);
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn run_event_sequence_rejects_wrong_tenant_without_consuming_sequence(pool: PgPool) {
        let (company_id, task_id, run_id) = seed_run(&pool, "run-seq-owner").await;
        let other_company_id: Uuid = sqlx::query_scalar(
            "INSERT INTO companies(slug,display_name) VALUES('run-seq-other','Other') RETURNING id",
        )
        .fetch_one(&pool)
        .await
        .expect("seed other company");

        let result = append(
            &pool,
            run_id,
            other_company_id,
            Some(task_id),
            &test_body(0),
        )
        .await;
        assert!(
            result.is_err(),
            "wrong-tenant append must propagate an error"
        );

        let event_count: i64 =
            sqlx::query_scalar("SELECT count(*) FROM run_execution_events WHERE run_id=$1")
                .bind(run_id)
                .fetch_one(&pool)
                .await
                .unwrap();
        let parent_counter: i64 = sqlx::query_scalar(
            "SELECT next_event_seq FROM agent_runs WHERE id=$1 AND company_id=$2 AND task_id=$3",
        )
        .bind(run_id)
        .bind(company_id)
        .bind(task_id)
        .fetch_one(&pool)
        .await
        .expect("run parent counter must exist");
        assert_eq!(event_count, 0);
        assert_eq!(parent_counter, 0);
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn caller_owned_transaction_rolls_back_event_and_parent_sequence(pool: PgPool) {
        let (company_id, task_id, run_id) =
            seed_run(&pool, "run-seq-caller-transaction-rollback").await;
        let mut tx = pool.begin().await.expect("begin caller transaction");

        let event = append_guarded_tx(&mut tx, run_id, company_id, Some(task_id), &test_body(7))
            .await
            .expect("append inside caller transaction");
        assert_eq!(event.event_seq, 1);
        tx.rollback().await.expect("roll back caller transaction");

        let event_count: i64 =
            sqlx::query_scalar("SELECT count(*) FROM run_execution_events WHERE run_id=$1")
                .bind(run_id)
                .fetch_one(&pool)
                .await
                .expect("count committed events");
        let parent_counter: i64 =
            sqlx::query_scalar("SELECT next_event_seq FROM agent_runs WHERE id=$1")
                .bind(run_id)
                .fetch_one(&pool)
                .await
                .expect("load parent sequence");

        assert_eq!(event_count, 0, "receipt must share the caller transaction");
        assert_eq!(
            parent_counter, 0,
            "rolled-back receipt must not consume a sequence"
        );
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn mixed_version_run_writers_use_parent_first_order_and_retry_unique_race(pool: PgPool) {
        let (company_id, task_id, run_id) = seed_run(&pool, "run-seq-mixed-lock-order").await;
        let trigger_type: i16 = sqlx::query_scalar(
            r#"SELECT tgtype
               FROM pg_trigger
               WHERE tgrelid='run_execution_events'::regclass
                 AND tgname='run_execution_events_sync_parent_sequence_trg'
                 AND NOT tgisinternal"#,
        )
        .fetch_one(&pool)
        .await
        .expect("load compatibility trigger type");
        assert_eq!(
            trigger_type, 7,
            "compatibility trigger must be BEFORE INSERT FOR EACH ROW"
        );

        let mut new_writer = pool.begin().await.expect("begin new writer");
        let reserved =
            next_run_seq_for_parent_tx(&mut new_writer, run_id, company_id, Some(task_id))
                .await
                .expect("reserve parent sequence");
        assert_eq!(reserved, 1);

        let legacy_pool = pool.clone();
        let legacy_attempt = tokio::spawn(async move {
            sqlx::query_scalar::<_, i64>(
                r#"INSERT INTO run_execution_events(
                       run_id,company_id,task_id,event_seq,event_type,payload
                   )
                   SELECT $1,$2,$3,COALESCE(MAX(event_seq),0)+1,
                          'legacy_racing_writer','{}'::jsonb
                   FROM run_execution_events
                   WHERE run_id=$1
                   RETURNING event_seq"#,
            )
            .bind(run_id)
            .bind(company_id)
            .bind(task_id)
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
            .expect("inspect legacy writer lock wait");
            if waiter_count > 0 {
                break;
            }
            assert!(
                tokio::time::Instant::now() < wait_deadline,
                "legacy writer must wait on the parent before inserting its child"
            );
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }

        sqlx::query(
            r#"INSERT INTO run_execution_events(
                   run_id,company_id,task_id,event_seq,event_type,payload
               ) VALUES($1,$2,$3,$4,'new_writer','{}'::jsonb)"#,
        )
        .bind(run_id)
        .bind(company_id)
        .bind(task_id)
        .bind(reserved)
        .execute(&mut *new_writer)
        .await
        .expect("new writer inserts reserved child");
        new_writer.commit().await.expect("commit new writer");

        let legacy_error = legacy_attempt
            .await
            .expect("legacy writer task must not panic")
            .expect_err("stale legacy sequence retries instead of deadlocking");
        let legacy_code = match legacy_error {
            sqlx::Error::Database(error) => error.code().map(|code| code.into_owned()),
            other => panic!("expected database uniqueness error, got {other}"),
        };
        assert_eq!(legacy_code.as_deref(), Some("23505"));

        let retried_seq: i64 = sqlx::query_scalar(
            r#"INSERT INTO run_execution_events(
                   run_id,company_id,task_id,event_seq,event_type,payload
               )
               SELECT $1,$2,$3,COALESCE(MAX(event_seq),0)+1,
                      'legacy_retry','{}'::jsonb
               FROM run_execution_events
               WHERE run_id=$1
               RETURNING event_seq"#,
        )
        .bind(run_id)
        .bind(company_id)
        .bind(task_id)
        .fetch_one(&pool)
        .await
        .expect("legacy retry commits after parent-first race");
        assert_eq!(retried_seq, 2);
    }

    fn minimal_runtime_event(run_id: Uuid, task_id: Uuid, event_id: Uuid) -> RuntimeEventV2 {
        RuntimeEventV2 {
            schema: super::super::runtime_event::RUNTIME_EVENT_SCHEMA_V2.into(),
            event_id,
            run_id,
            task_id: Some(task_id),
            attempt_id: None,
            sequence: 0,
            parent_event_id: None,
            ts_ms: 1,
            provider: None,
            model: None,
            requested_model: None,
            effective_model: None,
            model_source: None,
            fallback_reason: None,
            model_binding: None,
            event_kind: "completion".into(),
            status: "ok".into(),
            usage: None,
            cost_usd: None,
            retry: None,
            compaction: None,
            requires_action: None,
            hooks: None,
            task_progress: None,
            context: None,
            permission: None,
            mcp: None,
            payload: json!({"answer": "done"}),
        }
    }

    /// Regression: `append_next_runtime_event` used to set the new event's
    /// `parent_event_id` to the *previous row's DB-generated primary key* (`id`) instead of
    /// the previous runtime event's own logical `event_id`. Lineage validation
    /// (`validate_runtime_event_sequence_and_lineage_tx`) looks up the parent by
    /// `payload->'runtime_event'->>'event_id'`, which never matches a DB row id, so every
    /// chained append after the first failed with "runtime event parent_event_id is not an
    /// event in the target run". This proves a second call now succeeds and chains onto the
    /// first event's real `event_id`.
    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn append_next_runtime_event_chains_onto_the_prior_events_logical_id(pool: PgPool) {
        let (company_id, task_id, _unbound_fixture_run) =
            seed_run(&pool, "run-next-event-chain").await;
        let binding = HostModelBinding::host_selected(
            super::super::host_model_binding::SOURCE_ZERON_SELECTED,
            "omp",
            "openrouter/stealth/ox-alpha",
            "zeron-desktop:test-run-next-event-chain",
        )
        .expect("valid immutable test binding");
        // This desktop event stream is observational and owns no task lifecycle.
        let mut run_meta = json!({"execution_mode":"worker","task_lifecycle_authority":"none"});
        binding.attach_to_meta(&mut run_meta);
        let run_id: Uuid = sqlx::query_scalar(
            "INSERT INTO agent_runs(company_id,task_id,external_system,status,meta) \
             VALUES($1,$2,'zeron-desktop','running',$3) RETURNING id",
        )
        .bind(company_id)
        .bind(task_id)
        .bind(SqlxJson(run_meta))
        .fetch_one(&pool)
        .await
        .expect("admit immutable model binding for lineage test");
        // Exercise the same append-only capability used by a live worker.
        let pool = sqlx::postgres::PgPoolOptions::new()
            .max_connections(1)
            .after_connect(|conn, _| {
                Box::pin(async move {
                    sqlx::query("SET ROLE hsm_company_runtime")
                        .execute(conn)
                        .await?;
                    Ok(())
                })
            })
            .connect_with((*pool.connect_options()).clone())
            .await
            .expect("open runtime receipt writer");
        let first_event_id = Uuid::new_v4();
        let mut first_event = minimal_runtime_event(run_id, task_id, first_event_id);
        first_event.model_binding = Some(binding.clone());
        let first_row =
            append_next_runtime_event(&pool, run_id, company_id, Some(task_id), &first_event)
                .await
                .expect("first append in a run always succeeds");
        assert_eq!(
            first_row.payload.0["runtime_event"]["parent_event_id"],
            Value::Null,
            "the first event in a run has no parent"
        );

        let second_event_id = Uuid::new_v4();
        let mut second_event = minimal_runtime_event(run_id, task_id, second_event_id);
        second_event.model_binding = Some(binding);
        let second_row =
            append_next_runtime_event(&pool, run_id, company_id, Some(task_id), &second_event)
                .await
                .expect(
                    "the second chained append must succeed: it failed before the fix because \
                 parent_event_id was set to the prior row's DB id instead of its event_id",
                );
        assert_eq!(
            second_row.payload.0["runtime_event"]["parent_event_id"],
            Value::String(first_event_id.to_string()),
            "the second event must chain onto the first event's logical event_id, not its DB row id"
        );
        assert_ne!(
            second_row.payload.0["runtime_event"]["parent_event_id"],
            Value::String(first_row.id.to_string()),
            "parent_event_id must not be the run_execution_events row id"
        );
    }
}
