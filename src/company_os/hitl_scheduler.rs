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
    /// `company_signing_keys.key_id` of the principal asserting this override.
    #[serde(default)]
    pub signing_key_id: Option<String>,
    /// Detached Ed25519 signature over [`hitl_override_signing_payload`].
    #[serde(default)]
    pub signature_base64: Option<String>,
}

/// The exact facts a signer covers when authorising an override.
///
/// Both the client and the handler build the payload through this function —
/// if they disagree by so much as a field name, nothing verifies, so there
/// must be exactly one definition of it.
///
/// Deliberately only the *asserted* facts. `company_id` is bound structurally
/// by `signing_payload`, `direction` is derived server-side from the decision
/// pair, and the actor is established by which key verified rather than by
/// anything the payload claims about itself.
pub fn hitl_override_signing_payload(
    action_kind: &str,
    os_decision: &str,
    human_override: &str,
    context: &Value,
    workflow_id: Option<Uuid>,
) -> Value {
    json!({
        "action_kind": action_kind,
        "context": context,
        "human_override": human_override,
        "os_decision": os_decision,
        "workflow_id": workflow_id,
    })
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

    // An override may only be presented as signed if both halves are present;
    // the column CHECK enforces the same pairing at rest.
    let signed = match (&body.signing_key_id, &body.signature_base64) {
        (Some(key_id), Some(signature)) => Some((key_id.clone(), signature.clone())),
        (None, None) => None,
        _ => {
            return Err((
                StatusCode::BAD_REQUEST,
                Json(json!({
                    "error": "signing_key_id and signature_base64 must be supplied together"
                })),
            ))
        }
    };

    // KNOWN GAP, deliberately: unsigned overrides are accepted by default, so
    // the signing lane can be adopted incrementally. Companies opt in via
    // `work_package_policy.require_signed_hitl_overrides`. When the default
    // flips to true, `unsigned_overrides_are_accepted_by_default` fails — that
    // failure is the signal the posture moved, not a regression. Same shape
    // tbh.1 used to close the `enforce_delegation` fail-open.
    let require_signature = super::work_package_governance::policy_setting_named_tx(
        &mut tx,
        body.company_id,
        "require_signed_hitl_overrides",
        "HSM_COMPANY_REQUIRE_SIGNED_HITL_OVERRIDES",
        false,
    )
    .await
    .map_err(db_err)?;
    if require_signature.effective && signed.is_none() {
        return Err((
            StatusCode::FORBIDDEN,
            Json(json!({
                "error": "this company requires human overrides to be signed",
                "policy": "require_signed_hitl_overrides",
            })),
        ));
    }

    // Insert override event
    let (event_id, recorded_at): (Uuid, chrono::DateTime<chrono::Utc>) = sqlx::query_as(
        r#"
        INSERT INTO hitl_override_events
            (company_id, user_ref, action_kind, os_decision, human_override, direction, context, workflow_id,
             signing_key_id, signature_base64)
        VALUES ($1,$2,$3,$4,$5,$6,$7,$8,$9,$10)
        RETURNING id, created_at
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
    .bind(signed.as_ref().map(|(key_id, _)| key_id.as_str()))
    .bind(signed.as_ref().map(|(_, signature)| signature.as_str()))
    .fetch_one(&mut *tx)
    .await
    .map_err(db_err)?;

    // Verified inside the transaction and against the row's own server-assigned
    // `created_at`. A client-supplied timestamp would let a stolen key be used
    // after revocation while claiming an instant from before it, and verifying
    // outside the transaction would let the record commit without its proof.
    if let Some((key_id, signature)) = signed.as_ref() {
        let payload = hitl_override_signing_payload(
            &body.action_kind,
            &body.os_decision,
            &body.human_override,
            &body.context,
            body.workflow_id,
        );
        let signer = super::event_signatures::verify_signed_event(
            &mut *tx,
            body.company_id,
            super::event_signatures::DOMAIN_HITL_OVERRIDE,
            &payload,
            super::event_signatures::SignedEnvelope {
                key_id,
                signature_base64: signature,
                recorded_at,
            },
        )
        .await
        .map_err(|e| {
            (
                StatusCode::FORBIDDEN,
                Json(json!({ "error": format!("override signature rejected: {e}") })),
            )
        })?;

        // The signature proves someone holding that key signed these facts. It
        // does not by itself prove they are the principal the row is recorded
        // against — without this check, any key holder could sign an override
        // that lands attributed to whoever presented the request token.
        if signer.principal != actor {
            return Err((
                StatusCode::FORBIDDEN,
                Json(json!({
                    "error": "override signature belongs to a different principal",
                    "signed_by": signer.principal,
                    "recorded_as": actor,
                })),
            ));
        }
    }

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

#[cfg(test)]
mod override_signature_tests {
    use super::*;
    use axum::body::Body;
    use axum::http::{HeaderValue, Method, Request, StatusCode as Code};
    use base64::{engine::general_purpose::STANDARD as BASE64, Engine as _};
    use ed25519_dalek::{Signer, SigningKey};
    use tower::ServiceExt;

    use super::super::event_signatures::{
        payload_digest, register_signing_key, signing_payload, verify_signed_event, SignedEnvelope,
        DOMAIN_HITL_OVERRIDE,
    };

    struct Fixture {
        company_id: Uuid,
        owner_token: String,
        signing: SigningKey,
        public_key: String,
    }

    async fn fixture(pool: &PgPool, slug: &str, require_signature: bool) -> Fixture {
        let policy = if require_signature {
            r#"jsonb_build_object('work_package_policy',
                 jsonb_build_object('require_signed_hitl_overrides',true))"#
        } else {
            "'{}'::jsonb"
        };
        let company_id: Uuid = sqlx::query_scalar(&format!(
            "INSERT INTO companies(slug,display_name,metadata) VALUES($1,$1,{policy}) RETURNING id"
        ))
        .bind(slug)
        .fetch_one(pool)
        .await
        .unwrap();

        let bootstrap = super::super::work_package_api::bootstrap_owner_principal(
            pool, company_id, true,
        )
        .await
        .unwrap();
        let owner_token = bootstrap["principal_token"].as_str().unwrap().to_string();

        let signing = SigningKey::from_bytes(&[42u8; 32]);
        let public_key = BASE64.encode(signing.verifying_key().to_bytes());

        Fixture {
            company_id,
            owner_token,
            signing,
            public_key,
        }
    }

    fn headers(token: &str, company_id: Uuid) -> (String, String) {
        (token.to_string(), company_id.to_string())
    }

    fn sign_override(fx: &Fixture, body: &Value) -> String {
        let payload = hitl_override_signing_payload(
            body["action_kind"].as_str().unwrap(),
            body["os_decision"].as_str().unwrap(),
            body["human_override"].as_str().unwrap(),
            &body["context"],
            None,
        );
        BASE64.encode(
            fx.signing
                .sign(&signing_payload(
                    DOMAIN_HITL_OVERRIDE,
                    fx.company_id,
                    &payload_digest(&payload),
                ))
                .to_bytes(),
        )
    }

    async fn post_override(pool: &PgPool, fx: &Fixture, body: Value, dir: &str) -> Code {
        let state = ConsoleState::new(std::path::PathBuf::from(dir), Some(pool.clone()));
        let (token, company) = headers(&fx.owner_token, fx.company_id);
        let request = Request::builder()
            .method(Method::POST)
            .uri("/api/company/hitl/record-override")
            .header("content-type", "application/json")
            .header(
                super::super::work_package_governance::PRINCIPAL_TOKEN_HEADER,
                HeaderValue::from_str(&token).unwrap(),
            )
            .header(
                super::super::http_api::PRINCIPAL_COMPANY_HEADER,
                HeaderValue::from_str(&company).unwrap(),
            )
            .body(Body::from(serde_json::to_vec(&body).unwrap()))
            .unwrap();
        router()
            .with_state(state)
            .oneshot(request)
            .await
            .unwrap()
            .status()
    }

    fn override_body(fx: &Fixture) -> Value {
        json!({
            "company_id": fx.company_id,
            "user_ref": "ignored-server-derives-actor",
            "action_kind": "tool_execution",
            "os_decision": "pause",
            "human_override": "confirmed",
            "context": {"note": "operator approved the deploy"},
        })
    }

    async fn stored_signature(pool: &PgPool, company_id: Uuid) -> (Option<String>, Option<String>) {
        sqlx::query_as::<_, (Option<String>, Option<String>)>(
            "SELECT signing_key_id, signature_base64 FROM hitl_override_events WHERE company_id=$1",
        )
        .bind(company_id)
        .fetch_one(pool)
        .await
        .unwrap()
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn a_signed_override_is_stored_and_independently_verifiable(pool: PgPool) {
        let fx = fixture(&pool, "hitl-sig-happy", false).await;
        register_signing_key(
            &pool, fx.company_id, "owner", "company_agent", None, &fx.public_key, "test", None,
            None,
        )
        .await
        .expect("register the operator's key");

        let mut body = override_body(&fx);
        let signature = sign_override(&fx, &body);
        body["signing_key_id"] = json!(super::super::event_signatures::key_id_for(&fx.public_key));
        body["signature_base64"] = json!(signature);

        assert_eq!(
            post_override(&pool, &fx, body.clone(), "/tmp/hsm-hitl-sig-happy").await,
            Code::OK
        );

        let (key_id, stored) = stored_signature(&pool, fx.company_id).await;
        let key_id = key_id.expect("the key id is persisted");
        let stored = stored.expect("the signature is persisted");

        // The property that matters: an auditor with only the database can
        // re-establish who authorised this, without trusting the writer.
        let (recorded_at, action_kind, os_decision, human_override, context) = sqlx::query_as::<
            _,
            (
                chrono::DateTime<chrono::Utc>,
                String,
                String,
                String,
                Value,
            ),
        >(
            "SELECT created_at, action_kind, os_decision, human_override, context
               FROM hitl_override_events WHERE company_id=$1",
        )
        .bind(fx.company_id)
        .fetch_one(&pool)
        .await
        .unwrap();

        let signer = verify_signed_event(
            &pool,
            fx.company_id,
            DOMAIN_HITL_OVERRIDE,
            &hitl_override_signing_payload(
                &action_kind,
                &os_decision,
                &human_override,
                &context,
                None,
            ),
            SignedEnvelope {
                key_id: &key_id,
                signature_base64: &stored,
                recorded_at,
            },
        )
        .await
        .expect("the stored record re-verifies from the database alone");
        assert_eq!(signer.principal, "owner");
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn unsigned_overrides_are_accepted_by_default(pool: PgPool) {
        // KNOWN GAP, pinned deliberately. Signing is opt-in while the lane is
        // adopted, so this asserts the CURRENT posture, not the desired one.
        // When the default flips to required, this assertion fails — and that
        // failure is the signal the posture moved, not a regression. Same
        // pattern tbh.1 used to close the enforce_delegation fail-open.
        let fx = fixture(&pool, "hitl-sig-default-open", false).await;
        assert_eq!(
            post_override(&pool, &fx, override_body(&fx), "/tmp/hsm-hitl-sig-open").await,
            Code::OK
        );
        let (key_id, signature) = stored_signature(&pool, fx.company_id).await;
        assert!(key_id.is_none() && signature.is_none());
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn an_enforcing_company_refuses_an_unsigned_override(pool: PgPool) {
        let fx = fixture(&pool, "hitl-sig-enforced", true).await;
        assert_eq!(
            post_override(&pool, &fx, override_body(&fx), "/tmp/hsm-hitl-sig-enforced").await,
            Code::FORBIDDEN
        );
        let count: i64 =
            sqlx::query_scalar("SELECT count(*) FROM hitl_override_events WHERE company_id=$1")
                .bind(fx.company_id)
                .fetch_one(&pool)
                .await
                .unwrap();
        assert_eq!(count, 0, "a refused override must leave no record");
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn a_tampered_override_is_refused_and_leaves_no_record(pool: PgPool) {
        let fx = fixture(&pool, "hitl-sig-tamper", false).await;
        register_signing_key(
            &pool, fx.company_id, "owner", "company_agent", None, &fx.public_key, "test", None,
            None,
        )
        .await
        .unwrap();

        let signed_body = override_body(&fx);
        let signature = sign_override(&fx, &signed_body);

        // Sign "confirmed", submit "blocked" — the decision flip the whole
        // lane exists to make impossible.
        let mut submitted = signed_body;
        submitted["human_override"] = json!("blocked");
        submitted["signing_key_id"] =
            json!(super::super::event_signatures::key_id_for(&fx.public_key));
        submitted["signature_base64"] = json!(signature);

        assert_eq!(
            post_override(&pool, &fx, submitted, "/tmp/hsm-hitl-sig-tamper").await,
            Code::FORBIDDEN
        );
        let count: i64 =
            sqlx::query_scalar("SELECT count(*) FROM hitl_override_events WHERE company_id=$1")
                .bind(fx.company_id)
                .fetch_one(&pool)
                .await
                .unwrap();
        assert_eq!(
            count, 0,
            "the insert must roll back with its rejected signature"
        );
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn a_signature_from_a_different_principal_is_refused(pool: PgPool) {
        let fx = fixture(&pool, "hitl-sig-wrong-principal", false).await;
        // A validly signed payload, but the key belongs to someone else. The
        // row would otherwise be attributed to whoever presented the token.
        register_signing_key(
            &pool,
            fx.company_id,
            "some-other-agent",
            "company_agent",
            None,
            &fx.public_key,
            "test",
            None,
            None,
        )
        .await
        .unwrap();

        let mut body = override_body(&fx);
        let signature = sign_override(&fx, &body);
        body["signing_key_id"] = json!(super::super::event_signatures::key_id_for(&fx.public_key));
        body["signature_base64"] = json!(signature);

        assert_eq!(
            post_override(&pool, &fx, body, "/tmp/hsm-hitl-sig-wrong-principal").await,
            Code::FORBIDDEN
        );
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn a_half_supplied_signature_is_refused(pool: PgPool) {
        let fx = fixture(&pool, "hitl-sig-half", false).await;
        let mut body = override_body(&fx);
        body["signing_key_id"] = json!("k_whatever");
        assert_eq!(
            post_override(&pool, &fx, body, "/tmp/hsm-hitl-sig-half").await,
            Code::BAD_REQUEST
        );
    }
}
