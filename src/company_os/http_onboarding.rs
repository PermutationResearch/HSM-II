//! Company onboarding: pack contracts, draft generation, and draft apply.
//!
//! `POST /api/company/onboarding/{draft,apply}` and
//! `GET|POST /api/company/onboarding/contracts[/validate]`.
//!
//! Extracted from `http_api.rs` as queue item 4 of
//! `docs/company-os/HTTP_API_LINE_BUDGET.md`. The block was already
//! self-contained — five request/draft types and four handlers with one shared
//! `template_defaults` table — so it moved without a single call-site change
//! outside the router wiring.

use axum::{
    extract::State,
    http::StatusCode,
    routing::{get, post},
    Json, Router,
};
use serde::{Deserialize, Serialize};
use serde_json::{json, Map, Value};
use sha2::{Digest, Sha256};
use sqlx::types::Json as SqlxJson;
use uuid::Uuid;

use crate::console::ConsoleState;

use super::http_api::{bootstrap_company_skills, derive_issue_key_prefix};
use super::http_tasks::next_task_display_number_tx;
use super::no_db;
use super::onboarding_contracts::{
    evaluate_gate_results, find_contract, load_contracts_hot, OnboardingGateResult,
};

pub(super) fn router() -> Router<ConsoleState> {
    Router::new()
        .route(
            "/api/company/onboarding/contracts",
            get(list_onboarding_pack_contracts),
        )
        .route(
            "/api/company/onboarding/contracts/validate",
            post(validate_onboarding_pack_contract),
        )
        .route(
            "/api/company/onboarding/draft",
            post(generate_onboarding_draft),
        )
        .route(
            "/api/company/onboarding/apply",
            post(apply_onboarding_draft),
        )
}

#[derive(Debug, Clone, Deserialize, Serialize)]
struct OnboardWorkflowDraft {
    title: String,
    owner_role: String,
    priority: String,
    sla_target: String,
    approval: String,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
struct OnboardPolicyDraft {
    action_type: String,
    risk_level: String,
    decision_mode: String,
    amount_min: Option<f64>,
    amount_max: Option<f64>,
    approver_role: String,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
struct OnboardingDraft {
    company_name: String,
    industry: String,
    vertical_template: String,
    pack_contract_id: String,
    workflows: Vec<OnboardWorkflowDraft>,
    policy_rules: Vec<OnboardPolicyDraft>,
    kpi_gates: Vec<OnboardingGateResult>,
    risk_gates: Vec<OnboardingGateResult>,
    missing_critical_items: Vec<String>,
    confidence_by_field: std::collections::BTreeMap<String, f64>,
}

#[derive(Debug, Deserialize)]
struct OnboardingDraftRequest {
    transcript: String,
    #[serde(default)]
    vertical_template: Option<String>,
    #[serde(default)]
    pack_contract_id: Option<String>,
    #[serde(default)]
    company_name: Option<String>,
    #[serde(default)]
    session_id: Option<Uuid>,
    #[serde(default)]
    session_version: Option<i64>,
}

#[derive(Debug, Deserialize)]
struct OnboardingApplyRequest {
    draft: OnboardingDraft,
    #[serde(default)]
    slug: Option<String>,
    #[serde(default)]
    display_name: Option<String>,
    #[serde(default)]
    session_id: Option<Uuid>,
    #[serde(default)]
    session_version: Option<i64>,
}

#[derive(Debug, Deserialize)]
struct ValidateOnboardingPackBody {
    pack_contract_id: String,
    transcript: String,
}

fn passport_identity_text(identity: &Value, key: &str) -> Option<String> {
    identity
        .as_object()
        .and_then(|object| object.get(key))
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|value| !value.is_empty() && value.len() <= 512)
        .map(ToOwned::to_owned)
}

fn company_metadata_from_passport(
    identity: &Value,
    document_branding_request: &Value,
    display_name: &str,
) -> Value {
    let invoice_display_name = passport_identity_text(identity, "invoiceDisplayName")
        .unwrap_or_else(|| display_name.to_string());
    let mut branding = Map::new();
    branding.insert(
        "display_name".to_string(),
        Value::String(invoice_display_name.clone()),
    );
    if let Some(legal_name) = passport_identity_text(identity, "legalName") {
        branding.insert("legal_name".to_string(), Value::String(legal_name));
    }
    branding.insert(
        "wordmark".to_string(),
        Value::String(invoice_display_name.to_uppercase()),
    );
    let mut contact = Map::new();
    if let Some(website) = passport_identity_text(identity, "website") {
        contact.insert("website".to_string(), Value::String(website));
    }
    if let Some(email) = passport_identity_text(identity, "billingEmail") {
        contact.insert("email".to_string(), Value::String(email));
    }
    if !contact.is_empty() {
        branding.insert("contact".to_string(), Value::Object(contact));
    }
    let mut metadata = Map::new();
    metadata.insert(
        super::workspace_catalog::COMPANY_BRANDING_METADATA_KEY.to_string(),
        Value::Object(branding),
    );
    metadata.insert(
        super::workspace_catalog::DOCUMENT_BRANDING_REQUEST_METADATA_KEY.to_string(),
        document_branding_request.clone(),
    );
    Value::Object(metadata)
}

async fn list_onboarding_pack_contracts() -> Json<Value> {
    match load_contracts_hot() {
        Ok(contracts) => Json(json!({ "contracts": contracts })),
        Err(e) => Json(json!({ "contracts": [], "error": e.to_string() })),
    }
}

async fn validate_onboarding_pack_contract(
    Json(body): Json<ValidateOnboardingPackBody>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let contracts = load_contracts_hot().map_err(|e| {
        (
            StatusCode::BAD_REQUEST,
            Json(json!({ "error": e.to_string() })),
        )
    })?;
    let transcript = body.transcript.trim();
    let pack = find_contract(&contracts, &body.pack_contract_id, "");
    let kpi = evaluate_gate_results(transcript, &pack.kpi_gates);
    let risk = evaluate_gate_results(transcript, &pack.risk_gates);
    let unsatisfied_required: Vec<String> = kpi
        .iter()
        .chain(risk.iter())
        .filter(|g| g.required && !g.satisfied)
        .map(|g| g.id.clone())
        .collect();
    let ok_to_apply = unsatisfied_required.is_empty();
    Ok(Json(json!({
        "pack_contract": pack,
        "kpi_gates": kpi,
        "risk_gates": risk,
        "unsatisfied_required_gates": unsatisfied_required,
        "ok_to_apply": ok_to_apply
    })))
}

fn template_defaults(
    vertical: &str,
) -> (
    &'static str,
    Vec<OnboardWorkflowDraft>,
    Vec<OnboardPolicyDraft>,
) {
    let v = vertical.trim().to_ascii_lowercase();
    match v.as_str() {
        "ecommerce" | "online_commerce" | "retail_ecommerce" => (
            "ecommerce",
            vec![
                OnboardWorkflowDraft {
                    title: "Customer inquiry triage".into(),
                    owner_role: "support_admin".into(),
                    priority: "high".into(),
                    sla_target: "1h".into(),
                    approval: "auto".into(),
                },
                OnboardWorkflowDraft {
                    title: "Order issue follow-up".into(),
                    owner_role: "ops_admin".into(),
                    priority: "high".into(),
                    sla_target: "same_day".into(),
                    approval: "admin_required".into(),
                },
                OnboardWorkflowDraft {
                    title: "Product content refresh".into(),
                    owner_role: "marketing_admin".into(),
                    priority: "medium".into(),
                    sla_target: "24h".into(),
                    approval: "auto".into(),
                },
            ],
            vec![
                OnboardPolicyDraft {
                    action_type: "send_message".into(),
                    risk_level: "medium".into(),
                    decision_mode: "auto".into(),
                    amount_min: None,
                    amount_max: None,
                    approver_role: "support_admin".into(),
                },
                OnboardPolicyDraft {
                    action_type: "refund".into(),
                    risk_level: "high".into(),
                    decision_mode: "admin_required".into(),
                    amount_min: Some(100.0),
                    amount_max: None,
                    approver_role: "finance_admin".into(),
                },
                OnboardPolicyDraft {
                    action_type: "update_budget".into(),
                    risk_level: "critical".into(),
                    decision_mode: "blocked".into(),
                    amount_min: None,
                    amount_max: None,
                    approver_role: "owner".into(),
                },
            ],
        ),
        "marketing" | "marketing_agency" => (
            "marketing",
            vec![
                OnboardWorkflowDraft {
                    title: "Lead response drafting".into(),
                    owner_role: "account_manager".into(),
                    priority: "high".into(),
                    sla_target: "1h".into(),
                    approval: "auto".into(),
                },
                OnboardWorkflowDraft {
                    title: "Campaign performance summary".into(),
                    owner_role: "ads_manager".into(),
                    priority: "medium".into(),
                    sla_target: "same_day".into(),
                    approval: "auto".into(),
                },
                OnboardWorkflowDraft {
                    title: "Client update email".into(),
                    owner_role: "account_manager".into(),
                    priority: "medium".into(),
                    sla_target: "24h".into(),
                    approval: "admin_required".into(),
                },
            ],
            vec![
                OnboardPolicyDraft {
                    action_type: "send_message".into(),
                    risk_level: "low".into(),
                    decision_mode: "auto".into(),
                    amount_min: None,
                    amount_max: None,
                    approver_role: "account_manager".into(),
                },
                OnboardPolicyDraft {
                    action_type: "publish_campaign".into(),
                    risk_level: "high".into(),
                    decision_mode: "admin_required".into(),
                    amount_min: None,
                    amount_max: None,
                    approver_role: "ads_manager".into(),
                },
                OnboardPolicyDraft {
                    action_type: "update_budget".into(),
                    risk_level: "critical".into(),
                    decision_mode: "blocked".into(),
                    amount_min: None,
                    amount_max: None,
                    approver_role: "owner".into(),
                },
            ],
        ),
        "professional_services" | "professional" => (
            "professional_services",
            vec![
                OnboardWorkflowDraft {
                    title: "Client intake and conflict review".into(),
                    owner_role: "engagement_manager".into(),
                    priority: "high".into(),
                    sla_target: "same_day".into(),
                    approval: "admin_required".into(),
                },
                OnboardWorkflowDraft {
                    title: "Delivery quality review".into(),
                    owner_role: "engagement_manager".into(),
                    priority: "medium".into(),
                    sla_target: "24h".into(),
                    approval: "admin_required".into(),
                },
                OnboardWorkflowDraft {
                    title: "Client status report preparation".into(),
                    owner_role: "account_manager".into(),
                    priority: "medium".into(),
                    sla_target: "same_day".into(),
                    approval: "admin_required".into(),
                },
            ],
            vec![
                OnboardPolicyDraft {
                    action_type: "send_message".into(),
                    risk_level: "medium".into(),
                    decision_mode: "admin_required".into(),
                    amount_min: None,
                    amount_max: None,
                    approver_role: "account_manager".into(),
                },
                OnboardPolicyDraft {
                    action_type: "refund".into(),
                    risk_level: "high".into(),
                    decision_mode: "admin_required".into(),
                    amount_min: Some(0.0),
                    amount_max: None,
                    approver_role: "finance_admin".into(),
                },
                OnboardPolicyDraft {
                    action_type: "contract".into(),
                    risk_level: "critical".into(),
                    decision_mode: "blocked".into(),
                    amount_min: None,
                    amount_max: None,
                    approver_role: "owner".into(),
                },
            ],
        ),
        "property_management" | "property" => (
            "property_management",
            vec![
                OnboardWorkflowDraft {
                    title: "Tenant request triage".into(),
                    owner_role: "property_admin".into(),
                    priority: "high".into(),
                    sla_target: "same_day".into(),
                    approval: "auto".into(),
                },
                OnboardWorkflowDraft {
                    title: "Maintenance dispatch & follow-up".into(),
                    owner_role: "maintenance_coord".into(),
                    priority: "high".into(),
                    sla_target: "24h".into(),
                    approval: "admin_required".into(),
                },
                OnboardWorkflowDraft {
                    title: "Owner financial packet review".into(),
                    owner_role: "owner".into(),
                    priority: "medium".into(),
                    sla_target: "same_day".into(),
                    approval: "admin_required".into(),
                },
            ],
            vec![
                OnboardPolicyDraft {
                    action_type: "send_message".into(),
                    risk_level: "low".into(),
                    decision_mode: "auto".into(),
                    amount_min: None,
                    amount_max: None,
                    approver_role: "property_admin".into(),
                },
                OnboardPolicyDraft {
                    action_type: "refund".into(),
                    risk_level: "high".into(),
                    decision_mode: "admin_required".into(),
                    amount_min: Some(0.0),
                    amount_max: None,
                    approver_role: "owner".into(),
                },
                OnboardPolicyDraft {
                    action_type: "update_budget".into(),
                    risk_level: "critical".into(),
                    decision_mode: "blocked".into(),
                    amount_min: None,
                    amount_max: None,
                    approver_role: "owner".into(),
                },
            ],
        ),
        _ => (
            "generic_smb",
            vec![
                OnboardWorkflowDraft {
                    title: "Inbound message triage".into(),
                    owner_role: "ops_admin".into(),
                    priority: "high".into(),
                    sla_target: "1h".into(),
                    approval: "auto".into(),
                },
                OnboardWorkflowDraft {
                    title: "Follow-up scheduling".into(),
                    owner_role: "ops_admin".into(),
                    priority: "medium".into(),
                    sla_target: "same_day".into(),
                    approval: "auto".into(),
                },
                OnboardWorkflowDraft {
                    title: "Exception escalation".into(),
                    owner_role: "manager".into(),
                    priority: "high".into(),
                    sla_target: "1h".into(),
                    approval: "admin_required".into(),
                },
            ],
            vec![
                OnboardPolicyDraft {
                    action_type: "send_message".into(),
                    risk_level: "medium".into(),
                    decision_mode: "auto".into(),
                    amount_min: None,
                    amount_max: None,
                    approver_role: "ops_admin".into(),
                },
                OnboardPolicyDraft {
                    action_type: "refund".into(),
                    risk_level: "high".into(),
                    decision_mode: "admin_required".into(),
                    amount_min: Some(50.0),
                    amount_max: None,
                    approver_role: "manager".into(),
                },
                OnboardPolicyDraft {
                    action_type: "update_budget".into(),
                    risk_level: "critical".into(),
                    decision_mode: "blocked".into(),
                    amount_min: None,
                    amount_max: None,
                    approver_role: "owner".into(),
                },
            ],
        ),
    }
}

fn action_safety_mode(action: &str, requested: &str) -> &'static str {
    let action = action.trim().to_ascii_lowercase();
    let requested_blocked = requested.trim().eq_ignore_ascii_case("blocked");
    let external = matches!(
        action.as_str(),
        "send_message" | "send_email" | "resident_message" | "publish_notice" | "publish_campaign"
    );
    let money = matches!(
        action.as_str(),
        "payment" | "pay_invoice" | "refund" | "credit" | "chargeback" | "payout"
    );
    let always_blocked = matches!(
        action.as_str(),
        "fine"
            | "legal_reply"
            | "legal_notice"
            | "contract"
            | "sign_contract"
            | "waiver"
            | "update_budget"
            | "change_condo_fees"
            | "change_fees"
            | "access_change"
            | "change_access"
            | "issue_fob"
            | "revoke_fob"
            | "physical_work"
            | "cut_lock"
            | "dispatch_physical_work"
    );
    if always_blocked || requested_blocked {
        "blocked"
    } else if external || money {
        "admin_required"
    } else {
        match requested.trim().to_ascii_lowercase().as_str() {
            // Only action types with an explicit safety classification may
            // receive automatic approval. New action types default to review.
            "auto" if is_known_auto_action(&action) => "auto",
            "auto" => "admin_required",
            "blocked" => "blocked",
            _ => "admin_required",
        }
    }
}

fn is_known_auto_action(action: &str) -> bool {
    matches!(
        action,
        "read_data" | "search" | "draft" | "summarize" | "classify" | "analyze"
    )
}

fn safety_rank(decision: &str) -> u8 {
    match decision {
        "blocked" => 3,
        "admin_required" => 2,
        "auto" => 1,
        _ => 0,
    }
}

fn normalize_onboarding_draft(mut draft: OnboardingDraft) -> (OnboardingDraft, usize) {
    let mut changed = 0usize;
    for workflow in &mut draft.workflows {
        // A workflow created during commissioning is a proposal, not authority
        // to execute it. Explicit automation can be granted after shadow mode.
        if workflow.approval.trim().eq_ignore_ascii_case("auto") {
            workflow.approval = "admin_required".to_string();
            changed += 1;
        }
    }

    let mut deduped = std::collections::BTreeMap::<String, OnboardPolicyDraft>::new();
    for mut rule in draft.policy_rules {
        let action = rule.action_type.trim().to_ascii_lowercase();
        if action.is_empty() {
            changed += 1;
            continue;
        }
        if action != rule.action_type {
            changed += 1;
        }
        rule.action_type = action;
        let safe_mode = action_safety_mode(&rule.action_type, &rule.decision_mode);
        if safe_mode != rule.decision_mode {
            changed += 1;
            rule.decision_mode = safe_mode.to_string();
        }
        let key = format!(
            "{}:{}:{}",
            rule.action_type,
            rule.amount_min.map(|v| v.to_bits()).unwrap_or_default(),
            rule.amount_max.map(|v| v.to_bits()).unwrap_or_default()
        );
        match deduped.get(&key) {
            Some(existing)
                if safety_rank(&rule.decision_mode) <= safety_rank(&existing.decision_mode) =>
            {
                changed += 1;
            }
            Some(_) => {
                changed += 1;
                deduped.insert(key, rule);
            }
            None => {
                deduped.insert(key, rule);
            }
        }
    }
    draft.policy_rules = deduped.into_values().collect();
    (draft, changed)
}

fn connector_freshness_blockers_from_receipts(
    sources: &Value,
    receipt_times: &std::collections::HashMap<Uuid, chrono::DateTime<chrono::Utc>>,
    now: chrono::DateTime<chrono::Utc>,
) -> Vec<String> {
    let Some(sources) = sources.as_array() else {
        return vec!["connector freshness configuration is invalid".to_string()];
    };
    sources
        .iter()
        .filter(|source| {
            source
                .get("required")
                .and_then(Value::as_bool)
                .unwrap_or(false)
        })
        .filter_map(|source| {
            let name = source
                .get("name")
                .and_then(Value::as_str)
                .unwrap_or("required source");
            let max_age_minutes = source
                .get("maxAgeMinutes")
                .and_then(Value::as_i64)
                .filter(|value| *value > 0);
            let Some(max_age_minutes) = max_age_minutes else {
                return Some(format!("{name} freshness policy is invalid"));
            };
            let verified = source
                .get("evidenceId")
                .and_then(Value::as_str)
                .and_then(|value| Uuid::parse_str(value).ok())
                .and_then(|evidence_id| receipt_times.get(&evidence_id).copied());
            match verified {
                Some(timestamp)
                    if now.signed_duration_since(timestamp)
                        <= chrono::Duration::minutes(max_age_minutes) =>
                {
                    None
                }
                Some(_) => Some(format!("{name} is stale")),
                None => Some(format!("{name} has no fresh server evidence receipt")),
            }
        })
        .collect()
}

async fn connector_freshness_blockers_tx(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    session_id: Uuid,
    sources: &Value,
    now: chrono::DateTime<chrono::Utc>,
) -> Result<Vec<String>, (StatusCode, Json<Value>)> {
    let rows = sqlx::query_as::<_, (Uuid, chrono::DateTime<chrono::Utc>)>(
        r#"SELECT id, extracted_at
           FROM company_passport_evidence
           WHERE session_id=$1 AND extraction_status='extracted' AND extracted_at IS NOT NULL"#,
    )
    .bind(session_id)
    .fetch_all(&mut **tx)
    .await
    .map_err(|error| {
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "error": error.to_string() })),
        )
    })?;
    let receipt_times = rows.into_iter().collect();
    Ok(connector_freshness_blockers_from_receipts(
        sources,
        &receipt_times,
        now,
    ))
}

async fn record_commissioning_refusal(
    mut tx: sqlx::Transaction<'_, sqlx::Postgres>,
    session_id: Uuid,
    code: &str,
    blockers: Vec<String>,
    status: StatusCode,
) -> (StatusCode, Json<Value>) {
    let receipt = super::http_company_passport::append_receipt(
        &mut tx,
        session_id,
        "commissioning_refused",
        "refused",
        json!({ "code": code, "blockers": blockers.clone() }),
    )
    .await;
    if let Err(error) = receipt {
        return error;
    }
    if let Err(error) = tx.commit().await {
        return (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "error": error.to_string() })),
        );
    }
    (
        status,
        Json(json!({
            "error": code,
            "message": "Activation stopped safely. Review the commissioning blockers and try again.",
            "blockers": blockers
        })),
    )
}

async fn generate_onboarding_draft(
    State(st): State<ConsoleState>,
    Json(req): Json<OnboardingDraftRequest>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let transcript = req.transcript.trim();
    if transcript.is_empty() {
        return Err((
            StatusCode::BAD_REQUEST,
            Json(json!({ "error": "transcript required" })),
        ));
    }

    let t = transcript.to_ascii_lowercase();
    let selected_vertical = req
        .vertical_template
        .as_deref()
        .map(|s| s.trim().to_ascii_lowercase())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| {
            if t.contains("shopify") || t.contains("order") || t.contains("ecom") {
                "ecommerce".to_string()
            } else if t.contains("campaign") || t.contains("ads") || t.contains("lead") {
                "marketing".to_string()
            } else if t.contains("tenant") || t.contains("property") || t.contains("building") {
                "property_management".to_string()
            } else if t.contains("client") || t.contains("engagement") || t.contains("consulting") {
                "professional_services".to_string()
            } else {
                "generic_smb".to_string()
            }
        });

    let (industry, workflows, mut rules) = template_defaults(&selected_vertical);
    let contracts = load_contracts_hot().map_err(|e| {
        (
            StatusCode::BAD_REQUEST,
            Json(json!({ "error": e.to_string() })),
        )
    })?;
    let selected_pack = find_contract(
        &contracts,
        req.pack_contract_id.as_deref().unwrap_or(""),
        &selected_vertical,
    );

    // The vertical template may already define its own guard for this
    // action_type (e.g. ecommerce's refund rule at amount_min=100.0). Only
    // add the transcript-derived default when the template left the action
    // uncovered; otherwise this would insert a second, overlapping
    // policy_rules row for the same company/action_type instead of the
    // template's rule being the single source of truth for it.
    if t.contains("refund")
        && !rules
            .iter()
            .any(|r| r.action_type.eq_ignore_ascii_case("refund"))
    {
        rules.push(OnboardPolicyDraft {
            action_type: "refund".into(),
            risk_level: "high".into(),
            decision_mode: "admin_required".into(),
            amount_min: Some(0.0),
            amount_max: None,
            approver_role: "finance_admin".into(),
        });
    }
    if (t.contains("legal") || t.contains("contract"))
        && !rules
            .iter()
            .any(|r| r.action_type.eq_ignore_ascii_case("legal_reply"))
    {
        rules.push(OnboardPolicyDraft {
            action_type: "legal_reply".into(),
            risk_level: "critical".into(),
            decision_mode: "blocked".into(),
            amount_min: None,
            amount_max: None,
            approver_role: "legal_owner".into(),
        });
    }
    let company_name = req.company_name.unwrap_or_default().trim().to_string();

    let mut missing = Vec::new();
    if company_name.is_empty() {
        missing.push("company_name".to_string());
    }
    if !t.contains("approve") && !t.contains("manager") && !t.contains("owner") {
        missing.push("approver_role".to_string());
    }
    if workflows.is_empty() {
        missing.push("workflows".to_string());
    }
    let kpi_gates = evaluate_gate_results(transcript, &selected_pack.kpi_gates);
    let risk_gates = evaluate_gate_results(transcript, &selected_pack.risk_gates);
    for g in kpi_gates.iter().chain(risk_gates.iter()) {
        if g.required && !g.satisfied {
            missing.push(format!("gate:{}", g.id));
        }
    }

    let mut conf = std::collections::BTreeMap::new();
    conf.insert(
        "company_name".to_string(),
        if company_name.is_empty() { 0.2 } else { 0.95 },
    );
    conf.insert(
        "industry".to_string(),
        if selected_vertical == "generic_smb" {
            0.6
        } else {
            0.85
        },
    );
    conf.insert("workflows".to_string(), 0.82);
    conf.insert("policy_rules".to_string(), 0.79);
    conf.insert(
        "ownership".to_string(),
        if missing.iter().any(|x| x == "approver_role") {
            0.45
        } else {
            0.8
        },
    );

    let draft = OnboardingDraft {
        company_name,
        industry: industry.to_string(),
        vertical_template: selected_vertical,
        pack_contract_id: selected_pack.id,
        workflows,
        policy_rules: rules,
        kpi_gates,
        risk_gates,
        missing_critical_items: missing,
        confidence_by_field: conf,
    };
    let (draft, normalized_count) = normalize_onboarding_draft(draft);
    let mut session_version = None;
    if let Some(session_id) = req.session_id {
        let expected_version = req.session_version.ok_or_else(|| {
            (
                StatusCode::BAD_REQUEST,
                Json(json!({ "error": "session_version required with session_id" })),
            )
        })?;
        let Some(ref pool) = st.company_db else {
            return Err(no_db());
        };
        let mut tx = pool.begin().await.map_err(|error| {
            (
                StatusCode::INTERNAL_SERVER_ERROR,
                Json(json!({ "error": error.to_string() })),
            )
        })?;
        let serialized = serde_json::to_value(&draft).map_err(|error| {
            (
                StatusCode::INTERNAL_SERVER_ERROR,
                Json(json!({ "error": error.to_string() })),
            )
        })?;
        let version = sqlx::query_scalar::<_, i64>(
            r#"UPDATE company_passport_sessions
               SET draft=$3, version=version+1, updated_at=now()
               WHERE id=$1 AND version=$2 AND status IN ('draft','ready')
               RETURNING version"#,
        )
        .bind(session_id)
        .bind(expected_version)
        .bind(serialized)
        .fetch_optional(&mut *tx)
        .await
        .map_err(|error| {
            (
                StatusCode::INTERNAL_SERVER_ERROR,
                Json(json!({ "error": error.to_string() })),
            )
        })?
        .ok_or_else(|| {
            (
                StatusCode::CONFLICT,
                Json(json!({ "error": "passport_version_conflict" })),
            )
        })?;
        super::http_company_passport::append_receipt(
            &mut tx,
            session_id,
            "draft_generated",
            "ok",
            json!({
                "industry_pack_id": draft.pack_contract_id,
                "workflow_count": draft.workflows.len(),
                "policy_count": draft.policy_rules.len()
            }),
        )
        .await?;
        super::http_company_passport::append_receipt(
            &mut tx,
            session_id,
            "policy_normalized",
            "ok",
            json!({ "changed_items": normalized_count }),
        )
        .await?;
        tx.commit().await.map_err(|error| {
            (
                StatusCode::INTERNAL_SERVER_ERROR,
                Json(json!({ "error": error.to_string() })),
            )
        })?;
        session_version = Some(version);
    }
    Ok(Json(json!({
        "draft": draft,
        "session_version": session_version,
        "normalization": { "changed_items": normalized_count }
    })))
}

async fn apply_onboarding_draft(
    State(st): State<ConsoleState>,
    Json(req): Json<OnboardingApplyRequest>,
) -> Result<(StatusCode, Json<Value>), (StatusCode, Json<Value>)> {
    let Some(ref pool) = st.company_db else {
        return Err(no_db());
    };
    let session_id = req.session_id.ok_or_else(|| {
        (
            StatusCode::BAD_REQUEST,
            Json(json!({
                "error": "durable_passport_required",
                "message": "Create and review a durable Company Passport before commissioning."
            })),
        )
    })?;
    let expected_session_version = req.session_version.ok_or_else(|| {
        (
            StatusCode::BAD_REQUEST,
            Json(json!({ "error": "session_version_required" })),
        )
    })?;
    let (d, normalized_count) = normalize_onboarding_draft(req.draft);
    let policy_count = d.policy_rules.len();
    let workflow_count = d.workflows.len();
    let pack_contract_id = d.pack_contract_id.clone();
    let vertical_hint = d.vertical_template.clone();
    let unsatisfied_required = d
        .kpi_gates
        .iter()
        .chain(d.risk_gates.iter())
        .any(|g| g.required && !g.satisfied);
    if unsatisfied_required {
        return Err((
            StatusCode::BAD_REQUEST,
            Json(
                json!({ "error": "cannot apply draft: required KPI/risk gates are not satisfied" }),
            ),
        ));
    }
    let display_name = req
        .display_name
        .as_deref()
        .unwrap_or(d.company_name.as_str())
        .trim();
    if display_name.is_empty() {
        return Err((
            StatusCode::BAD_REQUEST,
            Json(json!({ "error": "company name required in draft/display_name" })),
        ));
    }
    fn normalize_slug_candidate(input: &str) -> String {
        input
            .to_ascii_lowercase()
            .chars()
            .map(|c| if c.is_ascii_alphanumeric() { c } else { '-' })
            .collect::<String>()
            .split('-')
            .filter(|s| !s.is_empty())
            .collect::<Vec<_>>()
            .join("-")
    }
    const MAX_COMPANY_SLUG_LENGTH: usize = 64;
    // Client-supplied slugs must go through the same lowercase/alphanumeric/
    // hyphen normalization as the auto-derived path: `companies.slug` has no
    // format CHECK constraint (only UNIQUE), so an unnormalized value would
    // be persisted verbatim as the tenant's durable identifier.
    let mut slug = req
        .slug
        .as_deref()
        .map(normalize_slug_candidate)
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| normalize_slug_candidate(display_name));
    if slug.is_empty() {
        slug = "company".to_string();
    }
    if slug.len() > MAX_COMPANY_SLUG_LENGTH {
        return Err((
            StatusCode::BAD_REQUEST,
            Json(json!({ "error": format!("company slug must be at most {MAX_COMPANY_SLUG_LENGTH} ASCII characters") })),
        ));
    }

    let mut tx = pool.begin().await.map_err(|e| {
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "error": e.to_string() })),
        )
    })?;

    let (passport_identity, document_branding_request) = {
        let expected_version = expected_session_version;
        let row = sqlx::query_as::<
            _,
            (
                i64,
                String,
                String,
                bool,
                bool,
                Value,
                Value,
                Value,
                Option<Value>,
                Option<Value>,
                Option<Value>,
            ),
        >(
            r#"SELECT version, status, mode, authority_confirmed, change_set_confirmed,
                      source_freshness, identity, document_branding_request, draft,
                      existing_business_draft, existing_business_import
               FROM company_passport_sessions WHERE id=$1 FOR UPDATE"#,
        )
        .bind(session_id)
        .fetch_optional(&mut *tx)
        .await
        .map_err(|error| {
            (
                StatusCode::INTERNAL_SERVER_ERROR,
                Json(json!({ "error": error.to_string() })),
            )
        })?;
        let Some((
            version,
            status,
            mode,
            authority_confirmed,
            change_set_confirmed,
            sources,
            passport_identity,
            document_branding_request,
            stored_draft,
            existing_business_draft,
            existing_business_import,
        )) = row
        else {
            return Err((
                StatusCode::NOT_FOUND,
                Json(json!({ "error": "Passport session not found" })),
            ));
        };
        let mut blockers = Vec::new();
        if version != expected_version {
            blockers.push(format!(
                "Passport version changed (expected {expected_version}, current {version})"
            ));
        }
        if !matches!(status.as_str(), "draft" | "ready") {
            blockers.push(format!("Passport status {status} cannot be commissioned"));
        }
        if !authority_confirmed {
            blockers.push("Authorized-person confirmation is missing".to_string());
        }
        if !change_set_confirmed {
            blockers.push("Change-set review confirmation is missing".to_string());
        }
        if mode == "import" {
            let choice = existing_business_draft
                .as_ref()
                .and_then(|value| value.get("choice"))
                .and_then(Value::as_str);
            if choice != Some("create_new") {
                blockers.push(
                    "Import mode can commission only the explicitly selected create-new branch"
                        .to_string(),
                );
            }
            let import_approved = existing_business_import
                .as_ref()
                .and_then(|value| value.get("status"))
                .and_then(Value::as_str)
                == Some("approved");
            if !import_approved {
                blockers.push(
                    "Import review approval is missing or the selective import was rolled back"
                        .to_string(),
                );
            } else {
                let current_review_digest = existing_business_draft
                    .as_ref()
                    .and_then(|value| value.get("review"))
                    .and_then(|review| serde_json::to_string(review).ok())
                    .map(|canonical| format!("{:x}", Sha256::digest(canonical.as_bytes())));
                let approved_review_digest = existing_business_import
                    .as_ref()
                    .and_then(|value| value.get("reviewDigest"))
                    .and_then(Value::as_str);
                if current_review_digest.as_deref() != approved_review_digest {
                    blockers.push(
                        "Import review changed after approval; approve the selective import again"
                            .to_string(),
                    );
                }
            }
        }
        blockers.extend(
            connector_freshness_blockers_tx(&mut tx, session_id, &sources, chrono::Utc::now())
                .await?,
        );
        let posted = serde_json::to_value(&d).map_err(|error| {
            (
                StatusCode::INTERNAL_SERVER_ERROR,
                Json(json!({ "error": error.to_string() })),
            )
        })?;
        let stored = stored_draft
            .and_then(|value| serde_json::from_value::<OnboardingDraft>(value).ok())
            .map(normalize_onboarding_draft)
            .and_then(|(draft, _)| serde_json::to_value(draft).ok());
        if stored.as_ref() != Some(&posted) {
            blockers.push("Posted change set does not match the saved Passport".to_string());
        }
        if !blockers.is_empty() {
            return Err(record_commissioning_refusal(
                tx,
                session_id,
                "commissioning_preconditions_failed",
                blockers,
                StatusCode::CONFLICT,
            )
            .await);
        }
        (passport_identity, document_branding_request)
    };

    let issue_prefix = derive_issue_key_prefix(&slug);
    let company_metadata = company_metadata_from_passport(
        &passport_identity,
        &document_branding_request,
        display_name,
    );
    let company_id: Uuid = sqlx::query_scalar(
        r#"INSERT INTO companies (slug, display_name, issue_key_prefix, metadata)
           VALUES ($1, $2, $3, $4) RETURNING id"#,
    )
    .bind(&slug)
    .bind(display_name)
    .bind(&issue_prefix)
    .bind(SqlxJson(company_metadata))
    .fetch_one(&mut *tx)
    .await
    .map_err(|e| {
        (
            StatusCode::BAD_REQUEST,
            Json(json!({ "error": e.to_string() })),
        )
    })?;

    // Bind the signed tenant context as soon as the provisional company row
    // exists.  All subsequent onboarding writes, including authority
    // bootstrap, must append history for this tenant rather than rely on a
    // caller-writable GUC or a superuser bypass.
    sqlx::query("SELECT company_set_tenant_context($1)")
        .bind(company_id)
        .execute(&mut *tx)
        .await
        .map_err(|e| {
            (
                StatusCode::INTERNAL_SERVER_ERROR,
                Json(json!({ "error": format!("company tenant context failed: {e}") })),
            )
        })?;

    for r in d.policy_rules {
        let risk = super::http_governance::normalize_risk(&r.risk_level).unwrap_or("medium");
        let decision = super::http_governance::normalize_decision(&r.decision_mode)
            .unwrap_or("admin_required");
        let action = r.action_type.trim().to_ascii_lowercase();
        if action.is_empty() {
            continue;
        }
        sqlx::query(
            r#"INSERT INTO policy_rules (company_id, action_type, risk_level, amount_min, amount_max, decision_mode)
               VALUES ($1, $2, $3, $4, $5, $6)"#,
        )
        .bind(company_id)
        .bind(action)
        .bind(risk)
        .bind(r.amount_min)
        .bind(r.amount_max)
        .bind(decision)
        .execute(&mut *tx)
        .await
        .map_err(|e| {
            (
                StatusCode::INTERNAL_SERVER_ERROR,
                Json(json!({ "error": e.to_string() })),
            )
        })?;
    }

    for w in d.workflows {
        let p = match w.priority.trim().to_ascii_lowercase().as_str() {
            "high" => 3,
            "low" => 1,
            _ => 2,
        };
        let state = match w.approval.trim().to_ascii_lowercase().as_str() {
            "blocked" => "blocked",
            "admin_required" => "waiting_admin",
            _ => "open",
        };
        let display_n = next_task_display_number_tx(&mut tx, company_id)
            .await
            .map_err(|e| {
                (
                    StatusCode::INTERNAL_SERVER_ERROR,
                    Json(json!({ "error": e.to_string() })),
                )
            })?;
        sqlx::query(
            r#"INSERT INTO tasks (company_id, title, specification, workspace_attachment_paths, capability_refs, state, owner_persona, priority, display_number)
               VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9)"#,
        )
        .bind(company_id)
        .bind(w.title.trim())
        .bind(format!(
            "onboarding workflow · sla_target={} · approval={}",
            w.sla_target, w.approval
        ))
        .bind(SqlxJson(json!([])))
        .bind(SqlxJson(json!([])))
        .bind(state)
        .bind(w.owner_role.trim())
        .bind(p)
        .bind(display_n)
        .execute(&mut *tx)
        .await
        .map_err(|e| {
            (
                StatusCode::INTERNAL_SERVER_ERROR,
                Json(json!({ "error": e.to_string() })),
            )
        })?;
    }

    let governance =
        super::work_package_api::bootstrap_owner_principal_in_tx(&mut tx, company_id, true)
            .await
            .map_err(|e| {
                (
                    StatusCode::INTERNAL_SERVER_ERROR,
                    Json(json!({ "error": format!("company identity bootstrap failed: {e}") })),
                )
            })?;
    let updated = sqlx::query(
        r#"UPDATE company_passport_sessions
               SET status='commissioned', company_id=$2, commissioned_at=now(),
                   updated_at=now(), version=version+1
               WHERE id=$1 AND status IN ('draft','ready')"#,
    )
    .bind(session_id)
    .bind(company_id)
    .execute(&mut *tx)
    .await
    .map_err(|error| {
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "error": error.to_string() })),
        )
    })?;
    if updated.rows_affected() != 1 {
        return Err((
            StatusCode::CONFLICT,
            Json(json!({ "error": "Passport commissioning state changed" })),
        ));
    }
    let commissioning_receipt = super::http_company_passport::append_receipt(
        &mut tx,
        session_id,
        "onboarding_applied",
        "ok",
        json!({
            "company_id": company_id,
            "slug": slug,
            "industry_pack_id": pack_contract_id,
            "workflow_count": workflow_count,
            "policy_count": policy_count,
            "policy_normalizations": normalized_count
        }),
    )
    .await?;
    tx.commit().await.map_err(|e| {
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "error": e.to_string() })),
        )
    })?;
    let bootstrap_imported = bootstrap_company_skills(
        pool,
        company_id,
        &slug,
        display_name,
        Some(vertical_hint.as_str()),
    )
    .await
    .unwrap_or(0);
    Ok((
        StatusCode::CREATED,
        Json(json!({
            "company_id": company_id,
            "slug": slug,
            "message": "onboarding draft applied",
            "commissioning_receipt_hash": commissioning_receipt,
            "bootstrap": { "imported": bootstrap_imported, "governance": governance }
        })),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn draft_with_rules(rules: Vec<OnboardPolicyDraft>) -> OnboardingDraft {
        OnboardingDraft {
            company_name: "Example Company".into(),
            industry: "property_management".into(),
            vertical_template: "property_management".into(),
            pack_contract_id: "property_management_ops_v1".into(),
            workflows: vec![OnboardWorkflowDraft {
                title: "Internal review".into(),
                owner_role: "owner".into(),
                priority: "medium".into(),
                sla_target: "same_day".into(),
                approval: "auto".into(),
            }],
            policy_rules: rules,
            kpi_gates: vec![],
            risk_gates: vec![],
            missing_critical_items: vec![],
            confidence_by_field: Default::default(),
        }
    }

    fn rule(action: &str, decision: &str) -> OnboardPolicyDraft {
        OnboardPolicyDraft {
            action_type: action.into(),
            risk_level: "medium".into(),
            decision_mode: decision.into(),
            amount_min: None,
            amount_max: None,
            approver_role: "owner".into(),
        }
    }

    #[test]
    fn server_normalization_blocks_material_actions_and_merges_duplicates() {
        let (draft, changed) = normalize_onboarding_draft(draft_with_rules(vec![
            rule("send_message", "auto"),
            rule("send_message", "blocked"),
            rule("refund", "auto"),
            rule("update_budget", "auto"),
            rule("cut_lock", "admin_required"),
        ]));
        assert!(changed >= 5);
        assert_eq!(draft.workflows[0].approval, "admin_required");
        assert_eq!(
            draft
                .policy_rules
                .iter()
                .filter(|rule| rule.action_type == "send_message")
                .count(),
            1
        );
        assert_eq!(
            draft
                .policy_rules
                .iter()
                .find(|rule| rule.action_type == "send_message")
                .unwrap()
                .decision_mode,
            "blocked"
        );
        assert_eq!(
            draft
                .policy_rules
                .iter()
                .find(|rule| rule.action_type == "refund")
                .unwrap()
                .decision_mode,
            "admin_required"
        );
        assert!(draft
            .policy_rules
            .iter()
            .filter(|rule| matches!(rule.action_type.as_str(), "update_budget" | "cut_lock"))
            .all(|rule| rule.decision_mode == "blocked"));
    }

    #[test]
    fn unlisted_action_types_cannot_be_commissioned_as_auto() {
        let (draft, changed) = normalize_onboarding_draft(draft_with_rules(vec![
            rule("export_resident_ledger", "auto"),
            rule("delete_records", "AUTO"),
            rule("archive_notes", "blocked"),
        ]));
        assert!(changed >= 3);
        let mode = |action: &str| {
            draft
                .policy_rules
                .iter()
                .find(|rule| rule.action_type == action)
                .map(|rule| rule.decision_mode.clone())
        };
        assert_eq!(
            mode("export_resident_ledger").as_deref(),
            Some("admin_required"),
            "an action type the safety lists do not name must not install as auto"
        );
        assert_eq!(mode("delete_records").as_deref(), Some("admin_required"));
        assert_eq!(mode("archive_notes").as_deref(), Some("blocked"));
    }

    #[test]
    fn connector_freshness_fails_closed_for_required_sources() {
        let now = chrono::Utc::now();
        let stale_id = Uuid::new_v4();
        let fresh_id = Uuid::new_v4();
        let receipt_times = std::collections::HashMap::from([
            (stale_id, now - chrono::Duration::minutes(61)),
            (fresh_id, now - chrono::Duration::minutes(5)),
        ]);
        let blockers = connector_freshness_blockers_from_receipts(
            &json!([
                { "name": "Bank", "required": true, "maxAgeMinutes": 60, "evidenceId": stale_id },
                { "name": "Invoices", "required": true },
                { "name": "Maintenance", "required": true, "maxAgeMinutes": 60, "evidenceId": fresh_id },
                { "name": "Optional CRM", "required": false }
            ]),
            &receipt_times,
            now,
        );
        assert_eq!(blockers.len(), 2);
        assert!(blockers.iter().any(|item| item.contains("Bank is stale")));
        assert!(blockers
            .iter()
            .any(|item| item.contains("Invoices freshness policy is invalid")));
    }

    #[test]
    fn commissioned_company_metadata_carries_invoice_branding_and_pending_request() {
        let metadata = company_metadata_from_passport(
            &json!({
                "companyName": "Acme Services",
                "legalName": "Acme Services Inc.",
                "invoiceDisplayName": "Acme",
                "billingEmail": "billing@acme.example",
                "website": "https://acme.example"
            }),
            &json!({
                "schema": crate::company_os::workspace_catalog::DOCUMENT_BRANDING_REQUEST_SCHEMA,
                "mode": "reference_invoice",
                "status": "pending_review",
                "base_format": "gestion_velora",
                "notes": "Keep the bilingual layout.",
                "reference_evidence_names": ["invoice-template.pdf"]
            }),
            "Acme Services",
        );
        assert_eq!(
            metadata
                .pointer("/company_branding/display_name")
                .and_then(Value::as_str),
            Some("Acme")
        );
        assert_eq!(
            metadata
                .pointer("/company_branding/legal_name")
                .and_then(Value::as_str),
            Some("Acme Services Inc.")
        );
        assert_eq!(
            metadata
                .pointer("/company_branding/contact/email")
                .and_then(Value::as_str),
            Some("billing@acme.example")
        );
        assert_eq!(
            metadata
                .pointer("/document_branding_request/status")
                .and_then(Value::as_str),
            Some("pending_review")
        );
    }
}
