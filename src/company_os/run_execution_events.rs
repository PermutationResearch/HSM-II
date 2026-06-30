//! Monotonic per-`run_id` execution trace for agent-chat / harness (TurnPlan v1 grammar).

use axum::{
    extract::{Path, Query, State},
    http::StatusCode,
    Json, Router,
};
use serde::{Deserialize, Serialize};
use serde_json::{json, Map, Value};
use sqlx::types::Json as SqlxJson;
use sqlx::{PgPool, Postgres, Transaction};
use uuid::Uuid;

use crate::console::ConsoleState;

use super::no_db;

pub const COMPANY_ACTION_EVENT_SCHEMA_V1: &str = "hsm.company_os.action_event.v1";

#[derive(Debug, Deserialize)]
pub struct RunEventsQuery {
    #[serde(default)]
    pub after_seq: Option<i64>,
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
    pub tool_name: Option<String>,
    pub duration_ms: Option<i32>,
    pub error_code: Option<String>,
    pub fallback_reason: Option<String>,
    pub payload: SqlxJson<Value>,
}

pub async fn next_run_seq_tx(
    tx: &mut Transaction<'_, Postgres>,
    run_id: Uuid,
) -> Result<i64, sqlx::Error> {
    let max: Option<i64> =
        sqlx::query_scalar("SELECT MAX(event_seq) FROM run_execution_events WHERE run_id = $1")
            .bind(run_id)
            .fetch_one(&mut **tx)
            .await?;
    Ok(max.unwrap_or(0) + 1)
}

pub async fn append(
    pool: &PgPool,
    run_id: Uuid,
    company_id: Uuid,
    task_id: Option<Uuid>,
    body: &AppendRunEventBody,
) -> Result<RunExecutionEventRow, sqlx::Error> {
    let mut tx = pool.begin().await?;
    let seq = next_run_seq_tx(&mut tx, run_id).await?;
    let payload =
        normalize_payload_for_raw_output_contract(body.tool_name.as_deref(), body.payload.clone());
    let row = sqlx::query_as::<_, RunExecutionEventRow>(
        r#"INSERT INTO run_execution_events (
               run_id, company_id, task_id, event_seq, event_type, phase,
               lane, backend, model, tool_name, duration_ms, error_code, fallback_reason, payload
           ) VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, $13, $14)
           RETURNING id, run_id, event_seq, event_type, phase, ts, lane, backend, model,
                     tool_name, duration_ms, error_code, fallback_reason, payload"#,
    )
    .bind(run_id)
    .bind(company_id)
    .bind(task_id)
    .bind(seq)
    .bind(&body.event_type)
    .bind(body.phase.as_deref())
    .bind(body.lane.as_deref())
    .bind(body.backend.as_deref())
    .bind(body.model.as_deref())
    .bind(body.tool_name.as_deref())
    .bind(body.duration_ms)
    .bind(body.error_code.as_deref())
    .bind(body.fallback_reason.as_deref())
    .bind(SqlxJson(payload))
    .fetch_one(&mut *tx)
    .await?;
    tx.commit().await?;
    if let Some(event_kind) = reputation_event_kind(&body.event_type) {
        crate::company_os::reputation::record_reputation_event(
            Some(pool),
            Some(company_id),
            task_id,
            Some(run_id),
            body.lane.as_deref().or(body.backend.as_deref()),
            "run",
            &run_id.to_string(),
            event_kind,
            None,
            json!({
                "surface": "run_execution_events",
                "event_type": body.event_type,
                "phase": body.phase,
                "tool_name": body.tool_name,
                "error_code": body.error_code,
                "fallback_reason": body.fallback_reason,
            }),
        )
        .await;
    }
    Ok(row)
}

fn reputation_event_kind(event_type: &str) -> Option<&'static str> {
    let event = event_type.to_ascii_lowercase();
    if event.contains("rollback") {
        Some("rollback")
    } else if event.contains("correction") || event.contains("self_correct") {
        Some("correction")
    } else if event.contains("reject") || event.contains("denied") {
        Some("rejection")
    } else if event.contains("approval") || event.contains("approved") {
        Some("approval")
    } else if event.contains("success") || event.contains("succeeded") {
        Some("success")
    } else if event.contains("failure") || event.contains("failed") || event.contains("error") {
        Some("failure")
    } else {
        None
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
    sqlx::query_as::<_, RunExecutionEventRow>(
        r#"SELECT id, run_id, event_seq, event_type, phase, ts, lane, backend, model,
                  tool_name, duration_ms, error_code, fallback_reason, payload
           FROM run_execution_events
           WHERE run_id = $1 AND event_seq > $2
           ORDER BY event_seq ASC
           LIMIT $3"#,
    )
    .bind(run_id)
    .bind(after_seq)
    .bind(limit)
    .fetch_all(pool)
    .await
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
        "tool_name": row.tool_name,
        "duration_ms": row.duration_ms,
        "error_code": row.error_code,
        "fallback_reason": row.fallback_reason,
        "payload": row.payload.0,
    })
}

pub fn router() -> Router<ConsoleState> {
    Router::new().route(
        "/api/company/companies/:company_id/agent-runs/:run_id/execution-events",
        axum::routing::get(list_run_events).post(append_run_event),
    )
}

async fn append_run_event(
    State(st): State<ConsoleState>,
    Path((company_id, run_id)): Path<(Uuid, Uuid)>,
    Json(body): Json<AppendRunEventBody>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let Some(ref pool) = st.company_db else {
        return Err(no_db());
    };
    let task_id: Option<Uuid> =
        sqlx::query_scalar("SELECT task_id FROM agent_runs WHERE id = $1 AND company_id = $2")
            .bind(run_id)
            .bind(company_id)
            .fetch_optional(pool)
            .await
            .map_err(internal)?;
    if task_id.is_none() {
        return Err((
            StatusCode::NOT_FOUND,
            Json(json!({ "error": "run not found" })),
        ));
    }
    let row = append(pool, run_id, company_id, task_id, &body)
        .await
        .map_err(internal)?;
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
    let exists: bool = sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM agent_runs WHERE id = $1 AND company_id = $2)",
    )
    .bind(run_id)
    .bind(company_id)
    .fetch_one(pool)
    .await
    .map_err(internal)?;
    if !exists {
        return Err((
            StatusCode::NOT_FOUND,
            Json(json!({ "error": "run not found" })),
        ));
    }
    let after = q.after_seq.unwrap_or(0);
    let rows = list_after_seq(pool, run_id, after, q.limit)
        .await
        .map_err(internal)?;
    let events: Vec<Value> = rows.iter().map(row_to_json).collect();
    let last_seq = rows.last().map(|r| r.event_seq);
    Ok(Json(json!({
        "run_id": run_id,
        "events": events,
        "last_seq": last_seq,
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
    use super::*;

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
            tool_name: Some("company_retrieval_program_run".to_string()),
            duration_ms: Some(12),
            error_code: None,
            fallback_reason: None,
            payload: SqlxJson(json!({"ok": true})),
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
}
