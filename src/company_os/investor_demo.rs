//! Isolated investor sandbox access for Company OS.
//!
//! This surface is deliberately not a second Company OS workspace. It issues
//! a one-time invite, redeems it into a short-lived opaque session, and exposes
//! only bounded synthetic workflow fixtures. The browser never receives the
//! Company OS transport bearer, a company principal token, a pack body, or a
//! production company identifier.

use axum::{
    extract::{Path, State},
    http::{HeaderMap, StatusCode},
    routing::{get, post},
    Json, Router,
};
use chrono::{DateTime, Duration, Utc};
use hsm_api_contract::{
    PackContentRefs, PackManifest, PackRiskLevel, PACK_KIND, PACK_MANIFEST_SCHEMA,
};
use serde::Deserialize;
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use sqlx::types::Json as SqlxJson;
use std::collections::BTreeMap;
use uuid::Uuid;

use crate::console::ConsoleState;

use super::{db_err, no_db};

pub(crate) const INVESTOR_DEMO_SCHEMA: &str = "hsm.company_os.investor_demo.v1";
const DEMO_ADMIN_TOKEN_ENV: &str = "HSM_COMPANY_OS_DEMO_ADMIN_TOKEN";
const DEMO_ADMIN_HEADER: &str = "x-company-os-demo-admin-token";
const DEMO_SESSION_HEADER: &str = "x-company-os-demo-session";
const DEFAULT_TRIAL_HOURS: u64 = 72;
const MAX_TRIAL_HOURS: u64 = 24 * 30;
const SESSION_HOURS: i64 = 24;
const DEFAULT_MAX_ACTIONS: i32 = 12;
const MAX_LABEL_BYTES: usize = 160;
const MAX_CODE_BYTES: usize = 128;
const MAX_SESSION_BYTES: usize = 128;

const WORKFLOW_IDS: [&str; 4] = [
    "prepare_document",
    "prepare_invoice",
    "route_maintenance_request",
    "summarize_meeting",
];

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct CreateTrialBody {
    #[serde(default)]
    label: Option<String>,
    #[serde(default)]
    expires_hours: Option<u64>,
    #[serde(default)]
    max_actions: Option<i32>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct RedeemBody {
    code: String,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct ActionBody {
    workflow_id: String,
}

#[derive(Debug, sqlx::FromRow)]
struct RedeemedDemoSession {
    company_display_name: String,
    investor_label: Option<String>,
    pack_version: String,
    expires_at: DateTime<Utc>,
}

#[derive(Debug, sqlx::FromRow)]
struct DemoSessionProjection {
    session_id: Uuid,
    company_display_name: String,
    investor_label: Option<String>,
    pack_version: String,
    expires_at: DateTime<Utc>,
    action_count: i32,
    max_actions: i32,
}

#[derive(Debug, sqlx::FromRow)]
struct DemoTrialStatus {
    trial_id: Uuid,
    company_display_name: String,
    investor_label: Option<String>,
    status: String,
    expires_at: DateTime<Utc>,
    redeemed_at: Option<DateTime<Utc>>,
    action_count: i64,
    max_actions: i32,
}

#[derive(Debug, sqlx::FromRow)]
struct IssuedTrial {
    trial_id: Uuid,
    #[allow(dead_code)]
    company_id: Uuid,
    expires_at: DateTime<Utc>,
}

pub(crate) fn router() -> Router<ConsoleState> {
    Router::new()
        .route("/api/investor-demo/trials", post(create_trial))
        .route("/api/investor-demo/trials/:trial_id", get(trial_status))
        .route(
            "/api/investor-demo/trials/:trial_id/revoke",
            post(revoke_trial),
        )
        .route("/api/investor-demo/redeem", post(redeem))
        .route("/api/investor-demo/session", get(session_projection))
        .route("/api/investor-demo/session/action", post(run_action))
}

fn error_response(status: StatusCode, error: impl Into<String>) -> (StatusCode, Json<Value>) {
    (status, Json(json!({ "error": error.into() })))
}

fn invalid_request(error: impl Into<String>) -> (StatusCode, Json<Value>) {
    error_response(StatusCode::BAD_REQUEST, error)
}

fn constant_time_eq(left: &[u8], right: &[u8]) -> bool {
    if left.len() != right.len() {
        return false;
    }
    let mut difference = 0u8;
    for (left, right) in left.iter().zip(right) {
        difference |= left ^ right;
    }
    difference == 0
}

fn hash_secret(secret: &str) -> String {
    format!("{:x}", Sha256::digest(secret.as_bytes()))
}

fn fresh_secret(prefix: &str) -> String {
    format!("{prefix}{}", Uuid::new_v4())
}

fn demo_admin_authorized(headers: &HeaderMap) -> Result<(), (StatusCode, Json<Value>)> {
    let Some(expected) = std::env::var(DEMO_ADMIN_TOKEN_ENV)
        .ok()
        .map(|value| value.trim().to_owned())
        .filter(|value| value.len() >= 32)
    else {
        return Err(error_response(
            StatusCode::SERVICE_UNAVAILABLE,
            "investor demo provisioning is not configured",
        ));
    };
    let presented = headers
        .get(DEMO_ADMIN_HEADER)
        .and_then(|value| value.to_str().ok())
        .map(str::trim)
        .unwrap_or("");
    if constant_time_eq(presented.as_bytes(), expected.as_bytes()) {
        Ok(())
    } else {
        Err(error_response(
            StatusCode::UNAUTHORIZED,
            "valid investor demo administrator authorization is required",
        ))
    }
}

fn demo_session_token(headers: &HeaderMap) -> Result<String, (StatusCode, Json<Value>)> {
    let token = headers
        .get(DEMO_SESSION_HEADER)
        .and_then(|value| value.to_str().ok())
        .map(str::trim)
        .unwrap_or("");
    if token.len() < 32
        || token.len() > MAX_SESSION_BYTES
        || !token.starts_with("cos_session_")
        || token.chars().any(char::is_control)
    {
        return Err(error_response(
            StatusCode::UNAUTHORIZED,
            "demo session is missing or invalid",
        ));
    }
    Ok(token.to_owned())
}

fn validate_label(label: Option<String>) -> Result<Option<String>, (StatusCode, Json<Value>)> {
    let normalized = label
        .map(|value| value.trim().to_owned())
        .filter(|value| !value.is_empty());
    if normalized
        .as_deref()
        .is_some_and(|value| value.len() > MAX_LABEL_BYTES || value.chars().any(char::is_control))
    {
        return Err(invalid_request(format!(
            "label must be at most {MAX_LABEL_BYTES} UTF-8 bytes and contain no control characters"
        )));
    }
    Ok(normalized)
}

fn validate_invite_code(code: &str) -> Result<String, (StatusCode, Json<Value>)> {
    let normalized = code.trim();
    if normalized.len() < 20
        || normalized.len() > MAX_CODE_BYTES
        || !normalized.starts_with("cos_demo_")
        || normalized.chars().any(char::is_control)
    {
        return Err(invalid_request("code is not a valid investor demo invite"));
    }
    Ok(normalized.to_owned())
}

fn validate_workflow(workflow_id: &str) -> Result<(), (StatusCode, Json<Value>)> {
    if WORKFLOW_IDS.contains(&workflow_id) {
        Ok(())
    } else {
        Err(invalid_request(
            "workflow_id is not available in the investor sandbox",
        ))
    }
}

fn demo_pack_manifest() -> PackManifest {
    let mut risk_levels = BTreeMap::new();
    risk_levels.insert("prepare_invoice".to_owned(), PackRiskLevel::High);
    risk_levels.insert("prepare_board_minutes".to_owned(), PackRiskLevel::Medium);
    risk_levels.insert("summarize_meeting".to_owned(), PackRiskLevel::Low);
    risk_levels.insert(
        "route_maintenance_request".to_owned(),
        PackRiskLevel::Medium,
    );
    risk_levels.insert("prepare_proposal".to_owned(), PackRiskLevel::High);

    PackManifest {
        schema: PACK_MANIFEST_SCHEMA.to_owned(),
        kind: PACK_KIND.to_owned(),
        id: "company-os.demo.property-management".to_owned(),
        version: "1.0.0".to_owned(),
        publisher: "company-os".to_owned(),
        name: "Company OS Property Management Demo".to_owned(),
        description: Some(
            "Synthetic investor sandbox pack derived from the provider-neutral property-management reference."
                .to_owned(),
        ),
        company_ids: Vec::new(),
        industries: vec!["property-management".to_owned()],
        roles: vec!["property-manager".to_owned()],
        locales: vec!["fr-CA".to_owned(), "en-CA".to_owned()],
        provides: vec![
            "document-profiles".to_owned(),
            "workflows".to_owned(),
            "policies".to_owned(),
            "approval-rules".to_owned(),
        ],
        supported_tasks: vec![
            "prepare_invoice".to_owned(),
            "prepare_board_minutes".to_owned(),
            "summarize_meeting".to_owned(),
            "route_maintenance_request".to_owned(),
            "prepare_proposal".to_owned(),
        ],
        required_approvals: vec![
            "invoice_send".to_owned(),
            "board_document_distribution".to_owned(),
            "external_communication".to_owned(),
        ],
        connectors: Vec::new(),
        requires: Vec::new(),
        data_scopes: vec!["company.profile".to_owned()],
        risk_levels,
        conflicts_with: Vec::new(),
        compatible_company_os: ">=1.0.0".to_owned(),
        tests: Vec::new(),
        retention: BTreeMap::new(),
        content: PackContentRefs::default(),
        digest: None,
    }
}

fn demo_capabilities() -> Value {
    json!(WORKFLOW_IDS)
}

fn session_safe_projection(projection: &DemoSessionProjection, now: DateTime<Utc>) -> Value {
    json!({
        "schema": INVESTOR_DEMO_SCHEMA,
        "sandbox": true,
        "active": true,
        "company": {
            "displayName": projection.company_display_name,
            "vertical": "property-management",
            "locale": "fr-CA",
            "documentStyle": "Velora Core adapted",
            "label": projection.investor_label,
        },
        "pack": {
            "displayName": "Property management reference pack",
            "version": projection.pack_version,
        },
        "expiresAt": projection.expires_at,
        "remainingSeconds": (projection.expires_at - now).num_seconds().max(0),
        "actionsUsed": projection.action_count,
        "actionsRemaining": (projection.max_actions - projection.action_count).max(0),
        "capabilities": demo_capabilities(),
        "dataPolicy": "synthetic demo data only",
        "privateCompanyData": false,
    })
}

fn redeemed_safe_projection(session: &RedeemedDemoSession) -> Value {
    json!({
        "schema": INVESTOR_DEMO_SCHEMA,
        "sandbox": true,
        "active": true,
        "company": {
            "displayName": session.company_display_name,
            "vertical": "property-management",
            "locale": "fr-CA",
            "documentStyle": "Velora Core adapted",
            "label": session.investor_label,
        },
        "pack": {
            "displayName": "Property management reference pack",
            "version": session.pack_version,
        },
        "expiresAt": session.expires_at,
        "capabilities": demo_capabilities(),
        "dataPolicy": "synthetic demo data only",
        "privateCompanyData": false,
    })
}

async fn create_trial(
    State(st): State<ConsoleState>,
    headers: HeaderMap,
    Json(body): Json<CreateTrialBody>,
) -> Result<(StatusCode, Json<Value>), (StatusCode, Json<Value>)> {
    demo_admin_authorized(&headers)?;
    let Some(pool) = st.company_db.as_ref() else {
        return Err(no_db());
    };
    let label = validate_label(body.label)?;
    let trial_hours = body
        .expires_hours
        .unwrap_or(DEFAULT_TRIAL_HOURS)
        .clamp(1, MAX_TRIAL_HOURS);
    let max_actions = body.max_actions.unwrap_or(DEFAULT_MAX_ACTIONS);
    if !(1..=100).contains(&max_actions) {
        return Err(invalid_request("max_actions must be between 1 and 100"));
    }

    let trial_id = Uuid::new_v4();
    let company_id = Uuid::new_v4();
    let invite_code = fresh_secret("cos_demo_");
    let invite_hash = hash_secret(&invite_code);
    let now = Utc::now();
    let expires_at = now + Duration::hours(trial_hours as i64);
    let slug = format!("investor-demo-{}", company_id.simple());
    let display_name = "Company OS Investor Sandbox";
    let pack = demo_pack_manifest();
    pack.validate()
        .map_err(|error| db_err("validate embedded investor demo pack", error.to_string()))?;
    let pack_digest = pack
        .canonical_digest()
        .map_err(|error| db_err("digest embedded investor demo pack", error.to_string()))?;
    let pack_value = serde_json::to_value(&pack)
        .map_err(|error| db_err("serialize embedded investor demo pack", error.to_string()))?;
    let company_metadata = json!({
        "company_os_demo": true,
        "demo_trial_id": trial_id,
        "vertical": "property-management",
        "company_branding": {
            "locale": "fr-CA",
            "document_style": "velora_core_adapted",
            "invoice_format": "velora_core_adapted"
        },
        "data_policy": "synthetic_only"
    });
    let profile_metadata = json!({
        "company_os_demo": true,
        "source": "company_os_investor_demo",
        "document_brand_profile": {
            "style": "Velora Core adapted",
            "invoice_format": "Velora Core adapted"
        }
    });

    let mut tx = pool
        .begin()
        .await
        .map_err(|error| db_err("start investor demo provisioning", error))?;
    // A demo sandbox is disposable by definition and is provisioned into the
    // runtime database, so it must declare itself: reads list production only.
    sqlx::query(
        r#"INSERT INTO public.companies
               (id, slug, display_name, hsmii_home, metadata, lifecycle)
           VALUES ($1, $2, $3, NULL, $4, 'fixture')"#,
    )
    .bind(company_id)
    .bind(&slug)
    .bind(display_name)
    .bind(SqlxJson(company_metadata))
    .execute(&mut *tx)
    .await
    .map_err(|error| db_err("create investor demo company", error))?;

    sqlx::query(
        r#"INSERT INTO public.company_profiles
               (company_id, industry, business_model, channel_mix,
                compliance_level, size_tier, inferred, profile_source, metadata)
           VALUES ($1, 'property-management', 'services', '[]'::jsonb,
                   'standard', 'solo', false, 'company_os_investor_demo', $2)"#,
    )
    .bind(company_id)
    .bind(SqlxJson(profile_metadata))
    .execute(&mut *tx)
    .await
    .map_err(|error| db_err("seed investor demo company profile", error))?;

    sqlx::query("SELECT public.company_set_tenant_context($1)")
        .bind(company_id)
        .execute(&mut *tx)
        .await
        .map_err(|error| db_err("bind investor demo tenant", error))?;

    let issued: IssuedTrial = sqlx::query_as(
        r#"SELECT trial_id, company_id, expires_at
             FROM public.company_os_demo_issue_trial(
                 $1, $2, $3, $4, $5, $6, $7, $8
             )"#,
    )
    .bind(trial_id)
    .bind(company_id)
    .bind(&invite_hash)
    .bind(expires_at)
    .bind(label.as_deref())
    .bind(&pack.id)
    .bind(&pack.version)
    .bind(max_actions)
    .fetch_one(&mut *tx)
    .await
    .map_err(|error| db_err("issue investor demo invite", error))?;

    let pack_version_id = Uuid::new_v4();
    sqlx::query(
        r#"INSERT INTO public.company_os_pack_versions
               (id, company_id, pack_id, pack_version, manifest,
                manifest_digest, content, published_by)
           VALUES ($1, $2, $3, $4, $5, $6, '{}'::jsonb, 'company-os-investor-demo')"#,
    )
    .bind(pack_version_id)
    .bind(company_id)
    .bind(&pack.id)
    .bind(&pack.version)
    .bind(SqlxJson(pack_value))
    .bind(&pack_digest)
    .execute(&mut *tx)
    .await
    .map_err(|error| db_err("seed investor demo pack", error))?;
    sqlx::query(
        r#"INSERT INTO public.company_os_pack_bindings
               (company_id, pack_version_id, active, priority, installed_by)
           VALUES ($1, $2, TRUE, 0, 'company-os-investor-demo')"#,
    )
    .bind(company_id)
    .bind(pack_version_id)
    .execute(&mut *tx)
    .await
    .map_err(|error| db_err("activate investor demo pack", error))?;

    tx.commit()
        .await
        .map_err(|error| db_err("commit investor demo provisioning", error))?;

    let invite_path = format!(
        "/investor-demo/accept?code={}",
        urlencoding::encode(&invite_code)
    );
    Ok((
        StatusCode::CREATED,
        Json(json!({
            "schema": INVESTOR_DEMO_SCHEMA,
            "sandbox": true,
            "trialId": issued.trial_id,
            "inviteCode": invite_code,
            "invitePath": invite_path,
            "expiresAt": issued.expires_at,
            "sessionHours": SESSION_HOURS,
            "maxActions": max_actions,
            "capabilities": demo_capabilities(),
            "warning": "Share this invite once. It cannot be retrieved after this response and opens synthetic demo data only.",
        })),
    ))
}

async fn redeem(
    State(st): State<ConsoleState>,
    Json(body): Json<RedeemBody>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let Some(pool) = st.company_db.as_ref() else {
        return Err(no_db());
    };
    let code = validate_invite_code(&body.code)?;
    let session_token = fresh_secret("cos_session_");
    let session_hash = hash_secret(&session_token);
    let now = Utc::now();
    let requested_session_expiry = now + Duration::hours(SESSION_HOURS);
    let row: Option<RedeemedDemoSession> = sqlx::query_as(
        r#"SELECT company_display_name, investor_label,
                  pack_version, expires_at
             FROM public.company_os_demo_redeem($1, $2, $3, $4)"#,
    )
    .bind(hash_secret(&code))
    .bind(&session_hash)
    .bind(requested_session_expiry)
    .bind(now)
    .fetch_optional(pool)
    .await
    .map_err(|error| db_err("redeem investor demo invite", error))?;
    let Some(row) = row else {
        return Err(error_response(
            StatusCode::UNAUTHORIZED,
            "This demo invite is invalid, expired, revoked, or already used",
        ));
    };

    let safe = redeemed_safe_projection(&row);
    Ok(Json(json!({
        "sessionToken": session_token,
        "session": safe,
    })))
}

async fn session_projection(
    State(st): State<ConsoleState>,
    headers: HeaderMap,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let Some(pool) = st.company_db.as_ref() else {
        return Err(no_db());
    };
    let token = demo_session_token(&headers)?;
    let now = Utc::now();
    let row: Option<DemoSessionProjection> = sqlx::query_as(
        r#"SELECT session_id, company_display_name, investor_label,
                  pack_version, expires_at, action_count, max_actions
             FROM public.company_os_demo_session_projection($1, $2)"#,
    )
    .bind(hash_secret(&token))
    .bind(now)
    .fetch_optional(pool)
    .await
    .map_err(|error| db_err("read investor demo session", error))?;
    let Some(row) = row else {
        return Err(error_response(
            StatusCode::UNAUTHORIZED,
            "Demo session has expired or been revoked",
        ));
    };
    Ok(Json(session_safe_projection(&row, now)))
}

async fn run_action(
    State(st): State<ConsoleState>,
    headers: HeaderMap,
    Json(body): Json<ActionBody>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let Some(pool) = st.company_db.as_ref() else {
        return Err(no_db());
    };
    let token = demo_session_token(&headers)?;
    let workflow_id = body.workflow_id.trim();
    validate_workflow(workflow_id)?;
    let now = Utc::now();
    let row: Option<DemoSessionProjection> = sqlx::query_as(
        r#"SELECT session_id, company_display_name, investor_label,
                  pack_version, expires_at, action_count, max_actions
             FROM public.company_os_demo_record_action($1, $2, $3)"#,
    )
    .bind(hash_secret(&token))
    .bind(workflow_id)
    .bind(now)
    .fetch_optional(pool)
    .await
    .map_err(|error| db_err("run investor demo action", error))?;
    let Some(row) = row else {
        let current: Option<DemoSessionProjection> = sqlx::query_as(
            r#"SELECT session_id, company_display_name, investor_label,
                      pack_version, expires_at, action_count, max_actions
                 FROM public.company_os_demo_session_projection($1, $2)"#,
        )
        .bind(hash_secret(&token))
        .bind(now)
        .fetch_optional(pool)
        .await
        .map_err(|error| db_err("inspect investor demo action refusal", error))?;
        let Some(current) = current else {
            return Err(error_response(
                StatusCode::UNAUTHORIZED,
                "Demo session has expired or been revoked",
            ));
        };
        if current.action_count >= current.max_actions {
            return Err(error_response(
                StatusCode::TOO_MANY_REQUESTS,
                "This demo session has reached its action limit",
            ));
        }
        return Err(error_response(
            StatusCode::CONFLICT,
            "This demo action is no longer available",
        ));
    };

    let output = demo_workflow_output(workflow_id);
    Ok(Json(json!({
        "schema": INVESTOR_DEMO_SCHEMA,
        "sandbox": true,
        "workflowId": workflow_id,
        "status": "preview",
        "title": output["title"],
        "output": output["output"],
        "downloadText": output["downloadText"],
        "receipt": {
            "actionNumber": row.action_count,
            "sessionId": row.session_id,
            "evidence": [
                {
                    "kind": "synthetic_fixture",
                    "label": "Company OS investor demo data",
                    "verified": true
                }
            ],
            "policy": "demo actions are previews only; no external effect is permitted",
            "privatePackContent": false
        },
        "session": session_safe_projection(&row, now),
    })))
}

fn demo_workflow_output(workflow_id: &str) -> Value {
    match workflow_id {
        "prepare_document" => json!({
            "title": "Board document preview",
            "output": {
                "documentType": "Procès-verbal — conseil d'administration",
                "format": "Velora Core adapted",
                "sections": ["Attendance", "Agenda", "Decisions", "Commitments"],
                "status": "Draft preview — not distributed"
            },
            "downloadText": "COMPANY OS INVESTOR SANDBOX\n\nPROCÈS-VERBAL — CONSEIL D'ADMINISTRATION\n\nFormat: Velora Core adapted\nStatus: Draft preview — not distributed\n\nSections: Attendance · Agenda · Decisions · Commitments"
        }),
        "prepare_invoice" => json!({
            "title": "Invoice preview",
            "output": {
                "documentType": "Service invoice",
                "format": "Velora Core adapted",
                "amount": "$1,250.00",
                "status": "Demo preview — not payable or sent",
                "approval": "Would require human approval before sending"
            },
            "downloadText": "COMPANY OS INVESTOR SANDBOX\n\nINVOICE PREVIEW\n\nFormat: Velora Core adapted\nAmount: $1,250.00\nStatus: Demo preview — not payable or sent\nApproval: Human approval required before sending"
        }),
        "route_maintenance_request" => json!({
            "title": "Maintenance request route",
            "output": {
                "request": "Waste-chute odour reported",
                "priority": "Medium",
                "nextOwner": "Property operations",
                "nextSteps": ["Confirm building and access", "Create vendor-ready brief", "Record follow-up date"],
                "status": "Simulated route — no vendor contacted"
            },
            "downloadText": "COMPANY OS INVESTOR SANDBOX\n\nMAINTENANCE ROUTE\n\nRequest: Waste-chute odour reported\nPriority: Medium\nNext owner: Property operations\nStatus: Simulated route — no vendor contacted"
        }),
        "summarize_meeting" => json!({
            "title": "Meeting memory preview",
            "output": {
                "meeting": "Synthetic board meeting",
                "decisions": ["Review the maintenance quote", "Confirm the next inspection window"],
                "commitments": ["Property manager — prepare follow-up", "Board — review before distribution"],
                "status": "Simulated summary — no messages sent"
            },
            "downloadText": "COMPANY OS INVESTOR SANDBOX\n\nMEETING MEMORY\n\nMeeting: Synthetic board meeting\nDecisions: Review the maintenance quote; Confirm the next inspection window\nCommitments: Property manager — prepare follow-up; Board — review before distribution\nStatus: Simulated summary — no messages sent"
        }),
        _ => unreachable!("workflow id is validated before fixture lookup"),
    }
}

async fn revoke_trial(
    State(st): State<ConsoleState>,
    Path(trial_id): Path<Uuid>,
    headers: HeaderMap,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    demo_admin_authorized(&headers)?;
    let Some(pool) = st.company_db.as_ref() else {
        return Err(no_db());
    };
    let revoked: bool = sqlx::query_scalar("SELECT public.company_os_demo_revoke_trial($1, $2)")
        .bind(trial_id)
        .bind(Utc::now())
        .fetch_one(pool)
        .await
        .map_err(|error| db_err("revoke investor demo trial", error))?;
    if !revoked {
        return Err(error_response(
            StatusCode::NOT_FOUND,
            "investor demo trial not found",
        ));
    }
    Ok(Json(json!({
        "schema": INVESTOR_DEMO_SCHEMA,
        "trialId": trial_id,
        "status": "revoked",
        "sessions": "revoked",
    })))
}

async fn trial_status(
    State(st): State<ConsoleState>,
    Path(trial_id): Path<Uuid>,
    headers: HeaderMap,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    demo_admin_authorized(&headers)?;
    let Some(pool) = st.company_db.as_ref() else {
        return Err(no_db());
    };
    let row: Option<DemoTrialStatus> = sqlx::query_as(
        r#"SELECT trial_id, company_display_name, investor_label, status,
                  expires_at, redeemed_at, action_count, max_actions
             FROM public.company_os_demo_trial_status($1)"#,
    )
    .bind(trial_id)
    .fetch_optional(pool)
    .await
    .map_err(|error| db_err("read investor demo trial status", error))?;
    let Some(row) = row else {
        return Err(error_response(
            StatusCode::NOT_FOUND,
            "investor demo trial not found",
        ));
    };
    Ok(Json(json!({
        "schema": INVESTOR_DEMO_SCHEMA,
        "sandbox": true,
        "trialId": row.trial_id,
        "companyDisplayName": row.company_display_name,
        "label": row.investor_label,
        "status": row.status,
        "expiresAt": row.expires_at,
        "redeemedAt": row.redeemed_at,
        "actionsUsed": row.action_count,
        "maxActions": row.max_actions,
    })))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn invite_and_session_hashes_are_one_way_and_stable() {
        let invite = "cos_demo_00000000-0000-4000-8000-000000000000";
        let first = hash_secret(invite);
        assert_eq!(first, hash_secret(invite));
        assert_eq!(first.len(), 64);
        assert_ne!(first, invite);
    }

    #[test]
    fn workflow_surface_is_bounded_to_synthetic_actions() {
        for workflow in WORKFLOW_IDS {
            assert!(validate_workflow(workflow).is_ok());
        }
        assert!(validate_workflow("send_invoice").is_err());
        assert!(validate_workflow("read_company_files").is_err());
    }

    #[test]
    fn embedded_demo_pack_is_valid_and_has_no_connector_authority() {
        let manifest = demo_pack_manifest();
        manifest.validate().expect("demo manifest is valid");
        assert!(manifest.company_ids.is_empty());
        assert!(manifest.connectors.is_empty());
        assert!(manifest.requires.is_empty());
        assert!(manifest.content.paths().is_empty());
    }
}
