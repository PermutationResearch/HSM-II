//! Proactive Human-in-the-Loop (HITL) scheduling with override learning.
//!
//! The OS decides: "should I pause and surface this action to the human, or proceed autonomously?"
//!
//! Decision flow:
//!   1. Agent calls `POST .../hitl/should-pause` with action_kind + risk_score.
//!   2. Scheduler checks the preference for (user_ref, action_kind):
//!      - mode=auto        → never pause
//!      - mode=always_ask  → always pause
//!      - mode=ask         → pause if risk_score >= risk_threshold
//!   3. Human sees the action (or not). If they override, agent calls
//!      `POST .../hitl/record-override`.
//!   4. After 3 consecutive same-direction overrides the preference auto-flips.
//!
//! Supported action_kinds:
//!   tool_execution | memory_write | agent_spawn | external_api_call
//!   data_delete    | budget_commit | role_change | workflow_transition

use axum::{
    extract::{Path, Query, State},
    http::StatusCode,
    routing::{get, post},
    Json, Router,
};
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sqlx::PgPool;
use uuid::Uuid;

use crate::console::ConsoleState;

// ---------------------------------------------------------------------------
// Constants
// ---------------------------------------------------------------------------

/// After this many consecutive same-direction overrides the preference flips.
const CONSECUTIVE_FLIP_THRESHOLD: i32 = 3;

/// Confidence increment per confirmed override, decrement on direction change.
const CONFIDENCE_INCREMENT: f64 = 0.1;
const CONFIDENCE_DECREMENT: f64 = 0.15;

// ---------------------------------------------------------------------------
// DB rows
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, sqlx::FromRow, Serialize)]
pub struct PreferenceRow {
    pub id: Uuid,
    pub company_id: Uuid,
    pub user_ref: String,
    pub action_kind: String,
    pub mode: String,
    pub risk_threshold: f64,
    pub override_count: i32,
    pub last_override_direction: Option<String>,
    pub confidence: f64,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

#[derive(Debug, Clone, sqlx::FromRow, Serialize)]
pub struct OverrideEventRow {
    pub id: Uuid,
    pub company_id: Uuid,
    pub user_ref: String,
    pub action_kind: String,
    pub os_decision: String,
    pub human_override: String,
    pub direction: String,
    pub context: sqlx::types::Json<Value>,
    pub workflow_id: Option<Uuid>,
    pub created_at: DateTime<Utc>,
}

// ---------------------------------------------------------------------------
// Request / response shapes
// ---------------------------------------------------------------------------

#[derive(Debug, Deserialize)]
#[allow(dead_code)]
pub struct ShouldPauseBody {
    pub company_id: Uuid,
    pub user_ref: String,
    pub action_kind: String,
    /// Risk score 0.0–1.0 assigned by the calling agent.
    #[serde(default)]
    pub risk_score: f64,
    /// Optional context for logging / transparency (passed through to override events).
    #[serde(default)]
    pub context: Value,
}
// context field intentionally kept for forward-compatibility with override recording

#[derive(Debug, Serialize)]
pub struct ShouldPauseResponse {
    pub should_pause: bool,
    pub reason: String,
    pub mode: String,
    pub risk_threshold: f64,
    pub risk_score: f64,
    pub confidence: f64,
}

#[derive(Debug, Deserialize)]
pub struct RecordOverrideBody {
    pub company_id: Uuid,
    pub user_ref: String,
    pub action_kind: String,
    /// What the OS decided: "proceed" | "pause"
    pub os_decision: String,
    /// What the human did: "confirmed" | "blocked" | "modified"
    pub human_override: String,
    #[serde(default)]
    pub context: Value,
    pub workflow_id: Option<Uuid>,
}

#[derive(Debug, Serialize)]
pub struct RecordOverrideResponse {
    pub event_id: Uuid,
    pub direction: String,
    pub preference_updated: bool,
    pub new_mode: Option<String>,
    pub new_override_count: i32,
    pub new_confidence: f64,
}

#[derive(Debug, Deserialize)]
pub struct PreferenceQuery {
    pub company_id: Uuid,
    pub user_ref: String,
}

#[derive(Debug, Deserialize)]
pub struct SetPreferenceBody {
    pub company_id: Uuid,
    pub user_ref: String,
    pub action_kind: String,
    /// "auto" | "ask" | "always_ask"
    pub mode: String,
    #[serde(default = "default_risk_threshold")]
    pub risk_threshold: f64,
    pub reset_learning: Option<bool>,
}

fn default_risk_threshold() -> f64 {
    0.5
}

// ---------------------------------------------------------------------------
// Router
// ---------------------------------------------------------------------------

pub fn router() -> Router<ConsoleState> {
    Router::new()
        .route("/api/company/hitl/should-pause", post(should_pause))
        .route("/api/company/hitl/record-override", post(record_override))
        .route(
            "/api/company/hitl/preferences",
            get(list_preferences).post(set_preference),
        )
        .route(
            "/api/company/hitl/preferences/:id",
            get(get_preference).put(update_preference),
        )
        .route("/api/company/hitl/override-history", get(override_history))
}

// ---------------------------------------------------------------------------
// Handlers
// ---------------------------------------------------------------------------

/// Core decision endpoint — called by agents before taking an action.
async fn should_pause(
    State(st): State<ConsoleState>,
    Json(body): Json<ShouldPauseBody>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let pool = require_pool(&st)?;

    validate_action_kind(&body.action_kind)?;
    let risk_score = body.risk_score.clamp(0.0, 1.0);

    let pref =
        get_or_default_preference(pool, body.company_id, &body.user_ref, &body.action_kind).await?;

    let (should_pause, reason) = decide(&pref, risk_score);

    Ok(Json(json!(ShouldPauseResponse {
        should_pause,
        reason,
        mode: pref.mode,
        risk_threshold: pref.risk_threshold,
        risk_score,
        confidence: pref.confidence,
    })))
}

/// Record a human override and trigger preference learning.
async fn record_override(
    State(st): State<ConsoleState>,
    Json(body): Json<RecordOverrideBody>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let pool = require_pool(&st)?;

    validate_action_kind(&body.action_kind)?;
    validate_os_decision(&body.os_decision)?;
    validate_human_override(&body.human_override)?;

    let direction = compute_direction(&body.os_decision, &body.human_override);

    // Insert override event
    let event_id: Uuid = sqlx::query_scalar(
        r#"
        INSERT INTO hitl_override_events
            (company_id, user_ref, action_kind, os_decision, human_override, direction, context, workflow_id)
        VALUES ($1,$2,$3,$4,$5,$6,$7,$8)
        RETURNING id
        "#,
    )
    .bind(body.company_id)
    .bind(&body.user_ref)
    .bind(&body.action_kind)
    .bind(&body.os_decision)
    .bind(&body.human_override)
    .bind(&direction)
    .bind(&body.context)
    .bind(body.workflow_id)
    .fetch_one(pool)
    .await
    .map_err(db_err)?;

    // Load or create the preference, then apply learning
    let pref =
        get_or_default_preference(pool, body.company_id, &body.user_ref, &body.action_kind).await?;
    let (new_count, new_mode, new_confidence, preference_updated) =
        apply_learning(pool, &pref, &direction, body.company_id).await?;

    Ok(Json(json!(RecordOverrideResponse {
        event_id,
        direction,
        preference_updated,
        new_mode,
        new_override_count: new_count,
        new_confidence,
    })))
}

async fn list_preferences(
    State(st): State<ConsoleState>,
    Query(q): Query<PreferenceQuery>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let pool = require_pool(&st)?;

    let rows = sqlx::query_as::<_, PreferenceRow>(
        r#"
        SELECT id, company_id, user_ref, action_kind, mode, risk_threshold,
               override_count, last_override_direction, confidence, created_at, updated_at
        FROM hitl_preferences
        WHERE company_id = $1 AND user_ref = $2
        ORDER BY action_kind
        "#,
    )
    .bind(q.company_id)
    .bind(q.user_ref)
    .fetch_all(pool)
    .await
    .map_err(db_err)?;

    Ok(Json(json!({ "preferences": rows, "total": rows.len() })))
}

async fn get_preference(
    State(st): State<ConsoleState>,
    Path(id): Path<Uuid>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let pool = require_pool(&st)?;

    let row = sqlx::query_as::<_, PreferenceRow>(
        r#"
        SELECT id, company_id, user_ref, action_kind, mode, risk_threshold,
               override_count, last_override_direction, confidence, created_at, updated_at
        FROM hitl_preferences WHERE id = $1
        "#,
    )
    .bind(id)
    .fetch_optional(pool)
    .await
    .map_err(db_err)?
    .ok_or_else(|| not_found("preference not found"))?;

    Ok(Json(json!(row)))
}

async fn set_preference(
    State(st): State<ConsoleState>,
    Json(body): Json<SetPreferenceBody>,
) -> Result<(StatusCode, Json<Value>), (StatusCode, Json<Value>)> {
    let pool = require_pool(&st)?;

    validate_action_kind(&body.action_kind)?;
    validate_mode(&body.mode)?;

    let reset = body.reset_learning.unwrap_or(false);
    let risk_threshold = body.risk_threshold.clamp(0.0, 1.0);

    let row = sqlx::query_as::<_, PreferenceRow>(
        r#"
        INSERT INTO hitl_preferences
            (company_id, user_ref, action_kind, mode, risk_threshold,
             override_count, last_override_direction, confidence)
        VALUES ($1,$2,$3,$4,$5,0,NULL,0.5)
        ON CONFLICT (company_id, user_ref, action_kind)
        DO UPDATE SET
            mode           = EXCLUDED.mode,
            risk_threshold = EXCLUDED.risk_threshold,
            override_count = CASE WHEN $6 THEN 0 ELSE hitl_preferences.override_count END,
            last_override_direction = CASE WHEN $6 THEN NULL ELSE hitl_preferences.last_override_direction END,
            confidence     = CASE WHEN $6 THEN 0.5 ELSE hitl_preferences.confidence END,
            updated_at     = NOW()
        RETURNING
            id, company_id, user_ref, action_kind, mode, risk_threshold,
            override_count, last_override_direction, confidence, created_at, updated_at
        "#,
    )
    .bind(body.company_id)
    .bind(body.user_ref)
    .bind(body.action_kind)
    .bind(body.mode)
    .bind(risk_threshold)
    .bind(reset)
    .fetch_one(pool)
    .await
    .map_err(db_err)?;

    Ok((StatusCode::OK, Json(json!(row))))
}

#[derive(Debug, Deserialize)]
pub struct UpdatePreferenceBody {
    pub mode: Option<String>,
    pub risk_threshold: Option<f64>,
}

async fn update_preference(
    State(st): State<ConsoleState>,
    Path(id): Path<Uuid>,
    Json(body): Json<UpdatePreferenceBody>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let pool = require_pool(&st)?;

    if let Some(ref m) = body.mode {
        validate_mode(m)?;
    }

    let row = sqlx::query_as::<_, PreferenceRow>(
        r#"
        UPDATE hitl_preferences SET
            mode           = COALESCE($2, mode),
            risk_threshold = COALESCE($3, risk_threshold),
            updated_at     = NOW()
        WHERE id = $1
        RETURNING
            id, company_id, user_ref, action_kind, mode, risk_threshold,
            override_count, last_override_direction, confidence, created_at, updated_at
        "#,
    )
    .bind(id)
    .bind(body.mode)
    .bind(body.risk_threshold)
    .fetch_optional(pool)
    .await
    .map_err(db_err)?
    .ok_or_else(|| not_found("preference not found"))?;

    Ok(Json(json!(row)))
}

#[derive(Debug, Deserialize)]
pub struct OverrideHistoryQuery {
    pub company_id: Uuid,
    pub user_ref: String,
    pub action_kind: Option<String>,
    #[serde(default = "default_limit")]
    pub limit: i64,
}

fn default_limit() -> i64 {
    50
}

async fn override_history(
    State(st): State<ConsoleState>,
    Query(q): Query<OverrideHistoryQuery>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let pool = require_pool(&st)?;

    let rows = sqlx::query_as::<_, OverrideEventRow>(
        r#"
        SELECT id, company_id, user_ref, action_kind, os_decision, human_override,
               direction, context,
               workflow_id, created_at
        FROM hitl_override_events
        WHERE company_id = $1
          AND user_ref   = $2
          AND ($3::TEXT IS NULL OR action_kind = $3)
        ORDER BY created_at DESC
        LIMIT $4
        "#,
    )
    .bind(q.company_id)
    .bind(q.user_ref)
    .bind(q.action_kind)
    .bind(q.limit)
    .fetch_all(pool)
    .await
    .map_err(db_err)?;

    Ok(Json(json!({ "events": rows, "total": rows.len() })))
}

// ---------------------------------------------------------------------------
// Core decision logic
// ---------------------------------------------------------------------------

fn decide(pref: &PreferenceRow, risk_score: f64) -> (bool, String) {
    match pref.mode.as_str() {
        "auto" => (false, "mode=auto: always proceed".into()),
        "always_ask" => (true, "mode=always_ask: always surface to human".into()),
        _ => {
            // mode=ask (default)
            if risk_score >= pref.risk_threshold {
                (
                    true,
                    format!(
                        "mode=ask: risk_score={:.2} >= threshold={:.2}",
                        risk_score, pref.risk_threshold
                    ),
                )
            } else {
                (
                    false,
                    format!(
                        "mode=ask: risk_score={:.2} < threshold={:.2}",
                        risk_score, pref.risk_threshold
                    ),
                )
            }
        }
    }
}

/// Determine which direction this override pushes the preference.
///
/// - If OS said "proceed" and human blocked/modified → human wants MORE pausing → toward_ask
/// - If OS said "pause"  and human confirmed         → human wants LESS pausing → toward_auto
/// - If OS said "proceed" and human confirmed        → no conflict → toward_auto (reinforces auto)
/// - If OS said "pause"  and human blocked/modified  → toward_ask (human wanted to pause but also change)
fn compute_direction(os_decision: &str, human_override: &str) -> String {
    match (os_decision, human_override) {
        ("proceed", "blocked") | ("proceed", "modified") => "toward_ask".into(),
        ("pause", "confirmed") => "toward_auto".into(),
        ("proceed", "confirmed") => "toward_auto".into(),
        ("pause", "blocked") | ("pause", "modified") => "toward_ask".into(),
        _ => "toward_ask".into(), // safe default
    }
}

/// Apply the learning update to the preference row.
///
/// Returns (new_count, new_mode, new_confidence, did_flip).
async fn apply_learning(
    pool: &PgPool,
    pref: &PreferenceRow,
    direction: &str,
    company_id: Uuid,
) -> Result<(i32, Option<String>, f64, bool), (StatusCode, Json<Value>)> {
    let same_direction = pref
        .last_override_direction
        .as_deref()
        .map(|d| d == direction)
        .unwrap_or(false);

    let new_count = if same_direction {
        pref.override_count + 1
    } else {
        1
    };

    let confidence_delta = if same_direction {
        CONFIDENCE_INCREMENT
    } else {
        -CONFIDENCE_DECREMENT
    };
    let new_confidence = (pref.confidence + confidence_delta).clamp(0.0, 1.0);

    // Check if we should auto-flip the mode
    let (new_mode, preference_updated) = if new_count >= CONSECUTIVE_FLIP_THRESHOLD {
        let flipped = match pref.mode.as_str() {
            "auto" => {
                if direction == "toward_ask" {
                    Some("ask".to_string())
                } else {
                    None
                }
            }
            "ask" => match direction {
                "toward_auto" => Some("auto".to_string()),
                "toward_ask" => Some("always_ask".to_string()),
                _ => None,
            },
            "always_ask" => {
                if direction == "toward_auto" {
                    Some("ask".to_string())
                } else {
                    None
                }
            }
            _ => None,
        };
        (flipped, true)
    } else {
        (None, false)
    };

    // Persist the update
    let mode_to_write = new_mode.as_deref().unwrap_or(&pref.mode);

    sqlx::query(
        r#"
        INSERT INTO hitl_preferences
            (company_id, user_ref, action_kind, mode, risk_threshold,
             override_count, last_override_direction, confidence)
        VALUES ($1,$2,$3,$4,$5,$6,$7,$8)
        ON CONFLICT (company_id, user_ref, action_kind) DO UPDATE SET
            mode                    = $4,
            override_count          = $6,
            last_override_direction = $7,
            confidence              = $8,
            updated_at              = NOW()
        "#,
    )
    .bind(company_id)
    .bind(&pref.user_ref)
    .bind(&pref.action_kind)
    .bind(mode_to_write)
    .bind(pref.risk_threshold)
    .bind(new_count)
    .bind(direction)
    .bind(new_confidence)
    .execute(pool)
    .await
    .map_err(db_err)?;

    Ok((new_count, new_mode, new_confidence, preference_updated))
}

// ---------------------------------------------------------------------------
// Helpers
// ---------------------------------------------------------------------------

/// Fetch existing preference or return an in-memory default (mode=ask, threshold=0.5).
async fn get_or_default_preference(
    pool: &PgPool,
    company_id: Uuid,
    user_ref: &str,
    action_kind: &str,
) -> Result<PreferenceRow, (StatusCode, Json<Value>)> {
    let row = sqlx::query_as::<_, PreferenceRow>(
        r#"
        SELECT id, company_id, user_ref, action_kind, mode, risk_threshold,
               override_count, last_override_direction, confidence, created_at, updated_at
        FROM hitl_preferences
        WHERE company_id = $1 AND user_ref = $2 AND action_kind = $3
        "#,
    )
    .bind(company_id)
    .bind(user_ref)
    .bind(action_kind)
    .fetch_optional(pool)
    .await
    .map_err(db_err)?;

    Ok(row.unwrap_or_else(|| PreferenceRow {
        id: Uuid::nil(),
        company_id,
        user_ref: user_ref.to_string(),
        action_kind: action_kind.to_string(),
        mode: "ask".to_string(),
        risk_threshold: 0.5,
        override_count: 0,
        last_override_direction: None,
        confidence: 0.5,
        created_at: Utc::now(),
        updated_at: Utc::now(),
    }))
}

fn validate_action_kind(kind: &str) -> Result<(), (StatusCode, Json<Value>)> {
    const VALID: &[&str] = &[
        "tool_execution",
        "memory_write",
        "agent_spawn",
        "external_api_call",
        "data_delete",
        "budget_commit",
        "role_change",
        "workflow_transition",
    ];
    if VALID.contains(&kind) {
        Ok(())
    } else {
        Err((
            StatusCode::BAD_REQUEST,
            Json(json!({
                "error": format!("invalid action_kind '{}'; must be one of: {}", kind, VALID.join(", "))
            })),
        ))
    }
}

fn validate_mode(mode: &str) -> Result<(), (StatusCode, Json<Value>)> {
    match mode {
        "auto" | "ask" | "always_ask" => Ok(()),
        _ => Err((
            StatusCode::BAD_REQUEST,
            Json(json!({ "error": "mode must be 'auto', 'ask', or 'always_ask'" })),
        )),
    }
}

fn validate_os_decision(d: &str) -> Result<(), (StatusCode, Json<Value>)> {
    match d {
        "proceed" | "pause" => Ok(()),
        _ => Err((
            StatusCode::BAD_REQUEST,
            Json(json!({ "error": "os_decision must be 'proceed' or 'pause'" })),
        )),
    }
}

fn validate_human_override(h: &str) -> Result<(), (StatusCode, Json<Value>)> {
    match h {
        "confirmed" | "blocked" | "modified" => Ok(()),
        _ => Err((
            StatusCode::BAD_REQUEST,
            Json(
                json!({ "error": "human_override must be 'confirmed', 'blocked', or 'modified'" }),
            ),
        )),
    }
}

fn require_pool(st: &ConsoleState) -> Result<&PgPool, (StatusCode, Json<Value>)> {
    st.company_db.as_ref().ok_or_else(|| {
        (
            StatusCode::SERVICE_UNAVAILABLE,
            Json(json!({ "error": "Company OS database not configured" })),
        )
    })
}

fn db_err(e: sqlx::Error) -> (StatusCode, Json<Value>) {
    (
        StatusCode::INTERNAL_SERVER_ERROR,
        Json(json!({ "error": e.to_string() })),
    )
}

fn not_found(msg: &str) -> (StatusCode, Json<Value>) {
    (StatusCode::NOT_FOUND, Json(json!({ "error": msg })))
}
