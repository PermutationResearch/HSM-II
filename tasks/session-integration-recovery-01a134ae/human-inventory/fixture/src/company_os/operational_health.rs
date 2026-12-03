//! Company-scoped, evidence-backed operational health projection for Console and Zeron.

use axum::{
    extract::{Path, Query, State},
    http::{HeaderMap, StatusCode},
    routing::get,
    Json, Router,
};
use chrono::{Duration, Utc};
use serde::Deserialize;
use serde_json::{json, Value};
use sqlx::Row;
use uuid::Uuid;

use crate::console::ConsoleState;

#[derive(Deserialize)]
struct WindowQuery {
    window: Option<String>,
}

pub(crate) fn router() -> Router<ConsoleState> {
    Router::new().route(
        "/api/company/companies/:company_id/operational-health",
        get(get_operational_health),
    )
}

fn window(input: Option<&str>) -> Result<(&'static str, Duration), (StatusCode, Json<Value>)> {
    match input.unwrap_or("24h") {
        "24h" => Ok(("24h", Duration::hours(24))),
        "7d" => Ok(("7d", Duration::days(7))),
        "30d" => Ok(("30d", Duration::days(30))),
        _ => Err((
            StatusCode::BAD_REQUEST,
            Json(json!({"error": "window must be 24h, 7d, or 30d"})),
        )),
    }
}

async fn get_operational_health(
    State(state): State<ConsoleState>,
    Path(company_id): Path<Uuid>,
    Query(query): Query<WindowQuery>,
    headers: HeaderMap,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let pool = state.company_db.as_ref().ok_or_else(super::no_db)?;
    let (window_label, span) = window(query.window.as_deref())?;
    let observed_at = Utc::now();
    let since = observed_at - span;
    let mut tx = company_os_core::database::begin_tenant_transaction(pool, company_id)
        .await
        .map_err(|error| super::db_err("operational health begin", error))?;
    super::http_ops::require_company_member_read_principal_tx(&mut tx, company_id, &headers)
        .await?;

    // Code Mode has a durable dispatch receipt for both discovery and tool
    // execution. Other lanes are excluded until their coverage is proven.
    let (searches, tool_calls): (i64, i64) = sqlx::query_as(
        r#"SELECT
             count(*) FILTER (WHERE payload->>'outcome'='tool_search'
                 AND payload->>'tool'='tool_search' AND payload->>'dispatch_success'='true'),
             count(*) FILTER (WHERE payload->>'outcome'='executed'
                 AND payload->>'tool'<>'tool_search'
                 AND payload ? 'dispatch_success')
           FROM governance_events
           WHERE company_id=$1 AND action='code_mode_dispatch' AND created_at >= $2"#,
    )
    .bind(company_id)
    .bind(since)
    .fetch_one(&mut *tx)
    .await
    .map_err(|error| super::db_err("operational tool search summary", error))?;

    let refresh_rows = sqlx::query(
        r#"SELECT source, provider, count(*)::bigint AS attempts,
                  count(*) FILTER (WHERE outcome='success')::bigint AS successes,
                  max(finished_at) AS last_attempt_at
           FROM company_operational_refresh_attempts
           WHERE company_id=$1 AND finished_at >= $2
           GROUP BY source, provider
           ORDER BY source, (count(*) FILTER (WHERE outcome='success'))::float / count(*),
                    count(*) DESC, provider"#,
    )
    .bind(company_id)
    .bind(since)
    .fetch_all(&mut *tx)
    .await
    .map_err(|error| super::db_err("operational refresh summary", error))?;
    let recent_attempts = sqlx::query(
        r#"SELECT attempt_id, source, provider, outcome, reason_code, duration_ms, finished_at
           FROM company_operational_refresh_attempts
           WHERE company_id=$1 AND finished_at >= $2
           ORDER BY finished_at DESC LIMIT 10"#,
    )
    .bind(company_id)
    .bind(since)
    .fetch_all(&mut *tx)
    .await
    .map_err(|error| super::db_err("operational refresh evidence", error))?;
    let recent_tool_receipts = sqlx::query(
        r#"SELECT id, created_at FROM governance_events
           WHERE company_id=$1 AND action='code_mode_dispatch' AND created_at >= $2
             AND payload->>'outcome' IN ('tool_search','executed')
             AND payload ? 'dispatch_success'
           ORDER BY created_at DESC LIMIT 10"#,
    )
    .bind(company_id)
    .bind(since)
    .fetch_all(&mut *tx)
    .await
    .map_err(|error| super::db_err("operational tool evidence", error))?;
    let latency = sqlx::query(
        r#"SELECT count(*)::bigint AS samples,
                  percentile_cont(0.5) WITHIN GROUP (ORDER BY added_ms) AS median_ms,
                  percentile_cont(0.95) WITHIN GROUP (ORDER BY added_ms) AS p95_ms,
                  percentile_cont(0.99) WITHIN GROUP (ORDER BY added_ms) AS p99_ms
           FROM (
             SELECT (payload->>'instrumented_ns')::double precision / 1000000.0
                  - (payload->>'baseline_ns')::double precision / 1000000.0 AS added_ms
             FROM governance_events
             WHERE company_id=$1 AND action='code_mode_latency_pair' AND created_at >= $2
               AND payload->>'schema'='hsm.company_os.code_mode_latency_pair.v1'
               AND (payload->>'instrumented_ns')::double precision >=
                   (payload->>'baseline_ns')::double precision
           ) paired"#,
    )
    .bind(company_id)
    .bind(since)
    .fetch_one(&mut *tx)
    .await
    .map_err(|error| super::db_err("operational latency summary", error))?;
    let latency_evidence = sqlx::query(
        r#"SELECT id, created_at, payload->>'tool' AS tool
           FROM governance_events
           WHERE company_id=$1 AND action='code_mode_latency_pair' AND created_at >= $2
             AND payload->>'schema'='hsm.company_os.code_mode_latency_pair.v1'
           ORDER BY created_at DESC LIMIT 10"#,
    )
    .bind(company_id)
    .bind(since)
    .fetch_all(&mut *tx)
    .await
    .map_err(|error| super::db_err("operational latency evidence", error))?;
    tx.commit()
        .await
        .map_err(|error| super::db_err("operational health commit", error))?;

    let mut connector_attempts = 0_i64;
    let mut connector_successes = 0_i64;
    let mut mcp_attempts = 0_i64;
    let mut mcp_successes = 0_i64;
    let mut providers = Vec::new();
    for row in refresh_rows {
        let source: String = row.get("source");
        let provider: String = row.get("provider");
        let attempts: i64 = row.get("attempts");
        let successes: i64 = row.get("successes");
        let last_attempt_at: chrono::DateTime<Utc> = row.get("last_attempt_at");
        if source == "connector" {
            connector_attempts += attempts;
            connector_successes += successes;
        } else if source == "company_os_mcp_client" {
            mcp_attempts += attempts;
            mcp_successes += successes;
        }
        providers.push(json!({
            "source": source, "provider": provider, "attempts": attempts,
            "successes": successes, "success_rate": successes as f64 / attempts as f64,
            "last_attempt_at": last_attempt_at,
        }));
    }
    let refresh_evidence = recent_attempts
        .into_iter()
        .map(|row| {
            json!({
                "attempt_id": row.get::<Uuid, _>("attempt_id"),
                "source": row.get::<String, _>("source"),
                "provider": row.get::<String, _>("provider"),
                "outcome": row.get::<String, _>("outcome"),
                "reason_code": row.get::<Option<String>, _>("reason_code"),
                "duration_ms": row.get::<i32, _>("duration_ms"),
                "finished_at": row.get::<chrono::DateTime<Utc>, _>("finished_at"),
            })
        })
        .collect::<Vec<_>>();
    let tool_evidence = recent_tool_receipts
        .into_iter()
        .map(|row| {
            json!({
                "governance_event_id": row.get::<Uuid, _>("id"),
                "created_at": row.get::<chrono::DateTime<Utc>, _>("created_at"),
            })
        })
        .collect::<Vec<_>>();
    let rate = |attempts: i64, successes: i64, unavailable_reason: &str| {
        if attempts == 0 {
            json!({"status": "insufficient_data", "attempts": 0, "successes": 0, "success_rate": null,
                   "reason": unavailable_reason})
        } else {
            json!({"status": "measured", "attempts": attempts, "successes": successes,
                   "success_rate": successes as f64 / attempts as f64})
        }
    };
    Ok(Json(json!({
        "schema": "hsm.company_os.operational_health.v1",
        "company_id": company_id,
        "window": window_label,
        "observed_at": observed_at,
        "tool_search": if tool_calls == 0 {
            json!({"status": "insufficient_data", "coverage": "code_mode", "definition": "successful_searches_divided_by_successful_tool_executions", "searches": searches,
                   "executed_tool_calls": 0, "searches_per_tool_call": null,
                   "reason": "No Code Mode tool executions were recorded in this window", "evidence": tool_evidence})
        } else {
            json!({"status": "measured", "coverage": "code_mode", "definition": "successful_searches_divided_by_successful_tool_executions", "searches": searches,
                   "executed_tool_calls": tool_calls,
                   "searches_per_tool_call": searches as f64 / tool_calls as f64, "evidence": tool_evidence})
        },
        "added_latency": if latency.get::<i64, _>("samples") == 0 {
            json!({"status": "insufficient_data", "coverage": "code_mode_executed_tools",
                "method": "same_call_underlying_span_vs_governed_dispatch_through_completion_receipt",
                "samples": 0, "median_ms": null, "p95_ms": null, "p99_ms": null,
                "reason": "No paired Code Mode tool timings were recorded in this window"})
        } else {
            json!({"status": "measured", "coverage": "code_mode_executed_tools",
                "method": "same_call_underlying_span_vs_governed_dispatch_through_completion_receipt",
                "samples": latency.get::<i64, _>("samples"),
                "median_ms": latency.get::<Option<f64>, _>("median_ms"),
                "p95_ms": latency.get::<Option<f64>, _>("p95_ms"),
                "p99_ms": latency.get::<Option<f64>, _>("p99_ms"),
                "evidence": latency_evidence.into_iter().map(|row| json!({
                    "governance_event_id": row.get::<Uuid, _>("id"),
                    "created_at": row.get::<chrono::DateTime<Utc>, _>("created_at"),
                    "tool": row.get::<String, _>("tool"),
                })).collect::<Vec<_>>()})
        },
        "oauth": {
            "capture_policy": "best_effort_terminal_attempts",
            "third_party": rate(connector_attempts, connector_successes, "No connector refresh attempts were recorded in this window"),
            "mcp_server": rate(mcp_attempts, mcp_successes, "No MCP-purpose session refresh attempts were recorded in this window"),
            "providers": providers,
            "recent_attempts": refresh_evidence,
        }
    })))
}
