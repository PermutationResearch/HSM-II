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

use super::no_db;
use super::run_status::RunStatus;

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

/// An attention-view column. Unlike [`COLUMNS`], these do not map to a stored
/// task state: a task's attention status is derived at read time by
/// [`derive_attention`] and is never written anywhere.
#[derive(Serialize, Clone)]
pub struct AttentionColumn {
    pub id: &'static str,
    pub label: &'static str,
    pub color: &'static str,
}

pub const ATTENTION_COLUMNS: &[AttentionColumn] = &[
    AttentionColumn {
        id: "needs_you",
        label: "Needs you",
        color: "#f59e0b",
    },
    AttentionColumn {
        id: "working",
        label: "Working",
        color: "#3b82f6",
    },
    AttentionColumn {
        id: "in_review",
        label: "In review",
        color: "#a855f7",
    },
    AttentionColumn {
        id: "ready",
        label: "Ready",
        color: "#10b981",
    },
    AttentionColumn {
        id: "queued",
        label: "Queued",
        color: "#6b7280",
    },
    AttentionColumn {
        id: "done",
        label: "Done",
        color: "#374151",
    },
];

/// Derived attention status for a task — computed per request, never stored.
///
/// The whole point of this type is the invariant that display status has no
/// storage: it is a pure function of durable facts (task state, latest run
/// status, the requires_human flag), so it can never go stale. Persisting the
/// result anywhere reintroduces the stale-status bug class this exists to kill.
pub struct Attention {
    pub status: &'static str,
    pub reason: &'static str,
}

/// Map durable facts to what the operator should do about the task right now.
///
/// Precedence is triage order, not lifecycle order: a blocked or failed task
/// outranks whatever else is true of it, and "the run handed off to an
/// operator" ([`RunStatus::Waiting`] — terminal by definition) is the canonical
/// "needs you". `requires_human` only demands attention once the run has
/// finished; while the run is live the human gate has not arrived yet.
pub fn derive_attention(
    task_state: &str,
    run_status: Option<RunStatus>,
    requires_human: bool,
) -> Attention {
    if task_state == "done" {
        return Attention {
            status: "done",
            reason: "task closed",
        };
    }
    if task_state == "blocked" {
        return Attention {
            status: "needs_you",
            reason: "task blocked",
        };
    }
    match run_status {
        Some(RunStatus::Error) => Attention {
            status: "needs_you",
            reason: "run failed",
        },
        Some(RunStatus::Waiting) => Attention {
            status: "needs_you",
            reason: "run handed off to operator",
        },
        // Guard arm carries no weight for exhaustiveness, so the arms below
        // still cover every RunStatus — the compiler keeps this match total
        // when a variant is added.
        _ if task_state == "waiting_admin" => Attention {
            status: "in_review",
            reason: "awaiting review",
        },
        Some(RunStatus::Running) => Attention {
            status: "working",
            reason: "run live",
        },
        Some(RunStatus::SettlementPending) => Attention {
            status: "working",
            reason: "run settling",
        },
        Some(RunStatus::Deferred) => Attention {
            status: "queued",
            reason: "parked on sensor predicate",
        },
        Some(RunStatus::Success) => {
            if requires_human {
                Attention {
                    status: "in_review",
                    reason: "run succeeded, human review required",
                }
            } else {
                Attention {
                    status: "ready",
                    reason: "run succeeded, close pending",
                }
            }
        }
        Some(RunStatus::Cancelled) => Attention {
            status: "needs_you",
            reason: "run cancelled",
        },
        Some(RunStatus::Idle) | None => {
            if task_state == "in_progress" {
                Attention {
                    status: "working",
                    reason: "in progress",
                }
            } else {
                Attention {
                    status: "queued",
                    reason: "not dispatched",
                }
            }
        }
    }
}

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

fn task_to_card(t: &BoardTaskRow, snap: Option<&BoardRunSnapRow>) -> Value {
    let attention = derive_attention(
        &t.state,
        snap.and_then(|s| RunStatus::parse(&s.run_status)),
        t.requires_human,
    );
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
        "attention": attention.status,
        "attention_reason": attention.reason,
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

    // Put stored states without a dedicated column (for example close_pending)
    // into backlog so every non-terminal task in fetch_tasks remains visible.
    let columns: Vec<Value> = COLUMNS
        .iter()
        .map(|col| {
            let cards: Vec<Value> = tasks
                .iter()
                .filter(|t| {
                    t.state == col.state
                        || (col.id == "backlog"
                            && !COLUMNS.iter().any(|known| known.state == t.state))
                })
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
    let attention_cols: Vec<Value> = ATTENTION_COLUMNS
        .iter()
        .map(|c| {
            json!({
                "id": c.id,
                "label": c.label,
                "color": c.color,
            })
        })
        .collect();
    Json(json!({ "columns": cols, "attention_columns": attention_cols }))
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

#[cfg(test)]
mod tests {
    use super::*;

    fn att(state: &str, run: Option<&str>, requires_human: bool) -> (&'static str, &'static str) {
        let a = derive_attention(
            state,
            run.map(|r| RunStatus::parse(r).unwrap()),
            requires_human,
        );
        (a.status, a.reason)
    }

    /// The triage table, stated once. Every (state, run_status) pairing the
    /// board can serve maps to exactly one attention status; a new RunStatus
    /// variant fails compilation in `derive_attention` before it gets here.
    #[test]
    fn attention_triage_table() {
        // Terminal task state wins over everything.
        assert_eq!(att("done", Some("error"), true).0, "done");

        // Blocked outranks any run fact.
        assert_eq!(att("blocked", Some("running"), false).0, "needs_you");

        // A failed or operator-handed-off run is the canonical "needs you",
        // even when the task sits in the review state.
        assert_eq!(att("in_progress", Some("error"), false).0, "needs_you");
        assert_eq!(att("waiting_admin", Some("error"), false).0, "needs_you");
        assert_eq!(att("in_progress", Some("waiting"), false).0, "needs_you");

        // Review state without a demanding run fact.
        assert_eq!(att("waiting_admin", None, false).0, "in_review");
        assert_eq!(att("waiting_admin", Some("success"), false).0, "in_review");

        // Live work.
        assert_eq!(att("in_progress", Some("running"), false).0, "working");
        assert_eq!(
            att("in_progress", Some("settlement_pending"), false).0,
            "working"
        );
        assert_eq!(att("in_progress", None, false).0, "working");

        // requires_human gates on the run FINISHING: while live it is still
        // "working"; on success it demands review instead of reading ready.
        assert_eq!(att("in_progress", Some("running"), true).0, "working");
        assert_eq!(att("in_progress", Some("success"), true).0, "in_review");
        assert_eq!(att("in_progress", Some("success"), false).0, "ready");

        // Parked and undispatched work queues.
        assert_eq!(att("in_progress", Some("deferred"), false).0, "queued");
        assert_eq!(att("open", None, false).0, "queued");
        assert_eq!(att("open", Some("idle"), false).0, "queued");
    }

    /// Every status derive_attention can emit has a column to land in, and
    /// every column is reachable — no silent gutter, no dead column.
    #[test]
    fn attention_statuses_and_columns_agree() {
        let reachable = [
            att("done", None, false).0,
            att("blocked", None, false).0,
            att("waiting_admin", None, false).0,
            att("in_progress", Some("running"), false).0,
            att("in_progress", Some("success"), false).0,
            att("open", None, false).0,
        ];
        for status in reachable {
            assert!(
                ATTENTION_COLUMNS.iter().any(|c| c.id == status),
                "derived status {status:?} has no attention column"
            );
        }
        for col in ATTENTION_COLUMNS {
            assert!(
                reachable.contains(&col.id),
                "attention column {:?} is unreachable",
                col.id
            );
        }
    }
}
