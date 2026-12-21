//! Authenticated, company-scoped live trace projection.
//!
//! OpenTelemetry exporters normally publish a span only after it ends, so the
//! OpenSearch trace index cannot truthfully represent work in progress.  This
//! SSE surface projects the authoritative PostgreSQL run/event ledger while a
//! run is active.  It deliberately exposes only span metadata; prompts, model
//! output, reasoning, tool inputs/results, and credentials never cross it.

use std::collections::{HashMap, VecDeque};
use std::convert::Infallible;
use std::time::Duration;

use axum::{
    extract::{Path, State},
    http::{HeaderMap, StatusCode},
    response::sse::{Event as SseEvent, KeepAlive, Sse},
    routing::get,
    Json, Router,
};
use chrono::{DateTime, Utc};
use futures_util::Stream;
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use sqlx::types::Json as SqlxJson;
use uuid::Uuid;

use crate::console::ConsoleState;

use super::{no_db, verify_company};

pub const TRACE_STREAM_SCHEMA_V1: &str = "hsm.company_os.trace_stream_event.v1";
const MAX_RUNS: i64 = 100;
const MAX_EVENTS_PER_POLL: i64 = 1_000;
const HEARTBEAT_INTERVAL: Duration = Duration::from_secs(15);
const TRACE_STREAM_CHANNEL: &str = "hsm_company_trace_stream";

type ApiError = (StatusCode, Json<Value>);

pub(crate) fn router() -> Router<ConsoleState> {
    Router::new().route(
        "/api/company/companies/:company_id/traces/stream",
        get(get_trace_stream),
    )
}

#[derive(Clone, sqlx::FromRow)]
struct LiveRunRow {
    id: Uuid,
    task_id: Option<Uuid>,
    status: String,
    started_at: DateTime<Utc>,
    finished_at: Option<DateTime<Utc>>,
    external_system: String,
    agent_name: Option<String>,
}

#[derive(Clone, sqlx::FromRow)]
struct LiveEventRow {
    id: Uuid,
    run_id: Uuid,
    event_seq: i64,
    event_type: String,
    phase: Option<String>,
    ts: DateTime<Utc>,
    tool_name: Option<String>,
    duration_ms: Option<i32>,
    error_code: Option<String>,
    payload: SqlxJson<Value>,
}

#[derive(Clone, sqlx::FromRow)]
struct LiveTaskEventRow {
    id: Uuid,
    task_id: Uuid,
    run_id: Uuid,
    event_seq: i64,
    event_type: String,
    ts: DateTime<Utc>,
    tool_name: Option<String>,
    error_code: Option<String>,
    payload: SqlxJson<Value>,
}

impl LiveTaskEventRow {
    fn as_live_event(&self) -> LiveEventRow {
        LiveEventRow {
            id: self.id,
            run_id: self.run_id,
            event_seq: self.event_seq,
            event_type: self.event_type.clone(),
            phase: Some(if self.event_type == "tool_error" {
                "error".into()
            } else {
                "running".into()
            }),
            ts: self.ts,
            tool_name: self.tool_name.clone(),
            duration_ms: None,
            error_code: self.error_code.clone(),
            payload: self.payload.clone(),
        }
    }
}

struct StreamState {
    pool: sqlx::PgPool,
    listener: sqlx::postgres::PgListener,
    company_id: Uuid,
    heartbeat: tokio::time::Interval,
    initial_snapshot: bool,
    pending: VecDeque<SseEvent>,
    run_status: HashMap<Uuid, String>,
    run_event_seq: HashMap<Uuid, i64>,
    task_event_seq: HashMap<Uuid, i64>,
    sequence: u64,
    last_heartbeat: std::time::Instant,
    stopped: bool,
}

fn bounded_text(value: Option<&str>, maximum: usize) -> Option<String> {
    let clean = value?.trim();
    if clean.is_empty() {
        return None;
    }
    Some(clean.chars().take(maximum).collect())
}

fn trace_id(run_id: Uuid) -> String {
    run_id.simple().to_string()
}

fn span_id(run_id: Uuid, correlation: &str) -> String {
    let digest = Sha256::digest(format!("{run_id}:{correlation}").as_bytes());
    digest[..8]
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

fn event_correlation(event: &LiveEventRow) -> String {
    event
        .payload
        .0
        .get("call_id")
        .or_else(|| {
            event
                .payload
                .0
                .get("runtime_event")
                .and_then(|v| v.get("event_id"))
        })
        .and_then(Value::as_str)
        .map(ToOwned::to_owned)
        .unwrap_or_else(|| format!("event:{}", event.id))
}

fn span_operation(event: &LiveEventRow) -> &'static str {
    let kind = event.event_type.to_ascii_lowercase();
    if event.tool_name.is_some() || kind.contains("tool") {
        "execute_tool"
    } else if kind.contains("model") || kind.contains("chat") || kind.contains("turn") {
        "chat"
    } else {
        "event"
    }
}

fn span_kind_and_status(event: &LiveEventRow) -> (&'static str, &'static str) {
    let kind = event.event_type.to_ascii_lowercase();
    if kind.contains("error") || kind.contains("failed") || event.error_code.is_some() {
        ("span_ended", "error")
    } else if kind.contains("complete") || kind.contains("finished") || kind.contains("success") {
        ("span_ended", "success")
    } else if kind.contains("start") || kind.contains("began") {
        ("span_started", "running")
    } else {
        ("span_updated", "running")
    }
}

fn event_envelope(company_id: Uuid, sequence: u64, event: &LiveEventRow) -> Value {
    let (kind, status) = span_kind_and_status(event);
    let duration_in_nanos = event
        .duration_ms
        .map(|milliseconds| i64::from(milliseconds).saturating_mul(1_000_000));
    let ended_at = (kind == "span_ended").then(|| event.ts.to_rfc3339());
    json!({
        "schema": TRACE_STREAM_SCHEMA_V1,
        "company_id": company_id,
        "sequence": sequence,
        "observed_at": Utc::now().to_rfc3339(),
        "kind": kind,
        "run_id": event.run_id,
        "trace_id": trace_id(event.run_id),
        "span_id": span_id(event.run_id, &event_correlation(event)),
        "parent_span_id": span_id(event.run_id, "root"),
        "name": bounded_text(Some(&event.event_type), 120),
        "operation": span_operation(event),
        "status": status,
        "started_at": event.ts.to_rfc3339(),
        "ended_at": ended_at,
        "duration_in_nanos": duration_in_nanos,
        "tool_name": bounded_text(event.tool_name.as_deref(), 120),
        "error_code": bounded_text(event.error_code.as_deref(), 120),
        "event_seq": event.event_seq,
        "phase": bounded_text(event.phase.as_deref(), 80),
    })
}

fn run_envelope(company_id: Uuid, sequence: u64, run: &LiveRunRow, kind: &str) -> Value {
    json!({
        "schema": TRACE_STREAM_SCHEMA_V1,
        "company_id": company_id,
        "sequence": sequence,
        "observed_at": Utc::now().to_rfc3339(),
        "kind": kind,
        "run_id": run.id,
        "task_id": run.task_id,
        "trace_id": trace_id(run.id),
        "span_id": span_id(run.id, "root"),
        "parent_span_id": Value::Null,
        "name": "agent run",
        "agent_name": bounded_text(run.agent_name.as_deref(), 120)
            .or_else(|| bounded_text(Some(&run.external_system), 120)),
        "operation": "invoke_agent",
        "status": run.status,
        "started_at": run.started_at.to_rfc3339(),
        "ended_at": run.finished_at.map(|value| value.to_rfc3339()),
        "duration_in_nanos": run.finished_at.map(|finished| {
            finished.signed_duration_since(run.started_at)
                .num_nanoseconds().unwrap_or(i64::MAX).max(0)
        }),
        "tool_name": Value::Null,
        "error_code": Value::Null,
    })
}

fn sse(kind: &str, value: Value) -> SseEvent {
    SseEvent::default().event(kind).data(value.to_string())
}

impl StreamState {
    fn next_sequence(&mut self) -> u64 {
        self.sequence = self.sequence.saturating_add(1);
        self.sequence
    }

    fn push(&mut self, kind: &str, mut value: Value) {
        let sequence = self.next_sequence();
        if let Some(object) = value.as_object_mut() {
            object.insert("sequence".into(), json!(sequence));
        }
        self.pending.push_back(sse(kind, value));
    }

    async fn refill(&mut self) -> Result<(), sqlx::Error> {
        if self.initial_snapshot {
            self.initial_snapshot = false;
        } else {
            loop {
                tokio::select! {
                    notification = self.listener.recv() => {
                        let notification = notification?;
                        if notification.payload() == self.company_id.to_string() {
                            break;
                        }
                    }
                    _ = self.heartbeat.tick() => break,
                }
            }
        }
        let runs = sqlx::query_as::<_, LiveRunRow>(
            r#"SELECT run.id,run.task_id,run.status,run.started_at,run.finished_at,
                      run.external_system,agent.name AS agent_name
                 FROM agent_runs run
                 LEFT JOIN company_agents agent
                   ON agent.company_id=run.company_id AND agent.id=run.company_agent_id
                WHERE run.company_id=$1
                  AND (run.status='running' OR run.finished_at > now()-interval '30 seconds')
                ORDER BY run.started_at DESC,run.id DESC
                LIMIT $2"#,
        )
        .bind(self.company_id)
        .bind(MAX_RUNS)
        .fetch_all(&self.pool)
        .await?;

        let mut run_by_id = HashMap::new();
        for run in &runs {
            run_by_id.insert(run.id, run.clone());
            match self.run_status.get(&run.id).cloned() {
                None => {
                    let kind = if run.status == "running" {
                        "run_started"
                    } else {
                        "run_ended"
                    };
                    self.push(kind, run_envelope(self.company_id, 0, run, kind));
                }
                Some(previous) if previous != run.status => {
                    self.push(
                        "run_ended",
                        run_envelope(self.company_id, 0, run, "run_ended"),
                    );
                }
                _ => {}
            }
            self.run_status.insert(run.id, run.status.clone());
        }

        let run_ids: Vec<Uuid> = runs.iter().map(|run| run.id).collect();
        if !run_ids.is_empty() {
            let mut events = sqlx::query_as::<_, LiveEventRow>(
                r#"SELECT id,run_id,event_seq,event_type,phase,ts,tool_name,duration_ms,error_code,payload
                     FROM run_execution_events
                    WHERE company_id=$1 AND run_id=ANY($2)
                    ORDER BY ts DESC,id DESC
                    LIMIT $3"#,
            )
            .bind(self.company_id)
            .bind(&run_ids)
            .bind(MAX_EVENTS_PER_POLL)
            .fetch_all(&self.pool)
            .await?;
            events.reverse();
            for event in events {
                let previous = self.run_event_seq.get(&event.run_id).copied().unwrap_or(-1);
                if event.event_seq <= previous {
                    continue;
                }
                let kind = span_kind_and_status(&event).0;
                self.push(kind, event_envelope(self.company_id, 0, &event));
                self.run_event_seq.insert(event.run_id, event.event_seq);
            }

            // Native tool lifecycle receipts intentionally live in the task
            // event ledger. They carry the fenced run_id in their sanitized
            // receipt, so join through the active run and never infer a run
            // from a task that may have had multiple attempts.
            let mut task_events = sqlx::query_as::<_, LiveTaskEventRow>(
                r#"SELECT event.id,event.task_id,run.id AS run_id,event.seq AS event_seq,
                          event.event_type,event.created_at AS ts,
                          NULLIF(event.payload->>'tool_name','') AS tool_name,
                          COALESCE(NULLIF(event.payload->>'error_code',''),
                                   NULLIF(event.payload->'structured_data'->>'reason_code',''),
                                   CASE WHEN event.payload->>'success'='false' THEN 'tool_failed' END) AS error_code,
                          event.payload
                     FROM task_events event
                     JOIN agent_runs run
                       ON run.company_id=event.company_id
                      AND run.task_id=event.task_id
                      AND event.payload->>'run_id'=run.id::text
                    WHERE event.company_id=$1 AND run.id=ANY($2)
                      AND event.event_type IN ('tool_start','tool_start_delta','tool_complete','tool_error')
                    ORDER BY event.created_at DESC,event.id DESC
                    LIMIT $3"#,
            )
            .bind(self.company_id)
            .bind(&run_ids)
            .bind(MAX_EVENTS_PER_POLL)
            .fetch_all(&self.pool)
            .await?;
            task_events.reverse();
            for event in task_events {
                let previous = self
                    .task_event_seq
                    .get(&event.task_id)
                    .copied()
                    .unwrap_or(-1);
                if event.event_seq <= previous {
                    continue;
                }
                let projected = event.as_live_event();
                let kind = span_kind_and_status(&projected).0;
                self.push(kind, event_envelope(self.company_id, 0, &projected));
                self.task_event_seq.insert(event.task_id, event.event_seq);
            }
        }

        self.run_status
            .retain(|run_id, _| run_by_id.contains_key(run_id));
        self.run_event_seq
            .retain(|run_id, _| run_by_id.contains_key(run_id));
        let current_tasks: Vec<Uuid> = runs.iter().filter_map(|run| run.task_id).collect();
        self.task_event_seq
            .retain(|task_id, _| current_tasks.contains(task_id));

        if self.pending.is_empty() && self.last_heartbeat.elapsed() >= HEARTBEAT_INTERVAL {
            self.last_heartbeat = std::time::Instant::now();
            self.push(
                "heartbeat",
                json!({
                    "schema": TRACE_STREAM_SCHEMA_V1,
                    "company_id": self.company_id,
                    "observed_at": Utc::now().to_rfc3339(),
                    "kind": "heartbeat",
                }),
            );
        }
        Ok(())
    }
}

async fn get_trace_stream(
    State(state): State<ConsoleState>,
    Path(company_id): Path<Uuid>,
    headers: HeaderMap,
) -> Result<Sse<impl Stream<Item = Result<SseEvent, Infallible>>>, ApiError> {
    let pool = state
        .company_db_read_only
        .as_ref()
        .or(state.company_db.as_ref())
        .ok_or_else(no_db)?
        .clone();
    super::http_ops::require_company_read_principal(&pool, company_id, &headers).await?;
    verify_company(&pool, company_id).await?;

    let mut listener = sqlx::postgres::PgListener::connect_with(&pool)
        .await
        .map_err(|error| {
            tracing::warn!(%error, %company_id, "live trace listener could not connect");
            (
                StatusCode::SERVICE_UNAVAILABLE,
                Json(json!({
                    "error": "live trace stream could not connect",
                    "schema": TRACE_STREAM_SCHEMA_V1,
                })),
            )
        })?;
    listener
        .listen(TRACE_STREAM_CHANNEL)
        .await
        .map_err(|error| {
            tracing::warn!(%error, %company_id, "live trace listener could not subscribe");
            (
                StatusCode::SERVICE_UNAVAILABLE,
                Json(json!({
                    "error": "live trace stream could not subscribe",
                    "schema": TRACE_STREAM_SCHEMA_V1,
                })),
            )
        })?;
    let mut heartbeat = tokio::time::interval_at(
        tokio::time::Instant::now() + HEARTBEAT_INTERVAL,
        HEARTBEAT_INTERVAL,
    );
    heartbeat.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    let mut pending = VecDeque::new();
    pending.push_back(sse(
        "reset",
        json!({
            "schema": TRACE_STREAM_SCHEMA_V1,
            "company_id": company_id,
            "sequence": 0,
            "observed_at": Utc::now().to_rfc3339(),
            "kind": "reset",
            "reason": "subscription_started",
        }),
    ));
    let stream = futures_util::stream::unfold(
        StreamState {
            pool,
            listener,
            company_id,
            heartbeat,
            initial_snapshot: true,
            pending,
            run_status: HashMap::new(),
            run_event_seq: HashMap::new(),
            task_event_seq: HashMap::new(),
            sequence: 0,
            last_heartbeat: std::time::Instant::now(),
            stopped: false,
        },
        |mut state| async move {
            loop {
                if let Some(event) = state.pending.pop_front() {
                    return Some((Ok(event), state));
                }
                if state.stopped {
                    return None;
                }
                if let Err(error) = state.refill().await {
                    state.stopped = true;
                    let event = sse(
                        "error",
                        json!({
                            "schema": TRACE_STREAM_SCHEMA_V1,
                            "company_id": state.company_id,
                            "sequence": state.next_sequence(),
                            "observed_at": Utc::now().to_rfc3339(),
                            "kind": "error",
                            "error": "live trace projection became unavailable",
                            "error_code": "trace_stream_query_failed",
                        }),
                    );
                    tracing::warn!(%error, company_id=%state.company_id, "live trace stream query failed");
                    return Some((Ok(event), state));
                }
            }
        },
    );
    Ok(Sse::new(stream).keep_alive(KeepAlive::default()))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn event(payload: Value) -> LiveEventRow {
        LiveEventRow {
            id: Uuid::parse_str("aaaaaaaa-aaaa-4aaa-8aaa-aaaaaaaaaaaa").unwrap(),
            run_id: Uuid::parse_str("11111111-1111-4111-8111-111111111111").unwrap(),
            event_seq: 3,
            event_type: "tool_start".into(),
            phase: Some("running".into()),
            ts: DateTime::parse_from_rfc3339("2026-09-15T12:00:00Z")
                .unwrap()
                .with_timezone(&Utc),
            tool_name: Some("company_os_inspect".into()),
            duration_ms: None,
            error_code: None,
            payload: SqlxJson(payload),
        }
    }

    #[test]
    fn start_event_is_projected_as_running_before_run_completion() {
        let company_id = Uuid::parse_str("22222222-2222-4222-8222-222222222222").unwrap();
        let value = event_envelope(company_id, 7, &event(json!({"call_id":"opaque-call"})));
        assert_eq!(value["kind"], "span_started");
        assert_eq!(value["status"], "running");
        assert!(value["ended_at"].is_null());
    }

    #[test]
    fn projection_never_serializes_raw_event_payload() {
        let company_id = Uuid::parse_str("22222222-2222-4222-8222-222222222222").unwrap();
        let value = event_envelope(
            company_id,
            7,
            &event(json!({
                "call_id":"opaque-call",
                "prompt":"TOP SECRET",
                "input":{"api_key":"secret"},
                "reasoning":"private chain"
            })),
        );
        let serialized = value.to_string();
        assert!(!serialized.contains("TOP SECRET"));
        assert!(!serialized.contains("api_key"));
        assert!(!serialized.contains("private chain"));
        assert!(!serialized.contains("opaque-call"));
        assert_eq!(value["tool_name"], "company_os_inspect");
    }
}
