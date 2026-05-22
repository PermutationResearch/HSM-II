//! Kanban board view for Company OS — Statica-style board adapted to the Rust stack.
//!
//! Provides a read-friendly grouped view of tasks by column (state) with joined
//! agent presence, without duplicating any write logic (moves call the existing
//! `PATCH /api/company/tasks/:id/state` endpoint).
//!
//! Routes (all under the company_os router, mounted at `/api/company/`):
//!   GET  /api/company/companies/:id/board            — full board (columns + tasks + agents)
//!   GET  /api/company/companies/:id/board/columns    — column config only (for static UI init)
//!   GET  /api/company/companies/:id/board/presence   — live agent presence (current task + status)

use axum::{
    extract::{Path, State},
    http::StatusCode,
    response::IntoResponse,
    routing::get,
    Json, Router,
};
use serde::Serialize;
use serde_json::{json, Value};
use sqlx::PgPool;
use uuid::Uuid;

use crate::console::ConsoleState;

// ── Column definitions ────────────────────────────────────────────────────────

/// A Kanban column definition — maps a DB task state to a display label.
#[derive(Serialize, Clone)]
pub struct BoardColumn {
    pub id: &'static str,
    pub label: &'static str,
    pub state: &'static str,
    pub color: &'static str,
    pub terminal: bool,
}

pub const COLUMNS: &[BoardColumn] = &[
    BoardColumn {
        id: "backlog",
        label: "Backlog",
        state: "open",
        color: "#6b7280",
        terminal: false,
    },
    BoardColumn {
        id: "in_progress",
        label: "In Progress",
        state: "in_progress",
        color: "#3b82f6",
        terminal: false,
    },
    BoardColumn {
        id: "awaiting_review",
        label: "Awaiting Review",
        state: "waiting_admin",
        color: "#f59e0b",
        terminal: false,
    },
    BoardColumn {
        id: "blocked",
        label: "Blocked",
        state: "blocked",
        color: "#ef4444",
        terminal: false,
    },
    BoardColumn {
        id: "done",
        label: "Done",
        state: "done",
        color: "#10b981",
        terminal: true,
    },
];

// ── DB row types ──────────────────────────────────────────────────────────────

#[derive(sqlx::FromRow)]
struct BoardTaskRow {
    id: Uuid,
    title: String,
    state: String,
    owner_persona: Option<String>,
    checked_out_by: Option<String>,
    priority: i32,
    display_number: i32,
    requires_human: bool,
    due_at: Option<chrono::DateTime<chrono::Utc>>,
    project_id: Option<Uuid>,
    parent_task_id: Option<Uuid>,
    created_at: String,
}

#[derive(sqlx::FromRow)]
struct BoardAgentRow {
    id: Uuid,
    name: String,
    title: Option<String>,
    role: String,
    status: String,
    adapter_type: Option<String>,
}

#[derive(sqlx::FromRow)]
struct BoardRunSnapRow {
    task_id: Uuid,
    run_status: String,
}

// ── Helpers ───────────────────────────────────────────────────────────────────

fn no_db() -> (StatusCode, Json<Value>) {
    (
        StatusCode::SERVICE_UNAVAILABLE,
        Json(json!({ "error": "company database not configured" })),
    )
}

fn task_to_card(t: &BoardTaskRow, snap: Option<&BoardRunSnapRow>) -> Value {
    json!({
        "id": t.id,
        "title": t.title,
        "state": t.state,
        "owner_persona": t.owner_persona,
        "checked_out_by": t.checked_out_by,
        "priority": t.priority,
        "display_number": t.display_number,
        "requires_human": t.requires_human,
        "due_at": t.due_at.map(|d| d.to_rfc3339()),
        "project_id": t.project_id,
        "parent_task_id": t.parent_task_id,
        "created_at": t.created_at,
        "run_status": snap.map(|s| s.run_status.as_str()),
    })
}

// ── Handlers ──────────────────────────────────────────────────────────────────

/// `GET /api/company/companies/:company_id/board`
///
/// Returns the full board state: column definitions, tasks grouped into columns,
/// and a compact agent roster (id, name, title, status) for avatar rendering.
async fn get_board(
    State(st): State<ConsoleState>,
    Path(company_id): Path<Uuid>,
) -> Result<impl IntoResponse, (StatusCode, Json<Value>)> {
    let Some(ref pool) = st.company_db else {
        return Err(no_db());
    };

    let (tasks, agents, snaps) = tokio::try_join!(
        fetch_tasks(pool, company_id),
        fetch_agents(pool, company_id),
        fetch_snaps(pool, company_id)
    )
    .map_err(|e| {
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "error": e.to_string() })),
        )
    })?;

    let snap_map: std::collections::HashMap<Uuid, &BoardRunSnapRow> =
        snaps.iter().map(|s| (s.task_id, s)).collect();

    // Build columns — tasks not matching a known column state go into "backlog"
    let columns: Vec<Value> = COLUMNS
        .iter()
        .map(|col| {
            let cards: Vec<Value> = tasks
                .iter()
                .filter(|t| t.state == col.state)
                .map(|t| task_to_card(t, snap_map.get(&t.id).copied()))
                .collect();
            json!({
                "id": col.id,
                "label": col.label,
                "state": col.state,
                "color": col.color,
                "terminal": col.terminal,
                "task_count": cards.len(),
                "tasks": cards,
            })
        })
        .collect();

    let agent_roster: Vec<Value> = agents
        .iter()
        .map(|a| {
            json!({
                "id": a.id,
                "name": a.name,
                "title": a.title,
                "role": a.role,
                "status": a.status,
                "adapter_type": a.adapter_type,
            })
        })
        .collect();

    Ok(Json(json!({
        "company_id": company_id,
        "columns": columns,
        "agents": agent_roster,
        "total_tasks": tasks.len(),
    })))
}

/// `GET /api/company/companies/:company_id/board/columns`
///
/// Returns just the column config — useful for the UI to initialise column order
/// before the full board loads.
async fn get_board_columns(Path(_company_id): Path<Uuid>) -> Json<Value> {
    let cols: Vec<Value> = COLUMNS
        .iter()
        .map(|c| {
            json!({
                "id": c.id,
                "label": c.label,
                "state": c.state,
                "color": c.color,
                "terminal": c.terminal,
            })
        })
        .collect();
    Json(json!({ "columns": cols }))
}

/// `GET /api/company/companies/:company_id/board/presence`
///
/// Lightweight agent presence snapshot: which agents are checked out on which tasks,
/// suitable for polling at 5-10s intervals to show live "who's working on what".
async fn get_board_presence(
    State(st): State<ConsoleState>,
    Path(company_id): Path<Uuid>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let Some(ref pool) = st.company_db else {
        return Err(no_db());
    };

    #[derive(sqlx::FromRow)]
    struct PresenceRow {
        task_id: Uuid,
        task_title: String,
        task_state: String,
        checked_out_by: Option<String>,
        checked_out_until: Option<chrono::DateTime<chrono::Utc>>,
        owner_persona: Option<String>,
    }

    let rows = sqlx::query_as::<_, PresenceRow>(
        r#"SELECT id AS task_id, title AS task_title, state AS task_state,
                  checked_out_by, checked_out_until, owner_persona
           FROM tasks
           WHERE company_id = $1
             AND state IN ('in_progress', 'waiting_admin')
           ORDER BY priority DESC, created_at"#,
    )
    .bind(company_id)
    .fetch_all(pool)
    .await
    .map_err(|e| {
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "error": e.to_string() })),
        )
    })?;

    let now = chrono::Utc::now();
    let presence: Vec<Value> = rows
        .into_iter()
        .map(|r| {
            let expired = r.checked_out_until.map(|d| d < now).unwrap_or(false);
            json!({
                "task_id": r.task_id,
                "task_title": r.task_title,
                "task_state": r.task_state,
                "agent_ref": r.checked_out_by,
                "owner_persona": r.owner_persona,
                "checkout_expires_at": r.checked_out_until.map(|d| d.to_rfc3339()),
                "checkout_expired": expired,
            })
        })
        .collect();

    Ok(Json(json!({
        "company_id": company_id,
        "presence": presence,
        "active_count": presence.len(),
    })))
}

// ── DB fetch helpers ──────────────────────────────────────────────────────────

async fn fetch_tasks(pool: &PgPool, company_id: Uuid) -> Result<Vec<BoardTaskRow>, sqlx::Error> {
    sqlx::query_as::<_, BoardTaskRow>(
        r#"SELECT id, title, state, owner_persona, checked_out_by, priority, display_number,
                  requires_human, due_at, project_id, parent_task_id, created_at::text
           FROM tasks
           WHERE company_id = $1
             AND state NOT IN ('cancelled', 'closed')
           ORDER BY priority DESC, created_at"#,
    )
    .bind(company_id)
    .fetch_all(pool)
    .await
}

async fn fetch_agents(pool: &PgPool, company_id: Uuid) -> Result<Vec<BoardAgentRow>, sqlx::Error> {
    sqlx::query_as::<_, BoardAgentRow>(
        r#"SELECT id, name, title, role, status, adapter_type
           FROM company_agents
           WHERE company_id = $1
           ORDER BY sort_order, name"#,
    )
    .bind(company_id)
    .fetch_all(pool)
    .await
}

async fn fetch_snaps(pool: &PgPool, company_id: Uuid) -> Result<Vec<BoardRunSnapRow>, sqlx::Error> {
    sqlx::query_as::<_, BoardRunSnapRow>(
        r#"SELECT task_id, run_status
           FROM task_run_snapshots
           WHERE company_id = $1"#,
    )
    .bind(company_id)
    .fetch_all(pool)
    .await
}

// ── Router ────────────────────────────────────────────────────────────────────

pub fn router() -> Router<ConsoleState> {
    Router::new()
        .route("/api/company/companies/:company_id/board", get(get_board))
        .route(
            "/api/company/companies/:company_id/board/columns",
            get(get_board_columns),
        )
        .route(
            "/api/company/companies/:company_id/board/presence",
            get(get_board_presence),
        )
}
