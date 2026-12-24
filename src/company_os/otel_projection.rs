//! Ledger-to-OpenTelemetry span projection.
//!
//! Company OS keeps `agent_runs` + `run_execution_events` as the authoritative
//! record of what an agent did. This module projects finished runs from that
//! ledger into OpenTelemetry spans tagged with the GenAI semantic conventions
//! (`gen_ai.operation.name` = `invoke_agent` / `chat` / `execute_tool`,
//! `gen_ai.request.model`, `gen_ai.usage.*`, `gen_ai.tool.name`, ...), so an
//! OTLP backend such as OpenSearch Trace Analytics can render them as Agent /
//! LLM / Tool spans with tokens and latency.
//!
//! Design rules:
//! - The ledger stays the source of truth. The trace store is a lossy view
//!   and is never read back by Company OS.
//! - Attributes come from an explicit allowlist of scalar ledger columns.
//!   Raw event payloads (prompts, tool input, outputs) are never exported;
//!   the only free-text field (a tool error message) passes through
//!   `redact_text` and is truncated.
//! - Span and trace ids are derived deterministically from `run_id` and
//!   `event_seq`, so re-projecting the same run (backfill, restart) yields the
//!   same ids instead of duplicate traces.
//!
//! The pure planner (`plan_run_spans`) has no OpenTelemetry dependency and is
//! unit-tested without a database. The exporter and the background loop are
//! behind the `otlp-telemetry` Cargo feature.

use chrono::{DateTime, Duration as ChronoDuration, Utc};
use serde_json::Value;
use sqlx::PgPool;
use std::collections::{HashMap, VecDeque};
use uuid::Uuid;

use super::run_execution_events::{self, RunExecutionEventRow};
use super::work_package_governance::redact_text;

/// `1` enables the background projector in `hsm_console`.
pub const ENV_ENABLED: &str = "HSM_OTEL_LEDGER_PROJECTION";
/// Poll interval in seconds (default 15).
pub const ENV_INTERVAL_SECS: &str = "HSM_OTEL_LEDGER_PROJECTION_INTERVAL_SECS";
/// How far back the first poll looks, in seconds (default 3600).
pub const ENV_LOOKBACK_SECS: &str = "HSM_OTEL_LEDGER_PROJECTION_LOOKBACK_SECS";
/// OTLP gRPC endpoint (shared with `crate::otel`).
pub const ENV_ENDPOINT: &str = "HSM_OTEL_EXPORTER_OTLP_ENDPOINT";
/// Service name (shared with `crate::otel`).
pub const ENV_SERVICE_NAME: &str = "HSM_OTEL_SERVICE_NAME";

#[cfg(feature = "otlp-telemetry")]
const DEFAULT_ENDPOINT: &str = "http://localhost:21890";
#[cfg(feature = "otlp-telemetry")]
const DEFAULT_SERVICE_NAME: &str = "company-os";
#[cfg(feature = "otlp-telemetry")]
const DEFAULT_INTERVAL_SECS: u64 = 15;
#[cfg(feature = "otlp-telemetry")]
const DEFAULT_LOOKBACK_SECS: i64 = 3600;
#[cfg(feature = "otlp-telemetry")]
const RUN_BATCH_LIMIT: i64 = 200;
const EVENT_PAGE_LIMIT: i64 = 2000;
pub const ERROR_MESSAGE_MAX_CHARS: usize = 256;
pub const FALLBACK_AGENT_NAME: &str = "company-os-worker";

/// Which GenAI operation a span represents. Mirrors the Agent / LLM / Tool
/// kinds that trace UIs derive from `gen_ai.operation.name`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SpanRole {
    Agent,
    Llm,
    Tool,
}

impl SpanRole {
    pub fn operation_name(self) -> &'static str {
        match self {
            SpanRole::Agent => "invoke_agent",
            SpanRole::Llm => "chat",
            SpanRole::Tool => "execute_tool",
        }
    }
}

/// Scalar attribute value. Kept independent of the OpenTelemetry crate so the
/// planner compiles and tests without the feature.
#[derive(Debug, Clone, PartialEq)]
pub enum AttrValue {
    Str(String),
    Int(i64),
    Float(f64),
    Bool(bool),
}

/// One span to emit. Ids are already final.
#[derive(Debug, Clone)]
pub struct SpanPlan {
    pub name: String,
    pub role: SpanRole,
    pub trace_id: [u8; 16],
    pub span_id: [u8; 8],
    pub parent_span_id: Option<[u8; 8]>,
    pub start: DateTime<Utc>,
    pub end: DateTime<Utc>,
    /// `Some(description)` marks the span as errored.
    pub error: Option<String>,
    pub attributes: Vec<(&'static str, AttrValue)>,
}

impl SpanPlan {
    pub fn attr(&self, key: &str) -> Option<&AttrValue> {
        self.attributes
            .iter()
            .find(|(k, _)| *k == key)
            .map(|(_, v)| v)
    }
}

/// The slice of `agent_runs` (joined to `company_agents.name`) the planner needs.
#[derive(Debug, Clone, sqlx::FromRow)]
pub struct ProjectedRun {
    pub id: Uuid,
    pub company_id: Uuid,
    pub task_id: Option<Uuid>,
    pub company_agent_id: Option<Uuid>,
    pub agent_name: Option<String>,
    pub status: String,
    pub started_at: DateTime<Utc>,
    pub finished_at: Option<DateTime<Utc>>,
    pub projection_updated_at: DateTime<Utc>,
    pub external_system: String,
    pub quality_verdict: Option<String>,
    pub quality_score: Option<f64>,
    pub quality_eval_run_id: Option<Uuid>,
    pub quality_scorer_version: Option<String>,
    pub quality_evaluated_at: Option<DateTime<Utc>>,
    pub quality_expires_at: Option<DateTime<Utc>>,
}

/// Stable keyset cursor for runs sharing the same projection timestamp.
#[derive(Debug, Clone)]
pub struct RunProjectionCursor {
    pub updated_at: DateTime<Utc>,
    pub after_run_id: Option<Uuid>,
}

impl RunProjectionCursor {
    pub fn from_timestamp(updated_at: DateTime<Utc>) -> Self {
        Self {
            updated_at,
            after_run_id: None,
        }
    }

    pub fn after_run(run: &ProjectedRun) -> Self {
        Self {
            updated_at: run.projection_updated_at,
            after_run_id: Some(run.id),
        }
    }
}

// ── Deterministic ids ──────────────────────────────────────────────────

/// FNV-1a 64-bit. Not cryptographic; only needs to be stable and spread
/// within one trace's handful of spans.
fn fnv1a64(bytes: &[u8]) -> u64 {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for byte in bytes {
        hash ^= u64::from(*byte);
        hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
    }
    hash
}

/// Trace id is the run id itself: one run, one trace, forever.
pub fn trace_id_for_run(run_id: Uuid) -> [u8; 16] {
    *run_id.as_bytes()
}

/// Span id derived from (run id, sequence). Sequence 0 is reserved for the
/// root span; ledger sequences start at 1. An all-zero span id is invalid in
/// OpenTelemetry, so it is remapped.
pub fn span_id_for(run_id: Uuid, seq: i64) -> [u8; 8] {
    let mut input = Vec::with_capacity(24);
    input.extend_from_slice(run_id.as_bytes());
    input.extend_from_slice(&seq.to_be_bytes());
    let mut id = fnv1a64(&input).to_be_bytes();
    if id == [0u8; 8] {
        id[7] = 1;
    }
    id
}

// ── Planner ────────────────────────────────────────────────────────────

fn push_str(attrs: &mut Vec<(&'static str, AttrValue)>, key: &'static str, value: Option<&str>) {
    if let Some(v) = value {
        let trimmed = v.trim();
        if !trimmed.is_empty() {
            attrs.push((key, AttrValue::Str(trimmed.to_string())));
        }
    }
}

fn push_int(attrs: &mut Vec<(&'static str, AttrValue)>, key: &'static str, value: Option<i64>) {
    if let Some(v) = value {
        attrs.push((key, AttrValue::Int(v)));
    }
}

fn payload_str<'a>(payload: &'a Value, key: &str) -> Option<&'a str> {
    payload.get(key).and_then(Value::as_str)
}

fn payload_i64(payload: &Value, key: &str) -> Option<i64> {
    payload.get(key).and_then(Value::as_i64)
}

fn payload_bool(payload: &Value, key: &str) -> Option<bool> {
    payload.get(key).and_then(Value::as_bool)
}

fn bounded_redacted(text: &str) -> String {
    let redacted = redact_text(text);
    let mut out: String = redacted.chars().take(ERROR_MESSAGE_MAX_CHARS).collect();
    if redacted.chars().count() > ERROR_MESSAGE_MAX_CHARS {
        out.push('…');
    }
    out
}

fn start_from_duration(end: DateTime<Utc>, duration_ms: Option<i32>) -> DateTime<Utc> {
    match duration_ms {
        Some(ms) if ms > 0 => end - ChronoDuration::milliseconds(i64::from(ms)),
        _ => end,
    }
}

struct PendingTool {
    seq: i64,
    start: DateTime<Utc>,
    tool_name: String,
    call_id: Option<String>,
}

fn tool_key(row: &RunExecutionEventRow) -> String {
    payload_str(&row.payload.0, "call_id")
        .map(str::to_string)
        .or_else(|| row.tool_name.clone())
        .unwrap_or_else(|| format!("seq:{}", row.event_seq))
}

fn display_model(row: &RunExecutionEventRow) -> &str {
    row.effective_model
        .as_deref()
        .or(row.model.as_deref())
        .or(row.requested_model.as_deref())
        .map(str::trim)
        .filter(|m| !m.is_empty())
        .unwrap_or("unknown-model")
}

/// Token usage: typed columns first, then the receipt's `usage` object, then
/// top-level payload keys (older terminal receipts).
fn usage_field(row: &RunExecutionEventRow, column: Option<i64>, key: &str) -> Option<i64> {
    column
        .or_else(|| {
            row.payload
                .0
                .get("usage")
                .and_then(|u| u.get(key))
                .and_then(Value::as_i64)
        })
        .or_else(|| payload_i64(&row.payload.0, key))
}

fn cost_field(row: &RunExecutionEventRow) -> Option<f64> {
    row.cost_usd
        .or_else(|| row.payload.0.get("cost_usd").and_then(Value::as_f64))
}

/// The desktop lane (`hsm.company_os.turn_receipt.v1`) serializes its turn
/// evidence as a JSON *string* under `payload.summary`:
/// `{"mcp_tools":[...],"mcp_tool_count":n,"usage":{"input_tokens","output_tokens"},"cost"}`.
/// The server never projected it into typed columns, so 75 of 400 desktop
/// turns with tool calls looked tool-less. Parse it once per row.
#[derive(Debug, Default, Clone, PartialEq)]
pub struct TurnSummaryEvidence {
    pub mcp_tools: Vec<String>,
    pub input_tokens: Option<i64>,
    pub output_tokens: Option<i64>,
}

pub fn parse_turn_summary(payload: &Value) -> TurnSummaryEvidence {
    // Newer desktop clients put the same evidence in the typed receipt
    // (`receipt.tool_calls`, `receipt.prompt_tokens`, ...); prefer that and
    // fall back to the legacy summary string.
    let receipt = payload.get("receipt");
    let typed_tools: Vec<String> = receipt
        .and_then(|r| r.get("tool_calls"))
        .and_then(Value::as_array)
        .map(|items| {
            items
                .iter()
                .filter_map(Value::as_str)
                .map(str::trim)
                .filter(|name| !name.is_empty() && name.len() <= 256)
                .map(str::to_string)
                .collect()
        })
        .unwrap_or_default();
    let typed_positive = |key: &str| {
        receipt
            .and_then(|r| r.get(key))
            .and_then(Value::as_i64)
            .filter(|v| *v > 0)
    };
    let typed = TurnSummaryEvidence {
        mcp_tools: typed_tools,
        input_tokens: typed_positive("prompt_tokens"),
        output_tokens: typed_positive("completion_tokens"),
    };
    if !typed.mcp_tools.is_empty() || typed.input_tokens.is_some() || typed.output_tokens.is_some()
    {
        return typed;
    }
    let Some(raw) = payload.get("summary").and_then(Value::as_str) else {
        return TurnSummaryEvidence::default();
    };
    let Ok(parsed) = serde_json::from_str::<Value>(raw) else {
        return TurnSummaryEvidence::default();
    };
    let mcp_tools = parsed
        .get("mcp_tools")
        .and_then(Value::as_array)
        .map(|items| {
            items
                .iter()
                .filter_map(Value::as_str)
                .map(str::trim)
                .filter(|name| !name.is_empty() && name.len() <= 256)
                .map(str::to_string)
                .collect()
        })
        .unwrap_or_default();
    let usage = parsed.get("usage");
    let positive = |key: &str| {
        usage
            .and_then(|u| u.get(key))
            .and_then(Value::as_i64)
            .filter(|v| *v > 0)
    };
    TurnSummaryEvidence {
        mcp_tools,
        input_tokens: positive("input_tokens"),
        output_tokens: positive("output_tokens"),
    }
}

/// Attributes shared by every LLM-call span, whatever ledger row it came from.
fn llm_attrs(row: &RunExecutionEventRow, agent_name: &str) -> Vec<(&'static str, AttrValue)> {
    let mut attrs = Vec::new();
    attrs.push((
        "gen_ai.operation.name",
        AttrValue::Str(SpanRole::Llm.operation_name().into()),
    ));
    push_str(
        &mut attrs,
        "gen_ai.request.model",
        row.requested_model.as_deref().or(row.model.as_deref()),
    );
    push_str(
        &mut attrs,
        "gen_ai.response.model",
        row.effective_model.as_deref().or(row.model.as_deref()),
    );
    push_str(
        &mut attrs,
        "gen_ai.provider.name",
        row.provider.as_deref().or(row.backend.as_deref()),
    );
    push_str(&mut attrs, "gen_ai.agent.name", Some(agent_name));
    push_int(
        &mut attrs,
        "gen_ai.usage.input_tokens",
        usage_field(row, row.prompt_tokens, "prompt_tokens"),
    );
    push_int(
        &mut attrs,
        "gen_ai.usage.output_tokens",
        usage_field(row, row.completion_tokens, "completion_tokens"),
    );
    push_int(
        &mut attrs,
        "hsm.usage.total_tokens",
        usage_field(row, row.total_tokens, "total_tokens"),
    );
    if let Some(cost) = cost_field(row) {
        attrs.push(("hsm.usage.cost_usd", AttrValue::Float(cost)));
    }
    push_str(&mut attrs, "hsm.model_source", row.model_source.as_deref());
    push_str(&mut attrs, "hsm.lane", row.lane.as_deref());
    push_str(&mut attrs, "hsm.backend", row.backend.as_deref());
    push_str(
        &mut attrs,
        "hsm.fallback_reason",
        row.fallback_reason.as_deref(),
    );
    push_str(&mut attrs, "hsm.error_code", row.error_code.as_deref());
    push_str(&mut attrs, "hsm.event_type", Some(row.event_type.as_str()));
    push_int(&mut attrs, "hsm.event_seq", Some(row.event_seq));
    attrs
}

/// Build the span tree for one finished run.
///
/// Root = the agent invocation. Children = one span per model call and one
/// per tool call. Two ledger shapes describe a model call:
///
/// - `model_call_completed` / `model_call_failed` (native worker): carry
///   `duration_ms`, so the span is `[ts - duration, ts]`.
/// - `runtime_turn_completed` / `runtime_turn_failed` (desktop / broker
///   lanes, `hsm.company_os.turn_receipt.v1`): no duration, so the span
///   runs from the previous ledger event (or run start) to `ts`.
///
/// Tool calls pair `tool_start` with `tool_complete` / `tool_error` by
/// `call_id`, falling back to tool name. The routing decision (`turn_plan`)
/// and the terminal receipt (`execution_complete` / `execution_error`) are
/// not spans; they annotate the root with the chosen lane/model and the
/// run-level usage, and run-level failures set the root's error status.
pub fn plan_run_spans(run: &ProjectedRun, events: &[RunExecutionEventRow]) -> Vec<SpanPlan> {
    let trace_id = trace_id_for_run(run.id);
    let root_span_id = span_id_for(run.id, 0);
    let mut children: Vec<SpanPlan> = Vec::new();
    // Keyed by `tool_key` (call_id, falling back to tool_name). Concurrent
    // tool_start events that share a key (no call_id on either) queue up
    // FIFO instead of overwriting one another, so the completion that
    // arrives first pairs with the start that arrived first rather than
    // silently clobbering an earlier start's timing.
    let mut pending_tools: HashMap<String, VecDeque<PendingTool>> = HashMap::new();
    let mut root_extra: Vec<(&'static str, AttrValue)> = Vec::new();
    let mut route_recorded = false;
    let mut terminal_recorded = false;
    let mut run_error_code: Option<String> = None;
    let last_turn = events.iter().rev().find(|event| {
        matches!(
            event.event_type.as_str(),
            "runtime_turn_failed" | "runtime_turn_completed" | "runtime_turn_cancelled"
        )
    });
    let mut refusals: i64 = 0;
    let mut last_event_ts: Option<DateTime<Utc>> = None;
    let mut prev_ts: Option<DateTime<Utc>> = None;

    let agent_name = run
        .agent_name
        .as_deref()
        .map(str::trim)
        .filter(|name| !name.is_empty())
        .unwrap_or(FALLBACK_AGENT_NAME)
        .to_string();

    for row in events {
        last_event_ts = Some(match last_event_ts {
            Some(prev) if prev > row.ts => prev,
            _ => row.ts,
        });
        let payload = &row.payload.0;
        match row.event_type.as_str() {
            "model_call_completed" | "model_call_failed" => {
                let failed = row.event_type == "model_call_failed";
                let error = failed.then(|| {
                    row.error_code
                        .clone()
                        .unwrap_or_else(|| "model_call_failed".to_string())
                });
                children.push(SpanPlan {
                    name: format!("chat {}", display_model(row)),
                    role: SpanRole::Llm,
                    trace_id,
                    span_id: span_id_for(run.id, row.event_seq),
                    parent_span_id: Some(root_span_id),
                    start: start_from_duration(row.ts, row.duration_ms),
                    end: row.ts,
                    error,
                    attributes: llm_attrs(row, &agent_name),
                });
            }
            "runtime_turn_completed" | "runtime_turn_failed" => {
                let failed = row.event_type == "runtime_turn_failed";
                let evidence = parse_turn_summary(payload);
                let mut attrs = llm_attrs(row, &agent_name);
                if failed {
                    if let Some((class, reason)) = payload_str(payload, "error")
                        .and_then(company_os_run_diagnostics::receipt_failure)
                    {
                        push_str(&mut attrs, "hsm.failure_class", Some(class));
                        push_str(&mut attrs, "hsm.reason_code", Some(reason));
                        if run.status == "error"
                            && last_turn.is_some_and(|turn| turn.event_seq == row.event_seq)
                        {
                            run_error_code = Some(reason.to_owned());
                        }
                    }
                }
                if attrs.iter().all(|(k, _)| *k != "gen_ai.usage.input_tokens") {
                    push_int(
                        &mut attrs,
                        "gen_ai.usage.input_tokens",
                        evidence.input_tokens,
                    );
                }
                if attrs
                    .iter()
                    .all(|(k, _)| *k != "gen_ai.usage.output_tokens")
                {
                    push_int(
                        &mut attrs,
                        "gen_ai.usage.output_tokens",
                        evidence.output_tokens,
                    );
                }
                push_int(
                    &mut attrs,
                    "hsm.turn_sequence",
                    payload_i64(payload, "turn_sequence"),
                );
                push_str(
                    &mut attrs,
                    "hsm.turn_outcome",
                    payload_str(payload, "outcome"),
                );
                push_int(
                    &mut attrs,
                    "hsm.turn_mcp_tool_count",
                    Some(evidence.mcp_tools.len() as i64),
                );
                let start = prev_ts.unwrap_or(run.started_at).min(row.ts);
                // The desktop lane records which MCP tools a turn used but not
                // when. Project each as an execute_tool span ending with the
                // turn so "chat with no tool" stays a truthful query.
                for (index, tool) in evidence.mcp_tools.iter().enumerate() {
                    let mut tool_attrs = Vec::new();
                    tool_attrs.push((
                        "gen_ai.operation.name",
                        AttrValue::Str(SpanRole::Tool.operation_name().into()),
                    ));
                    push_str(&mut tool_attrs, "gen_ai.tool.name", Some(tool.as_str()));
                    push_str(
                        &mut tool_attrs,
                        "gen_ai.agent.name",
                        Some(agent_name.as_str()),
                    );
                    tool_attrs.push(("hsm.tool.success", AttrValue::Bool(!failed)));
                    tool_attrs.push((
                        "hsm.tool.timing",
                        AttrValue::Str("turn_end_unknown_start".into()),
                    ));
                    push_int(&mut tool_attrs, "hsm.event_seq", Some(row.event_seq));
                    let seq = row
                        .event_seq
                        .saturating_mul(1_000)
                        .saturating_add(index as i64 + 1);
                    children.push(SpanPlan {
                        name: format!("execute_tool {tool}"),
                        role: SpanRole::Tool,
                        trace_id,
                        span_id: span_id_for(run.id, seq),
                        parent_span_id: Some(root_span_id),
                        start: row.ts,
                        end: row.ts,
                        error: None,
                        attributes: tool_attrs,
                    });
                }
                let error = failed.then(|| {
                    payload_str(payload, "error")
                        .map(str::trim)
                        .filter(|e| !e.is_empty())
                        .map(bounded_redacted)
                        .or_else(|| row.error_code.clone())
                        .unwrap_or_else(|| "runtime_turn_failed".to_string())
                });
                children.push(SpanPlan {
                    name: format!("chat {}", display_model(row)),
                    role: SpanRole::Llm,
                    trace_id,
                    span_id: span_id_for(run.id, row.event_seq),
                    parent_span_id: Some(root_span_id),
                    start,
                    end: row.ts,
                    error,
                    attributes: attrs,
                });
            }
            "tool_start" => {
                let tool_name = row
                    .tool_name
                    .clone()
                    .or_else(|| payload_str(payload, "tool_name").map(str::to_string))
                    .unwrap_or_else(|| "unknown-tool".to_string());
                pending_tools
                    .entry(tool_key(row))
                    .or_default()
                    .push_back(PendingTool {
                        seq: row.event_seq,
                        start: row.ts,
                        tool_name,
                        call_id: payload_str(payload, "call_id").map(str::to_string),
                    });
            }
            "tool_complete" | "tool_error" => {
                let key = tool_key(row);
                let pending = pending_tools.get_mut(&key).and_then(VecDeque::pop_front);
                if pending_tools.get(&key).is_some_and(VecDeque::is_empty) {
                    pending_tools.remove(&key);
                }
                let tool_name = row
                    .tool_name
                    .clone()
                    .or_else(|| payload_str(payload, "tool_name").map(str::to_string))
                    .or_else(|| pending.as_ref().map(|p| p.tool_name.clone()))
                    .unwrap_or_else(|| "unknown-tool".to_string());
                let (seq, start) = match pending.as_ref() {
                    Some(p) => (p.seq, p.start),
                    None => (row.event_seq, start_from_duration(row.ts, row.duration_ms)),
                };
                let success =
                    payload_bool(payload, "success").unwrap_or(row.event_type == "tool_complete");
                let failed = row.event_type == "tool_error" || !success;
                let mut attrs = Vec::new();
                attrs.push((
                    "gen_ai.operation.name",
                    AttrValue::Str(SpanRole::Tool.operation_name().into()),
                ));
                push_str(&mut attrs, "gen_ai.tool.name", Some(tool_name.as_str()));
                push_str(
                    &mut attrs,
                    "gen_ai.tool.call.id",
                    payload_str(payload, "call_id")
                        .or(pending.as_ref().and_then(|p| p.call_id.as_deref())),
                );
                push_str(&mut attrs, "gen_ai.agent.name", Some(agent_name.as_str()));
                attrs.push(("hsm.tool.success", AttrValue::Bool(!failed)));
                push_int(
                    &mut attrs,
                    "hsm.tool.output_len",
                    payload_i64(payload, "output_len"),
                );
                push_str(&mut attrs, "hsm.error_code", row.error_code.as_deref());
                push_int(&mut attrs, "hsm.event_seq", Some(seq));
                let error = failed.then(|| {
                    payload_str(payload, "message")
                        .map(bounded_redacted)
                        .or_else(|| row.error_code.clone())
                        .unwrap_or_else(|| "tool_error".to_string())
                });
                children.push(SpanPlan {
                    name: format!("execute_tool {tool_name}"),
                    role: SpanRole::Tool,
                    trace_id,
                    span_id: span_id_for(run.id, seq),
                    parent_span_id: Some(root_span_id),
                    start,
                    end: row.ts,
                    error,
                    attributes: attrs,
                });
            }
            "turn_plan" => {
                if !route_recorded {
                    route_recorded = true;
                    let plan = payload.get("plan").cloned().unwrap_or(Value::Null);
                    push_str(&mut root_extra, "hsm.route.lane", row.lane.as_deref());
                    push_str(&mut root_extra, "hsm.route.backend", row.backend.as_deref());
                    push_str(&mut root_extra, "hsm.route.model", row.model.as_deref());
                    push_str(
                        &mut root_extra,
                        "hsm.route.provider",
                        payload_str(&plan, "provider"),
                    );
                    push_str(
                        &mut root_extra,
                        "hsm.route.reason",
                        payload_str(&plan, "reason"),
                    );
                    push_str(
                        &mut root_extra,
                        "hsm.route.work_mode",
                        payload_str(&plan, "work_mode"),
                    );
                }
            }
            "execution_complete" | "execution_error" | "run_failed" | "run_error" | "succeeded" => {
                if !terminal_recorded
                    && (row.model.is_some()
                        || row.effective_model.is_some()
                        || row.requested_model.is_some())
                {
                    terminal_recorded = true;
                    push_str(
                        &mut root_extra,
                        "gen_ai.request.model",
                        row.requested_model.as_deref().or(row.model.as_deref()),
                    );
                    push_str(
                        &mut root_extra,
                        "gen_ai.response.model",
                        row.effective_model.as_deref().or(row.model.as_deref()),
                    );
                    push_str(
                        &mut root_extra,
                        "gen_ai.provider.name",
                        row.provider.as_deref().or(row.backend.as_deref()),
                    );
                    push_int(
                        &mut root_extra,
                        "gen_ai.usage.input_tokens",
                        usage_field(row, row.prompt_tokens, "prompt_tokens"),
                    );
                    push_int(
                        &mut root_extra,
                        "gen_ai.usage.output_tokens",
                        usage_field(row, row.completion_tokens, "completion_tokens"),
                    );
                    push_int(
                        &mut root_extra,
                        "hsm.usage.total_tokens",
                        usage_field(row, row.total_tokens, "total_tokens"),
                    );
                    if let Some(cost) = cost_field(row) {
                        root_extra.push(("hsm.usage.cost_usd", AttrValue::Float(cost)));
                    }
                    push_str(
                        &mut root_extra,
                        "hsm.model_source",
                        row.model_source.as_deref(),
                    );
                    push_str(&mut root_extra, "hsm.backend", row.backend.as_deref());
                    push_str(&mut root_extra, "hsm.lane", row.lane.as_deref());
                    push_str(
                        &mut root_extra,
                        "hsm.fallback_reason",
                        row.fallback_reason.as_deref(),
                    );
                }
                if matches!(
                    row.event_type.as_str(),
                    "execution_error" | "run_failed" | "run_error"
                ) {
                    run_error_code = row
                        .error_code
                        .clone()
                        .or(run_error_code)
                        .or_else(|| Some(row.event_type.clone()));
                } else if let Some(code) = row.error_code.as_deref() {
                    // A terminal receipt can carry an error code even when
                    // the event type is the "complete" shape.
                    run_error_code.get_or_insert_with(|| code.to_string());
                }
            }
            "dispatch_refused" => {
                refusals += 1;
            }
            _ => {}
        }
        prev_ts = Some(row.ts);
    }

    let root_end = run
        .finished_at
        .or(last_event_ts)
        .unwrap_or(run.started_at)
        .max(run.started_at);

    // A tool that started and never reported back is still a span: it ends
    // with the run and carries an explicit error, which is exactly the case
    // an operator wants to see.
    let mut orphaned: Vec<PendingTool> = pending_tools.into_values().flatten().collect();
    orphaned.sort_by_key(|p| p.seq);
    for pending in orphaned {
        let mut attrs = Vec::new();
        attrs.push((
            "gen_ai.operation.name",
            AttrValue::Str(SpanRole::Tool.operation_name().into()),
        ));
        push_str(
            &mut attrs,
            "gen_ai.tool.name",
            Some(pending.tool_name.as_str()),
        );
        push_str(
            &mut attrs,
            "gen_ai.tool.call.id",
            pending.call_id.as_deref(),
        );
        push_str(&mut attrs, "gen_ai.agent.name", Some(agent_name.as_str()));
        attrs.push(("hsm.tool.success", AttrValue::Bool(false)));
        push_int(&mut attrs, "hsm.event_seq", Some(pending.seq));
        children.push(SpanPlan {
            name: format!("execute_tool {}", pending.tool_name),
            role: SpanRole::Tool,
            trace_id,
            span_id: span_id_for(run.id, pending.seq),
            parent_span_id: Some(root_span_id),
            start: pending.start,
            end: root_end.max(pending.start),
            error: Some("tool_start without tool_complete".to_string()),
            attributes: attrs,
        });
    }

    let mut root_attrs = Vec::new();
    root_attrs.push((
        "gen_ai.operation.name",
        AttrValue::Str(SpanRole::Agent.operation_name().into()),
    ));
    root_attrs.push(("gen_ai.agent.name", AttrValue::Str(agent_name.clone())));
    push_str(
        &mut root_attrs,
        "gen_ai.agent.id",
        run.company_agent_id.map(|id| id.to_string()).as_deref(),
    );
    push_str(
        &mut root_attrs,
        "gen_ai.conversation.id",
        run.task_id.map(|id| id.to_string()).as_deref(),
    );
    root_attrs.push(("hsm.company_id", AttrValue::Str(run.company_id.to_string())));
    root_attrs.push(("hsm.run_id", AttrValue::Str(run.id.to_string())));
    push_str(
        &mut root_attrs,
        "hsm.task_id",
        run.task_id.map(|id| id.to_string()).as_deref(),
    );
    root_attrs.push(("hsm.run_status", AttrValue::Str(run.status.clone())));
    root_attrs.push((
        "hsm.external_system",
        AttrValue::Str(run.external_system.clone()),
    ));
    push_str(
        &mut root_attrs,
        "eval.verdict",
        run.quality_verdict.as_deref(),
    );
    if let Some(score) = run.quality_score {
        root_attrs.push(("eval.score", AttrValue::Float(score)));
    }
    push_str(
        &mut root_attrs,
        "eval.run.id",
        run.quality_eval_run_id.map(|id| id.to_string()).as_deref(),
    );
    push_str(
        &mut root_attrs,
        "eval.scorer.version",
        run.quality_scorer_version.as_deref(),
    );
    push_str(
        &mut root_attrs,
        "eval.evaluated_at",
        run.quality_evaluated_at
            .map(|value| value.to_rfc3339())
            .as_deref(),
    );
    push_str(
        &mut root_attrs,
        "eval.expires_at",
        run.quality_expires_at
            .map(|value| value.to_rfc3339())
            .as_deref(),
    );
    root_attrs.push((
        "hsm.child_span_count",
        AttrValue::Int(children.len() as i64),
    ));
    root_attrs.push(("hsm.event_count", AttrValue::Int(events.len() as i64)));
    if refusals > 0 {
        root_attrs.push(("hsm.dispatch_refusals", AttrValue::Int(refusals)));
    }
    push_str(&mut root_attrs, "hsm.error_code", run_error_code.as_deref());
    root_attrs.extend(root_extra);

    let root_error = match run.status.as_str() {
        "error" => Some(
            run_error_code
                .clone()
                .unwrap_or_else(|| "run_error".to_string()),
        ),
        "cancelled" => Some("cancelled".to_string()),
        _ => None,
    };

    let root = SpanPlan {
        name: format!("invoke_agent {agent_name}"),
        role: SpanRole::Agent,
        trace_id,
        span_id: root_span_id,
        parent_span_id: None,
        start: run.started_at,
        end: root_end,
        error: root_error,
        attributes: root_attrs,
    };

    children.sort_by(|a, b| a.start.cmp(&b.start).then(a.span_id.cmp(&b.span_id)));
    let mut plans = Vec::with_capacity(children.len() + 1);
    plans.push(root);
    plans.extend(children);
    plans
}

// ── Ledger readers ─────────────────────────────────────────────────────

/// Finished runs whose run or latest quality verdict changed after `since`.
///
/// Quality verdicts normally arrive after the run finishes. Including their
/// `recorded_at` time makes the deterministic root span re-project with the
/// new `eval.*` attributes instead of leaving the first export stale.
pub async fn list_finished_runs_since(
    pool: &PgPool,
    cursor: &RunProjectionCursor,
    limit: i64,
) -> Result<Vec<ProjectedRun>, sqlx::Error> {
    sqlx::query_as::<_, ProjectedRun>(
        r#"SELECT r.id, r.company_id, r.task_id, r.company_agent_id,
                  a.name AS agent_name, r.status, r.started_at, r.finished_at,
                  GREATEST(r.finished_at, COALESCE(verdict.recorded_at, r.finished_at))
                      AS projection_updated_at,
                  r.external_system,
                  verdict.verdict_state AS quality_verdict,
                  verdict.mean_score AS quality_score,
                  verdict.eval_run_id AS quality_eval_run_id,
                  verdict.scorer_version AS quality_scorer_version,
                  verdict.evaluated_at AS quality_evaluated_at,
                  verdict.expires_at AS quality_expires_at
           FROM agent_runs r
           LEFT JOIN company_agents a ON a.id = r.company_agent_id
           LEFT JOIN LATERAL (
               SELECT quality.verdict_state, quality.eval_run_id,
                      quality.scorer_version, quality.evaluated_at,
                      quality.expires_at, quality.recorded_at,
                      eval.mean_score::float8 AS mean_score
                 FROM company_run_quality_verdicts quality
                 JOIN company_eval_runs eval
                   ON eval.company_id = quality.company_id
                  AND eval.id = quality.eval_run_id
                WHERE quality.company_id = r.company_id
                  AND quality.run_id = r.id
                ORDER BY quality.recorded_at DESC, quality.id DESC
                LIMIT 1
           ) verdict ON TRUE
           WHERE r.finished_at IS NOT NULL
             AND (
                 GREATEST(r.finished_at, COALESCE(verdict.recorded_at, r.finished_at)) > $1
                 OR (
                     $2::uuid IS NOT NULL
                     AND GREATEST(r.finished_at, COALESCE(verdict.recorded_at, r.finished_at)) = $1
                     AND r.id > $2
                 )
             )
           ORDER BY projection_updated_at ASC, r.id ASC
           LIMIT $3"#,
    )
    .bind(cursor.updated_at)
    .bind(cursor.after_run_id)
    .bind(limit.clamp(1, 1000))
    .fetch_all(pool)
    .await
}

/// Every ledger event for one run, in sequence order.
pub async fn list_all_run_events(
    pool: &PgPool,
    run_id: Uuid,
) -> Result<Vec<RunExecutionEventRow>, sqlx::Error> {
    let mut all = Vec::new();
    let mut after_seq: i64 = 0;
    loop {
        let page =
            run_execution_events::list_after_seq(pool, run_id, after_seq, EVENT_PAGE_LIMIT).await?;
        let len = page.len();
        if let Some(last) = page.last() {
            after_seq = last.event_seq;
        }
        all.extend(page);
        if (len as i64) < EVENT_PAGE_LIMIT {
            break;
        }
    }
    Ok(all)
}

#[cfg(feature = "otlp-telemetry")]
pub mod sentry;
#[cfg(feature = "otlp-telemetry")]
mod sentry_poll;

fn env_flag_enabled(key: &str) -> bool {
    std::env::var(key).map(|v| v.trim() == "1").unwrap_or(false)
}

/// Independent opt-ins for OpenSearch and company-scoped Sentry export.
///
/// Returns `None` when disabled, or when the binary was built without the
/// `otlp-telemetry` feature (logged loudly so a misconfigured deployment does
/// not look like "no runs happened").
pub fn start_ledger_projection(pool: PgPool) -> Option<tokio::task::JoinHandle<()>> {
    let otlp = env_flag_enabled(ENV_ENABLED);
    let sentry = env_flag_enabled("HSM_SENTRY_AGENT_TRACING");
    if !otlp && !sentry {
        return None;
    }
    #[cfg(not(feature = "otlp-telemetry"))]
    {
        let _ = pool;
        tracing::warn!(
            "ledger tracing requested but this binary was built without the `otlp-telemetry` feature; \
             ledger span projection is NOT running"
        );
        None
    }
    #[cfg(feature = "otlp-telemetry")]
    {
        let sink = if sentry {
            match sentry::SentryExporter::from_env() {
                Ok(sink) => Some(sink),
                Err(error) => {
                    tracing::error!(%error, "Sentry agent tracing configuration rejected");
                    None
                }
            }
        } else {
            None
        };
        match (otlp, sink) {
            (false, None) => None,
            (true, None) => Some(tokio::spawn(export::run_projection_loop(pool))),
            (false, Some(sink)) => Some(tokio::spawn(sentry_poll::run(pool, sink))),
            (true, Some(sink)) => Some(tokio::spawn(async move {
                tokio::join!(
                    export::run_projection_loop(pool.clone()),
                    sentry_poll::run(pool, sink)
                );
            })),
        }
    }
}

#[cfg(feature = "otlp-telemetry")]
pub mod export {
    use super::*;
    use opentelemetry::trace::{
        Span as _, SpanId, SpanKind, Status, TraceContextExt, TraceId, Tracer as _,
        TracerProvider as _,
    };
    use opentelemetry::{Context, KeyValue};
    use opentelemetry_otlp::WithExportConfig;
    use opentelemetry_sdk::trace::SdkTracerProvider;
    use opentelemetry_sdk::Resource;
    use std::time::SystemTime;

    /// Owns a tracer provider dedicated to ledger projection. Independent of
    /// the process log subscriber, so it never fights `tracing_subscriber`
    /// for the global default.
    pub struct LedgerSpanExporter {
        provider: SdkTracerProvider,
        tracer: opentelemetry_sdk::trace::Tracer,
    }

    impl LedgerSpanExporter {
        pub fn from_env() -> anyhow::Result<Self> {
            let endpoint =
                std::env::var(ENV_ENDPOINT).unwrap_or_else(|_| DEFAULT_ENDPOINT.to_string());
            let service_name = std::env::var(ENV_SERVICE_NAME)
                .unwrap_or_else(|_| DEFAULT_SERVICE_NAME.to_string());
            Self::new(&endpoint, &service_name)
        }

        pub fn new(endpoint: &str, service_name: &str) -> anyhow::Result<Self> {
            let exporter = opentelemetry_otlp::SpanExporter::builder()
                .with_tonic()
                .with_endpoint(endpoint)
                .build()?;
            let provider = SdkTracerProvider::builder()
                .with_resource(
                    Resource::builder()
                        .with_service_name(service_name.to_string())
                        .with_attributes([KeyValue::new("hsm.projection", "ledger")])
                        .build(),
                )
                .with_batch_exporter(exporter)
                .build();
            let tracer = provider.tracer("company-os.ledger-projection");
            tracing::info!(
                endpoint,
                service_name,
                "ledger span projection exporter ready"
            );
            Ok(Self { provider, tracer })
        }

        /// Emit one run's span tree. Parents are emitted before children so
        /// the child can inherit the parent's span context.
        pub fn export(&self, plans: &[SpanPlan]) {
            let mut contexts: HashMap<[u8; 8], Context> = HashMap::new();
            for plan in plans {
                let parent_cx = plan
                    .parent_span_id
                    .and_then(|id| contexts.get(&id).cloned())
                    .unwrap_or_else(Context::new);
                let attributes: Vec<KeyValue> = plan
                    .attributes
                    .iter()
                    .map(|(key, value)| match value {
                        AttrValue::Str(s) => KeyValue::new(*key, s.clone()),
                        AttrValue::Int(i) => KeyValue::new(*key, *i),
                        AttrValue::Float(f) => KeyValue::new(*key, *f),
                        AttrValue::Bool(b) => KeyValue::new(*key, *b),
                    })
                    .collect();
                let status = match &plan.error {
                    Some(description) => Status::error(description.clone()),
                    None => Status::Ok,
                };
                let mut span = self
                    .tracer
                    .span_builder(plan.name.clone())
                    .with_kind(match plan.role {
                        SpanRole::Agent => SpanKind::Server,
                        SpanRole::Llm => SpanKind::Client,
                        SpanRole::Tool => SpanKind::Internal,
                    })
                    .with_trace_id(TraceId::from_bytes(plan.trace_id))
                    .with_span_id(SpanId::from_bytes(plan.span_id))
                    .with_start_time(SystemTime::from(plan.start))
                    .with_attributes(attributes)
                    .with_status(status)
                    .start_with_context(&self.tracer, &parent_cx);
                span.end_with_timestamp(SystemTime::from(plan.end));
                contexts.insert(plan.span_id, parent_cx.with_span(span));
            }
        }

        pub fn flush(&self) -> anyhow::Result<()> {
            self.provider
                .force_flush()
                .map_err(|error| anyhow::anyhow!("ledger span projection flush failed: {error}"))
        }
    }

    impl Drop for LedgerSpanExporter {
        fn drop(&mut self) {
            let _ = self.provider.shutdown();
        }
    }

    fn env_u64(key: &str, default: u64) -> u64 {
        std::env::var(key)
            .ok()
            .and_then(|v| v.trim().parse::<u64>().ok())
            .filter(|v| *v > 0)
            .unwrap_or(default)
    }

    /// Poll the ledger for newly finished runs and export each as one trace.
    /// The watermark is in-memory: a restart re-projects the lookback window,
    /// which is safe because ids are deterministic.
    pub async fn run_projection_loop(pool: PgPool) {
        let exporter = match LedgerSpanExporter::from_env() {
            Ok(exporter) => exporter,
            Err(error) => {
                tracing::error!(%error, "ledger span projection disabled: exporter build failed");
                return;
            }
        };
        let interval =
            std::time::Duration::from_secs(env_u64(ENV_INTERVAL_SECS, DEFAULT_INTERVAL_SECS));
        let lookback = env_u64(ENV_LOOKBACK_SECS, DEFAULT_LOOKBACK_SECS as u64) as i64;
        let mut cursor =
            RunProjectionCursor::from_timestamp(Utc::now() - ChronoDuration::seconds(lookback));
        tracing::info!(
            interval_secs = interval.as_secs(),
            lookback_secs = lookback,
            "ledger span projection loop started"
        );
        loop {
            match project_once(&pool, &exporter, cursor.clone()).await {
                Ok((count, next)) => {
                    if count > 0 {
                        tracing::info!(runs = count, "ledger span projection exported runs");
                    }
                    cursor = next;
                }
                Err(error) => {
                    tracing::warn!(%error, "ledger span projection poll failed; will retry");
                }
            }
            tokio::time::sleep(interval).await;
        }
    }

    /// One page. Returns the number exported and the last timestamp/id cursor.
    pub async fn project_once(
        pool: &PgPool,
        exporter: &LedgerSpanExporter,
        cursor: RunProjectionCursor,
    ) -> anyhow::Result<(usize, RunProjectionCursor)> {
        let runs = list_finished_runs_since(pool, &cursor, RUN_BATCH_LIMIT).await?;
        let mut exported = 0usize;
        for run in &runs {
            let events = list_all_run_events(pool, run.id).await?;
            let plans = plan_run_spans(run, &events);
            exporter.export(&plans);
            exported += 1;
        }
        if exported > 0 {
            exporter.flush()?;
        }
        let cursor = runs
            .last()
            .map(RunProjectionCursor::after_run)
            .unwrap_or(cursor);
        Ok((exported, cursor))
    }
}
