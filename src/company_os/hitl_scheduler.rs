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
    Json, Router,
    extract::{Extension, Path, Query, State},
    http::{HeaderMap, StatusCode},
    routing::{get, post},
};
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sqlx::{PgPool, Postgres, Transaction};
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
    #[serde(rename = "user_ref")]
    pub _user_ref: String,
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
    #[serde(rename = "user_ref")]
    pub _user_ref: String,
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
    Extension(admission): Extension<super::http_api::VerifiedMutationAdmission>,
    Json(body): Json<ShouldPauseBody>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    admission.require_company(body.company_id)?;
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
    headers: HeaderMap,
    Json(body): Json<RecordOverrideBody>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let pool = require_pool(&st)?;

    validate_action_kind(&body.action_kind)?;
    validate_os_decision(&body.os_decision)?;
    validate_human_override(&body.human_override)?;

    let direction = compute_direction(&body.os_decision, &body.human_override);
    let mut tx = pool.begin().await.map_err(db_err)?;
    super::http_api::lock_mutation_authority_tx(
        &mut tx,
        body.company_id,
        super::work_package_governance::SCOPE_POLICY,
    )
    .await?;
    let (actor, governance) = super::tool_catalog::require_governed_principal_tx(
        &mut tx,
        body.company_id,
        &headers,
        super::work_package_governance::SCOPE_POLICY,
    )
    .await?;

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
    .bind(&actor)
    .bind(&body.action_kind)
    .bind(&body.os_decision)
    .bind(&body.human_override)
    .bind(&direction)
    .bind(&body.context)
    .bind(body.workflow_id)
    .fetch_one(&mut *tx)
    .await
    .map_err(db_err)?;

    // Load or create the preference, then apply learning
    let pref =
        get_or_default_preference_tx(&mut tx, body.company_id, &actor, &body.action_kind).await?;
    let (new_count, new_mode, new_confidence, preference_updated) =
        apply_learning_tx(&mut tx, &pref, &direction, body.company_id).await?;

    super::tool_catalog::record_governed_receipt_tx(
        &mut tx,
        body.company_id,
        &actor,
        "hitl_override_recorded",
        "hitl_override",
        &event_id.to_string(),
        json!({
            "action_kind": body.action_kind,
            "direction": direction,
            "workflow_id": body.workflow_id,
        }),
        &governance,
    )
    .await?;
    tx.commit().await.map_err(db_err)?;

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
    headers: HeaderMap,
    Json(body): Json<SetPreferenceBody>,
) -> Result<(StatusCode, Json<Value>), (StatusCode, Json<Value>)> {
    let pool = require_pool(&st)?;

    validate_action_kind(&body.action_kind)?;
    validate_mode(&body.mode)?;

    let reset = body.reset_learning.unwrap_or(false);
    let risk_threshold = body.risk_threshold.clamp(0.0, 1.0);
    let mut tx = pool.begin().await.map_err(db_err)?;
    super::http_api::lock_mutation_authority_tx(
        &mut tx,
        body.company_id,
        super::work_package_governance::SCOPE_POLICY,
    )
    .await?;
    let (actor, governance) = super::tool_catalog::require_governed_principal_tx(
        &mut tx,
        body.company_id,
        &headers,
        super::work_package_governance::SCOPE_POLICY,
    )
    .await?;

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
    .bind(&actor)
    .bind(body.action_kind)
    .bind(body.mode)
    .bind(risk_threshold)
    .bind(reset)
    .fetch_one(&mut *tx)
    .await
    .map_err(db_err)?;

    super::tool_catalog::record_governed_receipt_tx(
        &mut tx,
        body.company_id,
        &actor,
        "hitl_preference_set",
        "hitl_preference",
        &row.id.to_string(),
        json!({"action_kind": row.action_kind, "mode": row.mode, "risk_threshold": row.risk_threshold}),
        &governance,
    )
    .await?;
    tx.commit().await.map_err(db_err)?;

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
    headers: HeaderMap,
    Json(body): Json<UpdatePreferenceBody>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let pool = require_pool(&st)?;

    if let Some(ref m) = body.mode {
        validate_mode(m)?;
    }

    let mut tx = pool.begin().await.map_err(db_err)?;
    // Tenant resolution happens WITHOUT a row lock so the canonical authority
    // lock can be taken first — the lock order must stay canonical -> rows
    // everywhere, or this route could cycle with a canonical-first writer
    // upserting the same preference row. company_id is immutable on the row,
    // so the unlocked pre-read cannot resolve a different tenant than the
    // FOR UPDATE re-read below.
    let (company_id, _): (Uuid, String) =
        sqlx::query_as("SELECT company_id,user_ref FROM hitl_preferences WHERE id=$1")
            .bind(id)
            .fetch_optional(&mut *tx)
            .await
            .map_err(db_err)?
            .ok_or_else(|| not_found("preference not found"))?;
    super::http_api::lock_mutation_authority_tx(
        &mut tx,
        company_id,
        super::work_package_governance::SCOPE_POLICY,
    )
    .await?;
    let (company_id, user_ref): (Uuid, String) =
        sqlx::query_as("SELECT company_id,user_ref FROM hitl_preferences WHERE id=$1 FOR UPDATE")
            .bind(id)
            .fetch_optional(&mut *tx)
            .await
            .map_err(db_err)?
            .ok_or_else(|| not_found("preference not found"))?;
    let (actor, governance) = super::tool_catalog::require_governed_principal_tx(
        &mut tx,
        company_id,
        &headers,
        super::work_package_governance::SCOPE_POLICY,
    )
    .await?;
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
    .fetch_optional(&mut *tx)
    .await
    .map_err(db_err)?
    .ok_or_else(|| not_found("preference not found"))?;

    super::tool_catalog::record_governed_receipt_tx(
        &mut tx,
        company_id,
        &actor,
        "hitl_preference_updated",
        "hitl_preference",
        &id.to_string(),
        json!({"user_ref": user_ref, "mode": row.mode, "risk_threshold": row.risk_threshold}),
        &governance,
    )
    .await?;
    tx.commit().await.map_err(db_err)?;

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
async fn apply_learning_tx(
    tx: &mut Transaction<'_, Postgres>,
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
    .execute(&mut **tx)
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

async fn get_or_default_preference_tx(
    tx: &mut Transaction<'_, Postgres>,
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
        FOR UPDATE
        "#,
    )
    .bind(company_id)
    .bind(user_ref)
    .bind(action_kind)
    .fetch_optional(&mut **tx)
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

#[cfg(test)]
mod mutation_authorization_tests {
    use super::*;
    use axum::body::Body;
    use axum::http::{Method, Request};
    use tower::ServiceExt;

    #[sqlx::test(migrations = "./migrations")]
    async fn hitl_mutations_require_verified_principal(pool: PgPool) {
        let company_id: Uuid = sqlx::query_scalar(
            r#"INSERT INTO companies (slug,display_name,metadata)
               VALUES ('hitl-auth-routes','hitl-auth-routes',
                 jsonb_build_object('work_package_policy',jsonb_build_object(
                   'require_principal_token',true,'enforce_delegation',true)))
               RETURNING id"#,
        )
        .fetch_one(&pool)
        .await
        .unwrap();
        let preference_id: Uuid = sqlx::query_scalar(
            r#"INSERT INTO hitl_preferences(company_id,user_ref,action_kind,mode)
               VALUES($1,'operator','tool_execution','ask') RETURNING id"#,
        )
        .bind(company_id)
        .fetch_one(&pool)
        .await
        .unwrap();
        let state = ConsoleState::new(
            std::path::PathBuf::from("/tmp/hsm-hitl-auth-routes"),
            Some(pool),
        );
        let cases = [
            (
                Method::POST,
                "/api/company/hitl/record-override".to_string(),
                json!({
                    "company_id":company_id,"user_ref":"forged-user",
                    "action_kind":"tool_execution","os_decision":"pause",
                    "human_override":"confirmed"
                }),
            ),
            (
                Method::POST,
                "/api/company/hitl/preferences".to_string(),
                json!({
                    "company_id":company_id,"user_ref":"forged-user",
                    "action_kind":"tool_execution","mode":"auto"
                }),
            ),
            (
                Method::PUT,
                format!("/api/company/hitl/preferences/{preference_id}"),
                json!({"mode":"auto"}),
            ),
        ];
        for (method, uri, body) in cases {
            let response = router()
                .with_state(state.clone())
                .oneshot(
                    Request::builder()
                        .method(method)
                        .uri(&uri)
                        .header("content-type", "application/json")
                        .body(Body::from(body.to_string()))
                        .unwrap(),
                )
                .await
                .unwrap();
            assert_eq!(response.status(), StatusCode::UNAUTHORIZED, "{uri}");
        }

        let pool = state.company_db.as_ref().unwrap();
        let owner_id: Uuid = sqlx::query_scalar(
            "INSERT INTO company_agents(company_id,name,role,status) VALUES($1,'owner','owner','active') RETURNING id",
        )
        .bind(company_id)
        .fetch_one(pool)
        .await
        .unwrap();
        let worker_id: Uuid = sqlx::query_scalar(
            "INSERT INTO company_agents(company_id,name,role,status) VALUES($1,'hitl-worker','worker','active') RETURNING id",
        )
        .bind(company_id)
        .fetch_one(pool)
        .await
        .unwrap();
        let token = "hsmp_hitl_route_scope_test_token";
        sqlx::query(
            r#"INSERT INTO company_principal_tokens
               (company_id,principal,token_hash,created_by,principal_kind,principal_id)
               VALUES($1,'hitl-worker',$2,'owner','company_agent',$3)"#,
        )
        .bind(company_id)
        .bind(super::super::work_package_governance::hash_principal_token(
            token,
        ))
        .bind(worker_id)
        .execute(pool)
        .await
        .unwrap();
        let delegation_id: Uuid = sqlx::query_scalar(
            r#"INSERT INTO company_delegations
               (company_id,grantor,grantee,action_scope,expires_at,grantor_kind,grantor_id,grantee_kind,grantee_id)
               VALUES($1,'owner','hitl-worker','company_os:memory',now()+interval '1 hour',
                      'company_agent',$2,'company_agent',$3) RETURNING id"#,
        )
        .bind(company_id)
        .bind(owner_id)
        .bind(worker_id)
        .fetch_one(pool)
        .await
        .unwrap();

        async fn request(
            state: ConsoleState,
            method: Method,
            uri: String,
            token: &str,
            body: Value,
        ) -> StatusCode {
            router()
                .with_state(state)
                .oneshot(
                    Request::builder()
                        .method(method)
                        .uri(uri)
                        .header("content-type", "application/json")
                        .header(
                            super::super::work_package_governance::PRINCIPAL_TOKEN_HEADER,
                            token,
                        )
                        .body(Body::from(body.to_string()))
                        .unwrap(),
                )
                .await
                .unwrap()
                .status()
        }

        let override_body = json!({
            "company_id":company_id,"user_ref":"forged-user",
            "action_kind":"tool_execution","os_decision":"pause",
            "human_override":"confirmed"
        });
        assert_eq!(
            request(
                state.clone(),
                Method::POST,
                "/api/company/hitl/record-override".to_string(),
                token,
                override_body.clone(),
            )
            .await,
            StatusCode::FORBIDDEN
        );
        sqlx::query("UPDATE company_delegations SET action_scope=$2 WHERE id=$1")
            .bind(delegation_id)
            .bind(super::super::work_package_governance::SCOPE_POLICY)
            .execute(pool)
            .await
            .unwrap();
        assert_eq!(
            request(
                state.clone(),
                Method::POST,
                "/api/company/hitl/record-override".to_string(),
                token,
                override_body,
            )
            .await,
            StatusCode::OK
        );
        let recorded_user: String = sqlx::query_scalar(
            "SELECT user_ref FROM hitl_override_events WHERE company_id=$1 ORDER BY created_at DESC LIMIT 1",
        )
        .bind(company_id)
        .fetch_one(pool)
        .await
        .unwrap();
        assert_eq!(recorded_user, "hitl-worker");

        let foreign_company_id: Uuid = sqlx::query_scalar(
            "INSERT INTO companies(slug,display_name) VALUES('hitl-auth-foreign','foreign') RETURNING id",
        )
        .fetch_one(pool)
        .await
        .unwrap();
        let foreign_preference_id: Uuid = sqlx::query_scalar(
            r#"INSERT INTO hitl_preferences(company_id,user_ref,action_kind,mode)
               VALUES($1,'foreign','tool_execution','ask') RETURNING id"#,
        )
        .bind(foreign_company_id)
        .fetch_one(pool)
        .await
        .unwrap();
        assert_eq!(
            request(
                state,
                Method::PUT,
                format!("/api/company/hitl/preferences/{foreign_preference_id}"),
                token,
                json!({"mode":"auto"}),
            )
            .await,
            StatusCode::UNAUTHORIZED
        );
    }
}
