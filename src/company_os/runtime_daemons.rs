//! Runtime daemon registry — the "Unified Runtime Dashboard" from Statica.
//!
//! Local agent daemons (see `src/bin/hsm_daemon.rs`) register with Company OS on
//! startup and emit heartbeats. The dashboard surfaces:
//!   - Which machines are running daemons
//!   - Which AI CLIs each daemon has detected (`claude`, `codex`, `gemini`, …)
//!   - Liveness (last heartbeat) and current status
//!
//! Routes:
//!   POST /api/company/companies/:id/runtime/daemons/register
//!   POST /api/company/companies/:id/runtime/daemons/:device_id/heartbeat
//!   GET  /api/company/companies/:id/runtime/daemons
//!   POST /api/company/companies/:id/runtime/daemons/:device_id/deregister

use axum::{
    extract::{Path, State},
    http::{HeaderMap, StatusCode},
    routing::{get, post},
    Json, Router,
};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sqlx::types::Json as SqlxJson;
use uuid::Uuid;

use crate::console::ConsoleState;

use super::no_db;

const DAEMON_OFFLINE_AFTER_SECS: i64 = 60;

#[derive(sqlx::FromRow, Serialize)]
struct DaemonRow {
    id: Uuid,
    company_id: Uuid,
    device_id: String,
    agent_ref: String,
    host: Option<String>,
    platform: Option<String>,
    detected_clis: SqlxJson<Value>,
    poll_interval_secs: i32,
    status: String,
    daemon_version: Option<String>,
    metadata: SqlxJson<Value>,
    execution_backend: Option<String>,
    execution_endpoint: Option<String>,
    registered_at: chrono::DateTime<chrono::Utc>,
    last_heartbeat_at: chrono::DateTime<chrono::Utc>,
}

// ── Register ──────────────────────────────────────────────────────────────────

#[derive(Deserialize)]
struct RegisterBody {
    device_id: String,
    agent_ref: String,
    #[serde(default)]
    host: Option<String>,
    #[serde(default)]
    platform: Option<String>,
    #[serde(default)]
    detected_clis: Vec<String>,
    #[serde(default = "default_poll")]
    poll_interval_secs: i32,
    #[serde(default)]
    daemon_version: Option<String>,
    #[serde(default)]
    metadata: Value,
    #[serde(default)]
    execution_backend: Option<String>,
    #[serde(default)]
    execution_endpoint: Option<String>,
}

fn default_poll() -> i32 {
    5
}

/// `POST /api/company/companies/:id/runtime/daemons/register`
///
/// Idempotent: a daemon calling register a second time updates its detected CLIs
/// and bumps the heartbeat. Composite key `(company_id, device_id, agent_ref)`.
async fn register_daemon(
    State(st): State<ConsoleState>,
    Path(company_id): Path<Uuid>,
    headers: HeaderMap,
    Json(body): Json<RegisterBody>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    super::daemon_auth::verify_daemon_bearer(&headers, company_id, &st).await?;
    let Some(ref pool) = st.company_db else {
        return Err(no_db());
    };

    if body.device_id.trim().is_empty() || body.agent_ref.trim().is_empty() {
        return Err((
            StatusCode::BAD_REQUEST,
            Json(json!({ "error": "device_id and agent_ref are required" })),
        ));
    }

    let detected_json = serde_json::to_value(&body.detected_clis).unwrap_or_else(|_| json!([]));
    let metadata = if body.metadata.is_null() {
        json!({})
    } else {
        body.metadata
    };

    let row = sqlx::query_as::<_, DaemonRow>(
        r#"INSERT INTO runtime_daemons
            (company_id, device_id, agent_ref, host, platform, detected_clis,
             poll_interval_secs, status, daemon_version, metadata,
             execution_backend, execution_endpoint,
             registered_at, last_heartbeat_at)
           VALUES ($1, $2, $3, $4, $5, $6, $7, 'online', $8, $9, $10, $11, now(), now())
           ON CONFLICT (company_id, device_id, agent_ref) DO UPDATE SET
             host = EXCLUDED.host,
             platform = EXCLUDED.platform,
             detected_clis = EXCLUDED.detected_clis,
             poll_interval_secs = EXCLUDED.poll_interval_secs,
             status = 'online',
             daemon_version = EXCLUDED.daemon_version,
             metadata = EXCLUDED.metadata,
             execution_backend = EXCLUDED.execution_backend,
             execution_endpoint = EXCLUDED.execution_endpoint,
             last_heartbeat_at = now()
           RETURNING id, company_id, device_id, agent_ref, host, platform, detected_clis,
                     poll_interval_secs, status, daemon_version, metadata,
                     execution_backend, execution_endpoint,
                     registered_at, last_heartbeat_at"#,
    )
    .bind(company_id)
    .bind(&body.device_id)
    .bind(&body.agent_ref)
    .bind(body.host)
    .bind(body.platform)
    .bind(&detected_json)
    .bind(body.poll_interval_secs.max(1))
    .bind(body.daemon_version)
    .bind(&metadata)
    .bind(body.execution_backend)
    .bind(body.execution_endpoint)
    .fetch_one(pool)
    .await
    .map_err(|e| {
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "error": e.to_string() })),
        )
    })?;

    Ok(Json(json!({
        "daemon": daemon_to_json(&row, chrono::Utc::now()),
    })))
}

// ── Heartbeat ─────────────────────────────────────────────────────────────────

#[derive(Deserialize)]
struct HeartbeatBody {
    agent_ref: String,
    #[serde(default)]
    status: Option<String>,
    #[serde(default)]
    metadata: Value,
}

/// `POST /api/company/companies/:id/runtime/daemons/:device_id/heartbeat`
async fn heartbeat_daemon(
    State(st): State<ConsoleState>,
    Path((company_id, device_id)): Path<(Uuid, String)>,
    headers: HeaderMap,
    Json(body): Json<HeartbeatBody>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    super::daemon_auth::verify_daemon_bearer(&headers, company_id, &st).await?;
    let Some(ref pool) = st.company_db else {
        return Err(no_db());
    };
    let status = body.status.as_deref().unwrap_or("online");
    if !["online", "idle", "offline", "error"].contains(&status) {
        return Err((
            StatusCode::BAD_REQUEST,
            Json(json!({ "error": "status must be online|idle|offline|error" })),
        ));
    }

    let updated = sqlx::query_scalar::<_, Uuid>(
        r#"UPDATE runtime_daemons
           SET last_heartbeat_at = now(),
               status = $4,
               metadata = CASE WHEN $5::jsonb = '{}'::jsonb THEN metadata ELSE $5 END
           WHERE company_id = $1 AND device_id = $2 AND agent_ref = $3
           RETURNING id"#,
    )
    .bind(company_id)
    .bind(&device_id)
    .bind(&body.agent_ref)
    .bind(status)
    .bind(if body.metadata.is_null() {
        json!({})
    } else {
        body.metadata
    })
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
            Json(json!({ "error": "daemon not registered — POST /register first" })),
        ));
    }

    Ok(Json(json!({ "ok": true })))
}

// ── List ──────────────────────────────────────────────────────────────────────

/// `GET /api/company/companies/:id/runtime/daemons`
///
/// Returns all known daemons for the company, with computed liveness based on
/// `last_heartbeat_at`. Daemons silent for more than `DAEMON_OFFLINE_AFTER_SECS`
/// are marked `offline` in the response even if their DB status is `online`.
async fn list_daemons(
    State(st): State<ConsoleState>,
    Path(company_id): Path<Uuid>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let Some(ref pool) = st.company_db else {
        return Err(no_db());
    };

    let rows = sqlx::query_as::<_, DaemonRow>(
        r#"SELECT id, company_id, device_id, agent_ref, host, platform, detected_clis,
                  poll_interval_secs, status, daemon_version, metadata,
                  execution_backend, execution_endpoint,
                  registered_at, last_heartbeat_at
           FROM runtime_daemons
           WHERE company_id = $1
           ORDER BY last_heartbeat_at DESC"#,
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
    let total = rows.len();
    let daemons: Vec<Value> = rows.iter().map(|r| daemon_to_json(r, now)).collect();
    let online = daemons
        .iter()
        .filter(|d| d.get("computed_status").and_then(|v| v.as_str()) == Some("online"))
        .count();

    // Aggregate the CLI inventory across all online daemons
    let mut cli_inventory: std::collections::HashSet<String> = Default::default();
    for d in &daemons {
        if d.get("computed_status").and_then(|v| v.as_str()) != Some("online") {
            continue;
        }
        if let Some(arr) = d.get("detected_clis").and_then(|v| v.as_array()) {
            for item in arr {
                if let Some(s) = item.as_str() {
                    cli_inventory.insert(s.to_string());
                }
            }
        }
    }
    let mut cli_inventory: Vec<String> = cli_inventory.into_iter().collect();
    cli_inventory.sort();

    Ok(Json(json!({
        "daemons": daemons,
        "total": total,
        "online": online,
        "cli_inventory": cli_inventory,
    })))
}

// ── Deregister ────────────────────────────────────────────────────────────────

#[derive(Deserialize)]
struct DeregisterBody {
    agent_ref: String,
}

/// `POST /api/company/companies/:id/runtime/daemons/:device_id/deregister`
///
/// Called by the daemon on graceful shutdown so the dashboard immediately reflects
/// the change (rather than waiting for the offline timeout).
async fn deregister_daemon(
    State(st): State<ConsoleState>,
    Path((company_id, device_id)): Path<(Uuid, String)>,
    headers: HeaderMap,
    Json(body): Json<DeregisterBody>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    super::daemon_auth::verify_daemon_bearer(&headers, company_id, &st).await?;
    let Some(ref pool) = st.company_db else {
        return Err(no_db());
    };

    sqlx::query(
        r#"UPDATE runtime_daemons SET status = 'offline', last_heartbeat_at = now()
           WHERE company_id = $1 AND device_id = $2 AND agent_ref = $3"#,
    )
    .bind(company_id)
    .bind(&device_id)
    .bind(&body.agent_ref)
    .execute(pool)
    .await
    .map_err(|e| {
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "error": e.to_string() })),
        )
    })?;

    Ok(Json(json!({ "ok": true })))
}

// ── Helpers ───────────────────────────────────────────────────────────────────

fn daemon_to_json(r: &DaemonRow, now: chrono::DateTime<chrono::Utc>) -> Value {
    let age = (now - r.last_heartbeat_at).num_seconds();
    let computed_status = if r.status == "offline" {
        "offline"
    } else if age > DAEMON_OFFLINE_AFTER_SECS {
        "offline"
    } else if r.status == "error" {
        "error"
    } else if r.status == "idle" {
        "idle"
    } else {
        "online"
    };
    json!({
        "id": r.id,
        "device_id": r.device_id,
        "agent_ref": r.agent_ref,
        "host": r.host,
        "platform": r.platform,
        "detected_clis": r.detected_clis.0,
        "poll_interval_secs": r.poll_interval_secs,
        "status": r.status,
        "computed_status": computed_status,
        "daemon_version": r.daemon_version,
        "metadata": r.metadata.0,
        "registered_at": r.registered_at.to_rfc3339(),
        "last_heartbeat_at": r.last_heartbeat_at.to_rfc3339(),
        "seconds_since_heartbeat": age,
        "execution_backend": r.execution_backend,
        "execution_endpoint": r.execution_endpoint,
    })
}

pub fn router() -> Router<ConsoleState> {
    Router::new()
        .route(
            "/api/company/companies/:company_id/runtime/daemons",
            get(list_daemons),
        )
        .route(
            "/api/company/companies/:company_id/runtime/daemons/register",
            post(register_daemon),
        )
        .route(
            "/api/company/companies/:company_id/runtime/daemons/:device_id/heartbeat",
            post(heartbeat_daemon),
        )
        .route(
            "/api/company/companies/:company_id/runtime/daemons/:device_id/deregister",
            post(deregister_daemon),
        )
}
