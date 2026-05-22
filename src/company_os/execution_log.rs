//! Durable per-task execution event log (google/ax-style seq + fork).
//!
//! Events are stored in `task_events` with monotonic `seq` per `task_id`.
//! Clients catch up with `GET …/events?after_seq=N`; harnesses append via
//! `POST …/execution-events`.

use axum::{
    extract::{Path, Query, State},
    http::StatusCode,
    Json, Router,
};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sqlx::types::Json as SqlxJson;
use sqlx::{PgPool, Postgres, Transaction};
use uuid::Uuid;

use crate::console::ConsoleState;

use super::no_db;

#[derive(Debug, Deserialize)]
pub struct EventsQuery {
    /// Return events with `seq > after_seq` (AX `--last-seq` catch-up).
    #[serde(default)]
    pub after_seq: Option<i64>,
    #[serde(default = "default_limit")]
    pub limit: i64,
}

fn default_limit() -> i64 {
    500
}

#[derive(Debug, Deserialize)]
pub struct AppendExecutionEventBody {
    pub event_type: String,
    #[serde(default)]
    pub actor: Option<String>,
    #[serde(default)]
    pub payload: Value,
}

#[derive(Debug, Deserialize)]
pub struct ForkTaskBody {
    /// Copy events with `seq <= from_seq` into the new task (required).
    pub from_seq: i64,
    #[serde(default)]
    pub title_suffix: Option<String>,
    #[serde(default)]
    pub actor: Option<String>,
}

#[derive(sqlx::FromRow, Serialize)]
pub struct ExecutionEventRow {
    pub id: Uuid,
    pub seq: i64,
    pub event_type: String,
    pub actor: String,
    pub payload: SqlxJson<Value>,
    pub created_at: chrono::DateTime<chrono::Utc>,
}

/// Next monotonic seq for a task (call inside a transaction when batching).
pub async fn next_seq_tx(
    tx: &mut Transaction<'_, Postgres>,
    task_id: Uuid,
) -> Result<i64, sqlx::Error> {
    let max: Option<i64> =
        sqlx::query_scalar("SELECT MAX(seq) FROM task_events WHERE task_id = $1")
            .bind(task_id)
            .fetch_one(&mut **tx)
            .await?;
    Ok(max.unwrap_or(0) + 1)
}

pub async fn next_seq(pool: &PgPool, task_id: Uuid) -> Result<i64, sqlx::Error> {
    let max: Option<i64> =
        sqlx::query_scalar("SELECT MAX(seq) FROM task_events WHERE task_id = $1")
            .bind(task_id)
            .fetch_optional(pool)
            .await?;
    Ok(max.unwrap_or(0) + 1)
}

/// Append one execution event with assigned `seq`.
pub async fn append(
    pool: &PgPool,
    task_id: Uuid,
    company_id: Uuid,
    event_type: &str,
    actor: &str,
    payload: Value,
) -> Result<ExecutionEventRow, sqlx::Error> {
    let mut tx = pool.begin().await?;
    let seq = next_seq_tx(&mut tx, task_id).await?;
    let row = sqlx::query_as::<_, ExecutionEventRow>(
        r#"INSERT INTO task_events (task_id, company_id, event_type, actor, payload, seq)
           VALUES ($1, $2, $3, $4, $5, $6)
           RETURNING id, seq, event_type, actor, payload, created_at"#,
    )
    .bind(task_id)
    .bind(company_id)
    .bind(event_type)
    .bind(actor)
    .bind(SqlxJson(payload))
    .bind(seq)
    .fetch_one(&mut *tx)
    .await?;
    tx.commit().await?;
    Ok(row)
}

/// Fire-and-forget append (matches legacy `emit_task_event` ergonomics).
pub async fn append_fire_and_forget(
    pool: &PgPool,
    task_id: Uuid,
    company_id: Uuid,
    event_type: &str,
    actor: &str,
    payload: Value,
) {
    let _ = append(pool, task_id, company_id, event_type, actor, payload).await;
}

pub async fn list_after_seq(
    pool: &PgPool,
    task_id: Uuid,
    after_seq: i64,
    limit: i64,
) -> Result<Vec<ExecutionEventRow>, sqlx::Error> {
    let limit = limit.clamp(1, 2000);
    sqlx::query_as::<_, ExecutionEventRow>(
        r#"SELECT id, seq, event_type, actor, payload, created_at
           FROM task_events
           WHERE task_id = $1 AND seq > $2
           ORDER BY seq ASC
           LIMIT $3"#,
    )
    .bind(task_id)
    .bind(after_seq)
    .bind(limit)
    .fetch_all(pool)
    .await
}

pub fn row_to_json(row: &ExecutionEventRow) -> Value {
    json!({
        "id": row.id,
        "seq": row.seq,
        "event_type": row.event_type,
        "actor": row.actor,
        "payload": row.payload.0,
        "created_at": row.created_at,
    })
}

async fn task_company_id(pool: &PgPool, task_id: Uuid) -> Result<Option<Uuid>, sqlx::Error> {
    sqlx::query_scalar("SELECT company_id FROM tasks WHERE id = $1")
        .bind(task_id)
        .fetch_optional(pool)
        .await
}

pub async fn fork_task(
    pool: &PgPool,
    src_task_id: Uuid,
    from_seq: i64,
    title_suffix: Option<&str>,
    actor: &str,
) -> Result<(Uuid, i64), ForkError> {
    if from_seq < 1 {
        return Err(ForkError::InvalidSeq);
    }

    #[derive(sqlx::FromRow)]
    struct SrcTask {
        company_id: Uuid,
        title: String,
        specification: Option<String>,
        context_notes: serde_json::Value,
        capability_refs: serde_json::Value,
        primary_goal_id: Option<Uuid>,
        owner_persona: Option<String>,
    }

    let src = sqlx::query_as::<_, SrcTask>(
        r#"SELECT company_id, title, specification, context_notes, capability_refs,
                  primary_goal_id, owner_persona
           FROM tasks WHERE id = $1"#,
    )
    .bind(src_task_id)
    .fetch_optional(pool)
    .await
    .map_err(ForkError::Db)?;

    let Some(src) = src else {
        return Err(ForkError::NotFound);
    };

    let suffix = title_suffix
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("(fork)");
    let new_title = format!("{} {}", src.title, suffix);

    let mut tx = pool.begin().await.map_err(ForkError::Db)?;

    let new_id: Uuid = sqlx::query_scalar(
        r#"INSERT INTO tasks (
               company_id, title, specification, state, owner_persona,
               context_notes, capability_refs, primary_goal_id,
               parent_task_id, forked_from_task_id, forked_from_seq
           )
           VALUES ($1, $2, $3, 'open', $4, $5, $6, $7, $8, $9, $10)
           RETURNING id"#,
    )
    .bind(src.company_id)
    .bind(&new_title)
    .bind(&src.specification)
    .bind(src.owner_persona.as_deref().unwrap_or(actor))
    .bind(&src.context_notes)
    .bind(&src.capability_refs)
    .bind(src.primary_goal_id)
    .bind(src_task_id)
    .bind(src_task_id)
    .bind(from_seq)
    .fetch_one(&mut *tx)
    .await
    .map_err(ForkError::Db)?;

    let copied: Vec<(String, String, SqlxJson<Value>)> = sqlx::query_as(
        r#"SELECT event_type, actor, payload
           FROM task_events
           WHERE task_id = $1 AND seq <= $2
           ORDER BY seq ASC"#,
    )
    .bind(src_task_id)
    .bind(from_seq)
    .fetch_all(&mut *tx)
    .await
    .map_err(ForkError::Db)?;

    let mut seq: i64 = 0;
    for (event_type, ev_actor, payload) in &copied {
        seq += 1;
        sqlx::query(
            r#"INSERT INTO task_events (task_id, company_id, event_type, actor, payload, seq)
               VALUES ($1, $2, $3, $4, $5, $6)"#,
        )
        .bind(new_id)
        .bind(src.company_id)
        .bind(event_type)
        .bind(ev_actor)
        .bind(payload)
        .bind(seq)
        .execute(&mut *tx)
        .await
        .map_err(ForkError::Db)?;
    }

    seq += 1;
    sqlx::query(
        r#"INSERT INTO task_events (task_id, company_id, event_type, actor, payload, seq)
           VALUES ($1, $2, 'fork', $3, $4, $5)"#,
    )
    .bind(new_id)
    .bind(src.company_id)
    .bind("fork")
    .bind(actor)
    .bind(SqlxJson(json!({
        "forked_from_task_id": src_task_id,
        "forked_from_seq": from_seq,
        "copied_events": copied.len(),
    })))
    .bind(seq)
    .execute(&mut *tx)
    .await
    .map_err(ForkError::Db)?;

    tx.commit().await.map_err(ForkError::Db)?;

    Ok((new_id, from_seq))
}

#[derive(Debug)]
pub enum ForkError {
    NotFound,
    InvalidSeq,
    Db(sqlx::Error),
}

impl From<sqlx::Error> for ForkError {
    fn from(e: sqlx::Error) -> Self {
        ForkError::Db(e)
    }
}

// ── HTTP handlers ─────────────────────────────────────────────────────────────

pub fn router() -> Router<ConsoleState> {
    Router::new()
        .route(
            "/api/company/tasks/:task_id/execution-events",
            axum::routing::post(post_append_execution_event),
        )
        .route(
            "/api/company/tasks/:task_id/fork",
            axum::routing::post(post_fork_task),
        )
}

async fn post_append_execution_event(
    Path(task_id): Path<Uuid>,
    State(st): State<ConsoleState>,
    Json(body): Json<AppendExecutionEventBody>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let Some(ref pool) = st.company_db else {
        return Err(no_db());
    };
    let Some(company_id) = task_company_id(pool, task_id).await.map_err(db_err)? else {
        return Err((
            StatusCode::NOT_FOUND,
            Json(json!({ "error": "task not found" })),
        ));
    };
    let actor = body
        .actor
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("harness");
    let event_type = body.event_type.trim();
    if event_type.is_empty() {
        return Err((
            StatusCode::BAD_REQUEST,
            Json(json!({ "error": "event_type required" })),
        ));
    }
    let row = append(pool, task_id, company_id, event_type, actor, body.payload)
        .await
        .map_err(db_err)?;
    Ok(Json(json!({ "event": row_to_json(&row) })))
}

async fn post_fork_task(
    Path(task_id): Path<Uuid>,
    State(st): State<ConsoleState>,
    Json(body): Json<ForkTaskBody>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let Some(ref pool) = st.company_db else {
        return Err(no_db());
    };
    let actor = body
        .actor
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("operator");
    match fork_task(
        pool,
        task_id,
        body.from_seq,
        body.title_suffix.as_deref(),
        actor,
    )
    .await
    {
        Ok((new_id, from_seq)) => Ok(Json(json!({
            "forked": true,
            "src_task_id": task_id,
            "dest_task_id": new_id,
            "from_seq": from_seq,
        }))),
        Err(ForkError::NotFound) => Err((
            StatusCode::NOT_FOUND,
            Json(json!({ "error": "task not found" })),
        )),
        Err(ForkError::InvalidSeq) => Err((
            StatusCode::BAD_REQUEST,
            Json(json!({ "error": "from_seq must be >= 1" })),
        )),
        Err(ForkError::Db(e)) => Err(db_err(e)),
    }
}

pub async fn get_execution_events_handler(
    Path(task_id): Path<Uuid>,
    Query(q): Query<EventsQuery>,
    State(st): State<ConsoleState>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let Some(ref pool) = st.company_db else {
        return Err(no_db());
    };
    let limit = q.limit.clamp(1, 2000);
    let rows = if let Some(after) = q.after_seq {
        list_after_seq(pool, task_id, after, limit)
            .await
            .map_err(db_err)?
    } else {
        sqlx::query_as::<_, ExecutionEventRow>(
            r#"SELECT id, seq, event_type, actor, payload, created_at
               FROM task_events WHERE task_id=$1
               ORDER BY seq ASC LIMIT $2"#,
        )
        .bind(task_id)
        .bind(limit)
        .fetch_all(pool)
        .await
        .map_err(db_err)?
    };
    let last_seq = rows.last().map(|r| r.seq);
    let items: Vec<Value> = rows.iter().map(row_to_json).collect();
    Ok(Json(json!({
        "task_id": task_id,
        "events": items,
        "last_seq": last_seq,
    })))
}

fn db_err(e: sqlx::Error) -> (StatusCode, Json<Value>) {
    (
        StatusCode::INTERNAL_SERVER_ERROR,
        Json(json!({ "error": e.to_string() })),
    )
}
