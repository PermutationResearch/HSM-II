//! Governed WebAuthn registration and payload-bound authentication ceremonies.
//!
//! Ceremony state is server-owned, expires quickly, and is consumed under a
//! row lock. The authentication helper is reused by the HITL recorder so the
//! assertion and the approval event commit together.

use axum::{
    extract::{Path, State},
    http::{HeaderMap, StatusCode},
    routing::post,
    Json, Router,
};
use chrono::{Duration, Utc};
use serde::Deserialize;
use serde_json::{json, Value};
use sqlx::types::Json as SqlxJson;
use sqlx::{Postgres, Row, Transaction};
use uuid::Uuid;
use webauthn_rs::prelude::{Passkey, PublicKeyCredential, RegisterPublicKeyCredential};

use crate::console::ConsoleState;

use super::tool_catalog::{record_governed_receipt_tx, require_governed_principal_tx};
use super::work_package_governance::{SCOPE_POLICY, SCOPE_SIGNING_KEYS};
use super::{bad_request, db_err, no_db, verify_company};

const CEREMONY_TTL: Duration = Duration::minutes(5);
const RECEIPT_REGISTRATION_STARTED: &str = "webauthn_registration_started";
const RECEIPT_REGISTRATION_COMPLETED: &str = "webauthn_registration_completed";
const RECEIPT_AUTHENTICATION_STARTED: &str = "webauthn_authentication_started";

struct ConfiguredWebauthn {
    rp_id: String,
    origin: String,
    verifier: webauthn_rs::Webauthn,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct RegistrationStartBody {
    principal: String,
    #[serde(default)]
    display_name: Option<String>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct RegistrationFinishBody {
    ceremony_id: Uuid,
    response: RegisterPublicKeyCredential,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct AuthenticationStartBody {
    #[serde(default)]
    target: Option<AuthenticationTarget>,
    #[serde(default)]
    action_kind: Option<String>,
    #[serde(default)]
    risk_score: Option<f64>,
    #[serde(default)]
    os_decision: Option<String>,
    #[serde(default)]
    human_override: Option<String>,
    #[serde(default)]
    context: Option<Value>,
    #[serde(default)]
    workflow_id: Option<Uuid>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct ExtensionEffectApprovalFinishBody {
    challenge_id: Uuid,
    decision: String,
    ceremony_id: Uuid,
    response: PublicKeyCredential,
}

#[derive(Debug, Deserialize)]
#[serde(
    tag = "kind",
    rename_all = "snake_case",
    rename_all_fields = "camelCase"
)]
enum AuthenticationTarget {
    TaskDecision {
        task_id: Uuid,
        decision_mode: String,
        #[serde(default)]
        reason: String,
    },
    TaskStateDecision {
        task_id: Uuid,
        state: String,
        source_channel_id: Uuid,
        source_message_id: Uuid,
    },
    EmailDecision {
        item_id: Uuid,
        decision: String,
        #[serde(default)]
        reason: String,
    },
    ExtensionEffectDecision {
        challenge_id: Uuid,
        decision: String,
    },
    DshCapabilityPromotion {
        adaptation_id: String,
        expected_version: i64,
        #[serde(default)]
        reason: String,
    },
}

#[derive(Clone, Debug)]
pub(crate) struct VerifiedWebauthnAssertion {
    pub key_id: String,
    pub credential_id: String,
    pub principal: String,
    pub counter: u32,
    pub ceremony_id: Uuid,
    pub payload_digest: String,
    pub response: Value,
}

pub fn router() -> Router<ConsoleState> {
    Router::new()
        .route(
            "/api/company/companies/:company_id/work-packages/signing-keys/webauthn/registration/start",
            post(registration_start),
        )
        .route(
            "/api/company/companies/:company_id/work-packages/signing-keys/webauthn/registration/finish",
            post(registration_finish),
        )
        .route(
            "/api/company/companies/:company_id/hitl/webauthn/authentication/start",
            post(authentication_start),
        )
        .route(
            "/api/company/companies/:company_id/extensions/effects/approval/finish",
            post(extension_effect_approval_finish),
        )
}

fn configured_webauthn() -> Result<ConfiguredWebauthn, (StatusCode, Json<Value>)> {
    let rp_id = std::env::var("HSM_WEBAUTHN_RP_ID")
        .ok()
        .map(|value| value.trim().to_string())
        .filter(|value| !value.is_empty())
        .ok_or_else(|| {
            (
                StatusCode::SERVICE_UNAVAILABLE,
                Json(json!({"error":"WebAuthn RP id is not configured"})),
            )
        })?;
    let origin = std::env::var("HSM_WEBAUTHN_ORIGIN")
        .ok()
        .map(|value| value.trim().to_string())
        .filter(|value| !value.is_empty())
        .ok_or_else(|| {
            (
                StatusCode::SERVICE_UNAVAILABLE,
                Json(json!({"error":"WebAuthn origin is not configured"})),
            )
        })?;
    let verifier = super::webauthn::build_webauthn(&rp_id, &origin).map_err(|error| {
        (
            StatusCode::SERVICE_UNAVAILABLE,
            Json(json!({"error":format!("WebAuthn configuration invalid: {error}")})),
        )
    })?;
    Ok(ConfiguredWebauthn {
        rp_id,
        origin,
        verifier,
    })
}

fn ceremony_error(error: super::webauthn::WebauthnBindingError) -> (StatusCode, Json<Value>) {
    (
        StatusCode::BAD_REQUEST,
        Json(json!({"error": format!("WebAuthn ceremony rejected: {error}")})),
    )
}

async fn require_owner_or_admin(
    tx: &mut Transaction<'_, Postgres>,
    company_id: Uuid,
    actor: &str,
    governance: &Value,
) -> Result<(), (StatusCode, Json<Value>)> {
    // Enrollment requires a live device-authorized human owner/admin.
    let authority = super::tool_call_approvals::active_human_decider_authority_tx(
        tx, company_id, actor, governance,
    )
    .await
    .map_err(|error| db_err("webauthn owner/admin guard", error))?
    .ok_or_else(super::tool_call_approvals::human_membership_required)?;
    let allowed = super::agent_oversight::role_is_owner_or_admin(&authority.role);
    if !allowed {
        return Err((
            StatusCode::FORBIDDEN,
            Json(json!({
                "error":"active owner/admin principal required for WebAuthn enrollment",
                "code":"owner_admin_authority_required",
            })),
        ));
    }
    Ok(())
}

async fn record_registration_authority_refusal(
    st: &ConsoleState,
    tx: Transaction<'_, Postgres>,
    company_id: Uuid,
    actor: &str,
    refusal: (StatusCode, Json<Value>),
) -> (StatusCode, Json<Value>) {
    if let Err(error) = tx.rollback().await {
        tracing::warn!(%company_id, %error, "WebAuthn registration refusal rollback failed");
    }
    super::http_worker::record_governance_refusal(
        st,
        company_id,
        actor,
        "webauthn_registration_refused",
        "company",
        company_id.to_string(),
        refusal.0,
        &refusal.1 .0,
    )
    .await;
    refusal
}

async fn existing_credentials(
    tx: &mut Transaction<'_, Postgres>,
    company_id: Uuid,
    principal: &str,
) -> Result<(Uuid, Vec<Passkey>), (StatusCode, Json<Value>)> {
    let rows = sqlx::query(
        "SELECT credential.user_unique_id, credential.passkey
           FROM company_webauthn_credentials credential
           JOIN company_signing_keys signing_key
             ON signing_key.id=credential.signing_key_id
            AND signing_key.company_id=credential.company_id
            AND signing_key.algorithm='es256'
            AND signing_key.verification_scheme='webauthn'
            AND signing_key.status='active'
            AND NOT signing_key.compromised
            AND signing_key.not_before<=clock_timestamp()
            AND (signing_key.expires_at IS NULL OR signing_key.expires_at>clock_timestamp())
          WHERE credential.company_id=$1 AND credential.principal=$2
          ORDER BY credential.created_at",
    )
    .bind(company_id)
    .bind(principal)
    .fetch_all(&mut **tx)
    .await
    .map_err(|error| db_err("webauthn credentials", error))?;
    let user_unique_id = rows
        .first()
        .map(|row| row.get::<Uuid, _>("user_unique_id"))
        .unwrap_or_else(Uuid::new_v4);
    let mut passkeys = Vec::with_capacity(rows.len());
    for row in rows {
        let value = row.get::<SqlxJson<Value>, _>("passkey").0;
        passkeys.push(super::webauthn::deserialize_passkey(value).map_err(ceremony_error)?);
    }
    Ok((user_unique_id, passkeys))
}

fn serialized_challenge(response: &Value) -> Result<String, (StatusCode, Json<Value>)> {
    response
        .pointer("/publicKey/challenge")
        .and_then(Value::as_str)
        .map(str::to_string)
        .ok_or_else(|| bad_request("WebAuthn response did not contain a challenge"))
}

pub(crate) fn task_decision_signing_payload(
    task_id: Uuid,
    decision_mode: &str,
    reason: &str,
    task_state: &str,
    requires_human: bool,
    task_version: &str,
) -> Value {
    json!({
        "schema": "hsm.company_os.human_approval.task_decision.v1",
        "action": "task_policy_decision",
        "task_id": task_id,
        "decision_mode": decision_mode,
        "reason": reason,
        "task_snapshot": {
            "state": task_state,
            "requires_human": requires_human,
            "updated_at": task_version,
        },
    })
}

pub(crate) fn task_state_decision_signing_payload(
    task_id: Uuid,
    state: &str,
    task_state: &str,
    requires_human: bool,
    task_version: &str,
    source_channel_id: Uuid,
    source_message_id: Uuid,
) -> Value {
    json!({
        "schema": "hsm.company_os.human_approval.task_state_decision.v1",
        "action": "task_state_changed",
        "task_id": task_id,
        "state": state,
        "task_snapshot": {
            "state": task_state,
            "requires_human": requires_human,
            "updated_at": task_version,
        },
        "channel_request": {
            "channel_id": source_channel_id,
            "message_id": source_message_id,
        },
    })
}

pub(crate) fn normalize_email_decision(value: &str) -> Option<&'static str> {
    match value.trim().to_ascii_lowercase().as_str() {
        "approve" | "approved" | "send" => Some("approve"),
        "reject" | "rejected" => Some("reject"),
        _ => None,
    }
}

pub(crate) fn email_decision_signing_payload(
    item_id: Uuid,
    decision: &str,
    reason: &str,
    item_status: &str,
    suggested_reply: Option<&str>,
    item_version: &str,
) -> Value {
    let draft_digest = suggested_reply
        .map(|draft| super::event_signatures::payload_digest(&json!({ "suggested_reply": draft })));
    json!({
        "schema": "hsm.company_os.human_approval.email_decision.v1",
        "action": "email_reply_decided",
        "item_id": item_id,
        "decision": decision,
        "reason": reason,
        "item_snapshot": {
            "status": item_status,
            "suggested_reply_digest": draft_digest,
            "updated_at": item_version,
        },
    })
}

pub(crate) fn extension_effect_approval_signing_payload(
    challenge_id: Uuid,
    operation_id: Uuid,
    principal_id: Uuid,
    policy_input_digest: &str,
    policy_advice_digest: &str,
    decision: &str,
) -> Value {
    json!({
        "schema": "hsm.company_os.human_approval.extension_effect.v1",
        "action": "extension_effect_decided",
        "challenge_id": challenge_id,
        "operation_id": operation_id,
        "principal_id": principal_id,
        "policy_input_digest": policy_input_digest,
        "policy_advice_digest": policy_advice_digest,
        "decision": decision,
    })
}

async fn authentication_payload_tx(
    tx: &mut Transaction<'_, Postgres>,
    company_id: Uuid,
    body: &AuthenticationStartBody,
) -> Result<Value, (StatusCode, Json<Value>)> {
    if let Some(target) = body.target.as_ref() {
        if body.action_kind.is_some()
            || body.os_decision.is_some()
            || body.risk_score.is_some()
            || body.human_override.is_some()
            || body.context.is_some()
            || body.workflow_id.is_some()
        {
            return Err(bad_request(
                "target cannot be combined with legacy HITL approval facts",
            ));
        }
        return match target {
            AuthenticationTarget::TaskDecision {
                task_id,
                decision_mode,
                reason,
            } => {
                let decision = super::http_governance::normalize_decision(decision_mode)
                    .ok_or_else(|| {
                        bad_request("decisionMode must be auto|admin_required|blocked")
                    })?;
                let reason = super::work_package_governance::redact_text(reason.trim());
                let row = sqlx::query(
                    "SELECT state,requires_human,updated_at::text AS updated_at,status_reason FROM tasks WHERE id=$1 AND company_id=$2",
                )
                .bind(task_id)
                .bind(company_id)
                .fetch_optional(&mut **tx)
                .await
                .map_err(|error| db_err("WebAuthn task approval target", error))?
                .ok_or_else(|| {
                    (
                        StatusCode::NOT_FOUND,
                        Json(json!({"error":"task approval target not found"})),
                    )
                })?;
                Ok(task_decision_signing_payload(
                    *task_id,
                    decision,
                    &reason,
                    row.get::<String, _>("state").as_str(),
                    row.get::<bool, _>("requires_human"),
                    row.get::<String, _>("updated_at").as_str(),
                ))
            }
            AuthenticationTarget::TaskStateDecision {
                task_id,
                state,
                source_channel_id,
                source_message_id,
            } => {
                let state = state.trim().to_ascii_lowercase();
                if !matches!(state.as_str(), "done" | "closed") {
                    return Err(bad_request("task state decision must be done|closed"));
                }
                let row = sqlx::query(
                    "SELECT state,requires_human,updated_at::text AS updated_at,status_reason FROM tasks WHERE id=$1 AND company_id=$2",
                )
                .bind(task_id)
                .bind(company_id)
                .fetch_optional(&mut **tx)
                .await
                .map_err(|error| db_err("WebAuthn task state target", error))?
                .ok_or_else(|| {
                    (
                        StatusCode::NOT_FOUND,
                        Json(json!({"error":"task state target not found"})),
                    )
                })?;
                let task_state = row.get::<String, _>("state");
                let requires_human = row.get::<bool, _>("requires_human");
                let expected_reason =
                    format!("channel_decision_request:{source_channel_id}:{source_message_id}");
                if matches!(task_state.as_str(), "done" | "closed")
                    || !requires_human
                    || row.get::<Option<String>, _>("status_reason").as_deref()
                        != Some(expected_reason.as_str())
                {
                    return Err((
                        StatusCode::CONFLICT,
                        Json(json!({
                            "error":"channel task-state request is no longer the exact pending human decision",
                            "code":"channel_decision_request_stale",
                        })),
                    ));
                }
                let typed_request: bool = sqlx::query_scalar(
                    r#"SELECT EXISTS(
                           SELECT 1
                           FROM agent_channel_messages message
                           CROSS JOIN LATERAL jsonb_array_elements(message.attachment_refs) attachment
                           WHERE message.company_id=$1
                             AND message.id=$2
                             AND message.channel_id=$3
                             AND message.task_id=$4
                             AND attachment->>'kind'='task_state_decision'
                             AND attachment->>'proposed_state'=$5
                             AND attachment->>'ref'=
                                 'company-os://tasks/' || $4::text || '/decisions/' ||
                                 message.idempotency_key
                       )"#,
                )
                .bind(company_id)
                .bind(source_message_id)
                .bind(source_channel_id)
                .bind(task_id)
                .bind(&state)
                .fetch_one(&mut **tx)
                .await
                .map_err(|error| db_err("WebAuthn channel decision source", error))?;
                if !typed_request {
                    return Err(bad_request(
                        "channel decision source is not the typed pending task-state request",
                    ));
                }
                Ok(task_state_decision_signing_payload(
                    *task_id,
                    &state,
                    &task_state,
                    requires_human,
                    row.get::<String, _>("updated_at").as_str(),
                    *source_channel_id,
                    *source_message_id,
                ))
            }
            AuthenticationTarget::EmailDecision {
                item_id,
                decision,
                reason,
            } => {
                let decision = normalize_email_decision(decision)
                    .ok_or_else(|| bad_request("decision must be approve|reject"))?;
                let reason = super::work_package_governance::redact_text(reason.trim());
                let row = sqlx::query(
                    "SELECT status,suggested_reply,updated_at::text AS updated_at FROM company_email_operator_queue WHERE id=$1 AND company_id=$2",
                )
                .bind(item_id)
                .bind(company_id)
                .fetch_optional(&mut **tx)
                .await
                .map_err(|error| db_err("WebAuthn email approval target", error))?
                .ok_or_else(|| {
                    (
                        StatusCode::NOT_FOUND,
                        Json(json!({"error":"email approval target not found"})),
                    )
                })?;
                let suggested_reply = row.get::<Option<String>, _>("suggested_reply");
                if decision == "approve"
                    && suggested_reply
                        .as_deref()
                        .is_none_or(|draft| draft.trim().is_empty())
                {
                    return Err(bad_request("email approval requires a suggested reply"));
                }
                Ok(email_decision_signing_payload(
                    *item_id,
                    decision,
                    &reason,
                    row.get::<String, _>("status").as_str(),
                    suggested_reply.as_deref(),
                    row.get::<String, _>("updated_at").as_str(),
                ))
            }
            AuthenticationTarget::ExtensionEffectDecision {
                challenge_id,
                decision,
            } => {
                let decision = match decision.trim().to_ascii_lowercase().as_str() {
                    "approve" | "approved" => "approved",
                    "deny" | "denied" | "reject" | "rejected" => "denied",
                    _ => return Err(bad_request("decision must be approved|denied")),
                };
                let row = sqlx::query(
                    r#"SELECT operation_id,principal_id,policy_input_digest,
                              policy_advice_digest
                        FROM company_extension_effect_policy_challenges
                        WHERE company_id=$1 AND challenge_id=$2
                          AND consumed_at IS NULL AND invalidated_at IS NULL
                          AND expires_at>clock_timestamp()
                          AND policy_advice_digest IS NOT NULL"#,
                )
                .bind(company_id)
                .bind(challenge_id)
                .fetch_optional(&mut **tx)
                .await
                .map_err(|error| db_err("WebAuthn extension effect approval target", error))?
                .ok_or_else(|| {
                    (
                        StatusCode::NOT_FOUND,
                        Json(json!({"error":"extension effect challenge is missing, expired, consumed, or has no bound policy advice"})),
                    )
                })?;
                Ok(extension_effect_approval_signing_payload(
                    *challenge_id,
                    row.get("operation_id"),
                    row.get("principal_id"),
                    row.get::<String, _>("policy_input_digest").as_str(),
                    row.get::<String, _>("policy_advice_digest").as_str(),
                    decision,
                ))
            }
            AuthenticationTarget::DshCapabilityPromotion {
                adaptation_id,
                expected_version,
                reason,
            } => {
                super::dsh_adaptation_catalog::promotion_signing_payload_tx(
                    tx,
                    company_id,
                    adaptation_id,
                    *expected_version,
                    reason,
                )
                .await
            }
        };
    }

    let action_kind = body
        .action_kind
        .as_deref()
        .ok_or_else(|| bad_request("actionKind is required"))?;
    let os_decision = body
        .os_decision
        .as_deref()
        .ok_or_else(|| bad_request("osDecision is required"))?;
    let human_override = body
        .human_override
        .as_deref()
        .ok_or_else(|| bad_request("humanOverride is required"))?;
    Ok(super::hitl_scheduler::hitl_override_signing_payload(
        action_kind,
        os_decision,
        human_override,
        body.context.as_ref().unwrap_or(&Value::Null),
        body.workflow_id,
        body.risk_score.unwrap_or_default(),
    ))
}

async fn registration_start(
    State(st): State<ConsoleState>,
    Path(company_id): Path<Uuid>,
    headers: HeaderMap,
    Json(body): Json<RegistrationStartBody>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let Some(ref pool) = st.company_db else {
        return Err(no_db());
    };
    verify_company(pool, company_id).await?;
    let principal = body.principal.trim();
    if principal.is_empty() {
        return Err(bad_request("principal is required"));
    }
    let webauthn = configured_webauthn()?;
    let mut tx = pool
        .begin()
        .await
        .map_err(|error| db_err("webauthn registration begin", error))?;
    super::http_api::lock_mutation_authority_tx(&mut tx, company_id, SCOPE_SIGNING_KEYS).await?;
    let (actor, governance) =
        require_governed_principal_tx(&mut tx, company_id, &headers, SCOPE_SIGNING_KEYS).await?;
    if let Err(refusal) = require_owner_or_admin(&mut tx, company_id, &actor, &governance).await {
        return Err(
            record_registration_authority_refusal(&st, tx, company_id, &actor, refusal).await,
        );
    }
    if principal != actor {
        return Err((
            StatusCode::FORBIDDEN,
            Json(json!({"error":"WebAuthn enrollment must target the authenticated principal"})),
        ));
    }
    let (user_unique_id, existing) = existing_credentials(&mut tx, company_id, principal).await?;
    let display_name = body
        .display_name
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .unwrap_or(principal);
    let (response, state) = super::webauthn::start_registration(
        &webauthn.verifier,
        user_unique_id,
        principal,
        display_name,
        &existing,
    )
    .map_err(ceremony_error)?;
    let response_value = serde_json::to_value(&response)
        .map_err(|error| db_err("webauthn registration response", error))?;
    let challenge = serialized_challenge(&response_value)?;
    let state_value =
        super::webauthn::serialize_registration_state(&state).map_err(ceremony_error)?;
    let ceremony_id: Uuid = sqlx::query_scalar(
        "INSERT INTO company_webauthn_ceremonies(company_id,principal,user_unique_id,kind,challenge,state,rp_id,origin,expires_at,created_by) VALUES($1,$2,$3,'registration',$4,$5,$6,$7,$8,$9) RETURNING id",
    )
    .bind(company_id)
    .bind(principal)
    .bind(user_unique_id)
    .bind(&challenge)
    .bind(SqlxJson(state_value))
    .bind(&webauthn.rp_id)
    .bind(&webauthn.origin)
    .bind(Utc::now() + CEREMONY_TTL)
    .bind(&actor)
    .fetch_one(&mut *tx)
    .await
    .map_err(|error| db_err("webauthn registration ceremony", error))?;
    record_governed_receipt_tx(
        &mut tx,
        company_id,
        &actor,
        RECEIPT_REGISTRATION_STARTED,
        "webauthn_ceremony",
        &ceremony_id.to_string(),
        json!({"principal":principal,"challenge":challenge}),
        &governance,
    )
    .await?;
    tx.commit()
        .await
        .map_err(|error| db_err("webauthn registration commit", error))?;
    Ok(Json(json!({
        "ok": true,
        "schema": "hsm.company_os.webauthn.registration_options.v1",
        "ceremony_id": ceremony_id,
        "public_key": response_value["publicKey"].clone(),
    })))
}

async fn registration_finish(
    State(st): State<ConsoleState>,
    Path(company_id): Path<Uuid>,
    headers: HeaderMap,
    Json(body): Json<RegistrationFinishBody>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let Some(ref pool) = st.company_db else {
        return Err(no_db());
    };
    verify_company(pool, company_id).await?;
    let mut tx = pool
        .begin()
        .await
        .map_err(|error| db_err("webauthn registration finish begin", error))?;
    super::http_api::lock_mutation_authority_tx(&mut tx, company_id, SCOPE_SIGNING_KEYS).await?;
    let (actor, governance) =
        require_governed_principal_tx(&mut tx, company_id, &headers, SCOPE_SIGNING_KEYS).await?;
    if let Err(refusal) = require_owner_or_admin(&mut tx, company_id, &actor, &governance).await {
        return Err(
            record_registration_authority_refusal(&st, tx, company_id, &actor, refusal).await,
        );
    }
    let row = sqlx::query(
        "SELECT principal,user_unique_id,state,rp_id,origin FROM company_webauthn_ceremonies WHERE id=$1 AND company_id=$2 AND principal=$3 AND created_by=$3 AND kind='registration' AND consumed_at IS NULL AND expires_at>now() FOR UPDATE",
    )
    .bind(body.ceremony_id)
    .bind(company_id)
    .bind(&actor)
    .fetch_optional(&mut *tx)
    .await
    .map_err(|error| db_err("webauthn registration ceremony lookup", error))?
    .ok_or_else(|| (StatusCode::CONFLICT, Json(json!({"error":"WebAuthn registration ceremony is missing, expired, or already consumed"}))))?;
    let principal = row.get::<String, _>("principal");
    let user_unique_id = row.get::<Uuid, _>("user_unique_id");
    let state =
        super::webauthn::deserialize_registration_state(row.get::<SqlxJson<Value>, _>("state").0)
            .map_err(ceremony_error)?;
    let webauthn = super::webauthn::build_webauthn(
        &row.get::<String, _>("rp_id"),
        &row.get::<String, _>("origin"),
    )
    .map_err(ceremony_error)?;
    let passkey = super::webauthn::finish_registration(&webauthn, &body.response, &state)
        .map_err(ceremony_error)?;
    let credential_id = super::webauthn::credential_id(&passkey);
    let public_key_der =
        super::webauthn::public_key_der_base64(&passkey).map_err(ceremony_error)?;
    let passkey_value = super::webauthn::serialize_passkey(&passkey).map_err(ceremony_error)?;
    let counter = super::webauthn::passkey_counter(&passkey).map_err(ceremony_error)?;
    let backup_eligible =
        super::webauthn::passkey_backup_eligible(&passkey).map_err(ceremony_error)?;
    let backup_state = super::webauthn::passkey_backup_state(&passkey).map_err(ceremony_error)?;
    let (key_row_id, key_id) = super::event_signatures::register_webauthn_signing_key_tx(
        &mut tx,
        company_id,
        &principal,
        "human",
        None,
        &public_key_der,
        &actor,
        None,
        None,
    )
    .await
    .map_err(|error| match error {
        super::event_signatures::SignatureError::Db(error) => db_err("webauthn signing key", error),
        error => bad_request(&format!("WebAuthn signing key rejected: {error}")),
    })?;
    sqlx::query(
        "INSERT INTO company_webauthn_credentials(company_id,signing_key_id,principal,user_unique_id,credential_id,passkey,counter,backup_eligible,backup_state) VALUES($1,$2,$3,$4,$5,$6,$7,$8,$9)",
    )
    .bind(company_id)
    .bind(key_row_id)
    .bind(&principal)
    .bind(user_unique_id)
    .bind(&credential_id)
    .bind(SqlxJson(passkey_value))
    .bind(counter as i64)
    .bind(backup_eligible)
    .bind(backup_state)
    .execute(&mut *tx)
    .await
    .map_err(|error| db_err("webauthn credential", error))?;
    sqlx::query("UPDATE company_webauthn_ceremonies SET consumed_at=now() WHERE id=$1 AND consumed_at IS NULL")
        .bind(body.ceremony_id)
        .execute(&mut *tx)
        .await
        .map_err(|error| db_err("webauthn registration consume", error))?;
    record_governed_receipt_tx(
        &mut tx,
        company_id,
        &actor,
        RECEIPT_REGISTRATION_COMPLETED,
        "webauthn_credential",
        &credential_id,
        json!({"principal":principal,"key_id":key_id,"credential_id":credential_id}),
        &governance,
    )
    .await?;
    tx.commit()
        .await
        .map_err(|error| db_err("webauthn registration finish commit", error))?;
    Ok(Json(
        json!({"ok":true,"schema":"hsm.company_os.webauthn.registration_result.v1","key_id":key_id,"credential_id":credential_id}),
    ))
}

async fn authentication_start(
    State(st): State<ConsoleState>,
    Path(company_id): Path<Uuid>,
    headers: HeaderMap,
    Json(body): Json<AuthenticationStartBody>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let Some(ref pool) = st.company_db else {
        return Err(no_db());
    };
    verify_company(pool, company_id).await?;
    let webauthn = configured_webauthn()?;
    let mut tx = pool
        .begin()
        .await
        .map_err(|error| db_err("webauthn authentication begin", error))?;
    super::http_api::lock_mutation_authority_tx(&mut tx, company_id, SCOPE_POLICY).await?;
    let (actor, governance) =
        require_governed_principal_tx(&mut tx, company_id, &headers, SCOPE_POLICY).await?;
    let payload = authentication_payload_tx(&mut tx, company_id, &body).await?;
    let payload_digest = super::event_signatures::payload_digest(&payload);
    let (_user_unique_id, passkeys) = existing_credentials(&mut tx, company_id, &actor).await?;
    if passkeys.is_empty() {
        return Err((
            StatusCode::NOT_FOUND,
            Json(json!({"error":"no WebAuthn credential is enrolled for this principal"})),
        ));
    }
    let ceremony_id = Uuid::new_v4();
    let (response, state) = super::webauthn::start_payload_bound_authentication(
        &webauthn.verifier,
        &passkeys,
        &payload_digest,
        ceremony_id,
    )
    .map_err(ceremony_error)?;
    let response_value = serde_json::to_value(&response)
        .map_err(|error| db_err("webauthn authentication response", error))?;
    let challenge = serialized_challenge(&response_value)?;
    let state_value =
        super::webauthn::serialize_authentication_state(&state).map_err(ceremony_error)?;
    sqlx::query(
        "INSERT INTO company_webauthn_ceremonies(id,company_id,principal,user_unique_id,kind,payload_digest,challenge,state,rp_id,origin,expires_at,created_by) VALUES($1,$2,$3,$4,'authentication',$5,$6,$7,$8,$9,$10,$11)",
    )
    .bind(ceremony_id)
    .bind(company_id)
    .bind(&actor)
    .bind(_user_unique_id)
    .bind(&payload_digest)
    .bind(&challenge)
    .bind(SqlxJson(state_value))
    .bind(&webauthn.rp_id)
    .bind(&webauthn.origin)
    .bind(Utc::now() + CEREMONY_TTL)
    .bind(&actor)
    .execute(&mut *tx)
    .await
    .map_err(|error| db_err("webauthn authentication ceremony", error))?;
    record_governed_receipt_tx(
        &mut tx,
        company_id,
        &actor,
        RECEIPT_AUTHENTICATION_STARTED,
        "webauthn_ceremony",
        &ceremony_id.to_string(),
        json!({"payload":payload,"payload_digest":payload_digest,"challenge":challenge}),
        &governance,
    )
    .await?;
    tx.commit()
        .await
        .map_err(|error| db_err("webauthn authentication commit", error))?;
    Ok(Json(
        json!({"ok":true,"schema":"hsm.company_os.webauthn.authentication_options.v1","ceremony_id":ceremony_id,"public_key":response_value["publicKey"].clone(),"payload_digest":payload_digest}),
    ))
}

async fn extension_effect_approval_finish(
    State(st): State<ConsoleState>,
    Path(company_id): Path<Uuid>,
    headers: HeaderMap,
    Json(body): Json<ExtensionEffectApprovalFinishBody>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let Some(ref runtime_pool) = st.company_db else {
        return Err(no_db());
    };
    let Some(ref executor_pool) = st.company_db_executor else {
        return Err(no_db());
    };
    verify_company(runtime_pool, company_id).await?;
    let mut actor_tx = runtime_pool
        .begin()
        .await
        .map_err(|error| db_err("extension effect approval principal", error))?;
    super::http_api::lock_mutation_authority_tx(
        &mut actor_tx,
        company_id,
        super::http_api::HUMAN_APPROVAL_SCOPE,
    )
    .await?;
    let principal = super::http_api::require_human_approval_principal_tx(
        &mut actor_tx,
        company_id,
        &headers,
        "",
    )
    .await;
    let (actor, governance) = match principal {
        Ok(value) => value,
        Err(refusal) => {
            if super::agent_oversight::is_reserved_authority_refusal(&refusal) {
                if let Err(error) = actor_tx.rollback().await {
                    tracing::warn!(%company_id, %error, "extension_effect_approval_refused rollback failed");
                }
                super::http_worker::record_governance_refusal(
                    &st,
                    company_id,
                    "company-os-admission",
                    "extension_effect_approval_refused",
                    "extension_effect_challenge",
                    body.challenge_id.to_string(),
                    refusal.0,
                    &refusal.1 .0,
                )
                .await;
            }
            return Err(refusal);
        }
    };
    let Some(human_authority) = super::tool_call_approvals::active_human_decider_authority_tx(
        &mut actor_tx,
        company_id,
        &actor,
        &governance,
    )
    .await
    .map_err(|error| db_err("extension effect human approver", error))?
    else {
        let refusal = super::tool_call_approvals::human_membership_required();
        actor_tx
            .rollback()
            .await
            .map_err(|error| db_err("extension effect approval refusal rollback", error))?;
        super::http_worker::record_governance_refusal(
            &st,
            company_id,
            &actor,
            "extension_effect_approval_refused",
            "extension_effect_challenge",
            body.challenge_id.to_string(),
            refusal.0,
            &refusal.1 .0,
        )
        .await;
        return Err(refusal);
    };
    let challenge: Option<(Uuid, Option<Uuid>, Option<Uuid>, String)> = sqlx::query_as(
        "SELECT principal_id,task_id,run_id,effect FROM company_extension_effect_policy_challenges WHERE company_id=$1 AND challenge_id=$2",
    )
    .bind(company_id)
    .bind(body.challenge_id)
    .fetch_optional(&mut *actor_tx)
    .await
    .map_err(|error| db_err("extension effect approval challenge", error))?
    ;
    let Some((principal_id, task_id, run_id, effect_class)) = challenge else {
        actor_tx
            .rollback()
            .await
            .map_err(|error| db_err("extension effect missing challenge rollback", error))?;
        return Err((
            StatusCode::NOT_FOUND,
            Json(json!({"error":"extension effect challenge not found"})),
        ));
    };
    let required_authority =
        super::agent_oversight::required_authority_for_effect_class(&effect_class);
    if let Some(refusal) = super::agent_oversight::effect_authority_refusal(
        &effect_class,
        &human_authority.role,
        "approving an extension effect",
    ) {
        actor_tx
            .rollback()
            .await
            .map_err(|error| db_err("extension effect authority refusal rollback", error))?;
        super::http_worker::record_governance_refusal(
            &st,
            company_id,
            &actor,
            "extension_effect_approval_refused",
            "extension_effect_challenge",
            body.challenge_id.to_string(),
            refusal.0,
            &refusal.1 .0,
        )
        .await;
        return Err(refusal);
    }
    let context = super::extension_trust::CapabilityTokenContext {
        company_id,
        principal_id,
        task_id,
        run_id,
    };
    let approval_id = super::extension_policy::record_effect_human_approval(
        executor_pool,
        context,
        body.challenge_id,
        &actor,
        &body.decision,
        body.ceremony_id,
        &body.response,
    )
    .await
    .map_err(|error| {
        (
            StatusCode::FORBIDDEN,
            Json(json!({"error":error.to_string()})),
        )
    })?;
    actor_tx
        .rollback()
        .await
        .map_err(|error| db_err("extension effect approval principal rollback", error))?;
    Ok(Json(json!({
        "ok": true,
        "schema": "hsm.company_os.extension_effect_approval_result.v1",
        "approval_id": approval_id,
        "challenge_id": body.challenge_id,
        "effect_class": effect_class,
        "required_authority": required_authority,
        "human_identity_id": human_authority.human_identity_id,
        "decision": match body.decision.trim().to_ascii_lowercase().as_str() {
            "approve" | "approved" => "approved",
            _ => "denied",
        },
    })))
}

pub(crate) async fn verify_human_approval_tx(
    tx: &mut Transaction<'_, Postgres>,
    company_id: Uuid,
    actor: &str,
    ceremony_id: Option<Uuid>,
    response: Option<&PublicKeyCredential>,
    payload: &Value,
) -> Result<Option<VerifiedWebauthnAssertion>, (StatusCode, Json<Value>)> {
    let assertion = match (ceremony_id, response) {
        (Some(ceremony_id), Some(response)) => {
            let assertion = verify_and_consume_authentication_tx(
                tx,
                company_id,
                ceremony_id,
                response,
                &super::event_signatures::payload_digest(payload),
            )
            .await
            .map_err(|error| {
                (
                    StatusCode::FORBIDDEN,
                    Json(json!({"error":format!("WebAuthn assertion rejected: {error}")})),
                )
            })?;
            if assertion.principal != actor {
                return Err((
                    StatusCode::FORBIDDEN,
                    Json(json!({
                        "error":"WebAuthn assertion belongs to a different principal",
                        "signed_by":assertion.principal,
                        "recorded_as":actor,
                    })),
                ));
            }
            Some(assertion)
        }
        (None, None) => None,
        _ => {
            return Err(bad_request(
                "webauthn_ceremony_id and webauthn_response must be supplied together",
            ));
        }
    };

    let require_signature = super::work_package_governance::policy_setting_named_tx(
        tx,
        company_id,
        "require_signed_hitl_overrides",
        "HSM_COMPANY_REQUIRE_SIGNED_HITL_OVERRIDES",
        false,
    )
    .await
    .map_err(|error| db_err("WebAuthn approval policy", error))?;
    if require_signature.effective && assertion.is_none() {
        return Err((
            StatusCode::FORBIDDEN,
            Json(json!({
                "error":"this company requires human decisions to include a WebAuthn assertion",
                "policy":"require_signed_hitl_overrides",
            })),
        ));
    }
    Ok(assertion)
}

pub(crate) fn assertion_receipt_evidence(assertion: &VerifiedWebauthnAssertion) -> Value {
    json!({
        "schema":"hsm.company_os.webauthn.approval_evidence.v1",
        "key_id":assertion.key_id,
        "credential_id":assertion.credential_id,
        "principal":assertion.principal,
        "counter":assertion.counter,
        "ceremony_id":assertion.ceremony_id,
        "payload_digest":assertion.payload_digest,
        "response":assertion.response,
    })
}

/// Verify one authentication assertion and atomically consume its ceremony.
/// The caller must still insert the approval event in the same transaction.
pub(crate) async fn verify_and_consume_authentication_tx(
    tx: &mut Transaction<'_, Postgres>,
    company_id: Uuid,
    ceremony_id: Uuid,
    response: &PublicKeyCredential,
    expected_payload_digest: &str,
) -> Result<VerifiedWebauthnAssertion, String> {
    let verified_at: chrono::DateTime<Utc> = sqlx::query_scalar("SELECT clock_timestamp()")
        .fetch_one(&mut **tx)
        .await
        .map_err(|error| format!("verification clock: {error}"))?;
    let row = sqlx::query(
        "SELECT principal,user_unique_id,payload_digest,challenge,state,rp_id,origin FROM company_webauthn_ceremonies WHERE id=$1 AND company_id=$2 AND kind='authentication' AND payload_digest=$3 AND consumed_at IS NULL AND expires_at>$4 FOR UPDATE",
    )
    .bind(ceremony_id)
    .bind(company_id)
    .bind(expected_payload_digest)
    .bind(verified_at)
    .fetch_optional(&mut **tx)
    .await
    .map_err(|error| format!("ceremony lookup: {error}"))?
    .ok_or_else(|| "WebAuthn authentication ceremony is missing, expired, already consumed, or bound to another payload".to_string())?;
    let principal = row.get::<String, _>("principal");
    let challenge = row.get::<String, _>("challenge");
    let ceremony_rp_id = row.get::<String, _>("rp_id");
    let ceremony_origin = row.get::<String, _>("origin");
    if challenge != super::webauthn::encoded_payload_challenge(expected_payload_digest, ceremony_id)
    {
        return Err("WebAuthn ceremony challenge does not match its payload binding".into());
    }
    let state =
        super::webauthn::deserialize_authentication_state(row.get::<SqlxJson<Value>, _>("state").0)
            .map_err(|error| error.to_string())?;
    let credentials = sqlx::query(
        "SELECT c.id,c.signing_key_id,c.credential_id,c.passkey,c.counter,k.key_id,k.public_key_base64 FROM company_webauthn_credentials c JOIN company_signing_keys k ON k.id=c.signing_key_id AND k.company_id=c.company_id AND k.principal_kind='human' AND k.algorithm='es256' AND k.verification_scheme='webauthn' AND k.status='active' AND NOT k.compromised AND k.not_before<=$3 AND (k.expires_at IS NULL OR k.expires_at>$3) WHERE c.company_id=$1 AND c.principal=$2 FOR UPDATE",
    )
    .bind(company_id)
    .bind(&principal)
    .bind(verified_at)
    .fetch_all(&mut **tx)
    .await
    .map_err(|error| format!("credential lookup: {error}"))?;
    let response_credential_id = super::webauthn::response_credential_id(response);
    let credential_row = credentials
        .into_iter()
        .find(|row| row.get::<String, _>("credential_id") == response_credential_id)
        .ok_or_else(|| {
            "WebAuthn credential is not enrolled for this company and principal".to_string()
        })?;
    let credential_row_id = credential_row.get::<Uuid, _>("id");
    let key_id = credential_row.get::<String, _>("key_id");
    let stored_counter = credential_row.get::<i64, _>("counter");
    let registered_public_key = credential_row.get::<String, _>("public_key_base64");
    let mut passkey =
        super::webauthn::deserialize_passkey(credential_row.get::<SqlxJson<Value>, _>("passkey").0)
            .map_err(|error| error.to_string())?;
    if super::webauthn::credential_id(&passkey) != response_credential_id {
        return Err("stored WebAuthn credential id does not match its immutable projection".into());
    }
    let deserialized_counter =
        super::webauthn::passkey_counter(&passkey).map_err(|error| error.to_string())?;
    if i64::try_from(deserialized_counter).ok() != Some(stored_counter) {
        return Err("stored WebAuthn counter does not match its credential state".into());
    }
    let projected_public_key =
        super::webauthn::public_key_der_base64(&passkey).map_err(|error| error.to_string())?;
    if projected_public_key != registered_public_key {
        return Err(
            "stored WebAuthn public key does not match its attribution registry key".into(),
        );
    }
    let webauthn = super::webauthn::build_webauthn(&ceremony_rp_id, &ceremony_origin)
        .map_err(|error| error.to_string())?;
    let result = super::webauthn::finish_authentication(&webauthn, response, &state)
        .map_err(|error| error.to_string())?;
    let new_counter = result.counter();
    if stored_counter > 0 && i64::from(new_counter) <= stored_counter {
        return Err(
            "WebAuthn authenticator counter did not advance; possible credential clone".into(),
        );
    }
    passkey.update_credential(&result).ok_or_else(|| {
        "WebAuthn result credential id did not match the enrolled passkey".to_string()
    })?;
    let update = sqlx::query(
        "UPDATE company_webauthn_credentials SET passkey=$2,counter=$3,backup_eligible=$4,backup_state=$5,last_used_at=now(),updated_at=now() WHERE id=$1 AND counter=$6",
    )
    .bind(credential_row_id)
    .bind(SqlxJson(super::webauthn::serialize_passkey(&passkey).map_err(|error| error.to_string())?))
    .bind(i64::from(new_counter))
    .bind(result.backup_eligible())
    .bind(result.backup_state())
    .bind(stored_counter)
    .execute(&mut **tx)
    .await
    .map_err(|error| format!("credential counter update: {error}"))?;
    if update.rows_affected() != 1 {
        return Err("WebAuthn credential counter update lost its compare-and-swap race".into());
    }
    let consume = sqlx::query("UPDATE company_webauthn_ceremonies SET consumed_at=$4 WHERE id=$1 AND company_id=$2 AND kind='authentication' AND payload_digest=$3 AND consumed_at IS NULL AND expires_at>$4")
        .bind(ceremony_id)
        .bind(company_id)
        .bind(expected_payload_digest)
        .bind(verified_at)
        .execute(&mut **tx)
        .await
        .map_err(|error| format!("ceremony consume: {error}"))?;
    if consume.rows_affected() != 1 {
        return Err("WebAuthn authentication ceremony was consumed concurrently".into());
    }
    Ok(VerifiedWebauthnAssertion {
        key_id,
        credential_id: response_credential_id,
        principal,
        counter: new_counter,
        ceremony_id,
        payload_digest: expected_payload_digest.to_string(),
        response: serde_json::to_value(response)
            .map_err(|error| format!("WebAuthn assertion serialization: {error}"))?,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use sqlx::PgPool;

    #[test]
    fn task_decision_payload_binds_item_decision_and_version() {
        let task_id = Uuid::from_u128(1);
        let payload = task_decision_signing_payload(
            task_id,
            "auto",
            "approved_in_ui",
            "waiting_admin",
            true,
            "2026-08-11 00:00:00+00",
        );
        assert_eq!(payload["task_id"], json!(task_id));
        assert_eq!(payload["decision_mode"], "auto");
        assert_ne!(
            payload,
            task_decision_signing_payload(
                task_id,
                "blocked",
                "approved_in_ui",
                "waiting_admin",
                true,
                "2026-08-11 00:00:00+00",
            )
        );
        assert_ne!(
            payload,
            task_decision_signing_payload(
                task_id,
                "auto",
                "approved_in_ui",
                "waiting_admin",
                true,
                "2026-08-11 00:00:01+00",
            )
        );
    }

    #[test]
    fn email_decision_payload_binds_draft_without_exposing_it() {
        let item_id = Uuid::from_u128(2);
        let first = email_decision_signing_payload(
            item_id,
            "approve",
            "approved_in_ui",
            "pending_approval",
            Some("private customer reply"),
            "2026-08-11 00:00:00+00",
        );
        let changed = email_decision_signing_payload(
            item_id,
            "approve",
            "approved_in_ui",
            "pending_approval",
            Some("different reply"),
            "2026-08-11 00:00:00+00",
        );
        assert_ne!(first, changed);
        assert!(!first.to_string().contains("private customer reply"));
        assert_eq!(normalize_email_decision("send"), Some("approve"));
        assert_eq!(normalize_email_decision("REJECTED"), Some("reject"));
    }

    #[test]
    fn extension_effect_approval_payload_binds_challenge_operation_policy_and_decision() {
        let challenge_id = Uuid::from_u128(10);
        let operation_id = Uuid::from_u128(11);
        let input_digest = format!("sha256:{}", "a".repeat(64));
        let advice_digest = format!("sha256:{}", "b".repeat(64));
        let approved = extension_effect_approval_signing_payload(
            challenge_id,
            operation_id,
            Uuid::from_u128(13),
            &input_digest,
            &advice_digest,
            "approved",
        );
        assert_eq!(approved["challenge_id"], json!(challenge_id));
        assert_eq!(approved["operation_id"], json!(operation_id));
        assert_ne!(
            approved,
            extension_effect_approval_signing_payload(
                challenge_id,
                Uuid::from_u128(12),
                Uuid::from_u128(13),
                &input_digest,
                &advice_digest,
                "approved",
            )
        );
        assert_ne!(
            approved,
            extension_effect_approval_signing_payload(
                challenge_id,
                operation_id,
                Uuid::from_u128(13),
                &input_digest,
                &format!("sha256:{}", "c".repeat(64)),
                "approved",
            )
        );
        assert_ne!(
            approved,
            extension_effect_approval_signing_payload(
                challenge_id,
                operation_id,
                Uuid::from_u128(13),
                &input_digest,
                &advice_digest,
                "denied",
            )
        );
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn approval_signature_requirement_is_company_policy_controlled(pool: PgPool) {
        let disabled_company: Uuid = sqlx::query_scalar(
            "INSERT INTO companies(slug,display_name,metadata)
             VALUES($1,$1,$2) RETURNING id",
        )
        .bind(format!("webauthn-policy-off-{}", Uuid::new_v4()))
        .bind(SqlxJson(json!({
            "work_package_policy": {"require_signed_hitl_overrides": false}
        })))
        .fetch_one(&pool)
        .await
        .expect("company with signing policy disabled");
        let payload = json!({"approval": "task-decision"});
        let mut disabled_tx = pool.begin().await.expect("disabled policy transaction");
        assert!(matches!(
            verify_human_approval_tx(
                &mut disabled_tx,
                disabled_company,
                "owner",
                None,
                None,
                &payload,
            )
            .await,
            Ok(None)
        ));
        disabled_tx
            .rollback()
            .await
            .expect("rollback disabled policy transaction");

        let enabled_company: Uuid = sqlx::query_scalar(
            "INSERT INTO companies(slug,display_name,metadata)
             VALUES($1,$1,$2) RETURNING id",
        )
        .bind(format!("webauthn-policy-on-{}", Uuid::new_v4()))
        .bind(SqlxJson(json!({
            "work_package_policy": {"require_signed_hitl_overrides": true}
        })))
        .fetch_one(&pool)
        .await
        .expect("company with signing policy enabled");
        let mut enabled_tx = pool.begin().await.expect("enabled policy transaction");
        let rejection = verify_human_approval_tx(
            &mut enabled_tx,
            enabled_company,
            "owner",
            None,
            None,
            &payload,
        )
        .await
        .expect_err("enabled policy must reject an unsigned approval");
        assert_eq!(rejection.0, StatusCode::FORBIDDEN);
        assert_eq!(
            rejection.1 .0["policy"],
            json!("require_signed_hitl_overrides")
        );
        enabled_tx
            .rollback()
            .await
            .expect("rollback enabled policy transaction");
    }

    /// Review finding AG-3: `require_owner_or_admin` gates WebAuthn
    /// enrollment; a model-backed agent must be refused even when its `role`
    /// reads `admin`. Tested directly against the guard (as
    /// `approval_signature_requirement_is_company_policy_controlled` above
    /// tests `verify_human_approval_tx` directly) since `registration_finish`
    /// reaches this guard before any ceremony configuration or lookup, and no
    /// WebAuthn ceremony state is needed to exercise it.
    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn a_model_backed_admin_cannot_pass_the_webauthn_enrollment_guard(pool: PgPool) {
        let company_id: Uuid = sqlx::query_scalar(
            "INSERT INTO companies(slug,display_name) VALUES('webauthn-model-admin','WebAuthn model admin') RETURNING id",
        )
        .fetch_one(&pool)
        .await
        .unwrap();
        sqlx::query(
            "INSERT INTO company_agents(company_id,name,role,status) VALUES($1,'model-admin','admin','active')",
        )
        .bind(company_id)
        .execute(&pool)
        .await
        .unwrap();

        // An admin job title does not establish a human membership identity.
        let mut tx = pool.begin().await.unwrap();
        let ordinary_agent_refusal =
            require_owner_or_admin(&mut tx, company_id, "model-admin", &Value::Null)
                .await
                .expect_err("an ordinary admin-titled agent is not a human membership");
        assert_eq!(
            ordinary_agent_refusal.1 .0["code"],
            "approval_human_membership_required"
        );
        tx.rollback().await.unwrap();

        sqlx::query(
            "UPDATE company_agents SET adapter_type='claude_code' WHERE company_id=$1 AND name='model-admin'",
        )
        .bind(company_id)
        .execute(&pool)
        .await
        .unwrap();

        let mut tx = pool.begin().await.unwrap();
        let error = require_owner_or_admin(&mut tx, company_id, "model-admin", &Value::Null)
            .await
            .expect_err("a model-backed admin carries no WebAuthn enrollment authority");
        let state = ConsoleState::new(std::env::temp_dir(), Some(pool.clone()));
        let error =
            record_registration_authority_refusal(&state, tx, company_id, "model-admin", error)
                .await;
        assert_eq!(error.0, StatusCode::FORBIDDEN);
        assert_eq!(
            error.1 .0["error"],
            "this approval requires an active, device-authorized human membership"
        );
        let reason: String = sqlx::query_scalar(
            "SELECT payload->>'reason' FROM governance_events
             WHERE company_id=$1 AND action='webauthn_registration_refused'
               AND subject_id=$2 ORDER BY created_at DESC LIMIT 1",
        )
        .bind(company_id)
        .bind(company_id.to_string())
        .fetch_one(&pool)
        .await
        .expect("WebAuthn registration refusal receipt");
        assert_eq!(reason, "approval_human_membership_required");

        // Positive control: an active, device-authorized human admin passes.
        let human_admin = super::super::tool_call_approvals::seed_test_human_decision_authority(
            &pool,
            company_id,
            "human-admin",
            "admin",
        )
        .await;
        let mut tx = pool.begin().await.unwrap();
        require_owner_or_admin(
            &mut tx,
            company_id,
            &human_admin.actor,
            &human_admin.governance,
        )
        .await
        .expect("an active human membership clears the WebAuthn enrollment guard");
        tx.rollback().await.unwrap();
    }

    #[test]
    fn receipt_evidence_retains_only_public_assertion_facts() {
        let evidence = assertion_receipt_evidence(&VerifiedWebauthnAssertion {
            key_id: "key-1".to_string(),
            credential_id: "credential-1".to_string(),
            principal: "owner".to_string(),
            counter: 4,
            ceremony_id: Uuid::from_u128(3),
            payload_digest: "digest".to_string(),
            response: json!({"id": "credential-1", "response": {"signature": "public"}}),
        });
        assert_eq!(
            evidence["schema"],
            json!("hsm.company_os.webauthn.approval_evidence.v1")
        );
        assert_eq!(evidence["counter"], json!(4));
        assert_eq!(evidence["principal"], json!("owner"));
        assert!(!evidence.to_string().contains("private_key"));
    }
}
