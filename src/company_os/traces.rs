//! HTTP endpoints for the agent run trace store.

use axum::{
    extract::{Path, Query, State},
    http::StatusCode,
    routing::get,
    Json, Router,
};
use serde::Deserialize;
use serde_json::{json, Value};
use sqlx::PgPool;
use uuid::Uuid;

use crate::console::ConsoleState;

use super::no_db;
use super::trace_store;

pub fn router() -> Router<ConsoleState> {
    Router::new()
        .route(
            "/api/company/companies/:company_id/traces",
            get(list_traces),
        )
        .route(
            "/api/company/companies/:company_id/traces/:trace_id",
            get(get_trace),
        )
}

#[derive(Deserialize)]
struct ListTracesQuery {
    #[serde(default)]
    failure_class: Option<String>,
    #[serde(default)]
    outcome: Option<String>,
    #[serde(default)]
    limit: Option<i64>,
    #[serde(default)]
    offset: Option<i64>,
}

async fn list_traces(
    State(st): State<ConsoleState>,
    Path(company_id): Path<Uuid>,
    Query(q): Query<ListTracesQuery>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let Some(ref pool) = st.company_db else {
        return Err(no_db());
    };
    let limit = q.limit.unwrap_or(50).clamp(1, 200);
    let offset = q.offset.unwrap_or(0).max(0);

    let rows = list_traces_query(
        pool,
        company_id,
        q.failure_class.as_deref(),
        q.outcome.as_deref(),
        limit,
        offset,
    )
    .await
    .map_err(|e| {
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({"error": e.to_string()})),
        )
    })?;

    Ok(Json(
        json!({ "traces": rows, "limit": limit, "offset": offset }),
    ))
}

async fn list_traces_query(
    pool: &PgPool,
    company_id: Uuid,
    failure_class: Option<&str>,
    outcome: Option<&str>,
    limit: i64,
    offset: i64,
) -> Result<Vec<Value>, sqlx::Error> {
    sqlx::query_scalar::<_, sqlx::types::Json<Value>>(
        r#"SELECT row_to_json(t)::jsonb
           FROM agent_run_traces t
           WHERE t.company_id = $1
             AND t.outcome <> 'settlement_pending'
             AND ($2::text IS NULL OR t.failure_class = $2)
             AND ($3::text IS NULL OR t.outcome = $3)
           ORDER BY t.created_at DESC
           LIMIT $4 OFFSET $5"#,
    )
    .bind(company_id)
    .bind(failure_class)
    .bind(outcome)
    .bind(limit)
    .bind(offset)
    .fetch_all(pool)
    .await
    .map(|rows| rows.into_iter().map(|r| r.0).collect())
}

async fn get_trace(
    State(st): State<ConsoleState>,
    Path((company_id, trace_id)): Path<(Uuid, Uuid)>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let Some(ref pool) = st.company_db else {
        return Err(no_db());
    };

    // Verify ownership
    let owned: bool = sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM agent_run_traces WHERE id = $1 AND company_id = $2 AND outcome <> 'settlement_pending')",
    )
    .bind(trace_id)
    .bind(company_id)
    .fetch_one(pool)
    .await
    .map_err(|e| {
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({"error": e.to_string()})),
        )
    })?;

    if !owned {
        return Err((
            StatusCode::NOT_FOUND,
            Json(json!({"error": "trace not found"})),
        ));
    }

    let header = trace_store::load_trace_header(pool, trace_id)
        .await
        .map_err(|e| {
            (
                StatusCode::INTERNAL_SERVER_ERROR,
                Json(json!({"error": e.to_string()})),
            )
        })?
        .unwrap_or(Value::Null);
    let steps = trace_store::load_trace_steps(pool, trace_id)
        .await
        .map_err(|e| {
            (
                StatusCode::INTERNAL_SERVER_ERROR,
                Json(json!({"error": e.to_string()})),
            )
        })?;

    Ok(Json(json!({
        "trace": header,
        "steps": steps,
        "step_count": steps.len(),
    })))
}
