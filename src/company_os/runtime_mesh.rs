//! Mesh-style executor pairing — laptop orchestrates, GPU box executes.

use axum::{
    extract::{Path, State},
    http::StatusCode,
    routing::{get, post},
    Json, Router,
};
use serde::Deserialize;
use serde_json::{json, Value};
use sqlx::PgPool;
use uuid::Uuid;

use crate::console::ConsoleState;

use super::{no_db, verify_company};

#[derive(sqlx::FromRow)]
struct MeshDaemonRow {
    device_id: String,
    agent_ref: String,
    host: Option<String>,
    platform: Option<String>,
    execution_backend: Option<String>,
    execution_endpoint: Option<String>,
    metadata: sqlx::types::Json<Value>,
    status: String,
    last_heartbeat_at: chrono::DateTime<chrono::Utc>,
}

fn mesh_role(row: &MeshDaemonRow) -> &'static str {
    let meta = &row.metadata.0;
    if meta
        .get("mesh_role")
        .and_then(|v| v.as_str())
        .is_some_and(|r| r == "orchestrator")
    {
        return "orchestrator";
    }
    if meta
        .get("capabilities")
        .and_then(|v| v.get("gpu"))
        .and_then(|v| v.as_bool())
        .unwrap_or(false)
    {
        return "executor";
    }
    if row
        .execution_backend
        .as_deref()
        .is_some_and(|b| b.contains("gpu") || b == "ollama" || b == "vllm")
    {
        return "executor";
    }
    if row.execution_endpoint.is_some() {
        return "executor";
    }
    "orchestrator"
}

fn daemon_mesh_json(row: &MeshDaemonRow, now: chrono::DateTime<chrono::Utc>) -> Value {
    let age = (now - row.last_heartbeat_at).num_seconds();
    let online = row.status != "offline" && age <= 60;
    json!({
        "device_id": row.device_id,
        "agent_ref": row.agent_ref,
        "host": row.host,
        "platform": row.platform,
        "mesh_role": mesh_role(row),
        "online": online,
        "execution_backend": row.execution_backend,
        "execution_endpoint": row.execution_endpoint,
        "metadata": row.metadata.0,
        "seconds_since_heartbeat": age,
    })
}

async fn get_mesh_pairing(
    State(st): State<ConsoleState>,
    Path(company_id): Path<Uuid>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let Some(ref pool) = st.company_db else {
        return Err(no_db());
    };
    verify_company(pool, company_id).await?;

    let rows = sqlx::query_as::<_, MeshDaemonRow>(
        r#"SELECT device_id, agent_ref, host, platform, execution_backend, execution_endpoint,
                  metadata, status, last_heartbeat_at
           FROM runtime_daemons WHERE company_id = $1 ORDER BY last_heartbeat_at DESC"#,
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
    let nodes: Vec<Value> = rows.iter().map(|r| daemon_mesh_json(r, now)).collect();
    let orchestrators: Vec<&Value> = nodes
        .iter()
        .filter(|n| n.get("mesh_role").and_then(|v| v.as_str()) == Some("orchestrator"))
        .collect();
    let executors: Vec<&Value> = nodes
        .iter()
        .filter(|n| n.get("mesh_role").and_then(|v| v.as_str()) == Some("executor"))
        .collect();

    let suggested_pairing = match (orchestrators.first(), executors.first()) {
        (Some(o), Some(e)) => Some(json!({
            "orchestrator_agent_ref": o.get("agent_ref"),
            "executor_agent_ref": e.get("agent_ref"),
            "executor_endpoint": e.get("execution_endpoint"),
            "pattern": "laptop_orchestrates_gpu_executes",
        })),
        _ => None,
    };

    Ok(Json(json!({
        "company_id": company_id,
        "nodes": nodes,
        "orchestrator_count": orchestrators.len(),
        "executor_count": executors.len(),
        "suggested_pairing": suggested_pairing,
    })))
}

#[derive(Deserialize)]
struct DispatchTaskBody {
    #[serde(default)]
    device_id: Option<String>,
    #[serde(default)]
    agent_ref: Option<String>,
    #[serde(default)]
    execution_backend: Option<String>,
    #[serde(default)]
    checkout: Option<bool>,
    /// When true and device_id/agent_ref omitted, pick the best online executor daemon.
    #[serde(default)]
    auto_select_executor: Option<bool>,
}

/// Mesh-lite: assign task to an online executor daemon (GPU box).
pub(crate) async fn dispatch_task_to_executor(
    pool: &PgPool,
    company_id: Uuid,
    task_id: Uuid,
) -> Result<Value, (StatusCode, Json<Value>)> {
    let row = pick_executor_daemon(pool, company_id).await.map_err(|e| {
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "error": e.to_string() })),
        )
    })?;
    let Some((device_id, agent_ref, backend)) = row else {
        return Err((
            StatusCode::CONFLICT,
            Json(json!({
                "error": "no online executor daemon",
                "hint": "Register hsm-daemon with HSM_DAEMON_GPU=1 or execution_endpoint set"
            })),
        ));
    };
    dispatch_task_inner(
        pool,
        company_id,
        task_id,
        &device_id,
        &agent_ref,
        backend.as_deref(),
        true,
    )
    .await
}

async fn pick_executor_daemon(
    pool: &PgPool,
    company_id: Uuid,
) -> Result<Option<(String, String, Option<String>)>, sqlx::Error> {
    let rows = sqlx::query_as::<_, MeshDaemonRow>(
        r#"SELECT device_id, agent_ref, host, platform, execution_backend, execution_endpoint,
                  metadata, status, last_heartbeat_at
           FROM runtime_daemons
           WHERE company_id = $1
             AND status IN ('online', 'idle')
             AND last_heartbeat_at >= now() - interval '60 seconds'
           ORDER BY last_heartbeat_at DESC"#,
    )
    .bind(company_id)
    .fetch_all(pool)
    .await?;
    let mut executors: Vec<&MeshDaemonRow> =
        rows.iter().filter(|r| mesh_role(r) == "executor").collect();
    if executors.is_empty() {
        executors = rows
            .iter()
            .filter(|r| r.execution_endpoint.is_some())
            .collect();
    }
    Ok(executors.first().map(|r| {
        (
            r.device_id.clone(),
            r.agent_ref.clone(),
            r.execution_backend.clone(),
        )
    }))
}

async fn dispatch_task_inner(
    pool: &PgPool,
    company_id: Uuid,
    task_id: Uuid,
    device_id: &str,
    agent_ref: &str,
    execution_backend: Option<&str>,
    checkout: bool,
) -> Result<Value, (StatusCode, Json<Value>)> {
    let daemon_ok = sqlx::query_scalar::<_, Uuid>(
        r#"SELECT id FROM runtime_daemons
           WHERE company_id = $1 AND device_id = $2 AND agent_ref = $3
             AND status IN ('online', 'idle')
             AND last_heartbeat_at >= now() - interval '60 seconds'"#,
    )
    .bind(company_id)
    .bind(device_id)
    .bind(agent_ref)
    .fetch_optional(pool)
    .await
    .map_err(|e| {
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "error": e.to_string() })),
        )
    })?;

    if daemon_ok.is_none() {
        return Err((
            StatusCode::CONFLICT,
            Json(
                json!({ "error": "daemon not online", "device_id": device_id, "agent_ref": agent_ref }),
            ),
        ));
    }

    let updated = sqlx::query_scalar::<_, Uuid>(
        r#"UPDATE tasks SET owner_persona = $3, updated_at = now()
           WHERE id = $1 AND company_id = $2 RETURNING id"#,
    )
    .bind(task_id)
    .bind(company_id)
    .bind(agent_ref)
    .fetch_optional(pool)
    .await
    .map_err(|e| {
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "error": e.to_string() })),
        )
    })?;

    if updated.is_none() {
        return Err((
            StatusCode::NOT_FOUND,
            Json(json!({ "error": "task not found" })),
        ));
    }

    if checkout {
        let _ = sqlx::query(
            r#"UPDATE tasks SET
                 checked_out_by = $3,
                 checked_out_until = NOW() + INTERVAL '1 hour',
                 state = CASE WHEN state IN ('open','todo','backlog') THEN 'in_progress' ELSE state END,
                 updated_at = now()
               WHERE id = $1 AND company_id = $2"#,
        )
        .bind(task_id)
        .bind(company_id)
        .bind(agent_ref)
        .execute(pool)
        .await;
    }

    if let Some(backend) = execution_backend.filter(|s| !s.is_empty()) {
        let _ = sqlx::query(
            r#"UPDATE runtime_daemons SET execution_backend = $4
               WHERE company_id = $1 AND device_id = $2 AND agent_ref = $3"#,
        )
        .bind(company_id)
        .bind(device_id)
        .bind(agent_ref)
        .bind(backend)
        .execute(pool)
        .await;
    }

    Ok(json!({
        "ok": true,
        "task_id": task_id,
        "owner_persona": agent_ref,
        "device_id": device_id,
        "execution_backend": execution_backend,
        "mesh_role": "executor",
    }))
}

async fn post_dispatch_task(
    State(st): State<ConsoleState>,
    Path((company_id, task_id)): Path<(Uuid, Uuid)>,
    Json(body): Json<DispatchTaskBody>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let Some(ref pool) = st.company_db else {
        return Err(no_db());
    };
    verify_company(pool, company_id).await?;

    let auto = body.auto_select_executor.unwrap_or(false);
    let (device_id, agent_ref) = match (body.device_id, body.agent_ref) {
        (Some(d), Some(a)) if !d.trim().is_empty() && !a.trim().is_empty() => (d, a),
        _ if auto => {
            let picked = pick_executor_daemon(pool, company_id).await.map_err(|e| {
                (
                    StatusCode::INTERNAL_SERVER_ERROR,
                    Json(json!({ "error": e.to_string() })),
                )
            })?;
            let Some((d, a, _)) = picked else {
                return Err((
                    StatusCode::CONFLICT,
                    Json(json!({ "error": "no online executor daemon" })),
                ));
            };
            (d, a)
        }
        _ => {
            return Err((
                StatusCode::BAD_REQUEST,
                Json(json!({
                    "error": "device_id and agent_ref required, or set auto_select_executor=true"
                })),
            ));
        }
    };

    let out = dispatch_task_inner(
        pool,
        company_id,
        task_id,
        device_id.trim(),
        agent_ref.trim(),
        body.execution_backend.as_deref(),
        body.checkout.unwrap_or(true),
    )
    .await?;
    Ok(Json(out))
}

pub fn router() -> Router<ConsoleState> {
    Router::new()
        .route(
            "/api/company/companies/:company_id/runtime/mesh-pairing",
            get(get_mesh_pairing),
        )
        .route(
            "/api/company/companies/:company_id/tasks/:task_id/dispatch",
            post(post_dispatch_task),
        )
}
