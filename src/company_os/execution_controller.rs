//! Single-writer execution controller — routes task runs to registered backends.
//!
//! Backends: native Hermes worker (default), Claude harness (`/run`), Ax harness (`/run-ax`),
//! remote daemon (checkout + poll; no direct RPC yet).

use axum::{
    extract::{Path, State},
    http::StatusCode,
    Json, Router,
};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use uuid::Uuid;

use crate::console::ConsoleState;

use super::execution_log;
use super::no_db;

/// Registered execution backend (env + runtime daemons).
#[derive(Clone, Debug, Serialize)]
pub struct ExecutionBackendInfo {
    pub id: String,
    pub label: String,
    pub kind: String,
    pub available: bool,
    pub endpoint: Option<String>,
    pub notes: Option<String>,
}

fn harness_base_url() -> Option<String> {
    std::env::var("HSM_CLAUDE_HARNESS_URL")
        .ok()
        .or_else(|| std::env::var("HSM_CLAUDE_HARNESS").ok())
        .map(|s| s.trim().trim_end_matches('/').to_string())
        .filter(|s| !s.is_empty())
}

pub fn list_backends() -> Vec<ExecutionBackendInfo> {
    let harness = harness_base_url();
    let harness_ok = harness.is_some();
    vec![
        ExecutionBackendInfo {
            id: "native_hermes".to_string(),
            label: "Native Hermes worker".to_string(),
            kind: "in_process".to_string(),
            available: true,
            endpoint: None,
            notes: Some("POST /api/company/tasks/:id/execute-worker (default)".to_string()),
        },
        ExecutionBackendInfo {
            id: "claude_harness".to_string(),
            label: "Claude Code harness".to_string(),
            kind: "http_ndjson".to_string(),
            available: harness_ok,
            endpoint: harness.clone().map(|u| format!("{u}/run")),
            notes: None,
        },
        ExecutionBackendInfo {
            id: "ax_harness".to_string(),
            label: "Ax typed harness".to_string(),
            kind: "http_ndjson".to_string(),
            available: harness_ok,
            endpoint: harness.map(|u| format!("{u}/run-ax")),
            notes: None,
        },
        ExecutionBackendInfo {
            id: "rlm_repl".to_string(),
            label: "RLM REPL (executor + Company OS tools)".to_string(),
            kind: "executor_typescript".to_string(),
            available: true,
            endpoint: Some(format!(
                "{}/execute",
                std::env::var("HSM_EXECUTOR_URL")
                    .unwrap_or_else(|_| "http://127.0.0.1:3849".to_string())
                    .trim_end_matches('/')
            )),
            notes: Some(
                "POST /api/company/tasks/:id/execute-worker with backend=rlm_repl".to_string(),
            ),
        },
        ExecutionBackendInfo {
            id: "remote_daemon".to_string(),
            label: "Remote hsm-daemon".to_string(),
            kind: "poll_checkout".to_string(),
            available: true,
            endpoint: None,
            notes: Some(
                "Assign task owner_persona to daemon agent_ref; daemon polls Company OS"
                    .to_string(),
            ),
        },
    ]
}

#[derive(Debug, Deserialize)]
pub struct ControlledExecuteBody {
    /// `native_hermes` | `rlm_repl` | `claude_harness` | `ax_harness` | `remote_daemon`
    #[serde(default)]
    pub backend: Option<String>,
    #[serde(default)]
    pub actor: Option<String>,
    #[serde(default)]
    pub prompt: Option<String>,
    #[serde(default)]
    pub skill_slug: Option<String>,
    #[serde(default)]
    pub ralph_iterations: Option<u8>,
    #[serde(default)]
    pub risk_level: Option<String>,
}

pub fn router() -> Router<ConsoleState> {
    Router::new()
        .route(
            "/api/company/execution/registry",
            axum::routing::get(get_execution_registry),
        )
        .route(
            "/api/company/tasks/:task_id/execute",
            axum::routing::post(post_controlled_execute),
        )
}

async fn get_execution_registry(
    State(st): State<ConsoleState>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let mut backends = list_backends();
    if let Some(ref pool) = st.company_db {
        #[derive(sqlx::FromRow)]
        struct DaemonRow {
            device_id: String,
            agent_ref: String,
            execution_backend: Option<String>,
            execution_endpoint: Option<String>,
            status: String,
        }
        if let Ok(rows) = sqlx::query_as::<_, DaemonRow>(
            r#"SELECT device_id, agent_ref, execution_backend, execution_endpoint, status
               FROM runtime_daemons
               WHERE status IN ('online', 'idle')
               ORDER BY last_heartbeat_at DESC
               LIMIT 50"#,
        )
        .fetch_all(pool)
        .await
        {
            for d in rows {
                backends.push(ExecutionBackendInfo {
                    id: format!("daemon:{}:{}", d.device_id, d.agent_ref),
                    label: format!("Daemon {} ({})", d.agent_ref, d.device_id),
                    kind: d
                        .execution_backend
                        .unwrap_or_else(|| "remote_daemon".to_string()),
                    available: true,
                    endpoint: d.execution_endpoint,
                    notes: Some(format!("status={}", d.status)),
                });
            }
        }
    }
    Ok(Json(json!({ "backends": backends })))
}

async fn post_controlled_execute(
    State(st): State<ConsoleState>,
    Path(task_id): Path<Uuid>,
    Json(body): Json<ControlledExecuteBody>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let backend = body
        .backend
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("native_hermes")
        .to_ascii_lowercase();

    match backend.as_str() {
        "native_hermes" | "hermes" | "default" => {
            // Delegate to existing execute-worker handler via internal JSON shape.
            let worker_body = super::ExecuteTaskWorkerBody {
                actor: body.actor,
                prompt: body.prompt,
                skill_slug: body.skill_slug,
                ralph_iterations: body.ralph_iterations,
                risk_level: body.risk_level,
                backend: body.backend.clone(),
                worker_lane: None,
            };
            let out = super::post_execute_task_worker(State(st), Path(task_id), Json(worker_body))
                .await?;
            Ok(Json(json!({
                "backend": "native_hermes",
                "controller": "company_os",
                "result": out.0,
            })))
        }
        "rlm_repl" | "rlm" | "repl" => {
            let worker_body = super::ExecuteTaskWorkerBody {
                actor: body.actor,
                prompt: body.prompt,
                skill_slug: body.skill_slug,
                ralph_iterations: body.ralph_iterations,
                risk_level: body.risk_level,
                backend: Some("rlm_repl".to_string()),
                worker_lane: None,
            };
            let out = super::post_execute_task_worker(State(st), Path(task_id), Json(worker_body))
                .await?;
            Ok(Json(json!({
                "backend": "rlm_repl",
                "controller": "company_os",
                "result": out.0,
            })))
        }
        "claude_harness" | "ax_harness" => {
            dispatch_harness_backend(&st, task_id, &backend, &body).await
        }
        "remote_daemon" => {
            let Some(ref pool) = st.company_db else {
                return Err(no_db());
            };
            let company_id: Option<Uuid> =
                sqlx::query_scalar("SELECT company_id FROM tasks WHERE id = $1")
                    .bind(task_id)
                    .fetch_optional(pool)
                    .await
                    .map_err(|e| {
                        (
                            StatusCode::INTERNAL_SERVER_ERROR,
                            Json(json!({ "error": e.to_string() })),
                        )
                    })?;
            let Some(company_id) = company_id else {
                return Err((
                    StatusCode::NOT_FOUND,
                    Json(json!({ "error": "task not found" })),
                ));
            };
            let dispatch =
                super::runtime_mesh::dispatch_task_to_executor(pool, company_id, task_id).await?;
            Ok(Json(json!({
                "backend": "remote_daemon",
                "started": true,
                "task_id": task_id,
                "controller": "company_os",
                "dispatch": dispatch,
                "message": "Task assigned to mesh executor; hsm-daemon will poll and run CLI.",
            })))
        }
        other => Err((
            StatusCode::BAD_REQUEST,
            Json(json!({
                "error": format!("unknown backend: {other}"),
                "allowed": ["native_hermes", "rlm_repl", "claude_harness", "ax_harness", "remote_daemon"],
            })),
        )),
    }
}

async fn dispatch_harness_backend(
    st: &ConsoleState,
    task_id: Uuid,
    backend: &str,
    body: &ControlledExecuteBody,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let Some(ref pool) = st.company_db else {
        return Err(no_db());
    };
    let base = harness_base_url().ok_or_else(|| {
        (
            StatusCode::SERVICE_UNAVAILABLE,
            Json(json!({
                "error": "HSM_CLAUDE_HARNESS_URL not set",
            })),
        )
    })?;

    let (company_id, title, spec): (Uuid, String, Option<String>) =
        sqlx::query_as("SELECT company_id, title, specification FROM tasks WHERE id = $1")
            .bind(task_id)
            .fetch_optional(pool)
            .await
            .map_err(|e| {
                (
                    StatusCode::INTERNAL_SERVER_ERROR,
                    Json(json!({ "error": e.to_string() })),
                )
            })?
            .ok_or_else(|| {
                (
                    StatusCode::NOT_FOUND,
                    Json(json!({ "error": "task not found" })),
                )
            })?;

    let actor = body.actor.as_deref().unwrap_or("execution-controller");
    let task_text = body.prompt.clone().unwrap_or_else(|| {
        format!(
            "{}\n\n{}",
            title,
            spec.as_deref().unwrap_or("(no specification)")
        )
    });

    let run_id: Uuid = sqlx::query_scalar(
        r#"INSERT INTO agent_runs (company_id, task_id, external_system, status)
           VALUES ($1, $2, $3, 'running')
           RETURNING id"#,
    )
    .bind(company_id)
    .bind(task_id)
    .bind(backend)
    .fetch_one(pool)
    .await
    .map_err(|e| {
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "error": e.to_string() })),
        )
    })?;

    execution_log::append_fire_and_forget(
        pool,
        task_id,
        company_id,
        "execution_start",
        actor,
        json!({
            "backend": backend,
            "run_id": run_id,
        }),
    )
    .await;

    let path = if backend == "ax_harness" {
        "/run-ax"
    } else {
        "/run"
    };
    let url = format!("{base}{path}");
    let harness_url = url.clone();
    let payload = if backend == "ax_harness" {
        json!({ "task_id": task_id.to_string(), "task": task_text })
    } else {
        json!({
            "task_id": task_id.to_string(),
            "prompt": format!("/agent\n\n{task_text}"),
        })
    };

    let pool_bg = pool.clone();
    let st_bg = st.clone();
    let actor_owned = actor.to_string();
    let backend_owned = backend.to_string();
    tokio::spawn(async move {
        if let Err(e) =
            consume_harness_ndjson(&url, &payload, &pool_bg, task_id, company_id, &actor_owned)
                .await
        {
            execution_log::append_fire_and_forget(
                &pool_bg,
                task_id,
                company_id,
                "execution_error",
                &actor_owned,
                json!({ "error": e.to_string(), "backend": backend_owned }),
            )
            .await;
            let _ = sqlx::query(
                "UPDATE agent_runs SET status = 'error', finished_at = now() WHERE id = $1",
            )
            .bind(run_id)
            .execute(&pool_bg)
            .await;
            return;
        }
        execution_log::append_fire_and_forget(
            &pool_bg,
            task_id,
            company_id,
            "execution_complete",
            &actor_owned,
            json!({ "backend": backend_owned, "run_id": run_id }),
        )
        .await;
        let _ = sqlx::query(
            "UPDATE agent_runs SET status = 'success', finished_at = now() WHERE id = $1",
        )
        .bind(run_id)
        .execute(&pool_bg)
        .await;
        let _ = st_bg; // keep ConsoleState alive for future hooks
    });

    Ok(Json(json!({
        "started": true,
        "backend": backend,
        "controller": "company_os",
        "task_id": task_id,
        "run_id": run_id,
        "harness_url": harness_url,
    })))
}

async fn consume_harness_ndjson(
    url: &str,
    payload: &Value,
    pool: &sqlx::PgPool,
    task_id: Uuid,
    company_id: Uuid,
    actor: &str,
) -> anyhow::Result<()> {
    let client = reqwest::Client::new();
    let res = client
        .post(url)
        .json(payload)
        .send()
        .await?
        .error_for_status()?;

    let bytes = res.bytes().await?;
    for line in bytes.split(|b| b == &b'\n') {
        if line.is_empty() {
            continue;
        }
        let v: Value = match serde_json::from_slice(line) {
            Ok(v) => v,
            Err(_) => continue,
        };
        let event_type = v
            .get("event_type")
            .and_then(|x| x.as_str())
            .unwrap_or("harness_event")
            .to_string();
        execution_log::append_fire_and_forget(pool, task_id, company_id, &event_type, actor, v)
            .await;
    }
    Ok(())
}
