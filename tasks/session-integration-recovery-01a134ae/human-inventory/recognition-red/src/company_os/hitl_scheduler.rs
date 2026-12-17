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
//!   4. After 3 consecutive same-direction overrides the learning acts. A
//!      flip that narrows autonomy (auto→ask, ask→always_ask) applies at once
//!      and is receipted `hitl_autonomy_narrowed`. A flip that widens it
//!      (always_ask→ask, ask→auto) only proposes: a human-owned preference
//!      queues a flip its owning human must approve.
//!
//! Supported action_kinds:
//!   tool_execution | memory_write | agent_spawn | external_api_call
//!   data_delete    | budget_commit | role_change | workflow_transition

use axum::{
    extract::{Extension, Path, Query, State},
    http::{HeaderMap, StatusCode},
    routing::{get, post},
    Json, Router,
};
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sqlx::{PgPool, Postgres, Transaction};
use uuid::Uuid;
use webauthn_rs::prelude::PublicKeyCredential;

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
    pub decision_shape_hash: String,
    pub decision_shape: sqlx::types::Json<Value>,
    pub risk_band: String,
    pub policy_version: String,
    pub shape_bound: bool,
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
    pub risk_score: f64,
    pub risk_band: String,
    pub decision_shape_hash: String,
    pub decision_shape: sqlx::types::Json<Value>,
    pub shape_bound: bool,
    pub os_decision: String,
    pub human_override: String,
    pub direction: String,
    pub context: sqlx::types::Json<Value>,
    pub workflow_id: Option<Uuid>,
    pub webauthn_key_id: Option<String>,
    pub webauthn_credential_id: Option<String>,
    pub webauthn_counter: Option<i64>,
    pub webauthn_ceremony_id: Option<Uuid>,
    pub webauthn_payload_digest: Option<String>,
    pub webauthn_response: Option<sqlx::types::Json<Value>>,
    pub created_at: DateTime<Utc>,
}

// ---------------------------------------------------------------------------
// Request / response shapes
// ---------------------------------------------------------------------------

#[derive(Debug, Deserialize)]
pub struct ShouldPauseBody {
    pub company_id: Uuid,
    pub user_ref: String,
    pub action_kind: String,
    /// Risk score 0.0–1.0 assigned by the calling agent.
    #[serde(default)]
    pub risk_score: f64,
    /// Context for the decision. Load-bearing: `should_pause` and
    /// `record_override` both pass this into `decision_shape`, which derives
    /// resource/scope/value_band/policy_version and `shape_bound` — the first
    /// gate `decide` checks. It is also passed through to override events for
    /// logging / transparency.
    #[serde(default)]
    pub context: Value,
}

#[derive(Debug, Serialize)]
pub struct ShouldPauseResponse {
    pub should_pause: bool,
    pub reason: String,
    /// Company risk posture in force when this decision was made
    /// ("normal" | "elevated" | "lockdown").
    pub posture: String,
    pub mode: String,
    pub risk_threshold: f64,
    pub risk_score: f64,
    pub confidence: f64,
    pub decision_shape_hash: String,
    pub decision_shape: Value,
    pub risk_band: String,
    pub shape_bound: bool,
}

#[derive(Debug, Deserialize)]
pub struct RecordOverrideBody {
    pub company_id: Uuid,
    #[serde(rename = "user_ref")]
    pub _user_ref: String,
    pub action_kind: String,
    /// Risk score used for the original decision. The server converts this to
    /// a stable risk band; callers cannot choose the band directly.
    #[serde(default)]
    pub risk_score: f64,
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
    /// A server-issued, payload-bound WebAuthn ceremony used instead of a
    /// detached signing-key signature.
    #[serde(default)]
    pub webauthn_ceremony_id: Option<Uuid>,
    #[serde(default)]
    pub webauthn_response: Option<PublicKeyCredential>,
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
    risk_score: f64,
) -> Value {
    let shape = decision_shape(action_kind, risk_score, context);
    json!({
        "action_kind": action_kind,
        "context": context,
        "decision_shape": shape.value,
        "decision_shape_hash": shape.digest,
        "human_override": human_override,
        "os_decision": os_decision,
        "risk_score": risk_score.clamp(0.0, 1.0),
        "workflow_id": workflow_id,
    })
}

#[derive(Debug, Serialize)]
pub struct RecordOverrideResponse {
    pub event_id: Uuid,
    pub direction: String,
    pub preference_updated: bool,
    /// A narrowing flip the learning applied.
    pub new_mode: Option<String>,
    /// A widening flip queued for its owner's approval, never applied here.
    pub proposed_mode: Option<String>,
    pub learned_flip_proposed: bool,
    pub approval_request_id: Option<Uuid>,
    /// How the override is bound to the person who recorded it:
    /// `signature`, `webauthn`, or `principal_token` (unsigned).
    pub attestation: &'static str,
    /// The detached signature's `company_signing_keys.key_id`, when signed.
    pub signing_key_id: Option<String>,
    pub new_override_count: i32,
    pub new_confidence: f64,
    pub decision_shape_hash: String,
    pub decision_shape: Value,
    pub shape_bound: bool,
}

#[derive(Debug, Clone)]
struct DecisionShape {
    digest: String,
    value: Value,
    risk_band: String,
    policy_version: String,
    bound: bool,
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

const DECISION_SHAPE_VERSION: &str = "hsm.hitl-decision-shape.v1";

fn safe_shape_field(context: &Value, field: &str) -> Option<String> {
    context
        .get(field)
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|value| !value.is_empty() && value.len() <= 256)
        .filter(|value| !value.chars().any(char::is_control))
        .map(str::to_string)
}

fn decision_shape(action_kind: &str, risk_score: f64, context: &Value) -> DecisionShape {
    let risk_score = risk_score.clamp(0.0, 1.0);
    let risk_band = if risk_score < 0.35 {
        "low"
    } else if risk_score < 0.70 {
        "medium"
    } else if risk_score < 0.90 {
        "high"
    } else {
        "critical"
    }
    .to_string();
    let resource = safe_shape_field(context, "resource");
    let scope = safe_shape_field(context, "scope");
    let value_band = safe_shape_field(context, "value_band")
        .map(|value| value.to_ascii_lowercase())
        .filter(|value| matches!(value.as_str(), "low" | "medium" | "high" | "critical"));
    let policy_version = safe_shape_field(context, "policy_version");
    let bound =
        resource.is_some() && scope.is_some() && value_band.is_some() && policy_version.is_some();
    let value = json!({
        "version": DECISION_SHAPE_VERSION,
        "action_kind": action_kind,
        "risk_band": risk_band,
        "resource": resource,
        "scope": scope,
        "value_band": value_band,
        "policy_version": policy_version,
    });
    DecisionShape {
        digest: super::event_signatures::payload_digest(&value),
        value,
        risk_band,
        policy_version: policy_version.unwrap_or_else(|| "unbound".into()),
        bound,
    }
}

// ---------------------------------------------------------------------------
// Router
// ---------------------------------------------------------------------------

pub fn router() -> Router<ConsoleState> {
    Router::new()
        .route("/api/company/hitl/should-pause", post(should_pause))
        .route("/api/company/hitl/record-override", post(record_override))
        .route(
            "/api/company/companies/:company_id/hitl/record-override",
            post(record_override_scoped),
        )
        .route(
            "/api/company/hitl/preferences",
            get(list_preferences).post(set_preference),
        )
        .route(
            "/api/company/hitl/preferences/:id",
            get(get_preference).put(update_preference),
        )
        .route(
            "/api/company/companies/:company_id/hitl/preferences/:id/learned-flip/decision",
            post(decide_learned_preference_flip),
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
    let shape = decision_shape(&body.action_kind, risk_score, &body.context);

    let pref = get_or_default_preference(
        pool,
        body.company_id,
        &body.user_ref,
        &body.action_kind,
        &shape,
    )
    .await?;

    let (should_pause, reason) = decide(&pref, risk_score);
    // Company risk posture floors the per-tuple decision — it only ever
    // tightens (bead hsm-doctrine-risk-posture-dial-qava).
    let posture = super::risk_posture::company_posture(pool, body.company_id)
        .await
        .map_err(db_err)?;
    let (should_pause, reason) = super::risk_posture::floor_hitl_decision(
        posture,
        should_pause,
        reason,
        &pref.mode,
        risk_score,
        pref.risk_threshold,
    );

    Ok(Json(json!(ShouldPauseResponse {
        should_pause,
        reason,
        posture: posture.slug().to_string(),
        mode: pref.mode,
        risk_threshold: pref.risk_threshold,
        risk_score,
        confidence: pref.confidence,
        decision_shape_hash: shape.digest,
        decision_shape: shape.value,
        risk_band: shape.risk_band,
        shape_bound: shape.bound,
    })))
}

/// Record a human override and trigger preference learning.
async fn record_override(
    State(st): State<ConsoleState>,
    headers: HeaderMap,
    Json(body): Json<RecordOverrideBody>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    record_override_inner(st, headers, body).await
}

async fn record_override_scoped(
    State(st): State<ConsoleState>,
    Path(company_id): Path<Uuid>,
    headers: HeaderMap,
    Json(body): Json<RecordOverrideBody>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    if body.company_id != company_id {
        return Err((
            StatusCode::BAD_REQUEST,
            Json(json!({ "error": "company_id does not match the scoped route" })),
        ));
    }
    record_override_inner(st, headers, body).await
}

/// A HITL write that only a person may make.
#[derive(Clone, Copy)]
enum AgentHitlWrite {
    Override,
    Preference,
}

/// Refuses a model-driven principal's HITL write and receipts the refusal.
/// Call after dropping the transaction so the receipt survives its rollback.
async fn refuse_agent_hitl_write(
    st: &ConsoleState,
    company_id: Uuid,
    actor: &str,
    write: AgentHitlWrite,
    subject_id: String,
) -> (StatusCode, Json<Value>) {
    let (message, reason_code, action, subject_type) = match write {
        AgentHitlWrite::Override => (
            "a human override must be recorded by a person; an agent cannot record one",
            "hitl_override_requires_human",
            "hitl_override_refused",
            "hitl_override",
        ),
        AgentHitlWrite::Preference => (
            "an autonomy preference is set by a person; an agent cannot set or change one",
            "hitl_preference_requires_human",
            "hitl_preference_refused",
            "hitl_preference",
        ),
    };
    let status = StatusCode::FORBIDDEN;
    let refusal = json!({
        "error": message,
        "code": reason_code,
        "reason_code": reason_code,
    });
    super::http_worker::record_governance_refusal(
        st,
        company_id,
        actor,
        action,
        subject_type,
        subject_id,
        status,
        &refusal,
    )
    .await;
    (status, Json(refusal))
}

async fn record_override_inner(
    st: ConsoleState,
    headers: HeaderMap,
    body: RecordOverrideBody,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let pool = require_pool(&st)?;

    validate_action_kind(&body.action_kind)?;
    validate_os_decision(&body.os_decision)?;
    validate_human_override(&body.human_override)?;

    let direction = compute_direction(&body.os_decision, &body.human_override);
    let risk_score = body.risk_score.clamp(0.0, 1.0);
    let shape = decision_shape(&body.action_kind, risk_score, &body.context);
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
    // An override records what a person decided. Three same-direction
    // overrides flip the preference to `auto`, and `auto` lets run capabilities
    // through without asking, so a model-driven principal recording overrides
    // could train its own gate open. Refuse it whatever scope it holds.
    if super::agent_oversight::principal_is_model_driven_tx(&mut tx, body.company_id, &actor)
        .await
        .map_err(db_err)?
    {
        drop(tx);
        return Err(refuse_agent_hitl_write(
            &st,
            body.company_id,
            &actor,
            AgentHitlWrite::Override,
            body.action_kind.clone(),
        )
        .await);
    }
    // A device-authorized human membership is recorded as such. A non-model
    // operator principal (refused above if model-driven) keeps its existing
    // authority here; only a human-owned preference can queue a learned flip,
    // because that flip waits for the same human's approval.
    let human_authority = super::tool_call_approvals::active_human_decider_authority_tx(
        &mut tx,
        body.company_id,
        &actor,
        &governance,
    )
    .await
    .map_err(db_err)?;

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
            ));
        }
    };

    let webauthn = match (body.webauthn_ceremony_id, body.webauthn_response.as_ref()) {
        (Some(ceremony_id), Some(response)) => Some((ceremony_id, response)),
        (None, None) => None,
        _ => {
            return Err((
                StatusCode::BAD_REQUEST,
                Json(json!({
                    "error": "webauthn_ceremony_id and webauthn_response must be supplied together"
                })),
            ));
        }
    };
    if signed.is_some() && webauthn.is_some() {
        return Err((
            StatusCode::BAD_REQUEST,
            Json(json!({
                "error": "a HITL override must use either a detached signature or WebAuthn, not both"
            })),
        ));
    }

    let payload = hitl_override_signing_payload(
        &body.action_kind,
        &body.os_decision,
        &body.human_override,
        &body.context,
        body.workflow_id,
        risk_score,
    );
    let webauthn_assertion = if let Some((ceremony_id, response)) = webauthn {
        let assertion = super::webauthn_api::verify_and_consume_authentication_tx(
            &mut tx,
            body.company_id,
            ceremony_id,
            response,
            &super::event_signatures::payload_digest(&payload),
        )
        .await
        .map_err(|error| {
            (
                StatusCode::FORBIDDEN,
                Json(json!({ "error": format!("WebAuthn assertion rejected: {error}") })),
            )
        })?;
        if assertion.principal != actor {
            return Err((
                StatusCode::FORBIDDEN,
                Json(json!({
                    "error": "WebAuthn assertion belongs to a different principal",
                    "signed_by": assertion.principal,
                    "recorded_as": actor,
                })),
            ));
        }
        Some(assertion)
    } else {
        None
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
    if require_signature.effective && signed.is_none() && webauthn_assertion.is_none() {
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
            (company_id, user_ref, action_kind, risk_score, risk_band,
             decision_shape_hash, decision_shape, shape_bound,
             os_decision, human_override, direction, context, workflow_id,
             signing_key_id, signature_base64, webauthn_key_id, webauthn_credential_id, webauthn_counter,
             webauthn_ceremony_id, webauthn_payload_digest, webauthn_response)
        VALUES ($1,$2,$3,$4,$5,$6,$7,$8,$9,$10,$11,$12,$13,$14,$15,$16,$17,$18,$19,$20,$21)
        RETURNING id, created_at
        "#,
    )
    .bind(body.company_id)
    .bind(&actor)
    .bind(&body.action_kind)
    .bind(risk_score)
    .bind(&shape.risk_band)
    .bind(&shape.digest)
    .bind(&shape.value)
    .bind(shape.bound)
    .bind(&body.os_decision)
    .bind(&body.human_override)
    .bind(&direction)
    .bind(&body.context)
    .bind(body.workflow_id)
    .bind(signed.as_ref().map(|(key_id, _)| key_id.as_str()))
    .bind(signed.as_ref().map(|(_, signature)| signature.as_str()))
    .bind(webauthn_assertion.as_ref().map(|assertion| assertion.key_id.as_str()))
    .bind(webauthn_assertion.as_ref().map(|assertion| assertion.credential_id.as_str()))
    .bind(webauthn_assertion.as_ref().map(|assertion| i64::from(assertion.counter)))
    .bind(webauthn_assertion.as_ref().map(|assertion| assertion.ceremony_id))
    .bind(webauthn_assertion.as_ref().map(|assertion| assertion.payload_digest.as_str()))
    .bind(
        webauthn_assertion
            .as_ref()
            .map(|assertion| sqlx::types::Json(assertion.response.clone())),
    )
    .fetch_one(&mut *tx)
    .await
    .map_err(db_err)?;

    // Verified inside the transaction and against the row's own server-assigned
    // `created_at`. A client-supplied timestamp would let a stolen key be used
    // after revocation while claiming an instant from before it, and verifying
    // outside the transaction would let the record commit without its proof.
    if let Some((key_id, signature)) = signed.as_ref() {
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

    let attestation = if signed.is_some() {
        "signature"
    } else if webauthn_assertion.is_some() {
        "webauthn"
    } else {
        "principal_token"
    };
    let signing_key_id = signed.as_ref().map(|(key_id, _)| key_id.clone());

    // Load or create the preference, then apply learning
    let pref =
        get_or_default_preference_tx(&mut tx, body.company_id, &actor, &body.action_kind, &shape)
            .await?;
    let learning = apply_learning_tx(&mut tx, &pref, &shape, &direction, body.company_id).await?;
    let preference_id = if learning.applied_mode.is_some() || learning.proposed_mode.is_some() {
        Some(
            sqlx::query_scalar::<_, Uuid>(
                r#"SELECT id FROM hitl_preferences
                   WHERE company_id=$1 AND user_ref=$2 AND action_kind=$3
                     AND decision_shape_hash=$4 FOR UPDATE"#,
            )
            .bind(body.company_id)
            .bind(&actor)
            .bind(&body.action_kind)
            .bind(&shape.digest)
            .fetch_one(&mut *tx)
            .await
            .map_err(db_err)?,
        )
    } else {
        None
    };
    // A narrowing flip makes the gate pause more often; the person who
    // overrode asked for exactly that, so it applies now and is receipted.
    if let (Some(preference_id), Some(applied_mode)) = (preference_id, &learning.applied_mode) {
        super::tool_catalog::record_governed_receipt_tx(
            &mut tx,
            body.company_id,
            &actor,
            "hitl_autonomy_narrowed",
            "hitl_preference",
            &preference_id.to_string(),
            json!({
                "action_kind": body.action_kind,
                "decision_shape_hash": shape.digest,
                "from_mode": pref.mode,
                "to_mode": applied_mode,
                "override_count": learning.count,
                "override_event_id": event_id,
                "attestation": attestation,
                "signing_key_id": signing_key_id,
            }),
            &governance,
        )
        .await?;
    }
    // A widening flip stays a proposal its owning human approves.
    let flip_owner = human_authority
        .as_ref()
        .filter(|_| learning.proposed_mode.is_some())
        .map(|authority| authority.human_identity_id);
    let approval_request_id = match (flip_owner, preference_id, &learning.proposed_mode) {
        (Some(flip_owner), Some(preference_id), Some(proposed_mode)) => {
            let approval_request_id = queue_learned_flip_approval_tx(
                &mut tx,
                body.company_id,
                preference_id,
                &actor,
                &pref.mode,
                proposed_mode,
                learning.count,
                flip_owner,
            )
            .await?;
            super::tool_catalog::record_governed_receipt_tx(
                &mut tx,
                body.company_id,
                &actor,
                "hitl_autonomy_widening_proposed",
                "hitl_preference",
                &preference_id.to_string(),
                json!({
                    "action_kind": body.action_kind,
                    "decision_shape_hash": shape.digest,
                    "from_mode": pref.mode,
                    "to_mode": proposed_mode,
                    "override_count": learning.count,
                    "override_event_id": event_id,
                    "approval_request_id": approval_request_id,
                    "attestation": attestation,
                    "signing_key_id": signing_key_id,
                }),
                &governance,
            )
            .await?;
            Some(approval_request_id)
        }
        _ => None,
    };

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
            "decision_shape_hash": shape.digest,
            "decision_shape": shape.value,
            "shape_bound": shape.bound,
            "workflow_id": body.workflow_id,
            "webauthn_key_id": webauthn_assertion.as_ref().map(|assertion| assertion.key_id.as_str()),
            "webauthn_credential_id": webauthn_assertion.as_ref().map(|assertion| assertion.credential_id.as_str()),
            "webauthn_ceremony_id": webauthn_assertion.as_ref().map(|assertion| assertion.ceremony_id),
            "webauthn_payload_digest": webauthn_assertion.as_ref().map(|assertion| assertion.payload_digest.as_str()),
            "human_authority": human_authority.as_ref().map(|authority| json!({
                "principal_token_id": authority.token_id,
                "membership_id": authority.membership_id,
                "human_identity_id": authority.human_identity_id,
                "role": authority.role,
            })),
            "learned_flip_approval_request_id": approval_request_id,
            "learned_narrowing_applied": learning.applied_mode,
            "attestation": attestation,
            "signing_key_id": signing_key_id,
        }),
        &governance,
    )
    .await?;
    tx.commit().await.map_err(db_err)?;

    Ok(Json(json!(RecordOverrideResponse {
        event_id,
        direction,
        preference_updated: learning.applied_mode.is_some(),
        new_mode: learning.applied_mode,
        proposed_mode: approval_request_id.and(learning.proposed_mode),
        learned_flip_proposed: approval_request_id.is_some(),
        approval_request_id,
        attestation,
        signing_key_id,
        new_override_count: learning.count,
        new_confidence: learning.confidence,
        decision_shape_hash: shape.digest,
        decision_shape: shape.value,
        shape_bound: shape.bound,
    })))
}

async fn queue_learned_flip_approval_tx(
    tx: &mut Transaction<'_, Postgres>,
    company_id: Uuid,
    preference_id: Uuid,
    user_ref: &str,
    expected_mode: &str,
    proposed_mode: &str,
    expected_override_count: i32,
    human_identity_id: Uuid,
) -> Result<Uuid, (StatusCode, Json<Value>)> {
    sqlx::query("SELECT pg_advisory_xact_lock(hashtextextended($1, 0))")
        .bind(format!("hitl_learned_flip:{company_id}:{preference_id}"))
        .execute(&mut **tx)
        .await
        .map_err(db_err)?;
    let pending: Option<(Uuid, sqlx::types::Json<Value>)> = sqlx::query_as(
        r#"SELECT id,request_payload FROM company_approval_requests
           WHERE company_id=$1 AND action_type='hitl_preference_flip'
             AND status='pending' AND request_payload->>'preference_id'=$2
           ORDER BY created_at DESC LIMIT 1 FOR UPDATE"#,
    )
    .bind(company_id)
    .bind(preference_id.to_string())
    .fetch_optional(&mut **tx)
    .await
    .map_err(db_err)?;
    if let Some((approval_id, payload)) = pending {
        let same_owner = payload
            .0
            .get("human_identity_id")
            .and_then(Value::as_str)
            .and_then(|value| Uuid::parse_str(value).ok())
            == Some(human_identity_id);
        let same_target = payload.0.get("expected_mode").and_then(Value::as_str)
            == Some(expected_mode)
            && payload.0.get("proposed_mode").and_then(Value::as_str) == Some(proposed_mode);
        if same_owner && same_target {
            sqlx::query(
                r#"UPDATE company_approval_requests
                   SET request_payload=request_payload || jsonb_build_object(
                         'expected_override_count',$3::integer),
                       updated_at=clock_timestamp()
                   WHERE company_id=$1 AND id=$2 AND status='pending'"#,
            )
            .bind(company_id)
            .bind(approval_id)
            .bind(expected_override_count)
            .execute(&mut **tx)
            .await
            .map_err(db_err)?;
            return Ok(approval_id);
        }
        sqlx::query(
            "UPDATE company_approval_requests SET status='expired',updated_at=clock_timestamp() WHERE company_id=$1 AND id=$2 AND status='pending'",
        )
        .bind(company_id)
        .bind(approval_id)
        .execute(&mut **tx)
        .await
        .map_err(db_err)?;
    }
    let request_payload = json!({
        "schema": "hsm.company_os.hitl_learned_preference_flip.v1",
        "preference_id": preference_id,
        "user_ref": user_ref,
        "expected_mode": expected_mode,
        "proposed_mode": proposed_mode,
        "expected_override_count": expected_override_count,
        "human_identity_id": human_identity_id,
        "decision_required_from": "preference_owner",
    });
    sqlx::query_scalar(
        r#"INSERT INTO company_approval_requests
             (company_id,risk_domain,risk_level,action_type,subject_type,subject_id,
              request_payload,policy_reason,status,requested_by,expires_at)
           VALUES($1,'human_in_the_loop','high','hitl_preference_flip','hitl_preference',$2,
                  $3,'learned HITL preference changes require owner approval','pending',$4,
                  clock_timestamp()+interval '24 hours')
           RETURNING id"#,
    )
    .bind(company_id)
    .bind(format!(
        "{preference_id}:{expected_mode}:{proposed_mode}:{expected_override_count}"
    ))
    .bind(sqlx::types::Json(request_payload))
    .bind(user_ref)
    .fetch_one(&mut **tx)
    .await
    .map_err(db_err)
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct LearnedPreferenceFlipDecisionBody {
    decision: String,
    #[serde(default)]
    reason: Option<String>,
}

/// Decide a learned preference flip. The decision is bound to the exact
/// preference state and to the human identity that owns that preference.
async fn decide_learned_preference_flip(
    State(st): State<ConsoleState>,
    Path((company_id, preference_id)): Path<(Uuid, Uuid)>,
    headers: HeaderMap,
    Json(body): Json<LearnedPreferenceFlipDecisionBody>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let decision = body.decision.trim().to_ascii_lowercase();
    if !matches!(decision.as_str(), "approve" | "reject") {
        return Err((
            StatusCode::BAD_REQUEST,
            Json(json!({"error":"decision must be approve or reject"})),
        ));
    }
    if body
        .reason
        .as_deref()
        .is_some_and(|reason| reason.len() > 1_024 || reason.chars().any(char::is_control))
    {
        return Err((
            StatusCode::BAD_REQUEST,
            Json(json!({"error":"reason must contain at most 1024 safe characters"})),
        ));
    }
    let pool = require_pool(&st)?;
    let mut tx = pool.begin().await.map_err(db_err)?;
    super::http_api::lock_mutation_authority_tx(
        &mut tx,
        company_id,
        super::http_api::HUMAN_APPROVAL_SCOPE,
    )
    .await?;
    let principal =
        super::http_api::require_human_approval_principal_tx(&mut tx, company_id, &headers, "")
            .await;
    let (actor, governance) = match principal {
        Ok(value) => value,
        Err(refusal) => {
            if super::agent_oversight::is_reserved_authority_refusal(&refusal) {
                if let Err(error) = tx.rollback().await {
                    tracing::warn!(%company_id, %error, "hitl_learned_flip_refused rollback failed");
                }
                super::http_worker::record_governance_refusal(
                    &st,
                    company_id,
                    "company-os-admission",
                    "hitl_learned_flip_refused",
                    "hitl_preference",
                    preference_id.to_string(),
                    refusal.0,
                    &refusal.1 .0,
                )
                .await;
            }
            return Err(refusal);
        }
    };
    let Some(human_authority) = super::tool_call_approvals::active_human_decider_authority_tx(
        &mut tx,
        company_id,
        &actor,
        &governance,
    )
    .await
    .map_err(db_err)?
    else {
        let refusal = super::tool_call_approvals::human_membership_required();
        drop(tx);
        super::http_worker::record_governance_refusal(
            &st,
            company_id,
            &actor,
            "hitl_learned_flip_refused",
            "hitl_preference",
            preference_id.to_string(),
            refusal.0,
            &refusal.1 .0,
        )
        .await;
        return Err(refusal);
    };

    let preference: Option<(String, String, i32)> = sqlx::query_as(
        r#"SELECT user_ref,mode,override_count FROM hitl_preferences
           WHERE company_id=$1 AND id=$2 FOR UPDATE"#,
    )
    .bind(company_id)
    .bind(preference_id)
    .fetch_optional(&mut *tx)
    .await
    .map_err(db_err)?;
    let Some((user_ref, current_mode, override_count)) = preference else {
        return Err(not_found("preference not found"));
    };
    let approval: Option<(
        Uuid,
        String,
        sqlx::types::Json<Value>,
        Option<chrono::DateTime<chrono::Utc>>,
    )> = sqlx::query_as(
        r#"SELECT id,status,request_payload,expires_at
               FROM company_approval_requests
               WHERE company_id=$1 AND action_type='hitl_preference_flip'
                 AND subject_type='hitl_preference' AND subject_id LIKE $2
                 AND status='pending'
               ORDER BY created_at DESC LIMIT 1 FOR UPDATE"#,
    )
    .bind(company_id)
    .bind(format!("{preference_id}:%"))
    .fetch_optional(&mut *tx)
    .await
    .map_err(db_err)?;
    let Some((approval_id, _status, payload, expires_at)) = approval else {
        return Err((
            StatusCode::NOT_FOUND,
            Json(json!({"error":"no pending learned preference flip for this preference"})),
        ));
    };
    let expected_mode = payload.0.get("expected_mode").and_then(Value::as_str);
    let proposed_mode = payload.0.get("proposed_mode").and_then(Value::as_str);
    let expected_override_count = payload
        .0
        .get("expected_override_count")
        .and_then(Value::as_i64)
        .and_then(|count| i32::try_from(count).ok());
    let proposed_identity = payload
        .0
        .get("human_identity_id")
        .and_then(Value::as_str)
        .and_then(|value| Uuid::parse_str(value).ok());
    // Only the human who owns the preference decides its learned flip. Any
    // other decider is refused without touching the owner's pending proposal.
    let decider_owns_preference =
        actor == user_ref && proposed_identity == Some(human_authority.human_identity_id);
    if !decider_owns_preference {
        super::tool_catalog::record_governed_receipt_tx(
            &mut tx,
            company_id,
            &actor,
            "hitl_learned_flip_refused",
            "hitl_preference",
            &preference_id.to_string(),
            json!({"approval_request_id":approval_id,"reason_code":"hitl_flip_not_preference_owner"}),
            &governance,
        )
        .await?;
        tx.commit().await.map_err(db_err)?;
        return Err((
            StatusCode::FORBIDDEN,
            Json(json!({
                "error":"only the human who owns this preference can decide its learned flip",
                "code":"hitl_flip_not_preference_owner",
            })),
        ));
    }
    let payload_matches = payload.0.get("preference_id").and_then(Value::as_str)
        == Some(preference_id.to_string().as_str())
        && payload.0.get("user_ref").and_then(Value::as_str) == Some(user_ref.as_str())
        && expected_mode == Some(current_mode.as_str())
        && proposed_mode.is_some_and(|mode| validate_mode(mode).is_ok())
        && expected_override_count == Some(override_count);
    let stale =
        expires_at.is_some_and(|expires_at| expires_at <= chrono::Utc::now()) || !payload_matches;
    if stale {
        sqlx::query(
            r#"UPDATE company_approval_requests
               SET status='expired',updated_at=clock_timestamp()
               WHERE company_id=$1 AND id=$2 AND status='pending'"#,
        )
        .bind(company_id)
        .bind(approval_id)
        .execute(&mut *tx)
        .await
        .map_err(db_err)?;
        super::tool_catalog::record_governed_receipt_tx(
            &mut tx,
            company_id,
            &actor,
            "hitl_learned_flip_expired",
            "hitl_preference",
            &preference_id.to_string(),
            json!({"approval_request_id":approval_id,"reason":"proposal is expired or no longer matches the preference owner/state"}),
            &governance,
        )
        .await?;
        tx.commit().await.map_err(db_err)?;
        return Err((
            StatusCode::CONFLICT,
            Json(
                json!({"error":"learned preference flip is expired or no longer matches the preference"}),
            ),
        ));
    }

    let applied_mode = if decision == "approve" {
        let result = sqlx::query(
            r#"UPDATE hitl_preferences SET mode=$3,updated_at=clock_timestamp()
               WHERE company_id=$1 AND id=$2 AND mode=$4 AND override_count=$5"#,
        )
        .bind(company_id)
        .bind(preference_id)
        .bind(proposed_mode)
        .bind(expected_mode)
        .bind(expected_override_count)
        .execute(&mut *tx)
        .await
        .map_err(db_err)?;
        if result.rows_affected() != 1 {
            return Err((
                StatusCode::CONFLICT,
                Json(json!({"error":"preference changed while applying the learned flip"})),
            ));
        }
        proposed_mode
            .expect("payload validation requires a proposed mode")
            .to_string()
    } else {
        current_mode.clone()
    };
    let receipt = json!({
        "schema":"hsm.company_os.hitl_learned_preference_flip_decision.v1",
        "approval_request_id":approval_id,
        "preference_id":preference_id,
        "decision":decision,
        "expected_mode":expected_mode,
        "proposed_mode":proposed_mode,
        "applied_mode":applied_mode,
        "decided_by":actor,
        "reason":body.reason,
        "human_authority":{
            "principal_token_id":human_authority.token_id,
            "membership_id":human_authority.membership_id,
            "human_identity_id":human_authority.human_identity_id,
            "role":human_authority.role,
        },
    });
    sqlx::query(
        r#"UPDATE company_approval_requests
           SET status=$3,decided_by=$4,decided_at=clock_timestamp(),
               request_payload=jsonb_set(request_payload,'{decision_receipt}',$5,true),
               updated_at=clock_timestamp()
           WHERE company_id=$1 AND id=$2 AND status='pending'"#,
    )
    .bind(company_id)
    .bind(approval_id)
    .bind(if decision == "approve" {
        "approved"
    } else {
        "rejected"
    })
    .bind(&actor)
    .bind(sqlx::types::Json(receipt.clone()))
    .execute(&mut *tx)
    .await
    .map_err(db_err)?;
    super::tool_catalog::record_governed_receipt_tx(
        &mut tx,
        company_id,
        &actor,
        "hitl_learned_flip_decided",
        "hitl_preference",
        &preference_id.to_string(),
        receipt,
        &governance,
    )
    .await?;
    tx.commit().await.map_err(db_err)?;

    Ok(Json(json!({
        "approval_request_id":approval_id,
        "preference_id":preference_id,
        "decision":decision,
        "preference_updated":decision == "approve",
        "mode":applied_mode,
    })))
}

async fn list_preferences(
    State(st): State<ConsoleState>,
    Query(q): Query<PreferenceQuery>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let pool = require_pool(&st)?;

    let rows = sqlx::query_as::<_, PreferenceRow>(
        r#"
        SELECT id, company_id, user_ref, action_kind, decision_shape_hash,
               decision_shape, risk_band, policy_version, shape_bound, mode, risk_threshold,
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
        SELECT id, company_id, user_ref, action_kind, decision_shape_hash,
               decision_shape, risk_band, policy_version, shape_bound, mode, risk_threshold,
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
    // A preference's mode is the gate itself: `auto` lets run capabilities
    // through unasked. Refusing agents only on overrides would leave this
    // direct path to the same outcome open.
    if super::agent_oversight::principal_is_model_driven_tx(&mut tx, body.company_id, &actor)
        .await
        .map_err(db_err)?
    {
        drop(tx);
        return Err(refuse_agent_hitl_write(
            &st,
            body.company_id,
            &actor,
            AgentHitlWrite::Preference,
            body.action_kind.clone(),
        )
        .await);
    }
    // A device-authorized human membership is recorded as such. A non-model
    // operator principal (refused above if model-driven) keeps its existing
    // authority here; only a human-owned preference can queue a learned flip,
    // because that flip waits for the same human's approval.
    let human_authority = super::tool_call_approvals::active_human_decider_authority_tx(
        &mut tx,
        body.company_id,
        &actor,
        &governance,
    )
    .await
    .map_err(db_err)?;

    let row = sqlx::query_as::<_, PreferenceRow>(
        r#"
        INSERT INTO hitl_preferences
            (company_id, user_ref, action_kind, decision_shape_hash,
             decision_shape, risk_band, policy_version, shape_bound, mode, risk_threshold,
             override_count, last_override_direction, confidence)
        VALUES ($1,$2,$3,'legacy-unbound',
                '{"version":"legacy-unbound.v0"}'::jsonb,'unbound','unbound',false,
                $4,$5,0,NULL,0.5)
        ON CONFLICT (company_id, user_ref, action_kind, decision_shape_hash)
        DO UPDATE SET
            mode           = EXCLUDED.mode,
            risk_threshold = EXCLUDED.risk_threshold,
            override_count = CASE WHEN $6 THEN 0 ELSE hitl_preferences.override_count END,
            last_override_direction = CASE WHEN $6 THEN NULL ELSE hitl_preferences.last_override_direction END,
            confidence     = CASE WHEN $6 THEN 0.5 ELSE hitl_preferences.confidence END,
            updated_at     = NOW()
        RETURNING
            id, company_id, user_ref, action_kind, decision_shape_hash,
            decision_shape, risk_band, policy_version, shape_bound, mode, risk_threshold,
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
        json!({
            "action_kind": row.action_kind,
            "mode": row.mode,
            "risk_threshold": row.risk_threshold,
            "human_authority": human_authority.as_ref().map(|authority| json!({
                "principal_token_id": authority.token_id,
                "membership_id": authority.membership_id,
                "human_identity_id": authority.human_identity_id,
                "role": authority.role,
            })),
        }),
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
    if super::agent_oversight::principal_is_model_driven_tx(&mut tx, company_id, &actor)
        .await
        .map_err(db_err)?
    {
        drop(tx);
        return Err(refuse_agent_hitl_write(
            &st,
            company_id,
            &actor,
            AgentHitlWrite::Preference,
            id.to_string(),
        )
        .await);
    }
    // As in `set_preference`: a human membership is recorded as such; a
    // non-model operator principal keeps its existing authority.
    let human_authority = super::tool_call_approvals::active_human_decider_authority_tx(
        &mut tx,
        company_id,
        &actor,
        &governance,
    )
    .await
    .map_err(db_err)?;
    if actor != user_ref {
        drop(tx);
        let status = StatusCode::FORBIDDEN;
        let refusal = json!({
            "error": "an autonomy preference can only be changed by its owning principal",
            "code": "hitl_preference_owner_required",
            "reason_code": "hitl_preference_owner_required",
        });
        super::http_worker::record_governance_refusal(
            &st,
            company_id,
            &actor,
            "hitl_preference_refused",
            "hitl_preference",
            id.to_string(),
            status,
            &refusal,
        )
        .await;
        return Err((status, Json(refusal)));
    }
    let row = sqlx::query_as::<_, PreferenceRow>(
        r#"
        UPDATE hitl_preferences SET
            mode           = COALESCE($2, mode),
            risk_threshold = COALESCE($3, risk_threshold),
            updated_at     = NOW()
        WHERE id = $1
        RETURNING
            id, company_id, user_ref, action_kind, decision_shape_hash,
            decision_shape, risk_band, policy_version, shape_bound, mode, risk_threshold,
            override_count, last_override_direction, confidence, created_at, updated_at
        "#,
    )
    .bind(id)
    .bind(body.mode)
    .bind(body.risk_threshold.map(|v| v.clamp(0.0, 1.0)))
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
        json!({
            "user_ref": user_ref,
            "mode": row.mode,
            "risk_threshold": row.risk_threshold,
            "human_authority": human_authority.as_ref().map(|authority| json!({
                "principal_token_id": authority.token_id,
                "membership_id": authority.membership_id,
                "human_identity_id": authority.human_identity_id,
                "role": authority.role,
            })),
        }),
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
        SELECT id, company_id, user_ref, action_kind, risk_score, risk_band,
               decision_shape_hash, decision_shape, shape_bound, os_decision, human_override,
               direction, context,
               workflow_id, webauthn_key_id, webauthn_credential_id,
               webauthn_counter, webauthn_ceremony_id, webauthn_payload_digest,
               webauthn_response, created_at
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
    if !pref.shape_bound {
        return (
            true,
            "decision shape is unseen or unbound: surface to human".into(),
        );
    }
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

/// Outcome of one learning update.
#[derive(Debug, Clone, PartialEq)]
struct LearningOutcome {
    count: i32,
    /// A narrowing flip, written to the preference.
    applied_mode: Option<String>,
    /// A widening flip, left for the owner's approval; the stored mode is
    /// unchanged.
    proposed_mode: Option<String>,
    confidence: f64,
}

/// Order of autonomy: `always_ask` < `ask` < `auto`. An unknown mode ranks
/// lowest, so a flip away from it is never treated as narrowing.
fn autonomy_rank(mode: &str) -> u8 {
    match mode {
        "always_ask" => 0,
        "ask" => 1,
        "auto" => 2,
        _ => 0,
    }
}

/// True when moving from `from` to `to` pauses more often.
fn narrows_autonomy(from: &str, to: &str) -> bool {
    autonomy_rank(to) < autonomy_rank(from)
}

/// Apply the learning update to the preference row.
///
/// A flip that narrows autonomy is written at once. A flip that widens it is
/// returned as `proposed_mode` and the stored mode is left unchanged; only its
/// owner's approval of the queued flip can widen it.
async fn apply_learning_tx(
    tx: &mut Transaction<'_, Postgres>,
    pref: &PreferenceRow,
    shape: &DecisionShape,
    direction: &str,
    company_id: Uuid,
) -> Result<LearningOutcome, (StatusCode, Json<Value>)> {
    if !shape.bound {
        return Ok(LearningOutcome {
            count: pref.override_count,
            applied_mode: None,
            proposed_mode: None,
            confidence: pref.confidence,
        });
    }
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
    let new_mode = if new_count >= CONSECUTIVE_FLIP_THRESHOLD {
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
        flipped
    } else {
        None
    };
    let (applied_mode, proposed_mode) = match new_mode {
        Some(mode) if narrows_autonomy(&pref.mode, &mode) => (Some(mode), None),
        other => (None, other),
    };

    // Persist the update
    let mode_to_write = applied_mode.as_deref().unwrap_or(pref.mode.as_str());

    sqlx::query(
        r#"
        INSERT INTO hitl_preferences
            (company_id, user_ref, action_kind, decision_shape_hash, decision_shape,
             risk_band, policy_version, shape_bound, mode, risk_threshold,
             override_count, last_override_direction, confidence)
        VALUES ($1,$2,$3,$4,$5,$6,$7,true,$8,$9,$10,$11,$12)
        ON CONFLICT (company_id, user_ref, action_kind, decision_shape_hash) DO UPDATE SET
            mode                    = $8,
            override_count          = $10,
            last_override_direction = $11,
            confidence              = $12,
            updated_at              = NOW()
        "#,
    )
    .bind(company_id)
    .bind(&pref.user_ref)
    .bind(&pref.action_kind)
    .bind(&shape.digest)
    .bind(&shape.value)
    .bind(&shape.risk_band)
    .bind(&shape.policy_version)
    .bind(mode_to_write)
    .bind(pref.risk_threshold)
    .bind(new_count)
    .bind(direction)
    .bind(new_confidence)
    .execute(&mut **tx)
    .await
    .map_err(db_err)?;

    Ok(LearningOutcome {
        count: new_count,
        applied_mode,
        proposed_mode,
        confidence: new_confidence,
    })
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
    shape: &DecisionShape,
) -> Result<PreferenceRow, (StatusCode, Json<Value>)> {
    let row = sqlx::query_as::<_, PreferenceRow>(
        r#"
        SELECT id, company_id, user_ref, action_kind, decision_shape_hash,
               decision_shape, risk_band, policy_version, shape_bound, mode, risk_threshold,
               override_count, last_override_direction, confidence, created_at, updated_at
        FROM hitl_preferences
        WHERE company_id = $1 AND user_ref = $2 AND action_kind = $3
          AND decision_shape_hash = $4 AND shape_bound = true
        "#,
    )
    .bind(company_id)
    .bind(user_ref)
    .bind(action_kind)
    .bind(&shape.digest)
    .fetch_optional(pool)
    .await
    .map_err(db_err)?;

    Ok(row.unwrap_or_else(|| PreferenceRow {
        id: Uuid::nil(),
        company_id,
        user_ref: user_ref.to_string(),
        action_kind: action_kind.to_string(),
        decision_shape_hash: shape.digest.clone(),
        decision_shape: sqlx::types::Json(shape.value.clone()),
        risk_band: shape.risk_band.clone(),
        policy_version: shape.policy_version.clone(),
        shape_bound: false,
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
    shape: &DecisionShape,
) -> Result<PreferenceRow, (StatusCode, Json<Value>)> {
    let row = sqlx::query_as::<_, PreferenceRow>(
        r#"
        SELECT id, company_id, user_ref, action_kind, decision_shape_hash,
               decision_shape, risk_band, policy_version, shape_bound, mode, risk_threshold,
               override_count, last_override_direction, confidence, created_at, updated_at
        FROM hitl_preferences
        WHERE company_id = $1 AND user_ref = $2 AND action_kind = $3
          AND decision_shape_hash = $4 AND shape_bound = true
        FOR UPDATE
        "#,
    )
    .bind(company_id)
    .bind(user_ref)
    .bind(action_kind)
    .bind(&shape.digest)
    .fetch_optional(&mut **tx)
    .await
    .map_err(db_err)?;

    Ok(row.unwrap_or_else(|| PreferenceRow {
        id: Uuid::nil(),
        company_id,
        user_ref: user_ref.to_string(),
        action_kind: action_kind.to_string(),
        decision_shape_hash: shape.digest.clone(),
        decision_shape: sqlx::types::Json(shape.value.clone()),
        risk_band: shape.risk_band.clone(),
        policy_version: shape.policy_version.clone(),
        shape_bound: false,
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
async fn test_human_authority(
    pool: &PgPool,
    company_id: Uuid,
    label: &str,
) -> super::tool_call_approvals::TestHumanDecisionAuthority {
    let mut authority = super::tool_call_approvals::seed_test_human_decision_authority(
        pool, company_id, label, "owner",
    )
    .await;
    let actor = format!("human-membership:{}", authority.membership_id);
    let token_id =
        Uuid::parse_str(authority.governance["principal_token_id"].as_str().unwrap()).unwrap();
    sqlx::query("UPDATE company_principal_tokens SET principal=$2 WHERE id=$1")
        .bind(token_id)
        .bind(&actor)
        .execute(pool)
        .await
        .unwrap();
    authority.actor = actor.clone();
    authority.governance["authenticated_principal"] = json!(actor);
    authority
}

#[cfg(test)]
fn test_human_headers(
    authority: &super::tool_call_approvals::TestHumanDecisionAuthority,
) -> HeaderMap {
    let mut headers = HeaderMap::new();
    headers.insert(
        super::work_package_governance::PRINCIPAL_TOKEN_HEADER,
        authority.principal_token.parse().unwrap(),
    );
    headers
}

#[cfg(test)]
mod decision_shape_invariant_tests {
    use super::*;

    #[test]
    fn learned_auto_does_not_authorize_a_materially_higher_risk_shape() {
        let preference = PreferenceRow {
            id: Uuid::new_v4(),
            company_id: Uuid::new_v4(),
            user_ref: "operator".into(),
            action_kind: "external_api_call".into(),
            decision_shape_hash: "shape-a".into(),
            decision_shape: sqlx::types::Json(json!({"version": DECISION_SHAPE_VERSION})),
            risk_band: "medium".into(),
            policy_version: "policy-v1".into(),
            shape_bound: false,
            mode: "auto".into(),
            risk_threshold: 0.5,
            override_count: CONSECUTIVE_FLIP_THRESHOLD,
            last_override_direction: Some("toward_auto".into()),
            confidence: 0.8,
            created_at: Utc::now(),
            updated_at: Utc::now(),
        };

        let (should_pause, _) = decide(&preference, 0.91);
        assert!(
            should_pause,
            "learned autonomy for one decision shape must not authorize a higher-risk shape"
        );
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn learned_autonomy_is_scoped_to_the_exact_decision_shape(pool: PgPool) {
        let company_id: Uuid = sqlx::query_scalar(
            "INSERT INTO companies(slug,display_name) VALUES('hitl-shape-scope','HITL shape scope') RETURNING id",
        )
        .fetch_one(&pool)
        .await
        .unwrap();
        let context_a = json!({
            "resource": "vendor:alpha",
            "scope": "invoice:approve",
            "value_band": "high",
            "policy_version": "ap-policy-v3"
        });
        let shape_a = decision_shape("external_api_call", 0.75, &context_a);

        let authority = test_human_authority(&pool, company_id, "shape-owner").await;
        let headers = test_human_headers(&authority);
        let state = ConsoleState::new(
            std::path::PathBuf::from("/tmp/hsm-hitl-decision-shape"),
            Some(pool.clone()),
        );
        let mut last_override = Value::Null;
        for _ in 0..CONSECUTIVE_FLIP_THRESHOLD {
            let Json(recorded) = record_override(
                State(state.clone()),
                headers.clone(),
                Json(
                    serde_json::from_value(json!({
                        "company_id":company_id,"user_ref":"forged-user",
                        "action_kind":"external_api_call","risk_score":0.75,
                        "os_decision":"pause","human_override":"confirmed",
                        "context":context_a,
                    }))
                    .unwrap(),
                ),
            )
            .await
            .unwrap();
            last_override = recorded;
        }
        assert_eq!(last_override["learned_flip_proposed"], true);
        assert_eq!(last_override["preference_updated"], false);
        let preference_id: Uuid = sqlx::query_scalar(
            "SELECT id FROM hitl_preferences WHERE company_id=$1 AND user_ref=$2 AND decision_shape_hash=$3",
        )
        .bind(company_id)
        .bind(&authority.actor)
        .bind(&shape_a.digest)
        .fetch_one(&pool)
        .await
        .unwrap();
        let Json(before_approval) = should_pause(
            State(state.clone()),
            Extension(super::super::http_api::VerifiedMutationAdmission {
                company_id,
                actor: authority.actor.clone(),
                platform_authority: false,
            }),
            Json(ShouldPauseBody {
                company_id,
                user_ref: authority.actor.clone(),
                action_kind: "external_api_call".into(),
                risk_score: 0.75,
                context: context_a.clone(),
            }),
        )
        .await
        .unwrap();
        assert_eq!(
            before_approval["should_pause"], true,
            "learning is a proposal until its owner approves"
        );
        let other_human = test_human_authority(&pool, company_id, "other-shape-owner").await;
        let refused = decide_learned_preference_flip(
            State(state.clone()),
            Path((company_id, preference_id)),
            test_human_headers(&other_human),
            Json(LearnedPreferenceFlipDecisionBody {
                decision: "approve".into(),
                reason: None,
            }),
        )
        .await
        .expect_err("another human cannot approve the owner's learned preference");
        assert_eq!(refused.0, StatusCode::FORBIDDEN);
        assert_eq!(refused.1["code"], "hitl_flip_not_preference_owner");
        let receipt_reason: String = sqlx::query_scalar(
            "SELECT payload->>'reason_code' FROM governance_events WHERE company_id=$1 AND action='hitl_learned_flip_refused' AND subject_id=$2 ORDER BY created_at DESC LIMIT 1",
        )
        .bind(company_id)
        .bind(preference_id.to_string())
        .fetch_one(&pool)
        .await
        .expect("non-owner learned flip refusal receipt");
        assert_eq!(receipt_reason, "hitl_flip_not_preference_owner");
        decide_learned_preference_flip(
            State(state.clone()),
            Path((company_id, preference_id)),
            headers,
            Json(LearnedPreferenceFlipDecisionBody {
                decision: "approve".into(),
                reason: Some("Reviewed exact decision shape".into()),
            }),
        )
        .await
        .unwrap();
        let admission = super::super::http_api::VerifiedMutationAdmission {
            company_id,
            actor: authority.actor.clone(),
            platform_authority: false,
        };
        let decision = |risk_score: f64, context: Value| ShouldPauseBody {
            company_id,
            user_ref: authority.actor.clone(),
            action_kind: "external_api_call".into(),
            risk_score,
            context,
        };

        let Json(matched) = should_pause(
            State(state.clone()),
            Extension(admission.clone()),
            Json(decision(0.75, context_a.clone())),
        )
        .await
        .unwrap();
        assert_eq!(matched["should_pause"], json!(false));
        assert_eq!(matched["decision_shape_hash"], json!(shape_a.digest));

        let mut context_b = context_a.clone();
        context_b["resource"] = json!("vendor:beta");
        let Json(unseen_resource) = should_pause(
            State(state.clone()),
            Extension(admission.clone()),
            Json(decision(0.75, context_b)),
        )
        .await
        .unwrap();
        assert_eq!(unseen_resource["should_pause"], json!(true));

        let Json(higher_risk) = should_pause(
            State(state),
            Extension(admission),
            Json(decision(0.95, context_a)),
        )
        .await
        .unwrap();
        assert_eq!(higher_risk["should_pause"], json!(true));
        assert_eq!(higher_risk["risk_band"], json!("critical"));
    }

    /// Learned narrowing applies at once with a receipt; learned widening
    /// still only queues the owner's approval and leaves the gate as it was.
    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn learning_narrows_autonomy_at_once_and_only_proposes_widening(pool: PgPool) {
        let company_id: Uuid = sqlx::query_scalar(
            "INSERT INTO companies(slug,display_name) VALUES('hitl-learning-gate','HITL learning gate') RETURNING id",
        )
        .fetch_one(&pool)
        .await
        .unwrap();
        let context = json!({
            "resource": "vendor:alpha",
            "scope": "invoice:approve",
            "value_band": "high",
            "policy_version": "ap-policy-v3"
        });
        let shape = decision_shape("external_api_call", 0.75, &context);
        let authority = test_human_authority(&pool, company_id, "learning-owner").await;
        let headers = test_human_headers(&authority);
        let state = ConsoleState::new(
            std::path::PathBuf::from("/tmp/hsm-hitl-learning-gate"),
            Some(pool.clone()),
        );
        let override_n_times = |os_decision: &'static str, human_override: &'static str| {
            let state = state.clone();
            let headers = headers.clone();
            let context = context.clone();
            async move {
                let mut last = Value::Null;
                for _ in 0..CONSECUTIVE_FLIP_THRESHOLD {
                    let Json(recorded) = record_override(
                        State(state.clone()),
                        headers.clone(),
                        Json(
                            serde_json::from_value(json!({
                                "company_id":company_id,"user_ref":"forged-user",
                                "action_kind":"external_api_call","risk_score":0.75,
                                "os_decision":os_decision,"human_override":human_override,
                                "context":context,
                            }))
                            .unwrap(),
                        ),
                    )
                    .await
                    .unwrap();
                    last = recorded;
                }
                last
            }
        };
        let stored_mode = || {
            let pool = pool.clone();
            let actor = authority.actor.clone();
            let digest = shape.digest.clone();
            async move {
                sqlx::query_scalar::<_, String>(
                    "SELECT mode FROM hitl_preferences WHERE company_id=$1 AND user_ref=$2 AND decision_shape_hash=$3",
                )
                .bind(company_id)
                .bind(actor)
                .bind(digest)
                .fetch_one(&pool)
                .await
                .unwrap()
            }
        };
        let receipts = |action: &'static str| {
            let pool = pool.clone();
            async move {
                sqlx::query_scalar::<_, sqlx::types::Json<Value>>(
                    "SELECT payload FROM governance_events WHERE company_id=$1 AND action=$2 ORDER BY created_at",
                )
                .bind(company_id)
                .bind(action)
                .fetch_all(&pool)
                .await
                .unwrap()
                .into_iter()
                .map(|payload| payload.0)
                .collect::<Vec<_>>()
            }
        };
        let flip_requests = || {
            let pool = pool.clone();
            async move {
                sqlx::query_scalar::<_, i64>(
                    "SELECT COUNT(*) FROM company_approval_requests WHERE company_id=$1 AND action_type='hitl_preference_flip'",
                )
                .bind(company_id)
                .fetch_one(&pool)
                .await
                .unwrap()
            }
        };

        // Three "the OS should have paused" overrides narrow ask -> always_ask.
        let narrowed = override_n_times("proceed", "blocked").await;
        assert_eq!(narrowed["preference_updated"], true, "{narrowed}");
        assert_eq!(narrowed["new_mode"], "always_ask", "{narrowed}");
        assert_eq!(narrowed["learned_flip_proposed"], false, "{narrowed}");
        assert_eq!(narrowed["attestation"], "principal_token", "{narrowed}");
        assert_eq!(narrowed["signing_key_id"], Value::Null, "{narrowed}");
        assert_eq!(stored_mode().await, "always_ask");
        assert_eq!(flip_requests().await, 0, "a narrowing needs no approval");
        let narrowing_receipts = receipts("hitl_autonomy_narrowed").await;
        assert_eq!(narrowing_receipts.len(), 1, "{narrowing_receipts:?}");
        assert_eq!(narrowing_receipts[0]["from_mode"], "ask");
        assert_eq!(narrowing_receipts[0]["to_mode"], "always_ask");
        assert_eq!(narrowing_receipts[0]["attestation"], "principal_token");
        let recorded = receipts("hitl_override_recorded").await;
        assert!(
            recorded
                .iter()
                .all(|receipt| receipt["attestation"] == "principal_token"),
            "{recorded:?}"
        );

        // Three "it was fine to proceed" overrides would widen always_ask ->
        // ask: that stays a proposal for the owner and the gate is unchanged.
        let widening = override_n_times("pause", "confirmed").await;
        assert_eq!(widening["preference_updated"], false, "{widening}");
        assert_eq!(widening["new_mode"], Value::Null, "{widening}");
        assert_eq!(widening["learned_flip_proposed"], true, "{widening}");
        assert_eq!(widening["proposed_mode"], "ask", "{widening}");
        assert_eq!(stored_mode().await, "always_ask");
        assert_eq!(flip_requests().await, 1);
        assert_eq!(receipts("hitl_autonomy_narrowed").await.len(), 1);
        let proposals = receipts("hitl_autonomy_widening_proposed").await;
        assert_eq!(proposals.len(), 1, "{proposals:?}");
        assert_eq!(proposals[0]["from_mode"], "always_ask");
        assert_eq!(proposals[0]["to_mode"], "ask");
        assert_eq!(
            proposals[0]["approval_request_id"],
            widening["approval_request_id"]
        );
    }
}

#[cfg(test)]
mod mutation_authorization_tests {
    use super::*;
    use axum::body::Body;
    use axum::http::{Method, Request};
    use tower::ServiceExt;

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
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
                override_body.clone(),
            )
            .await,
            StatusCode::FORBIDDEN
        );
        let refusal: String = sqlx::query_scalar(
            "SELECT payload->>'reason' FROM governance_events WHERE company_id=$1 AND action='hitl_override_refused' ORDER BY created_at DESC LIMIT 1",
        )
        .bind(company_id)
        .fetch_one(pool)
        .await
        .expect("delegated agent override refusal receipt");
        assert_eq!(refusal, "hitl_override_requires_human");
        let human = test_human_authority(pool, company_id, "override-owner").await;
        assert_eq!(
            request(
                state.clone(),
                Method::POST,
                "/api/company/hitl/record-override".to_string(),
                &human.principal_token,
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
        assert_eq!(recorded_user, human.actor);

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

        let bootstrap =
            super::super::work_package_api::bootstrap_owner_principal(pool, company_id, true)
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
            body["risk_score"].as_f64().unwrap_or_default(),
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
            "risk_score": 0.75,
            "os_decision": "pause",
            "human_override": "confirmed",
            "context": {
                "note": "operator approved the deploy",
                "resource": "deployment:production",
                "scope": "release",
                "value_band": "high",
                "policy_version": "deploy-policy-v1"
            },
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

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn a_signed_override_is_stored_and_independently_verifiable(pool: PgPool) {
        let fx = fixture(&pool, "hitl-sig-happy", false).await;
        register_signing_key(
            &pool,
            fx.company_id,
            "owner",
            "company_agent",
            None,
            &fx.public_key,
            "test",
            None,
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
        let (recorded_at, action_kind, os_decision, human_override, context, risk_score) =
            sqlx::query_as::<
                _,
                (
                    chrono::DateTime<chrono::Utc>,
                    String,
                    String,
                    String,
                    Value,
                    f64,
                ),
            >(
                "SELECT created_at, action_kind, os_decision, human_override, context, risk_score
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
                risk_score,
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

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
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

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn an_agent_cannot_record_a_human_override(pool: PgPool) {
        // Three same-direction overrides flip a preference to `auto`, which
        // lets run capabilities through unasked. An agent holding policy scope
        // must not be able to train its own gate open.
        let fx = fixture(&pool, "hitl-agent-override", false).await;
        let bot_token = seed_policy_agent(&pool, fx.company_id).await;

        let body = override_body(&fx);
        let bot = Fixture {
            owner_token: bot_token.to_string(),
            ..fx
        };
        assert_eq!(
            post_override(&pool, &bot, body, "/tmp/hsm-hitl-agent-override").await,
            Code::FORBIDDEN
        );
        let recorded: i64 =
            sqlx::query_scalar("SELECT count(*) FROM hitl_override_events WHERE company_id=$1")
                .bind(bot.company_id)
                .fetch_one(&pool)
                .await
                .unwrap();
        assert_eq!(recorded, 0, "a refused override leaves no record");
        let receipts: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM governance_events WHERE company_id=$1 AND action='hitl_override_refused'",
        )
        .bind(bot.company_id)
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(receipts, 1, "the refusal is receipted");
    }

    /// Seeds a model-backed agent that the bootstrap owner delegated policy
    /// scope to, and returns its principal token.
    async fn seed_policy_agent(pool: &PgPool, company_id: Uuid) -> &'static str {
        let (owner_id, owner_name): (Uuid, String) = sqlx::query_as(
            "SELECT id, name FROM company_agents WHERE company_id=$1 AND role='owner' AND adapter_type IS NULL LIMIT 1",
        )
        .bind(company_id)
        .fetch_one(pool)
        .await
        .expect("bootstrap owner");
        let bot_id: Uuid = sqlx::query_scalar(
            "INSERT INTO company_agents(company_id,name,role,status,adapter_type) VALUES($1,'sales-bot','member','active','claude') RETURNING id",
        )
        .bind(company_id)
        .fetch_one(pool)
        .await
        .unwrap();
        let bot_token = "hsmp_hitl_agent_override_token";
        sqlx::query(
            r#"INSERT INTO company_principal_tokens
               (company_id,principal,token_hash,created_by,principal_kind,principal_id)
               VALUES($1,'sales-bot',$2,$3,'company_agent',$4)"#,
        )
        .bind(company_id)
        .bind(super::super::work_package_governance::hash_principal_token(
            bot_token,
        ))
        .bind(&owner_name)
        .bind(bot_id)
        .execute(pool)
        .await
        .unwrap();
        sqlx::query(
            r#"INSERT INTO company_delegations
               (company_id,grantor,grantee,action_scope,expires_at,grantor_kind,grantor_id,grantee_kind,grantee_id)
               VALUES($1,$2,'sales-bot',$3,now()+interval '1 hour','company_agent',$4,'company_agent',$5)"#,
        )
        .bind(company_id)
        .bind(&owner_name)
        .bind(super::super::work_package_governance::SCOPE_POLICY)
        .bind(owner_id)
        .bind(bot_id)
        .execute(pool)
        .await
        .unwrap();
        bot_token
    }

    async fn send(
        pool: &PgPool,
        company_id: Uuid,
        token: &str,
        method: Method,
        uri: String,
        body: Value,
    ) -> Code {
        let state = ConsoleState::new(
            std::path::PathBuf::from("/tmp/hsm-hitl-agent-preference"),
            Some(pool.clone()),
        );
        let request = Request::builder()
            .method(method)
            .uri(uri)
            .header("content-type", "application/json")
            .header(
                super::super::work_package_governance::PRINCIPAL_TOKEN_HEADER,
                HeaderValue::from_str(token).unwrap(),
            )
            .header(
                super::super::http_api::PRINCIPAL_COMPANY_HEADER,
                HeaderValue::from_str(&company_id.to_string()).unwrap(),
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

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn an_agent_cannot_set_or_update_an_autonomy_preference(pool: PgPool) {
        // `mode=auto` is the gate itself. Refusing agent overrides is not
        // enough if the agent can write the mode directly.
        let fx = fixture(&pool, "hitl-agent-preference", false).await;
        let bot_token = seed_policy_agent(&pool, fx.company_id).await;
        let owner_name: String = sqlx::query_scalar(
            "SELECT name FROM company_agents WHERE company_id=$1 AND role='owner' AND adapter_type IS NULL LIMIT 1",
        )
        .bind(fx.company_id)
        .fetch_one(&pool)
        .await
        .unwrap();
        let preference_id: Uuid = sqlx::query_scalar(
            r#"INSERT INTO hitl_preferences(company_id,user_ref,action_kind,mode)
               VALUES($1,$2,'tool_execution','ask') RETURNING id"#,
        )
        .bind(fx.company_id)
        .bind(&owner_name)
        .fetch_one(&pool)
        .await
        .unwrap();
        let mode = |pool: PgPool| async move {
            sqlx::query_scalar::<_, String>("SELECT mode FROM hitl_preferences WHERE id=$1")
                .bind(preference_id)
                .fetch_one(&pool)
                .await
                .unwrap()
        };

        assert_eq!(
            send(
                &pool,
                fx.company_id,
                bot_token,
                Method::PUT,
                format!("/api/company/hitl/preferences/{preference_id}"),
                json!({"mode": "auto"}),
            )
            .await,
            Code::FORBIDDEN,
            "an agent cannot flip a person's preference to auto"
        );
        assert_eq!(mode(pool.clone()).await, "ask");
        assert_eq!(
            send(
                &pool,
                fx.company_id,
                bot_token,
                Method::POST,
                "/api/company/hitl/preferences".to_string(),
                json!({
                    "company_id": fx.company_id,
                    "user_ref": "ignored-server-derives-actor",
                    "action_kind": "tool_execution",
                    "mode": "auto"
                }),
            )
            .await,
            Code::FORBIDDEN,
            "an agent cannot write its own auto preference"
        );
        let agent_rows: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM hitl_preferences WHERE company_id=$1 AND user_ref='sales-bot'",
        )
        .bind(fx.company_id)
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(agent_rows, 0, "a refused set leaves no row");
        let receipts: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM governance_events WHERE company_id=$1 AND action='hitl_preference_refused'",
        )
        .bind(fx.company_id)
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(receipts, 2, "both refusals are receipted");

        // Control: the person who owns the preference can still change it.
        assert_eq!(
            send(
                &pool,
                fx.company_id,
                &fx.owner_token,
                Method::PUT,
                format!("/api/company/hitl/preferences/{preference_id}"),
                json!({"mode": "auto"}),
            )
            .await,
            Code::OK
        );
        assert_eq!(mode(pool.clone()).await, "auto");
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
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

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn a_tampered_override_is_refused_and_leaves_no_record(pool: PgPool) {
        let fx = fixture(&pool, "hitl-sig-tamper", false).await;
        register_signing_key(
            &pool,
            fx.company_id,
            "owner",
            "company_agent",
            None,
            &fx.public_key,
            "test",
            None,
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

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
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

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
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

#[cfg(test)]
mod posture_floor_tests {
    //! Risk-posture floors over HITL (bead hsm-doctrine-risk-posture-dial-qava).

    use super::*;
    use axum::body::{to_bytes, Body};
    use axum::http::{Method, Request};
    use tower::ServiceExt;

    async fn seed_company(pool: &PgPool, slug: &str) -> Uuid {
        sqlx::query_scalar("INSERT INTO companies(slug,display_name) VALUES($1,$1) RETURNING id")
            .bind(slug)
            .fetch_one(pool)
            .await
            .unwrap()
    }

    async fn set_posture_sql(pool: &PgPool, company_id: Uuid, level: &str) {
        sqlx::query(
            r#"UPDATE companies
               SET metadata = jsonb_set(COALESCE(metadata,'{}'::jsonb), '{risk_posture}',
                   jsonb_build_object('level',$2::text), true)
               WHERE id=$1"#,
        )
        .bind(company_id)
        .bind(level)
        .execute(pool)
        .await
        .unwrap();
    }

    fn admission_for(company_id: Uuid) -> super::super::http_api::VerifiedMutationAdmission {
        super::super::http_api::VerifiedMutationAdmission {
            company_id,
            actor: "operator".into(),
            platform_authority: false,
        }
    }

    /// The acceptance arc: the same action proceeds under `normal`, pauses
    /// under `elevated` (auto floored to ask), pauses under `lockdown`.
    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn same_action_tightens_as_posture_rises(pool: PgPool) {
        let company_id = seed_company(&pool, "posture-floor-arc").await;
        let context = json!({
            "resource": "vendor:alpha",
            "scope": "invoice:approve",
            "value_band": "high",
            "policy_version": "ap-policy-v3"
        });
        let shape = decision_shape("external_api_call", 0.75, &context);
        let human = test_human_authority(&pool, company_id, "posture-owner").await;
        sqlx::query(
            "INSERT INTO hitl_preferences(company_id,user_ref,action_kind,mode,decision_shape_hash,decision_shape,risk_band,policy_version,shape_bound) VALUES($1,$2,'external_api_call','auto',$3,$4,$5,$6,true)",
        )
        .bind(company_id)
        .bind(&human.actor)
        .bind(&shape.digest)
        .bind(sqlx::types::Json(shape.value.clone()))
        .bind(&shape.risk_band)
        .bind(&shape.policy_version)
        .execute(&pool)
        .await
        .unwrap();
        let state = ConsoleState::new(
            std::path::PathBuf::from("/tmp/hsm-posture-floor-arc"),
            Some(pool.clone()),
        );
        let call = |st: ConsoleState| {
            let actor = human.actor.clone();
            let context = context.clone();
            async move {
                let Json(decision) = should_pause(
                    State(st),
                    Extension(super::super::http_api::VerifiedMutationAdmission {
                        company_id,
                        actor: actor.clone(),
                        platform_authority: false,
                    }),
                    Json(ShouldPauseBody {
                        company_id,
                        user_ref: actor,
                        action_kind: "external_api_call".into(),
                        risk_score: 0.75,
                        context,
                    }),
                )
                .await
                .unwrap();
                decision
            }
        };

        let normal = call(state.clone()).await;
        assert_eq!(
            normal["should_pause"],
            json!(false),
            "auto proceeds under normal"
        );
        assert_eq!(normal["posture"], json!("normal"));

        set_posture_sql(&pool, company_id, "elevated").await;
        let elevated = call(state.clone()).await;
        assert_eq!(
            elevated["should_pause"],
            json!(true),
            "elevated floors auto to ask"
        );
        assert_eq!(elevated["posture"], json!("elevated"));

        set_posture_sql(&pool, company_id, "lockdown").await;
        let lockdown = call(state).await;
        assert_eq!(lockdown["should_pause"], json!(true));
        assert_eq!(lockdown["posture"], json!("lockdown"));
    }

    /// Seed a governed principal with a policy-scope delegation, returning
    /// the bearer token — the same recipe the route-scope test above uses.
    async fn seed_policy_principal(pool: &PgPool, company_id: Uuid) -> &'static str {
        let owner_id: Uuid = sqlx::query_scalar(
            "INSERT INTO company_agents(company_id,name,role,status) VALUES($1,'posture-owner','owner','active') RETURNING id",
        )
        .bind(company_id)
        .fetch_one(pool)
        .await
        .unwrap();
        let worker_id: Uuid = sqlx::query_scalar(
            "INSERT INTO company_agents(company_id,name,role,status) VALUES($1,'posture-operator','worker','active') RETURNING id",
        )
        .bind(company_id)
        .fetch_one(pool)
        .await
        .unwrap();
        let token = "hsmp_posture_dial_test_token";
        sqlx::query(
            r#"INSERT INTO company_principal_tokens
               (company_id,principal,token_hash,created_by,principal_kind,principal_id)
               VALUES($1,'posture-operator',$2,'posture-owner','company_agent',$3)"#,
        )
        .bind(company_id)
        .bind(super::super::work_package_governance::hash_principal_token(
            token,
        ))
        .bind(worker_id)
        .execute(pool)
        .await
        .unwrap();
        sqlx::query(
            r#"INSERT INTO company_delegations
               (company_id,grantor,grantee,action_scope,expires_at,grantor_kind,grantor_id,grantee_kind,grantee_id)
               VALUES($1,'posture-owner','posture-operator',$4,now()+interval '1 hour',
                      'company_agent',$2,'company_agent',$3)"#,
        )
        .bind(company_id)
        .bind(owner_id)
        .bind(worker_id)
        .bind(super::super::work_package_governance::SCOPE_POLICY)
        .execute(pool)
        .await
        .unwrap();
        token
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn posture_changes_are_receipted_and_readable(pool: PgPool) {
        let company_id = seed_company(&pool, "posture-endpoint-receipts").await;
        let token = seed_policy_principal(&pool, company_id).await;
        let state = ConsoleState::new(
            std::path::PathBuf::from("/tmp/hsm-posture-endpoint"),
            Some(pool.clone()),
        );
        let send = |method: Method, body: Option<Value>| {
            let state = state.clone();
            async move {
                let request = Request::builder()
                    .method(method)
                    .uri(format!("/api/company/companies/{company_id}/risk-posture"))
                    .header("content-type", "application/json")
                    .header(
                        super::super::work_package_governance::PRINCIPAL_TOKEN_HEADER,
                        token,
                    );
                let request = match body {
                    Some(value) => request.body(Body::from(value.to_string())).unwrap(),
                    None => request.body(Body::empty()).unwrap(),
                };
                let response = super::super::risk_posture::router()
                    .with_state(state)
                    .oneshot(request)
                    .await
                    .unwrap();
                let status = response.status();
                let bytes = to_bytes(response.into_body(), 1 << 20).await.unwrap();
                let value: Value = serde_json::from_slice(&bytes).unwrap();
                (status, value)
            }
        };

        let (status, raised) = send(
            Method::PUT,
            Some(json!({"level": "elevated", "reason": "incident drill"})),
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(raised["level"], "elevated");
        assert_eq!(raised["previous_level"], "normal");

        let (status, read) = send(Method::GET, None).await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(read["level"], "elevated");

        // Lowering goes through the same governed path and is receipted too.
        let (status, lowered) = send(Method::PUT, Some(json!({"level": "normal"}))).await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(lowered["previous_level"], "elevated");

        let receipts: Vec<sqlx::types::Json<Value>> = sqlx::query_scalar(
            r#"SELECT payload FROM governance_events
               WHERE company_id=$1 AND action='risk_posture_changed'
               ORDER BY created_at"#,
        )
        .bind(company_id)
        .fetch_all(&pool)
        .await
        .unwrap();
        assert_eq!(receipts.len(), 2, "every posture change is receipted");
        assert_eq!(receipts[0].0["to"], "elevated");
        assert_eq!(receipts[1].0["from"], "elevated");
        assert_eq!(receipts[1].0["to"], "normal");
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn posture_change_refuses_unverified_principals(pool: PgPool) {
        let company_id: Uuid = sqlx::query_scalar(
            r#"INSERT INTO companies (slug,display_name,metadata)
               VALUES ('posture-auth-gate','posture-auth-gate',
                 jsonb_build_object('work_package_policy',jsonb_build_object(
                   'require_principal_token',true,'enforce_delegation',true)))
               RETURNING id"#,
        )
        .fetch_one(&pool)
        .await
        .unwrap();
        set_posture_sql(&pool, company_id, "lockdown").await;
        let state = ConsoleState::new(
            std::path::PathBuf::from("/tmp/hsm-posture-auth-gate"),
            Some(pool.clone()),
        );

        // An ungoverned attempt to LOWER the posture must fail at the gate.
        let response = super::super::risk_posture::router()
            .with_state(state)
            .oneshot(
                Request::builder()
                    .method(Method::PUT)
                    .uri(format!("/api/company/companies/{company_id}/risk-posture"))
                    .header("content-type", "application/json")
                    .body(Body::from(json!({"level": "normal"}).to_string()))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::UNAUTHORIZED);

        let level: Option<String> = sqlx::query_scalar(
            "SELECT metadata->'risk_posture'->>'level' FROM companies WHERE id=$1",
        )
        .bind(company_id)
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(level.as_deref(), Some("lockdown"), "posture must not lower");
    }
}
