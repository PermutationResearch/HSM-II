//! Fleet telemetry: the collector side of `crate::telemetry`, plus the
//! heartbeat an opted-in install sends.
//!
//! Two roles, one module:
//!
//! * **Reporter** (every install with `HSM_TELEMETRY=1`): [`spawn_heartbeat`]
//!   posts an `hsm.heartbeat` technical event every
//!   `HSM_TELEMETRY_HEARTBEAT_SECS` (default 900) through the existing
//!   opt-in client. The payload is health and counters only — see
//!   `docs/company-os/TELEMETRY.md` for the exhaustive field list.
//! * **Collector** (the one instance the vendor runs with
//!   `HSM_FLEET_TELEMETRY_INGEST=1`): `POST /api/company/telemetry/v1/ingest`
//!   accepts `hsm.telemetry.v1` envelopes without a principal (an install has
//!   none), bounded by an optional shared key, a body cap, a per-install
//!   rate cap and strict schema checks, and stores them in `fleet_installs`
//!   / `fleet_events`. `GET /api/company/telemetry/v1/fleet` is the
//!   operator read behind the normal bearer transport.
//!
//! Nothing here is authorization or business truth: a heartbeat says "this
//! install was alive and looked like this", never "do something".

use axum::{
    body::Bytes,
    extract::{Query, State},
    http::{HeaderMap, StatusCode},
    routing::{get, post},
    Json, Router,
};
use serde::Deserialize;
use serde_json::{json, Value};
use sqlx::PgPool;
use std::time::Duration;

use crate::console::ConsoleState;

pub const INGEST_PATH: &str = "/api/company/telemetry/v1/ingest";
const FLEET_PATH: &str = "/api/company/telemetry/v1/fleet";
const ENVELOPE_SCHEMA: &str = "hsm.telemetry.v1";
/// Larger than any envelope the client builds; blocks abuse, not features.
const MAX_BODY_BYTES: usize = 32 * 1024;
/// Events accepted per install per minute before the collector answers 429.
const MAX_EVENTS_PER_MINUTE: i64 = 120;
const DEFAULT_HEARTBEAT_SECS: u64 = 900;
const MIN_HEARTBEAT_SECS: u64 = 60;

pub fn router() -> Router<ConsoleState> {
    Router::new()
        // Keep the literal visible to the mutation-authority inventory. INGEST_PATH remains the
        // shared runtime/transport constant, and a test below pins the two values together.
        .route("/api/company/telemetry/v1/ingest", post(ingest))
        .route(FLEET_PATH, get(fleet))
}

/// True only on the collector instance. Everywhere else the ingest route
/// answers 404 so a stray envelope never lands in a customer's database.
fn ingest_enabled() -> bool {
    std::env::var("HSM_FLEET_TELEMETRY_INGEST")
        .map(|value| matches!(value.trim(), "1" | "true" | "on"))
        .unwrap_or(false)
}

/// Optional shared key. When set, reporters must send it as
/// `Authorization: Bearer …` (the client does when `HSM_TELEMETRY_KEY` is
/// configured). It keeps drive-by noise out; it is not a secret in the
/// security sense because every opted-in install carries it.
fn ingest_key() -> Option<String> {
    std::env::var("HSM_FLEET_TELEMETRY_INGEST_KEY")
        .ok()
        .map(|value| value.trim().to_owned())
        .filter(|value| !value.is_empty())
}

fn bearer(headers: &HeaderMap) -> Option<&str> {
    headers
        .get(axum::http::header::AUTHORIZATION)?
        .to_str()
        .ok()?
        .strip_prefix("Bearer ")
        .map(str::trim)
}

fn reject(status: StatusCode, message: &str) -> (StatusCode, Json<Value>) {
    (status, Json(json!({ "error": message })))
}

/// Install ids are client-minted UUID strings; anything else is refused so
/// the primary key cannot be used to smuggle text.
fn valid_install_id(value: &str) -> bool {
    uuid::Uuid::parse_str(value).is_ok()
}

fn short_text(value: Option<&Value>, max: usize) -> Option<String> {
    let text = value?.as_str()?.trim();
    (!text.is_empty() && text.len() <= max).then(|| text.to_owned())
}

async fn ingest(
    State(state): State<ConsoleState>,
    headers: HeaderMap,
    body: Bytes,
) -> Result<StatusCode, (StatusCode, Json<Value>)> {
    if !ingest_enabled() {
        return Err(reject(StatusCode::NOT_FOUND, "not a telemetry collector"));
    }
    if let Some(expected) = ingest_key() {
        let presented = bearer(&headers).unwrap_or_default();
        if !constant_time_eq(presented.as_bytes(), expected.as_bytes()) {
            return Err(reject(StatusCode::UNAUTHORIZED, "telemetry key rejected"));
        }
    }
    if body.len() > MAX_BODY_BYTES {
        return Err(reject(StatusCode::PAYLOAD_TOO_LARGE, "envelope too large"));
    }
    let envelope: Value = serde_json::from_slice(&body)
        .map_err(|_| reject(StatusCode::BAD_REQUEST, "envelope is not JSON"))?;
    let Some(pool) = state.company_db.as_ref() else {
        return Err(reject(
            StatusCode::SERVICE_UNAVAILABLE,
            "collector database unavailable",
        ));
    };
    let accepted = ParsedEnvelope::parse(&envelope)
        .map_err(|message| reject(StatusCode::BAD_REQUEST, message))?;

    let mut tx = pool.begin().await.map_err(|error| {
        tracing::warn!(error = %error, "fleet telemetry begin failed");
        reject(StatusCode::SERVICE_UNAVAILABLE, "collector unavailable")
    })?;
    // Serialize the per-install rate check against the insert below: without
    // this lock, two concurrent requests for the same install_id can both
    // read the same pre-insert count and both pass the cap. The lock is
    // scoped to this install_id only (no head-of-line blocking across
    // installs) and is released automatically at commit/rollback.
    sqlx::query("SELECT pg_advisory_xact_lock(hashtextextended($1, 4171))")
        .bind(&accepted.install_id)
        .execute(&mut *tx)
        .await
        .map_err(|error| {
            tracing::warn!(error = %error, "fleet telemetry rate lock failed");
            reject(StatusCode::SERVICE_UNAVAILABLE, "collector unavailable")
        })?;
    let recent: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM fleet_events \
         WHERE install_id = $1 AND received_at > now() - interval '1 minute'",
    )
    .bind(&accepted.install_id)
    .fetch_one(&mut *tx)
    .await
    .map_err(|error| {
        tracing::warn!(error = %error, "fleet telemetry rate query failed");
        reject(StatusCode::SERVICE_UNAVAILABLE, "collector unavailable")
    })?;
    if recent >= MAX_EVENTS_PER_MINUTE {
        return Err(reject(StatusCode::TOO_MANY_REQUESTS, "install rate cap"));
    }

    let heartbeat = (accepted.event_type == "hsm.heartbeat").then(|| accepted.payload.clone());
    sqlx::query(
        "INSERT INTO fleet_installs \
             (install_id, app_version, os, arch, \"binary\", last_event_type, last_heartbeat, event_count) \
         VALUES ($1, $2, $3, $4, $5, $6, $7, 1) \
         ON CONFLICT (install_id) DO UPDATE SET \
             last_seen_at = now(), \
             app_version = EXCLUDED.app_version, \
             os = EXCLUDED.os, \
             arch = EXCLUDED.arch, \
             \"binary\" = COALESCE(EXCLUDED.\"binary\", fleet_installs.\"binary\"), \
             last_event_type = EXCLUDED.last_event_type, \
             last_heartbeat = COALESCE(EXCLUDED.last_heartbeat, fleet_installs.last_heartbeat), \
             event_count = fleet_installs.event_count + 1",
    )
    .bind(&accepted.install_id)
    .bind(&accepted.app_version)
    .bind(&accepted.os)
    .bind(&accepted.arch)
    .bind(&accepted.binary)
    .bind(&accepted.event_type)
    .bind(heartbeat)
    .execute(&mut *tx)
    .await
    .map_err(|error| {
        tracing::warn!(error = %error, "fleet_installs upsert failed");
        reject(StatusCode::SERVICE_UNAVAILABLE, "collector unavailable")
    })?;
    sqlx::query(
        "INSERT INTO fleet_events (install_id, category, event_type, app_version, envelope) \
         VALUES ($1, $2, $3, $4, $5)",
    )
    .bind(&accepted.install_id)
    .bind(&accepted.category)
    .bind(&accepted.event_type)
    .bind(&accepted.app_version)
    .bind(&envelope)
    .execute(&mut *tx)
    .await
    .map_err(|error| {
        tracing::warn!(error = %error, "fleet_events insert failed");
        reject(StatusCode::SERVICE_UNAVAILABLE, "collector unavailable")
    })?;
    tx.commit().await.map_err(|error| {
        tracing::warn!(error = %error, "fleet telemetry commit failed");
        reject(StatusCode::SERVICE_UNAVAILABLE, "collector unavailable")
    })?;
    Ok(StatusCode::ACCEPTED)
}

fn constant_time_eq(a: &[u8], b: &[u8]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    a.iter().zip(b).fold(0u8, |acc, (x, y)| acc | (x ^ y)) == 0
}

/// The subset of `hsm.telemetry.v1` the collector keys on. Everything else
/// stays inside the stored envelope.
struct ParsedEnvelope {
    install_id: String,
    category: String,
    event_type: String,
    app_version: Option<String>,
    os: Option<String>,
    arch: Option<String>,
    binary: Option<String>,
    payload: Value,
}

impl ParsedEnvelope {
    fn parse(envelope: &Value) -> Result<Self, &'static str> {
        let object = envelope.as_object().ok_or("envelope must be an object")?;
        if object.get("schema").and_then(Value::as_str) != Some(ENVELOPE_SCHEMA) {
            return Err("unsupported envelope schema");
        }
        let install_id = short_text(object.get("install_id"), 64)
            .filter(|value| valid_install_id(value))
            .ok_or("install_id must be a UUID")?;
        let category = short_text(object.get("category"), 64).ok_or("category is required")?;
        let event_type =
            short_text(object.get("event_type"), 128).ok_or("event_type is required")?;
        if !event_type
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'.' | b'_' | b'-'))
        {
            return Err("event_type must be a dotted identifier");
        }
        let payload = object.get("payload").cloned().unwrap_or_else(|| json!({}));
        Ok(Self {
            install_id,
            category,
            event_type,
            app_version: short_text(object.get("app_version"), 64),
            os: short_text(object.get("os"), 32),
            arch: short_text(object.get("arch"), 32),
            binary: short_text(object.get("binary"), 64),
            payload,
        })
    }
}

#[derive(Deserialize)]
struct FleetQuery {
    limit: Option<i64>,
}

/// Operator read: one row per install, newest activity first, plus totals.
async fn fleet(
    State(state): State<ConsoleState>,
    Query(query): Query<FleetQuery>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let Some(pool) = state
        .company_db_read_only
        .as_ref()
        .or(state.company_db.as_ref())
    else {
        return Err(reject(
            StatusCode::SERVICE_UNAVAILABLE,
            "collector database unavailable",
        ));
    };
    let limit = query.limit.unwrap_or(200).clamp(1, 1000);
    let rows = sqlx::query(
        "SELECT install_id, first_seen_at, last_seen_at, app_version, os, arch, \"binary\", \
                last_event_type, last_heartbeat, event_count \
         FROM fleet_installs ORDER BY last_seen_at DESC LIMIT $1",
    )
    .bind(limit)
    .fetch_all(pool)
    .await
    .map_err(|error| {
        tracing::warn!(error = %error, "fleet read failed");
        reject(StatusCode::SERVICE_UNAVAILABLE, "collector unavailable")
    })?;
    use sqlx::Row as _;
    let installs: Vec<Value> = rows
        .iter()
        .map(|row| {
            json!({
                "install_id": row.get::<String, _>("install_id"),
                "first_seen_at": row.get::<chrono::DateTime<chrono::Utc>, _>("first_seen_at"),
                "last_seen_at": row.get::<chrono::DateTime<chrono::Utc>, _>("last_seen_at"),
                "app_version": row.get::<Option<String>, _>("app_version"),
                "os": row.get::<Option<String>, _>("os"),
                "arch": row.get::<Option<String>, _>("arch"),
                "binary": row.get::<Option<String>, _>("binary"),
                "last_event_type": row.get::<Option<String>, _>("last_event_type"),
                "last_heartbeat": row.get::<Option<Value>, _>("last_heartbeat"),
                "event_count": row.get::<i64, _>("event_count"),
            })
        })
        .collect();
    let (total_installs, active_24h, events_24h): (i64, i64, i64) = sqlx::query_as(
        "SELECT (SELECT count(*) FROM fleet_installs), \
                (SELECT count(*) FROM fleet_installs WHERE last_seen_at > now() - interval '24 hours'), \
                (SELECT count(*) FROM fleet_events WHERE received_at > now() - interval '24 hours')",
    )
    .fetch_one(pool)
    .await
    .map_err(|error| {
        tracing::warn!(error = %error, "fleet totals failed");
        reject(StatusCode::SERVICE_UNAVAILABLE, "collector unavailable")
    })?;
    Ok(Json(json!({
        "schema": "hsm.fleet_telemetry.summary.v1",
        "collector": ingest_enabled(),
        "totals": {
            "installs": total_installs,
            "active_24h": active_24h,
            "events_24h": events_24h,
        },
        "installs": installs,
    })))
}

/// Reporter side. Returns `None` (and spawns nothing) unless the opt-in
/// telemetry client is enabled, so a default install never runs this task.
pub fn spawn_heartbeat(pool: PgPool) -> Option<tokio::task::JoinHandle<()>> {
    let client = crate::telemetry::client();
    if !client.is_enabled() {
        return None;
    }
    let interval = std::env::var("HSM_TELEMETRY_HEARTBEAT_SECS")
        .ok()
        .and_then(|value| value.trim().parse::<u64>().ok())
        .unwrap_or(DEFAULT_HEARTBEAT_SECS)
        .max(MIN_HEARTBEAT_SECS);
    let started = std::time::Instant::now();
    Some(tokio::spawn(async move {
        let mut ticker = tokio::time::interval(Duration::from_secs(interval));
        ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        // The first tick fires immediately: one heartbeat at boot, then every interval.
        loop {
            ticker.tick().await;
            let payload = heartbeat_payload(&pool, started.elapsed(), interval).await;
            client.record_technical("hsm.heartbeat", payload);
        }
    }))
}

/// Health and counters only. Adding a field here means adding it to
/// docs/company-os/TELEMETRY.md in the same change.
async fn heartbeat_payload(pool: &PgPool, uptime: Duration, interval_secs: u64) -> Value {
    let postgres_ok = sqlx::query_scalar::<_, i32>("SELECT 1")
        .fetch_one(pool)
        .await
        .is_ok();
    let runs = if postgres_ok {
        match sqlx::query_as::<_, (String, i64)>(
            "SELECT status::text, count(*) FROM agent_runs \
             WHERE started_at > now() - make_interval(secs => $1) GROUP BY 1",
        )
        .bind(interval_secs as f64)
        .fetch_all(pool)
        .await
        {
            Ok(rows) => Value::Object(
                rows.into_iter()
                    .map(|(status, count)| (status, Value::from(count)))
                    .collect(),
            ),
            Err(error) => {
                tracing::warn!(%error, "fleet heartbeat run counts unavailable");
                Value::Null
            }
        }
    } else {
        Value::Null
    };
    // Supervision detail carries worker names and instance ids; the heartbeat
    // keeps only the aggregate verdict and the counts.
    let supervision = crate::company_os::worker_supervisor::health_json();
    let workers = json!({
        "status": supervision.get("status").cloned().unwrap_or(Value::Null),
        "registered": supervision.get("registered_worker_count").cloned().unwrap_or(Value::Null),
        "failing": supervision
            .get("failing_workers")
            .and_then(Value::as_array)
            .map(Vec::len)
            .unwrap_or(0),
    });
    json!({
        "uptime_seconds": uptime.as_secs(),
        "interval_seconds": interval_secs,
        "postgres_ok": postgres_ok,
        "workers": workers,
        "runs_by_status": runs,
        "companion": std::env::var("HSM_COMPANY_OS_COMPANION").ok(),
        "profile": std::env::var("COMPANY_OS_PROFILE").ok(),
        "image_digest": std::env::var("COMPANY_OS_IMAGE").ok().and_then(|image| {
            image.split_once("@sha256:").map(|(_, digest)| format!("sha256:{}", &digest[..digest.len().min(16)]))
        }),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn heartbeat_distinguishes_an_empty_interval_from_unavailable_counts(pool: PgPool) {
        let session = sqlx::postgres::PgPoolOptions::new()
            .max_connections(1)
            .connect_with(pool.connect_options().as_ref().clone())
            .await
            .unwrap();
        sqlx::query("CREATE TEMP TABLE agent_runs (status text, started_at timestamptz)")
            .execute(&session)
            .await
            .unwrap();
        let empty = heartbeat_payload(&session, Duration::ZERO, 60).await;
        assert_eq!(empty["runs_by_status"], json!({}));

        sqlx::query("ALTER TABLE pg_temp.agent_runs DROP COLUMN status")
            .execute(&session)
            .await
            .unwrap();
        let unavailable = heartbeat_payload(&session, Duration::ZERO, 60).await;
        assert_eq!(unavailable["postgres_ok"], true);
        assert_eq!(unavailable.get("runs_by_status"), Some(&Value::Null));
        session.close().await;
    }

    #[test]
    fn ingest_path_matches_the_inventory_visible_router_literal() {
        assert_eq!(INGEST_PATH, "/api/company/telemetry/v1/ingest");
    }

    fn envelope(overrides: Value) -> Value {
        let mut base = json!({
            "schema": "hsm.telemetry.v1",
            "category": "technical_usage",
            "event_type": "hsm.heartbeat",
            "timestamp_rfc3339": "2026-09-17T00:00:00.000Z",
            "session_id": "s",
            "install_id": "7c9e6679-7425-40de-944b-e07fc1f90ae7",
            "app_version": "0.1.0",
            "os": "macos",
            "arch": "aarch64",
            "payload": {"postgres_ok": true}
        });
        if let (Some(target), Some(source)) = (base.as_object_mut(), overrides.as_object()) {
            for (key, value) in source {
                target.insert(key.clone(), value.clone());
            }
        }
        base
    }

    #[test]
    fn parses_a_well_formed_envelope() {
        let parsed = ParsedEnvelope::parse(&envelope(json!({}))).expect("valid envelope");
        assert_eq!(parsed.install_id, "7c9e6679-7425-40de-944b-e07fc1f90ae7");
        assert_eq!(parsed.event_type, "hsm.heartbeat");
        assert_eq!(parsed.app_version.as_deref(), Some("0.1.0"));
        assert_eq!(parsed.payload, json!({"postgres_ok": true}));
    }

    #[test]
    fn rejects_wrong_schema_bad_install_id_and_odd_event_types() {
        assert_eq!(
            ParsedEnvelope::parse(&envelope(json!({"schema": "hsm.telemetry.v2"}))).err(),
            Some("unsupported envelope schema")
        );
        assert_eq!(
            ParsedEnvelope::parse(&envelope(json!({"install_id": "not-a-uuid"}))).err(),
            Some("install_id must be a UUID")
        );
        assert_eq!(
            ParsedEnvelope::parse(&envelope(json!({"event_type": "drop table; --"}))).err(),
            Some("event_type must be a dotted identifier")
        );
        assert_eq!(
            ParsedEnvelope::parse(&json!([1, 2])).err(),
            Some("envelope must be an object")
        );
    }

    #[test]
    fn oversized_text_fields_are_dropped_not_stored() {
        let long = "x".repeat(65);
        let parsed = ParsedEnvelope::parse(&envelope(json!({"app_version": long}))).expect("valid");
        assert_eq!(parsed.app_version, None);
    }

    #[test]
    fn constant_time_eq_compares_content_not_prefix() {
        assert!(constant_time_eq(b"abc", b"abc"));
        assert!(!constant_time_eq(b"abc", b"abd"));
        assert!(!constant_time_eq(b"abc", b"ab"));
    }
}
