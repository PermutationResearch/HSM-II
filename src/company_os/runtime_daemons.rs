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

/// Records an authenticated daemon mutation against the credential that
/// authorized it.
///
/// The actor is the credential's identity, not anything the request said, so
/// the receipt cannot attribute a mutation to a daemon that did not make it.
/// A receipt failure fails the mutation: an unrecorded daemon lifecycle change
/// is exactly the gap this bead exists to close.
async fn record_daemon_receipt(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    identity: &super::daemon_auth::DaemonIdentity,
    action: &str,
) -> Result<(), (StatusCode, Json<Value>)> {
    sqlx::query(
        r#"INSERT INTO governance_events
               (company_id, actor, action, subject_type, subject_id, payload, severity, origin)
           VALUES ($1, $2, $3, 'runtime_daemon', $4, $5, 'info', 'system')"#,
    )
    .bind(identity.company_id)
    .bind(&identity.agent_ref)
    .bind(action)
    .bind(&identity.device_id)
    .bind(json!({
        "credential_id": identity.credential_id,
        "device_id": identity.device_id,
        "agent_ref": identity.agent_ref,
    }))
    .execute(&mut **tx)
    .await
    .map(|_| ())
    .map_err(|error| {
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "error": format!("daemon receipt failed: {error}") })),
        )
    })
}

fn daemon_db_error(label: &str, error: sqlx::Error) -> (StatusCode, Json<Value>) {
    (
        StatusCode::INTERNAL_SERVER_ERROR,
        Json(json!({ "error": format!("{label}: {error}") })),
    )
}

/// The credential authenticated, but it named a different daemon than the
/// request did.
///
/// 403 rather than 401: the caller *is* authenticated, it just is not the
/// daemon it claims to be.
fn forged_identity() -> (StatusCode, Json<Value>) {
    (
        StatusCode::FORBIDDEN,
        Json(json!({
            "error": "daemon credential does not match the requested device_id/agent_ref"
        })),
    )
}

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

    let mut tx = pool
        .begin()
        .await
        .map_err(|error| daemon_db_error("daemon register begin failed", error))?;
    let identity =
        super::daemon_auth::authenticate_daemon_tx(&mut tx, &headers, company_id).await?;
    // The credential names the daemon; the body only echoes it. A mismatch is a
    // forged identity, so refuse rather than quietly registering under the true
    // one — a caller that thinks it is another daemon should be told it is not.
    if !identity.matches_request(&body.device_id, &body.agent_ref) {
        return Err(forged_identity());
    }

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
    .fetch_one(&mut *tx)
    .await
    .map_err(|error| daemon_db_error("daemon register failed", error))?;

    record_daemon_receipt(&mut tx, &identity, "runtime_daemon_registered").await?;
    tx.commit()
        .await
        .map_err(|error| daemon_db_error("daemon register commit failed", error))?;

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
    let Some(ref pool) = st.company_db else {
        return Err(no_db());
    };
    let mut tx = pool
        .begin()
        .await
        .map_err(|error| daemon_db_error("daemon heartbeat begin failed", error))?;
    let identity =
        super::daemon_auth::authenticate_daemon_tx(&mut tx, &headers, company_id).await?;
    // Both the path device_id and the body agent_ref are caller-supplied; the
    // credential is what actually says which daemon this is.
    if !identity.matches_request(&device_id, &body.agent_ref) {
        return Err(forged_identity());
    }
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
    .fetch_optional(&mut *tx)
    .await
    .map_err(|error| daemon_db_error("daemon heartbeat failed", error))?;

    if updated.is_none() {
        return Err((
            StatusCode::NOT_FOUND,
            Json(json!({ "error": "daemon not registered — POST /register first" })),
        ));
    }

    record_daemon_receipt(&mut tx, &identity, "runtime_daemon_heartbeat").await?;
    tx.commit()
        .await
        .map_err(|error| daemon_db_error("daemon heartbeat commit failed", error))?;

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
    let Some(ref pool) = st.company_db else {
        return Err(no_db());
    };
    let mut tx = pool
        .begin()
        .await
        .map_err(|error| daemon_db_error("daemon deregister begin failed", error))?;
    let identity =
        super::daemon_auth::authenticate_daemon_tx(&mut tx, &headers, company_id).await?;
    // Deregistration retires a runtime identity, so a forged agent_ref here
    // would let one daemon take another offline.
    if !identity.matches_request(&device_id, &body.agent_ref) {
        return Err(forged_identity());
    }

    sqlx::query(
        r#"UPDATE runtime_daemons SET status = 'offline', last_heartbeat_at = now()
           WHERE company_id = $1 AND device_id = $2 AND agent_ref = $3"#,
    )
    .bind(company_id)
    .bind(&device_id)
    .bind(&body.agent_ref)
    .execute(&mut *tx)
    .await
    .map_err(|error| daemon_db_error("daemon deregister failed", error))?;

    record_daemon_receipt(&mut tx, &identity, "runtime_daemon_deregistered").await?;
    tx.commit()
        .await
        .map_err(|error| daemon_db_error("daemon deregister commit failed", error))?;

    Ok(Json(json!({ "ok": true })))
}

// ── Helpers ───────────────────────────────────────────────────────────────────

fn daemon_to_json(r: &DaemonRow, now: chrono::DateTime<chrono::Utc>) -> Value {
    let age = (now - r.last_heartbeat_at).num_seconds();
    let computed_status = if r.status == "offline" || age > DAEMON_OFFLINE_AFTER_SECS {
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

#[cfg(test)]
mod tests {
    use super::*;
    use axum::{body::Body, http::Request};
    use tower::ServiceExt;

    const TRANSPORT_TOKEN: &str = "daemon-router-transport-token";

    async fn seed_company(pool: &sqlx::PgPool, slug: &str) -> Uuid {
        sqlx::query_scalar("INSERT INTO companies(slug,display_name) VALUES($1,$1) RETURNING id")
            .bind(slug)
            .fetch_one(pool)
            .await
            .expect("seed company")
    }

    fn lifecycle_request(
        uri: String,
        authorization_token: &str,
        daemon_credential: Option<&str>,
        body: Value,
    ) -> Request<Body> {
        let mut builder = Request::builder()
            .method("POST")
            .uri(uri)
            .header("authorization", format!("Bearer {authorization_token}"))
            .header("content-type", "application/json");
        if let Some(credential) = daemon_credential {
            builder = builder.header(
                super::super::daemon_auth::DAEMON_CREDENTIAL_HEADER,
                credential,
            );
        }
        builder
            .body(Body::from(body.to_string()))
            .expect("lifecycle request")
    }

    fn register_body(device_id: &str, agent_ref: &str) -> Value {
        json!({
            "device_id": device_id,
            "agent_ref": agent_ref,
            "host": "daemon-router-test",
            "platform": "test",
            "detected_clis": ["codex"],
            "poll_interval_secs": 5,
            "metadata": {"proof": "full-router"}
        })
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn full_router_requires_transport_plus_bound_daemon_identity(pool: sqlx::PgPool) {
        let env_guard =
            crate::company_os::tool_cycle_journal::credential_env_lock_for_tests().await;
        std::env::set_var("HSM_COMPANY_API_BEARER_TOKEN", TRANSPORT_TOKEN);
        std::env::remove_var("HSM_COMPANY_API_ALLOW_NO_AUTH");

        let company_id = seed_company(&pool, "daemon-full-router").await;
        let minted = super::super::daemon_auth::mint_daemon_credential(
            &pool,
            company_id,
            "device-real",
            "agent-real",
            None,
            false,
        )
        .await
        .expect("mint daemon credential");
        let state = ConsoleState::new(
            std::path::PathBuf::from("/tmp/daemon-full-router"),
            Some(pool.clone()),
        );
        let router = crate::console::console_router(state);
        let register_uri = format!("/api/company/companies/{company_id}/runtime/daemons/register");

        let transport_only = router
            .clone()
            .oneshot(lifecycle_request(
                register_uri.clone(),
                TRANSPORT_TOKEN,
                None,
                register_body("device-real", "agent-real"),
            ))
            .await
            .expect("transport-only response");
        assert_eq!(transport_only.status(), StatusCode::UNAUTHORIZED);

        let credential_in_authorization = router
            .clone()
            .oneshot(lifecycle_request(
                register_uri.clone(),
                &minted.token,
                None,
                register_body("device-real", "agent-real"),
            ))
            .await
            .expect("credential-in-authorization response");
        assert_eq!(
            credential_in_authorization.status(),
            StatusCode::UNAUTHORIZED,
            "daemon credential cannot replace the transport bearer"
        );

        let forged_agent = router
            .clone()
            .oneshot(lifecycle_request(
                register_uri.clone(),
                TRANSPORT_TOKEN,
                Some(&minted.token),
                register_body("device-real", "agent-forged"),
            ))
            .await
            .expect("forged-agent response");
        assert_eq!(forged_agent.status(), StatusCode::FORBIDDEN);

        let registered = router
            .clone()
            .oneshot(lifecycle_request(
                register_uri,
                TRANSPORT_TOKEN,
                Some(&minted.token),
                register_body("device-real", "agent-real"),
            ))
            .await
            .expect("register response");
        assert!(registered.status().is_success());

        let forged_device = router
            .clone()
            .oneshot(lifecycle_request(
                format!(
                    "/api/company/companies/{company_id}/runtime/daemons/device-forged/heartbeat"
                ),
                TRANSPORT_TOKEN,
                Some(&minted.token),
                json!({"agent_ref":"agent-real","status":"idle","metadata":{}}),
            ))
            .await
            .expect("forged-device response");
        assert_eq!(forged_device.status(), StatusCode::FORBIDDEN);

        let heartbeat = router
            .clone()
            .oneshot(lifecycle_request(
                format!(
                    "/api/company/companies/{company_id}/runtime/daemons/device-real/heartbeat"
                ),
                TRANSPORT_TOKEN,
                Some(&minted.token),
                json!({"agent_ref":"agent-real","status":"idle","metadata":{"tick":1}}),
            ))
            .await
            .expect("heartbeat response");
        assert!(heartbeat.status().is_success());

        let deregistered = router
            .oneshot(lifecycle_request(
                format!(
                    "/api/company/companies/{company_id}/runtime/daemons/device-real/deregister"
                ),
                TRANSPORT_TOKEN,
                Some(&minted.token),
                json!({"agent_ref":"agent-real"}),
            ))
            .await
            .expect("deregister response");
        assert!(deregistered.status().is_success());

        let status: String = sqlx::query_scalar(
            "SELECT status FROM runtime_daemons WHERE company_id=$1 AND device_id='device-real'",
        )
        .bind(company_id)
        .fetch_one(&pool)
        .await
        .expect("daemon status");
        assert_eq!(status, "offline");
        let receipts: Vec<(String, i64)> = sqlx::query_as(
            r#"SELECT action, count(*)
                 FROM governance_events
                WHERE company_id=$1 AND action LIKE 'runtime_daemon_%'
                GROUP BY action ORDER BY action"#,
        )
        .bind(company_id)
        .fetch_all(&pool)
        .await
        .expect("daemon receipts");
        assert_eq!(
            receipts,
            vec![
                ("runtime_daemon_deregistered".to_string(), 1),
                ("runtime_daemon_heartbeat".to_string(), 1),
                ("runtime_daemon_registered".to_string(), 1),
            ]
        );

        std::env::remove_var("HSM_COMPANY_API_BEARER_TOKEN");
        drop(env_guard);
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn receipt_failure_rolls_back_daemon_dml_and_credential_stamp(pool: sqlx::PgPool) {
        let env_guard =
            crate::company_os::tool_cycle_journal::credential_env_lock_for_tests().await;
        std::env::set_var("HSM_COMPANY_API_BEARER_TOKEN", TRANSPORT_TOKEN);
        std::env::remove_var("HSM_COMPANY_API_ALLOW_NO_AUTH");

        let company_id = seed_company(&pool, "daemon-receipt-rollback").await;
        let minted = super::super::daemon_auth::mint_daemon_credential(
            &pool,
            company_id,
            "device-atomic",
            "agent-atomic",
            None,
            false,
        )
        .await
        .expect("mint daemon credential");
        let receipt_table = sqlx::query_scalar::<_, String>(
            r#"SELECT CASE
                 WHEN to_regclass('public.governance_events_stored') IS NOT NULL
                   THEN 'governance_events_stored'
                 ELSE 'governance_events'
               END"#,
        )
        .fetch_one(&pool)
        .await
        .expect("resolve physical receipt table");
        let failure_fixture = format!(
            r#"CREATE FUNCTION fail_daemon_receipt_for_test() RETURNS trigger
               LANGUAGE plpgsql AS $$
               BEGIN
                 IF NEW.action = 'runtime_daemon_registered' THEN
                   RAISE EXCEPTION 'forced daemon receipt failure';
                 END IF;
                 RETURN NEW;
               END;
               $$;
               CREATE TRIGGER fail_daemon_receipt_for_test
               BEFORE INSERT ON {receipt_table}
               FOR EACH ROW EXECUTE FUNCTION fail_daemon_receipt_for_test();"#
        );
        sqlx::raw_sql(&failure_fixture)
            .execute(&pool)
            .await
            .expect("install receipt failure trigger");

        let state = ConsoleState::new(
            std::path::PathBuf::from("/tmp/daemon-receipt-rollback"),
            Some(pool.clone()),
        );
        let response = crate::console::console_router(state)
            .oneshot(lifecycle_request(
                format!("/api/company/companies/{company_id}/runtime/daemons/register"),
                TRANSPORT_TOKEN,
                Some(&minted.token),
                register_body("device-atomic", "agent-atomic"),
            ))
            .await
            .expect("register response");
        assert_eq!(response.status(), StatusCode::INTERNAL_SERVER_ERROR);

        let daemon_rows: i64 =
            sqlx::query_scalar("SELECT count(*) FROM runtime_daemons WHERE company_id=$1")
                .bind(company_id)
                .fetch_one(&pool)
                .await
                .expect("daemon row count");
        assert_eq!(daemon_rows, 0, "receipt failure must roll back daemon DML");
        let last_used: Option<chrono::DateTime<chrono::Utc>> =
            sqlx::query_scalar("SELECT last_used_at FROM runtime_daemon_credentials WHERE id=$1")
                .bind(minted.credential_id)
                .fetch_one(&pool)
                .await
                .expect("credential stamp");
        assert!(
            last_used.is_none(),
            "credential stamp belongs to the same rolled-back transaction"
        );

        std::env::remove_var("HSM_COMPANY_API_BEARER_TOKEN");
        drop(env_guard);
    }
}
