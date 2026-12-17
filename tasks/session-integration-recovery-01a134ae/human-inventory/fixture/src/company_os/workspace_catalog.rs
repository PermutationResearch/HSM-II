//! Workspace-level credentials and skill-bank APIs for the company console.

use aes_gcm::{
    aead::{Aead, KeyInit, Payload},
    Aes256Gcm, Nonce,
};
use axum::{
    extract::{Extension, Path, Query, State},
    http::{HeaderMap, StatusCode},
    routing::get,
    Json, Router,
};
use base64::Engine as _;
use rand::RngCore;
use serde::{Deserialize, Serialize};
use serde_json::{json, Map, Value};
use sqlx::types::Json as SqlxJson;
use std::collections::BTreeMap;
use std::path::{Path as StdPath, PathBuf};
use uuid::Uuid;

use crate::console::ConsoleState;
use crate::skill_markdown::{enumerate_skill_md_under_root, external_skill_dir_roots_from_env};

use super::no_db;
use super::{db_err, verify_company};

pub fn router() -> Router<ConsoleState> {
    Router::new()
        .route(
            "/api/company/companies/:company_id/credentials",
            get(list_credentials)
                .put(put_credential)
                .delete(delete_credential),
        )
        .route(
            "/api/company/companies/:company_id/credentials/rewrap",
            axum::routing::post(rewrap_credentials),
        )
        .route(
            "/api/company/companies/:company_id/skills/bank",
            get(get_skill_bank),
        )
        .route(
            "/api/company/companies/:company_id/skills/bank/entry",
            get(get_skill_bank_entry),
        )
        .route(
            "/api/company/companies/:company_id/skills/import-hermes",
            axum::routing::post(import_hermes_skills),
        )
        .route(
            "/api/company/companies/:company_id/skills/agentskills/export",
            get(export_agentskills_bundle),
        )
        .route(
            "/api/company/companies/:company_id/skills/agentskills/import",
            axum::routing::post(import_agentskills_bundle),
        )
        .route(
            "/api/company/companies/:company_id/skills/agentskills/import-from-fs",
            axum::routing::post(import_agentskills_from_fs),
        )
        .route(
            "/api/company/companies/:company_id/skills/proposals/promote",
            axum::routing::post(promote_skill_proposal_governed),
        )
        .route(
            "/api/company/companies/:company_id/migrations/legacy-agent-data",
            axum::routing::post(import_legacy_agent_data),
        )
        .route(
            "/api/company/companies/:company_id/skills/bootstrap/prune",
            axum::routing::post(prune_bootstrap_skills),
        )
        .route(
            "/api/company/companies/:company_id/browser/providers",
            get(get_browser_providers),
        )
        .route(
            "/api/company/companies/:company_id/profile",
            get(get_company_profile).put(put_company_profile),
        )
        .route(
            "/api/company/companies/:company_id/document-profile",
            get(get_document_profile).put(put_document_profile),
        )
        .route(
            "/api/company/companies/:company_id/workflow-packs",
            get(get_workflow_packs),
        )
        .route(
            "/api/company/companies/:company_id/operator-inbox",
            get(get_operator_inbox),
        )
        .route(
            "/api/company/companies/:company_id/connectors",
            get(list_connectors).post(upsert_connector),
        )
        .route(
            "/api/company/companies/:company_id/connectors/:connector_id",
            axum::routing::patch(patch_connector),
        )
        .route(
            "/api/company/connectors/templates",
            get(list_connector_templates),
        )
        .route(
            "/api/company/connectors/openapi/import",
            axum::routing::post(import_openapi_template),
        )
        .route(
            "/api/company/companies/:company_id/email/operator-queue",
            get(list_email_operator_queue).post(ingest_email_operator_item),
        )
        .route(
            "/api/company/email/operator-queue/:item_id/propose-reply",
            axum::routing::post(propose_email_reply),
        )
        .route(
            "/api/company/email/operator-queue/:item_id/decision",
            axum::routing::post(decide_email_reply),
        )
        .route(
            "/api/company/companies/:company_id/thread-sessions",
            get(list_thread_sessions).put(put_thread_session),
        )
        .route(
            "/api/company/companies/:company_id/thread-sessions/:session_key/join",
            axum::routing::post(post_join_thread_session),
        )
}

#[derive(Debug, Serialize, sqlx::FromRow)]
struct CredentialRow {
    id: Uuid,
    company_id: Uuid,
    provider_key: String,
    label: String,
    env_var: Option<String>,
    masked_preview: String,
    notes: Option<String>,
    status: String,
    metadata: SqlxJson<Value>,
    created_at: String,
    updated_at: String,
}

#[derive(Debug, Deserialize)]
struct PutCredentialBody {
    provider_key: String,
    #[serde(default)]
    label: Option<String>,
    #[serde(default)]
    env_var: Option<String>,
    secret_value: String,
    #[serde(default)]
    notes: Option<String>,
    #[serde(default)]
    metadata: Option<Value>,
}

#[derive(Debug, Deserialize)]
struct DeleteCredentialBody {
    provider_key: String,
}

#[derive(Debug, Serialize, sqlx::FromRow)]
struct CompanyConnectorRow {
    id: Uuid,
    company_id: Uuid,
    connector_key: String,
    label: String,
    provider_key: String,
    base_url: Option<String>,
    auth_mode: String,
    credential_provider_key: Option<String>,
    policy: SqlxJson<Value>,
    status: String,
    last_success_at: Option<chrono::DateTime<chrono::Utc>>,
    last_failure_at: Option<chrono::DateTime<chrono::Utc>>,
    last_error: Option<String>,
    metadata: SqlxJson<Value>,
    created_at: String,
    updated_at: String,
}

#[derive(Debug, Deserialize)]
struct UpsertConnectorBody {
    connector_key: String,
    #[serde(default)]
    label: Option<String>,
    provider_key: String,
    #[serde(default)]
    base_url: Option<String>,
    #[serde(default)]
    auth_mode: Option<String>,
    #[serde(default)]
    credential_provider_key: Option<String>,
    #[serde(default)]
    policy: Option<Value>,
    #[serde(default)]
    metadata: Option<Value>,
}

#[derive(Debug, Deserialize)]
struct PatchConnectorBody {
    #[serde(default)]
    status: Option<String>,
    #[serde(default)]
    last_error: Option<String>,
    #[serde(default)]
    policy: Option<Value>,
    #[serde(default)]
    metadata: Option<Value>,
}

#[derive(Debug, Deserialize)]
struct OpenApiImportBody {
    provider_key: String,
    connector_key: String,
    spec_url: String,
    #[serde(default)]
    max_operations: Option<usize>,
}

#[derive(Debug, Serialize, sqlx::FromRow)]
struct EmailOperatorQueueRow {
    id: Uuid,
    company_id: Uuid,
    connector_key: Option<String>,
    mailbox: String,
    thread_id: Option<String>,
    message_id: Option<String>,
    from_address: String,
    subject: String,
    body_text: String,
    suggested_reply: Option<String>,
    suggested_by_agent: Option<String>,
    status: String,
    owner_decision: Option<String>,
    decided_by: Option<String>,
    decided_at: Option<chrono::DateTime<chrono::Utc>>,
    sent_at: Option<chrono::DateTime<chrono::Utc>>,
    metadata: SqlxJson<Value>,
    created_at: String,
    updated_at: String,
}

#[derive(Debug, Deserialize)]
struct IngestEmailOperatorBody {
    mailbox: String,
    from_address: String,
    subject: String,
    body_text: String,
    #[serde(default)]
    connector_key: Option<String>,
    #[serde(default)]
    thread_id: Option<String>,
    #[serde(default)]
    message_id: Option<String>,
    #[serde(default)]
    metadata: Option<Value>,
}

#[derive(Debug, Deserialize)]
struct ProposeEmailReplyBody {
    suggested_reply: String,
    #[serde(default, rename = "agent_name")]
    _agent_name: Option<String>,
}

#[derive(Debug, Deserialize)]
struct DecideEmailReplyBody {
    decision: String,
    #[serde(rename = "actor")]
    _actor: String,
    #[serde(default)]
    reason: Option<String>,
    #[serde(default)]
    webauthn_ceremony_id: Option<Uuid>,
    #[serde(default)]
    webauthn_response: Option<webauthn_rs::prelude::PublicKeyCredential>,
}

#[derive(Debug, Deserialize, Default)]
struct EmailOperatorQueueQuery {
    #[serde(default)]
    status: Option<String>,
}

#[derive(Debug, Deserialize, Default)]
struct ImportHermesSkillsBody {
    #[serde(default)]
    include_optional: Option<bool>,
    #[serde(default)]
    dry_run: Option<bool>,
}

#[derive(Debug, Deserialize, Default)]
struct PruneBootstrapSkillsBody {
    #[serde(default)]
    pack: Option<String>,
    #[serde(default)]
    dry_run: Option<bool>,
    #[serde(default)]
    mode: Option<String>, // prune|disable
}

#[derive(Debug, Serialize, Deserialize, Default, Clone)]
struct AgentSkillsProvenance {
    #[serde(default)]
    source: Option<String>,
    #[serde(default)]
    pack: Option<String>,
}

#[derive(Debug, Serialize, Deserialize, Default, Clone)]
struct AgentSkillsRecord {
    slug: String,
    name: String,
    #[serde(default)]
    description: Option<String>,
    body: String,
    #[serde(default)]
    provenance: Option<AgentSkillsProvenance>,
}

#[derive(Debug, Serialize, Deserialize, Default)]
struct ImportAgentSkillsBody {
    #[serde(default)]
    dry_run: Option<bool>,
    #[serde(default)]
    overwrite: Option<bool>,
    #[serde(default)]
    skills: Vec<AgentSkillsRecord>,
}

#[derive(Debug, Deserialize, Default)]
struct ImportAgentSkillsFromFsBody {
    #[serde(default)]
    roots: Option<Vec<String>>,
    #[serde(default)]
    include_env_roots: Option<bool>,
    #[serde(default)]
    dry_run: Option<bool>,
    #[serde(default)]
    overwrite: Option<bool>,
    #[serde(default)]
    source_tag: Option<String>,
    #[serde(default)]
    pack: Option<String>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(default, rename_all = "kebab-case")]
struct AgentSkillFrontmatter {
    name: Option<String>,
    #[serde(alias = "title")]
    title: Option<String>,
    description: Option<String>,
    #[serde(alias = "summary")]
    summary: Option<String>,
    license: Option<String>,
    compatibility: Option<String>,
    metadata: Option<BTreeMap<String, String>>,
    allowed_tools: Option<String>,
}

#[derive(Debug, Serialize, Deserialize, Default, Clone)]
struct LegacyMemoryImportRecord {
    title: String,
    body: String,
    #[serde(default)]
    tags: Option<Vec<String>>,
    #[serde(default)]
    kind: Option<String>,
    #[serde(default)]
    scope: Option<String>,
    #[serde(default)]
    source: Option<String>,
}

#[derive(Debug, Serialize, Deserialize, Default)]
struct LegacyAgentDataImportBody {
    source: String,
    #[serde(default)]
    dry_run: Option<bool>,
    #[serde(default)]
    overwrite_skills: Option<bool>,
    #[serde(default)]
    skills: Vec<AgentSkillsRecord>,
    #[serde(default)]
    memories: Vec<LegacyMemoryImportRecord>,
    #[serde(default)]
    command_allowlist: Vec<String>,
}

#[derive(Debug, Serialize, sqlx::FromRow)]
struct CompanyProfileRow {
    company_id: Uuid,
    industry: String,
    business_model: String,
    channel_mix: SqlxJson<Value>,
    compliance_level: String,
    size_tier: String,
    inferred: bool,
    profile_source: String,
    metadata: SqlxJson<Value>,
    created_at: String,
    updated_at: String,
}

#[derive(Debug, Deserialize, Default)]
struct PutCompanyProfileBody {
    #[serde(default)]
    industry: Option<String>,
    #[serde(default)]
    business_model: Option<String>,
    #[serde(default)]
    channel_mix: Option<Value>,
    #[serde(default)]
    compliance_level: Option<String>,
    #[serde(default)]
    size_tier: Option<String>,
    #[serde(default)]
    inferred: Option<bool>,
    #[serde(default)]
    profile_source: Option<String>,
    #[serde(default)]
    metadata: Option<Value>,
    #[serde(default)]
    infer_defaults: Option<bool>,
}

pub(crate) const DOCUMENT_BRAND_PROFILE_SCHEMA: &str = "company_os.document_brand_profile.v1";
pub(crate) const DOCUMENT_PROFILE_RESPONSE_SCHEMA: &str = "company_os.document_profile_response.v1";
pub(crate) const DOCUMENT_BRAND_PROFILE_METADATA_KEY: &str = "document_brand_profile";
pub(crate) const COMPANY_BRANDING_METADATA_KEY: &str = "company_branding";
pub(crate) const DOCUMENT_BRANDING_REQUEST_METADATA_KEY: &str = "document_branding_request";
pub(crate) const DOCUMENT_BRANDING_REQUEST_SCHEMA: &str = "company_os.document_branding_request.v1";
const MAX_DOCUMENT_BRAND_PROFILE_BYTES: usize = 32 * 1024;
const DEFAULT_DOCUMENT_BRAND_PROFILE_JSON: &str =
    include_str!("../../config/company-os-document-brand-profile.v1.json");

fn validate_document_profile_tree(value: &Value, path: &str, depth: usize) -> Result<(), String> {
    if depth > 10 {
        return Err(format!("{path} exceeds the maximum nesting depth"));
    }
    match value {
        Value::Array(items) => {
            if items.len() > 128 {
                return Err(format!("{path} contains too many items"));
            }
            for (index, item) in items.iter().enumerate() {
                validate_document_profile_tree(item, &format!("{path}[{index}]"), depth + 1)?;
            }
        }
        Value::Object(object) => {
            if object.len() > 128 {
                return Err(format!("{path} contains too many fields"));
            }
            for (key, nested) in object {
                if key.len() > 128 {
                    return Err(format!("{path} has a field name that is too long"));
                }
                let normalized = key.to_ascii_lowercase().replace(['-', '_'], "");
                if normalized.contains("password")
                    || normalized.contains("secret")
                    || normalized.contains("token")
                    || normalized.contains("apikey")
                    || normalized.contains("credential")
                {
                    return Err(format!("{path}.{key} is not allowed in a document profile"));
                }
                validate_document_profile_tree(nested, &format!("{path}.{key}"), depth + 1)?;
            }
        }
        Value::String(text) if text.len() > 4096 => {
            return Err(format!("{path} contains a string that is too long"));
        }
        _ => {}
    }
    Ok(())
}

pub(crate) fn validate_document_brand_profile(value: &Value) -> Result<(), String> {
    let Some(object) = value.as_object() else {
        return Err("document_profile must be a JSON object".to_string());
    };
    let schema = object.get("schema").and_then(Value::as_str).unwrap_or("");
    if schema != DOCUMENT_BRAND_PROFILE_SCHEMA {
        return Err(format!(
            "document_profile.schema must be {DOCUMENT_BRAND_PROFILE_SCHEMA}"
        ));
    }
    let status = object
        .get("status")
        .and_then(Value::as_str)
        .unwrap_or("active");
    if !matches!(status, "active" | "draft") {
        return Err("document_profile.status must be active or draft".to_string());
    }
    for key in ["brand", "invoice_format"] {
        if !object.get(key).is_some_and(Value::is_object) {
            return Err(format!("document_profile.{key} must be a JSON object"));
        }
    }
    validate_document_profile_tree(value, "document_profile", 0)?;
    let serialized = serde_json::to_vec(value)
        .map_err(|error| format!("document_profile could not be serialized: {error}"))?;
    if serialized.len() > MAX_DOCUMENT_BRAND_PROFILE_BYTES {
        return Err(format!(
            "document_profile is too large ({} bytes; maximum is {MAX_DOCUMENT_BRAND_PROFILE_BYTES})",
            serialized.len()
        ));
    }
    Ok(())
}

fn profile_with_resolution_source(mut profile: Value, kind: &str) -> Value {
    if let Some(object) = profile.as_object_mut() {
        let mut source = match object.remove("source") {
            Some(Value::Object(source)) => source,
            _ => serde_json::Map::new(),
        };
        source.insert("kind".to_string(), Value::String(kind.to_string()));
        object.insert("source".to_string(), Value::Object(source));
    }
    profile
}

fn company_brand_object(metadata: Option<&Value>) -> Option<&Map<String, Value>> {
    let object = metadata?.as_object()?;
    [COMPANY_BRANDING_METADATA_KEY, "branding", "brand"]
        .iter()
        .find_map(|key| object.get(*key).and_then(Value::as_object))
}

fn non_empty_brand_string(object: Option<&Map<String, Value>>, keys: &[&str]) -> Option<String> {
    keys.iter().find_map(|key| {
        object
            .and_then(|value| value.get(*key))
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .map(ToOwned::to_owned)
    })
}

fn generic_document_colors() -> Value {
    json!({
        "warm_ivory": "#F7F3EA",
        "ink": "#1F1E1B",
        "velora_olive": "#596B5C",
        "warm_grey": "#858078",
        "white": "#FFFFFF",
        "alert_red": "#8A3D35",
        "alert_tint": "#F4E3DE",
        "review_amber": "#8A6426",
        "review_tint": "#F3E7CC"
    })
}

fn adapt_default_document_brand_profile(
    mut profile: Value,
    company_display_name: Option<&str>,
    company_metadata: Option<&Value>,
) -> Value {
    let supplied_brand = company_brand_object(company_metadata);
    let display_name =
        non_empty_brand_string(supplied_brand, &["display_name", "displayName", "name"])
            .or_else(|| {
                company_display_name
                    .map(str::trim)
                    .filter(|value| !value.is_empty())
                    .map(ToOwned::to_owned)
            })
            .unwrap_or_else(|| "Company".to_string());
    let legal_name = non_empty_brand_string(supplied_brand, &["legal_name", "legalName"]);
    let wordmark = non_empty_brand_string(supplied_brand, &["wordmark"])
        .unwrap_or_else(|| display_name.to_ascii_uppercase());
    let invoice_legal_name = legal_name.clone();
    let supplied_logo = supplied_brand
        .and_then(|brand| brand.get("logo"))
        .filter(|value| value.is_object())
        .cloned();
    let supplied_contact = supplied_brand
        .and_then(|brand| brand.get("contact"))
        .filter(|value| value.is_object())
        .cloned();
    let supplied_colors = supplied_brand
        .and_then(|brand| brand.get("colors"))
        .filter(|value| value.is_object())
        .cloned();
    let supplied_typography = supplied_brand
        .and_then(|brand| brand.get("typography"))
        .filter(|value| value.is_object())
        .cloned();

    if let Some(object) = profile.as_object_mut() {
        if let Some(brand) = object.get_mut("brand").and_then(Value::as_object_mut) {
            brand.insert(
                "display_name".to_string(),
                Value::String(display_name.clone()),
            );
            brand.insert("wordmark".to_string(), Value::String(wordmark.clone()));
            if let Some(legal_name) = legal_name {
                brand.insert("legal_name".to_string(), Value::String(legal_name));
                brand.remove("legal_name_status");
            } else {
                brand.insert(
                    "legal_name".to_string(),
                    Value::String(display_name.clone()),
                );
                brand.insert(
                    "legal_name_status".to_string(),
                    Value::String("needs_confirmation".to_string()),
                );
            }
            for key in ["tagline_fr", "tagline_en"] {
                if let Some(value) = supplied_brand.and_then(|brand| brand.get(key)) {
                    if value.as_str().is_some_and(|text| !text.trim().is_empty()) {
                        brand.insert(key.to_string(), value.clone());
                    } else {
                        brand.remove(key);
                    }
                } else {
                    brand.remove(key);
                }
            }
            if let Some(logo) = supplied_logo {
                brand.insert("logo".to_string(), logo);
            } else {
                brand.insert(
                    "logo".to_string(),
                    json!({ "alt": display_name, "status": "not_provided" }),
                );
            }
            if let Some(contact) = supplied_contact.clone() {
                brand.insert("contact".to_string(), contact);
            } else {
                brand.remove("contact");
            }
            brand.insert(
                "colors".to_string(),
                supplied_colors.unwrap_or_else(generic_document_colors),
            );
            if let Some(typography) = supplied_typography {
                brand.insert("typography".to_string(), typography);
            } else {
                brand.remove("typography");
            }
        }

        if let Some(source) = object.get_mut("source").and_then(Value::as_object_mut) {
            source.insert(
                "base_profile_id".to_string(),
                Value::String("gestion-velora".to_string()),
            );
            source.insert("adapted_to_company_branding".to_string(), Value::Bool(true));
        }
        if let Some(invoice_format) = object
            .get_mut("invoice_format")
            .and_then(Value::as_object_mut)
        {
            if let Some(header) = invoice_format
                .get_mut("header")
                .and_then(Value::as_object_mut)
            {
                header.insert(
                    "brand_wordmark".to_string(),
                    Value::String(wordmark.clone()),
                );
            }
            if let Some(payment) = invoice_format
                .get_mut("payment")
                .and_then(Value::as_object_mut)
            {
                if let Some(legal_name) = invoice_legal_name.as_deref() {
                    payment.insert(
                        "payee_text_fr".to_string(),
                        Value::String(format!("Chèques à l'ordre de {legal_name}.")),
                    );
                    payment.insert(
                        "payee_text_en".to_string(),
                        Value::String(format!("Cheques payable to {legal_name}.")),
                    );
                } else {
                    payment.remove("payee_text_fr");
                    payment.remove("payee_text_en");
                }
            }
            if let Some(footer) = invoice_format
                .get_mut("footer")
                .and_then(Value::as_object_mut)
            {
                let contact = supplied_contact.as_ref().and_then(Value::as_object);
                for (profile_key, contact_key) in [("website", "website"), ("email", "email")] {
                    if let Some(value) = contact
                        .and_then(|object| object.get(contact_key))
                        .and_then(Value::as_str)
                        .map(str::trim)
                        .filter(|value| !value.is_empty())
                    {
                        footer.insert(
                            profile_key.to_string(),
                            Value::String(value.to_ascii_uppercase()),
                        );
                    } else {
                        footer.remove(profile_key);
                    }
                }
            }
        }
        let document_setup = company_metadata
            .and_then(Value::as_object)
            .and_then(|metadata| metadata.get(DOCUMENT_BRANDING_REQUEST_METADATA_KEY))
            .filter(|value| value.is_object())
            .cloned()
            .unwrap_or_else(|| {
                json!({
                    "schema": DOCUMENT_BRANDING_REQUEST_SCHEMA,
                    "mode": "baseline_adapted",
                    "status": "ready",
                    "base_format": "gestion_velora"
                })
            });
        object.insert("document_setup".to_string(), document_setup);
    }
    profile
}

pub(crate) fn default_document_brand_profile() -> Value {
    match serde_json::from_str::<Value>(DEFAULT_DOCUMENT_BRAND_PROFILE_JSON) {
        Ok(profile) if validate_document_brand_profile(&profile).is_ok() => profile,
        Ok(profile) => {
            tracing::error!(
                target: "hsm.document_profile",
                "built-in document profile failed validation; using minimal fallback"
            );
            let _ = profile;
            json!({
                "schema": DOCUMENT_BRAND_PROFILE_SCHEMA,
                "profile_id": "gestion-velora",
                "status": "active",
                "source": {"kind": "platform_default"},
                "brand": {"display_name": "Gestion Velora"},
                "invoice_format": {"languages": ["fr-CA", "en-CA"], "currency": "CAD"}
            })
        }
        Err(error) => {
            tracing::error!(
                target: "hsm.document_profile",
                %error,
                "built-in document profile JSON could not be parsed; using minimal fallback"
            );
            json!({
                "schema": DOCUMENT_BRAND_PROFILE_SCHEMA,
                "profile_id": "gestion-velora",
                "status": "active",
                "source": {"kind": "platform_default"},
                "brand": {"display_name": "Gestion Velora"},
                "invoice_format": {"languages": ["fr-CA", "en-CA"], "currency": "CAD"}
            })
        }
    }
}

pub(crate) fn resolve_document_brand_profile_for_company(
    metadata: Option<&Value>,
    company_display_name: Option<&str>,
    company_metadata: Option<&Value>,
) -> (Value, &'static str) {
    let stored = metadata
        .and_then(Value::as_object)
        .and_then(|object| object.get(DOCUMENT_BRAND_PROFILE_METADATA_KEY))
        .filter(|candidate| validate_document_brand_profile(candidate).is_ok())
        .cloned();
    match stored {
        Some(profile) => (
            profile_with_resolution_source(profile, "company_override"),
            "company_override",
        ),
        None if company_display_name.is_some_and(|value| !value.trim().is_empty())
            || company_brand_object(company_metadata).is_some() =>
        {
            (
                profile_with_resolution_source(
                    adapt_default_document_brand_profile(
                        default_document_brand_profile(),
                        company_display_name,
                        company_metadata,
                    ),
                    "company_default_adapted",
                ),
                "company_default_adapted",
            )
        }
        None => (default_document_brand_profile(), "platform_default"),
    }
}

#[cfg(test)]
fn resolve_document_brand_profile(metadata: Option<&Value>) -> (Value, &'static str) {
    resolve_document_brand_profile_for_company(metadata, None, None)
}

#[cfg(test)]
mod document_profile_tests {
    use super::*;

    #[test]
    fn built_in_gestion_velora_profile_is_versioned_and_invoice_ready() {
        let profile = default_document_brand_profile();
        assert_eq!(
            profile.get("schema").and_then(Value::as_str),
            Some(DOCUMENT_BRAND_PROFILE_SCHEMA)
        );
        assert_eq!(
            profile
                .pointer("/brand/display_name")
                .and_then(Value::as_str),
            Some("Gestion Velora")
        );
        assert_eq!(
            profile
                .pointer("/invoice_format/labor/after_hours_rate")
                .and_then(Value::as_i64),
            Some(60)
        );
        assert_eq!(
            profile
                .pointer("/invoice_format/labor/minimum_hours")
                .and_then(Value::as_i64),
            Some(3)
        );
        assert!(validate_document_brand_profile(&profile).is_ok());
    }

    #[test]
    fn valid_company_override_wins_and_invalid_metadata_falls_back() {
        let override_profile = json!({
            "schema": DOCUMENT_BRAND_PROFILE_SCHEMA,
            "profile_id": "custom",
            "status": "active",
            "brand": {"display_name": "Custom Company"},
            "invoice_format": {"currency": "USD"}
        });
        let metadata = json!({
            DOCUMENT_BRAND_PROFILE_METADATA_KEY: override_profile,
            "unrelated": {"must_be_preserved": true}
        });
        let (resolved, source) = resolve_document_brand_profile(Some(&metadata));
        assert_eq!(source, "company_override");
        assert_eq!(
            resolved
                .pointer("/brand/display_name")
                .and_then(Value::as_str),
            Some("Custom Company")
        );
        assert_eq!(
            resolved.pointer("/source/kind").and_then(Value::as_str),
            Some("company_override")
        );

        let invalid = json!({
            DOCUMENT_BRAND_PROFILE_METADATA_KEY: {
                "schema": "wrong",
                "brand": {},
                "invoice_format": {}
            }
        });
        let (fallback, fallback_source) = resolve_document_brand_profile(Some(&invalid));
        assert_eq!(fallback_source, "platform_default");
        assert_eq!(
            fallback.pointer("/source/kind").and_then(Value::as_str),
            Some("platform_default")
        );
    }

    #[test]
    fn company_default_adapts_branding_without_leaking_gestion_velora_identity() {
        let company_metadata = json!({
            COMPANY_BRANDING_METADATA_KEY: {
                "display_name": "Acme Property Services"
            }
        });
        let (profile, source) = resolve_document_brand_profile_for_company(
            Some(&json!({})),
            Some("Acme Property Services"),
            Some(&company_metadata),
        );
        assert_eq!(source, "company_default_adapted");
        assert_eq!(
            profile
                .pointer("/brand/display_name")
                .and_then(Value::as_str),
            Some("Acme Property Services")
        );
        assert_eq!(
            profile.pointer("/brand/wordmark").and_then(Value::as_str),
            Some("ACME PROPERTY SERVICES")
        );
        assert!(profile.pointer("/brand/tagline_fr").is_none());
        assert!(profile.pointer("/brand/contact/email").is_none());
        assert!(profile.pointer("/brand/logo/asset_ref").is_none());
        assert_eq!(
            profile
                .pointer("/invoice_format/labor/after_hours_rate")
                .and_then(Value::as_i64),
            Some(60)
        );
        assert!(validate_document_brand_profile(&profile).is_ok());
    }

    #[test]
    fn company_branding_and_pending_request_are_carried_into_default_profile() {
        let company_metadata = json!({
            COMPANY_BRANDING_METADATA_KEY: {
                "display_name": "Acme",
                "legal_name": "Acme Services Inc.",
                "colors": {"primary": "#123456"},
                "contact": {"email": "billing@acme.example"}
            },
            DOCUMENT_BRANDING_REQUEST_METADATA_KEY: {
                "schema": DOCUMENT_BRANDING_REQUEST_SCHEMA,
                "mode": "reference_invoice",
                "status": "pending_review",
                "reference_evidence_names": ["invoice-template.pdf"]
            }
        });
        let (profile, source) =
            resolve_document_brand_profile_for_company(None, Some("Acme"), Some(&company_metadata));
        assert_eq!(source, "company_default_adapted");
        assert_eq!(
            profile.pointer("/brand/legal_name").and_then(Value::as_str),
            Some("Acme Services Inc.")
        );
        assert_eq!(
            profile
                .pointer("/brand/colors/primary")
                .and_then(Value::as_str),
            Some("#123456")
        );
        assert_eq!(
            profile
                .pointer("/document_setup/status")
                .and_then(Value::as_str),
            Some("pending_review")
        );
    }

    #[test]
    fn document_profile_validation_rejects_secrets_and_unversioned_payloads() {
        let secret = json!({
            "schema": DOCUMENT_BRAND_PROFILE_SCHEMA,
            "brand": {"display_name": "Custom", "api_token": "do-not-store"},
            "invoice_format": {}
        });
        assert!(validate_document_brand_profile(&secret)
            .expect_err("secret-bearing profile must be rejected")
            .contains("not allowed"));
        let unversioned = json!({"brand": {}, "invoice_format": {}});
        assert!(validate_document_brand_profile(&unversioned).is_err());
    }
}

#[derive(Debug, Deserialize, Default)]
struct ConnectorTemplateQuery {
    #[serde(default)]
    category: Option<String>,
    #[serde(default)]
    company_id: Option<Uuid>,
}

#[derive(Debug, sqlx::FromRow, Serialize)]
struct OperatorInboxTaskRow {
    id: Uuid,
    title: String,
    state: String,
    priority: i32,
    requires_human: bool,
    status_reason: Option<String>,
    created_at: String,
}

#[derive(Debug, sqlx::FromRow, Serialize)]
struct OperatorInboxFailureRow {
    id: Uuid,
    failure_class: String,
    confidence: f32,
    created_at: String,
}

#[derive(Debug, sqlx::FromRow, Serialize)]
struct OperatorInboxResilienceAlertRow {
    id: Uuid,
    proposal_id: Uuid,
    action: String,
    severity: String,
    title: String,
    body: String,
    created_at: String,
    visible_until: String,
}

fn mask_secret(secret: &str) -> String {
    let _ = secret;
    "configured".to_string()
}

fn decode_credential_key(raw: &str) -> Option<[u8; 32]> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }
    let candidate = if let Some(rest) = trimmed.strip_prefix("base64:") {
        base64::engine::general_purpose::STANDARD
            .decode(rest.trim())
            .ok()?
    } else if let Ok(v) = base64::engine::general_purpose::STANDARD.decode(trimmed) {
        v
    } else {
        trimmed.as_bytes().to_vec()
    };
    if candidate.len() != 32 {
        return None;
    }
    let mut out = [0u8; 32];
    out.copy_from_slice(&candidate);
    Some(out)
}

fn current_credential_key_id() -> String {
    std::env::var("HSM_COMPANY_CREDENTIALS_KEY_ID")
        .ok()
        .map(|value| value.trim().to_string())
        .filter(|value| !value.is_empty())
        .unwrap_or_else(|| "default".to_string())
}

fn credential_key_bytes_for(key_id: &str) -> Option<[u8; 32]> {
    let current = current_credential_key_id();
    let raw = if key_id == current {
        std::env::var("HSM_COMPANY_CREDENTIALS_KEY").ok()?
    } else {
        let suffix: String = key_id
            .chars()
            .map(|ch| {
                if ch.is_ascii_alphanumeric() {
                    ch.to_ascii_uppercase()
                } else {
                    '_'
                }
            })
            .collect();
        std::env::var(format!("HSM_COMPANY_CREDENTIALS_KEY_{suffix}")).ok()?
    };
    decode_credential_key(&raw)
}

#[cfg(test)]
pub(crate) async fn credential_env_lock() -> tokio::sync::MutexGuard<'static, ()> {
    static LOCK: std::sync::OnceLock<tokio::sync::Mutex<()>> = std::sync::OnceLock::new();
    LOCK.get_or_init(|| tokio::sync::Mutex::new(()))
        .lock()
        .await
}

pub(crate) fn encrypt_credential_secret_for(context: &str, secret: &str) -> Result<String, String> {
    let key_id = current_credential_key_id();
    let Some(key) = credential_key_bytes_for(&key_id) else {
        return Err(
            "credential encryption is required but HSM_COMPANY_CREDENTIALS_KEY is missing/invalid"
                .to_string(),
        );
    };
    let cipher = Aes256Gcm::new_from_slice(&key).map_err(|e| format!("cipher init failed: {e}"))?;
    let mut nonce = [0u8; 12];
    rand::thread_rng().fill_bytes(&mut nonce);
    let ct = cipher
        .encrypt(
            Nonce::from_slice(&nonce),
            Payload {
                msg: secret.as_bytes(),
                aad: context.as_bytes(),
            },
        )
        .map_err(|_| "credential encryption failed".to_string())?;
    let nonce_b64 = base64::engine::general_purpose::STANDARD.encode(nonce);
    let ct_b64 = base64::engine::general_purpose::STANDARD.encode(ct);
    Ok(format!("enc:v2:{key_id}:{nonce_b64}:{ct_b64}"))
}

pub(crate) fn decrypt_company_secret_stored_for(
    context: &str,
    stored: &str,
) -> Result<String, String> {
    let t = stored.trim();
    if t.starts_with("enc:v2:") {
        let mut parts = t.splitn(5, ':');
        let _enc = parts.next();
        let _ver = parts.next();
        let key_id = parts.next().unwrap_or("");
        let nonce_b64 = parts.next().unwrap_or("");
        let ct_b64 = parts.next().unwrap_or("");
        if key_id.is_empty() {
            return Err("credential ciphertext key id missing".to_string());
        }
        let Some(key) = credential_key_bytes_for(key_id) else {
            return Err(format!("credential key id is unavailable: {key_id}"));
        };
        return decrypt_credential_payload(&key, nonce_b64, ct_b64, Some(context));
    }
    if !t.starts_with("enc:v1:") {
        return Err("plaintext credential storage is not accepted".to_string());
    }
    let current_id = current_credential_key_id();
    let Some(key) = credential_key_bytes_for(&current_id) else {
        return Err(
            "cannot decrypt credential: HSM_COMPANY_CREDENTIALS_KEY is missing/invalid".to_string(),
        );
    };
    let mut parts = t.splitn(4, ':');
    let _enc = parts.next();
    let ver = parts.next().unwrap_or("");
    let nonce_b64 = parts.next().unwrap_or("");
    let ct_b64 = parts.next().unwrap_or("");
    if ver != "v1" {
        return Err("unsupported credential ciphertext version".to_string());
    }
    decrypt_credential_payload(&key, nonce_b64, ct_b64, None)
}

fn decrypt_credential_payload(
    key: &[u8; 32],
    nonce_b64: &str,
    ct_b64: &str,
    context: Option<&str>,
) -> Result<String, String> {
    let nonce_bytes = base64::engine::general_purpose::STANDARD
        .decode(nonce_b64)
        .map_err(|_| "credential nonce decode failed".to_string())?;
    let ct = base64::engine::general_purpose::STANDARD
        .decode(ct_b64)
        .map_err(|_| "credential ciphertext decode failed".to_string())?;
    if nonce_bytes.len() != 12 {
        return Err("credential nonce length invalid".to_string());
    }
    let cipher = Aes256Gcm::new_from_slice(key).map_err(|e| format!("cipher init failed: {e}"))?;
    let pt = cipher
        .decrypt(
            Nonce::from_slice(&nonce_bytes),
            Payload {
                msg: ct.as_slice(),
                aad: context.unwrap_or("").as_bytes(),
            },
        )
        .map_err(|_| "credential decryption failed".to_string())?;
    String::from_utf8(pt).map_err(|_| "credential decrypted to non-utf8".to_string())
}

fn legacy_secret_for_rewrap(context: &str, stored: &str) -> Result<String, String> {
    let trimmed = stored.trim();
    if trimmed.starts_with("enc:") {
        decrypt_company_secret_stored_for(context, trimmed)
    } else {
        Ok(trimmed.to_string())
    }
}

fn decode_secret_for_rewrap(context: &str, stored: &str) -> Result<(String, bool), String> {
    let trimmed = stored.trim();
    if trimmed.starts_with("enc:v2:") {
        let key_id = trimmed.split(':').nth(2).unwrap_or("");
        let plaintext = decrypt_company_secret_stored_for(context, trimmed)?;
        return Ok((plaintext, key_id != current_credential_key_id()));
    }
    Ok((legacy_secret_for_rewrap(context, trimmed)?, true))
}

pub(crate) fn company_credential_context(company_id: Uuid, provider_key: &str) -> String {
    format!(
        "company:{company_id}:credential:{}",
        provider_key.trim().to_ascii_lowercase()
    )
}

pub(crate) fn connector_secret_context(
    company_id: Uuid,
    provider: &str,
    account_ref: &str,
    field: &str,
) -> String {
    format!(
        "company:{company_id}:connector:{}:{}:{field}",
        provider.trim().to_ascii_lowercase(),
        account_ref.trim()
    )
}

pub(crate) fn tool_operand_context(company_id: Uuid, execution_id: Uuid) -> String {
    format!("company:{company_id}:tool_execution:{execution_id}:operands")
}

async fn list_credentials(
    State(st): State<ConsoleState>,
    Path(company_id): Path<Uuid>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let Some(ref pool) = st.company_db else {
        return Err(no_db());
    };
    verify_company(pool, company_id).await?;
    let rows = sqlx::query_as::<_, CredentialRow>(
        r#"SELECT id, company_id, provider_key, label, env_var, masked_preview, notes, status,
                  metadata, created_at::text, updated_at::text
           FROM company_credentials
           WHERE company_id = $1
           ORDER BY lower(provider_key)"#,
    )
    .bind(company_id)
    .fetch_all(pool)
    .await
    .map_err(|e| db_err("list_credentials", &e))?;
    let credentials = rows
        .into_iter()
        .filter_map(|row| serde_json::to_value(row).ok())
        .map(|value| super::work_package_governance::redact_value(&value))
        .collect::<Vec<_>>();
    Ok(Json(json!({ "credentials": credentials })))
}

async fn put_credential(
    State(st): State<ConsoleState>,
    Path(company_id): Path<Uuid>,
    headers: HeaderMap,
    Json(body): Json<PutCredentialBody>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let Some(ref pool) = st.company_db else {
        return Err(no_db());
    };
    verify_company(pool, company_id).await?;
    let provider_key = body.provider_key.trim().to_ascii_lowercase();
    if provider_key.is_empty() {
        return Err((
            StatusCode::BAD_REQUEST,
            Json(json!({ "error": "provider_key required" })),
        ));
    }
    let secret_value = body.secret_value.trim();
    if secret_value.is_empty() {
        return Err((
            StatusCode::BAD_REQUEST,
            Json(json!({ "error": "secret_value required" })),
        ));
    }
    let safe_notes = body
        .notes
        .as_deref()
        .map(super::work_package_governance::redact_secret_text);
    let safe_metadata =
        super::work_package_governance::redact_value(&body.metadata.unwrap_or_else(|| json!({})));
    let safe_label = super::work_package_governance::redact_secret_text(
        body.label.as_deref().unwrap_or(&provider_key),
    );
    let mut tx = pool
        .begin()
        .await
        .map_err(|e| db_err("put_credential.begin", &e))?;
    // Handler-owned admission (hsm-self-resolving-principal-admission-zwzy):
    // canonical lock first, then the family's in-tx revalidation.
    super::http_api::lock_mutation_authority_tx(
        &mut tx,
        company_id,
        super::work_package_governance::SCOPE_CONNECTORS,
    )
    .await?;
    let (actor, governance) = super::tool_catalog::require_governed_principal_tx(
        &mut tx,
        company_id,
        &headers,
        super::work_package_governance::SCOPE_CONNECTORS,
    )
    .await?;
    let credential_context = company_credential_context(company_id, &provider_key);
    let encrypted_secret = encrypt_credential_secret_for(&credential_context, secret_value)
        .map_err(|e| (StatusCode::FAILED_DEPENDENCY, Json(json!({ "error": e }))))?;
    if !encrypted_secret.starts_with("enc:v2:") {
        return Err((
            StatusCode::FAILED_DEPENDENCY,
            Json(json!({"error":"credential encryption did not produce an enc:v2 envelope"})),
        ));
    }
    let row = sqlx::query_as::<_, CredentialRow>(
        r#"INSERT INTO company_credentials (
               company_id, provider_key, label, env_var, secret_value, masked_preview, notes, status, metadata
           ) VALUES (
               $1, $2, $3, $4, $5, $6, $7, 'connected', $8::jsonb
           )
           ON CONFLICT (company_id, provider_key) DO UPDATE
              SET label = EXCLUDED.label,
                  env_var = EXCLUDED.env_var,
                  secret_value = EXCLUDED.secret_value,
                  masked_preview = EXCLUDED.masked_preview,
                  notes = EXCLUDED.notes,
                  status = 'connected',
                  metadata = EXCLUDED.metadata,
                  updated_at = now()
           RETURNING id, company_id, provider_key, label, env_var, masked_preview, notes, status,
                     metadata, created_at::text, updated_at::text"#,
    )
    .bind(company_id)
    .bind(&provider_key)
    .bind(&safe_label)
    .bind(body.env_var.as_deref())
    .bind(&encrypted_secret)
    .bind(mask_secret(secret_value))
    .bind(safe_notes.as_deref())
    .bind(SqlxJson(safe_metadata))
    .fetch_one(&mut *tx)
    .await
    .map_err(|e| db_err("put_credential", &e))?;
    sqlx::query(
        r#"INSERT INTO company_connectors
              (company_id, connector_key, label, provider_key, auth_mode, credential_provider_key, policy, metadata, status)
           VALUES
              ($1, $2, $3, $4, 'api_key', $5, '{}'::jsonb, '{}'::jsonb, 'configured')
           ON CONFLICT (company_id, connector_key) DO UPDATE
              SET label = EXCLUDED.label,
                  provider_key = EXCLUDED.provider_key,
                  credential_provider_key = EXCLUDED.credential_provider_key,
                  updated_at = NOW()"#,
    )
    .bind(company_id)
    .bind(&provider_key)
    .bind(&safe_label)
    .bind(&provider_key)
    .bind(&provider_key)
    .execute(&mut *tx)
    .await
    .map_err(|e| db_err("put_credential.connector_projection", &e))?;
    super::tool_catalog::record_governed_receipt_tx(
        &mut tx,
        company_id,
        &actor,
        "credential_upsert",
        "credential",
        &provider_key,
        json!({
            "provider_key": provider_key,
            "status": "connected",
            "encrypted": true,
        }),
        &governance,
    )
    .await?;
    tx.commit()
        .await
        .map_err(|e| db_err("put_credential.commit", &e))?;
    let credential = super::work_package_governance::redact_value(
        &serde_json::to_value(row).unwrap_or_else(|_| json!({})),
    );
    Ok(Json(json!({ "credential": credential })))
}

async fn delete_credential(
    State(st): State<ConsoleState>,
    Path(company_id): Path<Uuid>,
    headers: HeaderMap,
    Json(body): Json<DeleteCredentialBody>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let Some(ref pool) = st.company_db else {
        return Err(no_db());
    };
    verify_company(pool, company_id).await?;
    let provider_key = body.provider_key.trim().to_ascii_lowercase();
    if provider_key.is_empty() {
        return Err((
            StatusCode::BAD_REQUEST,
            Json(json!({ "error": "provider_key required" })),
        ));
    }
    let mut tx = pool
        .begin()
        .await
        .map_err(|e| db_err("delete_credential.begin", &e))?;
    // Handler-owned admission (hsm-self-resolving-principal-admission-zwzy).
    super::http_api::lock_mutation_authority_tx(
        &mut tx,
        company_id,
        super::work_package_governance::SCOPE_CONNECTORS,
    )
    .await?;
    let (actor, governance) = super::tool_catalog::require_governed_principal_tx(
        &mut tx,
        company_id,
        &headers,
        super::work_package_governance::SCOPE_CONNECTORS,
    )
    .await?;
    let result =
        sqlx::query("DELETE FROM company_credentials WHERE company_id = $1 AND provider_key = $2")
            .bind(company_id)
            .bind(&provider_key)
            .execute(&mut *tx)
            .await
            .map_err(|e| db_err("delete_credential", &e))?;
    if result.rows_affected() == 0 {
        return Err((
            StatusCode::NOT_FOUND,
            Json(json!({ "error": "credential not found" })),
        ));
    }
    sqlx::query("UPDATE company_connectors SET status='error',updated_at=NOW() WHERE company_id=$1 AND credential_provider_key=$2")
        .bind(company_id).bind(&provider_key).execute(&mut *tx).await
        .map_err(|e| db_err("delete_credential.connector_projection", &e))?;
    super::tool_catalog::record_governed_receipt_tx(
        &mut tx,
        company_id,
        &actor,
        "credential_delete",
        "credential",
        &provider_key,
        json!({"provider_key":provider_key}),
        &governance,
    )
    .await?;
    tx.commit()
        .await
        .map_err(|e| db_err("delete_credential.commit", &e))?;
    Ok(Json(json!({ "ok": true, "provider_key": provider_key })))
}

/// One-shot, repeatable migration for credentials written before encrypted
/// envelopes became mandatory. The AES key intentionally never enters SQL, so
/// this must run in the application process under authenticated owner/admin
/// authority. Every row is locked and the full rewrap plus receipt commits
/// atomically; a single malformed/encryption failure rolls the operation back.
async fn rewrap_credentials(
    State(st): State<ConsoleState>,
    Path(company_id): Path<Uuid>,
    headers: HeaderMap,
    Extension(admission): Extension<super::http_api::VerifiedMutationAdmission>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let Some(ref pool) = st.company_db else {
        return Err(no_db());
    };
    verify_company(pool, company_id).await?;
    let mut tx = pool
        .begin()
        .await
        .map_err(|e| db_err("rewrap_credentials.begin", &e))?;
    admission.require_company(company_id)?;
    super::http_api::lock_mutation_authority_tx(
        &mut tx,
        company_id,
        super::work_package_governance::SCOPE_CONNECTORS,
    )
    .await?;
    let (actor, governance) = super::http_api::revalidate_mutation_admission_tx(
        &mut tx,
        &headers,
        &admission,
        super::work_package_governance::SCOPE_CONNECTORS,
    )
    .await?;
    let is_admin: bool = sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM company_agents WHERE company_id=$1 AND name=$2 AND status='active' AND lower(role) IN ('owner','admin') AND adapter_type IS NULL)",
    )
    .bind(company_id)
    .bind(&actor)
    .fetch_one(&mut *tx)
    .await
    .map_err(|e| db_err("rewrap_credentials.authority", &e))?;
    if !is_admin {
        let refusal = (
            StatusCode::FORBIDDEN,
            Json(json!({"error":"credential rewrap requires an authenticated owner/admin"})),
        );
        if let Err(error) = tx.rollback().await {
            tracing::warn!(%company_id, %error, "credential rewrap refusal rollback failed");
        }
        super::http_worker::record_governance_refusal(
            &st,
            company_id,
            &actor,
            "credential_rewrap_refused",
            "company",
            company_id.to_string(),
            refusal.0,
            &refusal.1 .0,
        )
        .await;
        return Err(refusal);
    }

    let credential_rows = sqlx::query_as::<_, (Uuid, String, String)>(
        "SELECT id,provider_key,secret_value FROM company_credentials WHERE company_id=$1 FOR UPDATE",
    )
    .bind(company_id)
    .fetch_all(&mut *tx)
    .await
    .map_err(|e| db_err("rewrap_credentials.credentials", &e))?;
    let mut company_credentials_rewrapped = 0usize;
    for (id, provider_key, stored) in &credential_rows {
        let context = company_credential_context(company_id, provider_key);
        let (plaintext, needs_rewrap) = decode_secret_for_rewrap(&context, stored)
            .map_err(|e| (StatusCode::FAILED_DEPENDENCY, Json(json!({"error":e}))))?;
        if !needs_rewrap {
            continue;
        }
        company_credentials_rewrapped += 1;
        let encrypted = encrypt_credential_secret_for(&context, &plaintext)
            .map_err(|e| (StatusCode::FAILED_DEPENDENCY, Json(json!({"error":e}))))?;
        sqlx::query("UPDATE company_credentials SET secret_value=$2,masked_preview='configured',updated_at=NOW() WHERE id=$1")
            .bind(id)
            .bind(encrypted)
            .execute(&mut *tx)
            .await
            .map_err(|e| db_err("rewrap_credentials.credential_update", &e))?;
    }

    let connector_rows = sqlx::query_as::<
        _,
        (Uuid, String, String, SqlxJson<Value>, Option<String>),
    >(
        "SELECT id,provider,account_ref,auth_state,refresh_token FROM connector_accounts WHERE company_id=$1 FOR UPDATE",
    )
    .bind(company_id)
    .fetch_all(&mut *tx)
    .await
    .map_err(|e| db_err("rewrap_credentials.connectors", &e))?;
    let mut connector_auth_rewrapped = 0usize;
    let mut connector_refresh_rewrapped = 0usize;
    for (id, provider, account_ref, SqlxJson(auth_state), refresh_token) in connector_rows {
        let auth_context =
            connector_secret_context(company_id, &provider, &account_ref, "auth_state");
        let refresh_context =
            connector_secret_context(company_id, &provider, &account_ref, "refresh_token");
        let (serialized_auth, auth_needs_rewrap) =
            match auth_state.get("__encrypted").and_then(Value::as_str) {
                Some(stored) => decode_secret_for_rewrap(&auth_context, stored)
                    .map_err(|e| (StatusCode::FAILED_DEPENDENCY, Json(json!({"error":e}))))?,
                None => (
                    serde_json::to_string(&auth_state).map_err(|e| {
                        (
                            StatusCode::INTERNAL_SERVER_ERROR,
                            Json(json!({"error":e.to_string()})),
                        )
                    })?,
                    true,
                ),
            };
        let decoded_refresh = refresh_token
            .as_deref()
            .map(|stored| decode_secret_for_rewrap(&refresh_context, stored))
            .transpose()
            .map_err(|e| (StatusCode::FAILED_DEPENDENCY, Json(json!({"error":e}))))?;
        let refresh_needs_rewrap = decoded_refresh
            .as_ref()
            .is_some_and(|(_, needs_rewrap)| *needs_rewrap);
        if !auth_needs_rewrap && !refresh_needs_rewrap {
            continue;
        }
        let encrypted_auth = if auth_needs_rewrap {
            connector_auth_rewrapped += 1;
            Some(SqlxJson(json!({
                "__encrypted": encrypt_credential_secret_for(&auth_context, &serialized_auth).map_err(|e| (
                    StatusCode::FAILED_DEPENDENCY,
                    Json(json!({"error":e}))
                ))?
            })))
        } else {
            None
        };
        let encrypted_refresh = if refresh_needs_rewrap {
            connector_refresh_rewrapped += 1;
            let plaintext = &decoded_refresh.as_ref().unwrap().0;
            Some(
                encrypt_credential_secret_for(&refresh_context, plaintext)
                    .map_err(|e| (StatusCode::FAILED_DEPENDENCY, Json(json!({"error":e}))))?,
            )
        } else {
            None
        };
        sqlx::query(
            "UPDATE connector_accounts SET auth_state=COALESCE($2,auth_state),refresh_token=COALESCE($3,refresh_token),access_token_hint=CASE WHEN $2::jsonb IS NULL THEN access_token_hint ELSE 'configured' END,updated_at=NOW() WHERE id=$1",
        )
        .bind(id)
        .bind(encrypted_auth)
        .bind(encrypted_refresh)
        .execute(&mut *tx)
        .await
        .map_err(|e| db_err("rewrap_credentials.connector_update", &e))?;
    }

    let counts = json!({
        "company_credentials": company_credentials_rewrapped,
        "connector_auth_states": connector_auth_rewrapped,
        "connector_refresh_tokens": connector_refresh_rewrapped,
    });
    super::tool_catalog::record_governed_receipt_tx(
        &mut tx,
        company_id,
        &actor,
        "credential_rewrap_completed",
        "company",
        &company_id.to_string(),
        counts.clone(),
        &governance,
    )
    .await?;
    tx.commit()
        .await
        .map_err(|e| db_err("rewrap_credentials.commit", &e))?;
    Ok(Json(json!({"ok":true,"rewrapped":counts})))
}

#[cfg(test)]
mod credential_governance_tests {
    use super::*;

    #[tokio::test]
    async fn v2_envelopes_are_key_identified_context_bound_and_plaintext_fails_closed() {
        let _env = credential_env_lock().await;
        std::env::set_var(
            "HSM_COMPANY_CREDENTIALS_KEY",
            "base64:AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA=",
        );
        std::env::set_var("HSM_COMPANY_CREDENTIALS_KEY_ID", "test-key");
        let company_id = Uuid::new_v4();
        let context = company_credential_context(company_id, "billing");
        let envelope = encrypt_credential_secret_for(&context, "super-secret").unwrap();
        assert!(envelope.starts_with("enc:v2:test-key:"));
        assert_eq!(
            decrypt_company_secret_stored_for(&context, &envelope).unwrap(),
            "super-secret"
        );
        assert!(decrypt_company_secret_stored_for(
            &company_credential_context(company_id, "other-provider"),
            &envelope
        )
        .is_err());
        assert!(decrypt_company_secret_stored_for(&context, "plaintext-secret").is_err());
        assert!(decrypt_company_secret_stored_for(&context, "enc:v2:test-key:bad:bad").is_err());
        std::env::remove_var("HSM_COMPANY_CREDENTIALS_KEY_ID");
        std::env::remove_var("HSM_COMPANY_CREDENTIALS_KEY");
    }

    /// Review finding AG-3: credential rewrap requires owner/admin authority,
    /// and a model-backed agent must be excluded even when its `role` reads
    /// `admin`. The principal is self-delegated for `company_os:connectors`
    /// so admission's own revalidation (already adapter-excluded elsewhere)
    /// is not what refuses this request — the unconditional `is_admin` check
    /// immediately below admission is. No credential rows exist, so no
    /// `HSM_COMPANY_CREDENTIALS_KEY` is needed; the gate is reached and
    /// decided before the rewrap loop ever runs.
    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn a_model_backed_admin_cannot_rewrap_credentials(pool: sqlx::PgPool) {
        let company_id: Uuid = sqlx::query_scalar(
            "INSERT INTO companies(slug,display_name,metadata) VALUES('credential-rewrap-model-admin','Credential rewrap model admin','{\"work_package_policy\":{\"enforce_delegation\":true}}') RETURNING id",
        )
        .fetch_one(&pool)
        .await
        .unwrap();
        let model_admin_id: Uuid = sqlx::query_scalar(
            "INSERT INTO company_agents(company_id,name,role,status) VALUES($1,'model-admin','admin','active') RETURNING id",
        )
        .bind(company_id)
        .fetch_one(&pool)
        .await
        .unwrap();
        let raw_token = "hsmp_workspace_credential_model_admin_test";
        sqlx::query("INSERT INTO company_principal_tokens(company_id,principal,token_hash,created_by,principal_kind,principal_id) VALUES($1,'model-admin',$2,'model-admin','company_agent',$3)")
            .bind(company_id)
            .bind(super::super::work_package_governance::hash_principal_token(raw_token))
            .bind(model_admin_id)
            .execute(&pool)
            .await
            .unwrap();
        // A `company_os:connectors` delegation from a separate human owner
        // clears the admission revalidation layer, so the refusal below can
        // only come from the owner/admin check. The grant is not
        // self-issued: a self-grant's standing would depend on this agent's
        // own adapter wiring, which the test deliberately flips.
        let grantor_id: Uuid = sqlx::query_scalar(
            "INSERT INTO company_agents(company_id,name,role,status) VALUES($1,'delegation-root','owner','active') RETURNING id",
        )
        .bind(company_id)
        .fetch_one(&pool)
        .await
        .unwrap();
        sqlx::query("INSERT INTO company_delegations(company_id,grantor,grantee,action_scope,expires_at,grantor_kind,grantor_id,grantee_kind,grantee_id) VALUES($1,'delegation-root','model-admin',$2,now()+interval '1 hour','company_agent',$3,'company_agent',$4)")
            .bind(company_id)
            .bind(super::super::work_package_governance::SCOPE_CONNECTORS)
            .bind(grantor_id)
            .bind(model_admin_id)
            .execute(&pool)
            .await
            .unwrap();
        sqlx::query(
            "UPDATE company_agents SET adapter_type='claude_code' WHERE company_id=$1 AND name='model-admin'",
        )
        .bind(company_id)
        .execute(&pool)
        .await
        .unwrap();

        let mut headers = HeaderMap::new();
        headers.insert(
            super::super::work_package_governance::PRINCIPAL_TOKEN_HEADER,
            raw_token.parse().unwrap(),
        );
        let state = ConsoleState::new(
            "/tmp/hsm-credential-rewrap-model-admin".into(),
            Some(pool.clone()),
        );
        let admission = super::super::http_api::VerifiedMutationAdmission {
            company_id,
            actor: "model-admin".into(),
            platform_authority: false,
        };

        let error = rewrap_credentials(
            State(state.clone()),
            Path(company_id),
            headers.clone(),
            Extension(admission.clone()),
        )
        .await
        .expect_err("a model-backed admin carries no credential-rewrap authority");
        assert_eq!(error.0, StatusCode::FORBIDDEN);
        assert_eq!(
            error.1 .0["error"],
            "credential rewrap requires an authenticated owner/admin"
        );
        let refusal_reason: String = sqlx::query_scalar(
            "SELECT payload->>'reason' FROM governance_events WHERE company_id=$1 AND action='credential_rewrap_refused' ORDER BY created_at DESC LIMIT 1",
        )
        .bind(company_id)
        .fetch_one(&pool)
        .await
        .expect("credential rewrap refusal receipt");
        assert_eq!(
            refusal_reason,
            "credential rewrap requires an authenticated owner/admin"
        );
        let receipted: bool = sqlx::query_scalar(
            "SELECT EXISTS(SELECT 1 FROM governance_events WHERE company_id=$1 AND action='credential_rewrap_completed')",
        )
        .bind(company_id)
        .fetch_one(&pool)
        .await
        .unwrap();
        assert!(
            !receipted,
            "the refused rewrap must not commit its completion receipt"
        );

        // Positive control: strip the adapter wiring from the identical,
        // identically-delegated admin-titled principal and the same request
        // now clears the gate.
        sqlx::query(
            "UPDATE company_agents SET adapter_type=NULL WHERE company_id=$1 AND name='model-admin'",
        )
        .bind(company_id)
        .execute(&pool)
        .await
        .unwrap();
        let Json(rewrapped) = rewrap_credentials(
            State(state),
            Path(company_id),
            headers,
            Extension(admission),
        )
        .await
        .expect("a human admin without a model adapter clears the credential-rewrap guard");
        assert_eq!(rewrapped["ok"], true);
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn credential_mutations_require_delegation_and_store_only_encrypted_material(
        pool: sqlx::PgPool,
    ) {
        let _env = credential_env_lock().await;
        std::env::set_var(
            "HSM_COMPANY_CREDENTIALS_KEY",
            "base64:AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA=",
        );
        let company_id: Uuid = sqlx::query_scalar(
            "INSERT INTO companies(slug,display_name,metadata) VALUES('credential-governance','Credential Governance','{\"work_package_policy\":{\"enforce_delegation\":true}}') RETURNING id",
        )
        .fetch_one(&pool)
        .await
        .unwrap();
        let owner_id: Uuid = sqlx::query_scalar(
            "INSERT INTO company_agents(company_id,name,role) VALUES($1,'owner','owner') RETURNING id",
        )
        .bind(company_id)
        .fetch_one(&pool)
        .await
        .unwrap();
        let worker_id: Uuid = sqlx::query_scalar(
            "INSERT INTO company_agents(company_id,name,role) VALUES($1,'worker','worker') RETURNING id",
        )
        .bind(company_id)
        .fetch_one(&pool)
        .await
        .unwrap();
        let raw_token = "hsmp_workspace_credential_worker_test";
        sqlx::query("INSERT INTO company_principal_tokens(company_id,principal,token_hash,created_by,principal_kind,principal_id) VALUES($1,'worker',$2,'owner','company_agent',$3)")
            .bind(company_id)
            .bind(super::super::work_package_governance::hash_principal_token(raw_token))
            .bind(worker_id)
            .execute(&pool)
            .await
            .unwrap();
        let state = ConsoleState::new("/tmp/hsm-credential-governance".into(), Some(pool.clone()));
        let body = || PutCredentialBody {
            provider_key: "example".into(),
            label: Some("Example".into()),
            env_var: None,
            secret_value: "plaintext-must-never-persist".into(),
            notes: Some("safe".into()),
            metadata: Some(json!({"region":"ca"})),
        };

        let denied = put_credential(
            State(state.clone()),
            Path(company_id),
            HeaderMap::new(),
            Json(body()),
        )
        .await
        .expect_err("principal token required before credential processing");
        assert_eq!(denied.0, StatusCode::UNAUTHORIZED);

        let mut headers = HeaderMap::new();
        headers.insert(
            super::super::work_package_governance::PRINCIPAL_TOKEN_HEADER,
            raw_token.parse().unwrap(),
        );
        let denied = put_credential(
            State(state.clone()),
            Path(company_id),
            headers.clone(),
            Json(body()),
        )
        .await
        .expect_err("unscoped worker denied while delegation enforcement is enabled");
        assert_eq!(denied.0, StatusCode::FORBIDDEN);

        sqlx::query("INSERT INTO company_delegations(company_id,grantor,grantee,action_scope,expires_at,grantor_kind,grantor_id,grantee_kind,grantee_id) VALUES($1,'owner','worker',$2,now()+interval '1 hour','company_agent',$3,'company_agent',$4)")
            .bind(company_id)
            .bind(super::super::work_package_governance::SCOPE_CONNECTORS)
            .bind(owner_id)
            .bind(worker_id)
            .execute(&pool)
            .await
            .unwrap();
        let _ = put_credential(
            State(state.clone()),
            Path(company_id),
            headers.clone(),
            Json(body()),
        )
        .await
        .expect("delegated credential write succeeds");
        let stored: String = sqlx::query_scalar(
            "SELECT secret_value FROM company_credentials WHERE company_id=$1 AND provider_key='example'",
        )
        .bind(company_id)
        .fetch_one(&pool)
        .await
        .unwrap();
        assert!(stored.starts_with("enc:v2:"));
        assert!(!stored.contains("plaintext-must-never-persist"));
        let receipt_ok: bool = sqlx::query_scalar(
            "SELECT EXISTS(SELECT 1 FROM governance_events WHERE company_id=$1 AND action='credential_upsert' AND origin='system' AND payload#>>'{governance,delegation,mode}'='delegated')",
        )
        .bind(company_id)
        .fetch_one(&pool)
        .await
        .unwrap();
        assert!(receipt_ok);

        let _ = delete_credential(
            State(state),
            Path(company_id),
            headers,
            Json(DeleteCredentialBody {
                provider_key: "example".into(),
            }),
        )
        .await
        .expect("delegated credential delete succeeds");
        let remaining: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM company_credentials WHERE company_id=$1 AND provider_key='example'",
        )
        .bind(company_id)
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(remaining, 0);

        let owner_token = "hsmp_workspace_credential_owner_test";
        sqlx::query("INSERT INTO company_principal_tokens(company_id,principal,token_hash,created_by,principal_kind,principal_id) VALUES($1,'owner',$2,'owner','company_agent',$3)")
            .bind(company_id)
            .bind(super::super::work_package_governance::hash_principal_token(owner_token))
            .bind(owner_id)
            .execute(&pool)
            .await
            .unwrap();
        sqlx::query("INSERT INTO company_delegations(company_id,grantor,grantee,action_scope,expires_at,grantor_kind,grantor_id,grantee_kind,grantee_id) VALUES($1,'owner','owner',$2,now()+interval '1 hour','company_agent',$3,'company_agent',$3)")
            .bind(company_id)
            .bind(super::super::work_package_governance::SCOPE_CONNECTORS)
            .bind(owner_id)
            .execute(&pool)
            .await
            .unwrap();
        sqlx::query("INSERT INTO company_credentials(company_id,provider_key,label,secret_value,masked_preview) VALUES($1,'legacy','Legacy','legacy-company-secret','legacy')")
            .bind(company_id)
            .execute(&pool)
            .await
            .unwrap();
        sqlx::query("INSERT INTO connector_accounts(company_id,provider,account_ref,auth_state,refresh_token) VALUES($1,'legacy','primary',$2,'legacy-refresh-secret')")
            .bind(company_id)
            .bind(SqlxJson(json!({"access_token":"legacy-access-secret"})))
            .execute(&pool)
            .await
            .unwrap();
        let mut owner_headers = HeaderMap::new();
        owner_headers.insert(
            super::super::work_package_governance::PRINCIPAL_TOKEN_HEADER,
            owner_token.parse().unwrap(),
        );
        let Json(rewrapped) = rewrap_credentials(
            State(ConsoleState::new(
                "/tmp/hsm-credential-rewrap".into(),
                Some(pool.clone()),
            )),
            Path(company_id),
            owner_headers,
            Extension(super::super::http_api::VerifiedMutationAdmission {
                company_id,
                actor: "owner".into(),
                platform_authority: false,
            }),
        )
        .await
        .expect("owner rewrap succeeds");
        assert_eq!(rewrapped["rewrapped"]["company_credentials"], 1);
        let company_encrypted: bool = sqlx::query_scalar("SELECT secret_value LIKE 'enc:v2:%' FROM company_credentials WHERE company_id=$1 AND provider_key='legacy'")
            .bind(company_id).fetch_one(&pool).await.unwrap();
        let connector_encrypted: bool = sqlx::query_scalar("SELECT auth_state->>'__encrypted' LIKE 'enc:v2:%' AND refresh_token LIKE 'enc:v2:%' FROM connector_accounts WHERE company_id=$1 AND provider='legacy'")
            .bind(company_id).fetch_one(&pool).await.unwrap();
        assert!(company_encrypted && connector_encrypted);
        std::env::remove_var("HSM_COMPANY_CREDENTIALS_KEY");
    }
}

#[derive(Debug, sqlx::FromRow)]
struct AgentSkillUsageRow {
    name: String,
    capabilities: Option<String>,
    adapter_config: SqlxJson<Value>,
}

#[derive(Debug, sqlx::FromRow, Serialize)]
struct CompanySkillBankRow {
    id: Uuid,
    company_id: Uuid,
    slug: String,
    name: String,
    description: String,
    body: String,
    skill_path: String,
    source: String,
    updated_at: String,
}

#[derive(Debug, Serialize, sqlx::FromRow)]
struct SharedThreadSessionRow {
    id: Uuid,
    company_id: Uuid,
    session_key: String,
    title: String,
    participants: SqlxJson<Value>,
    state: SqlxJson<Value>,
    is_active: bool,
    created_by: Option<String>,
    created_at: String,
    updated_at: String,
}

#[derive(Debug, Deserialize)]
struct PutThreadSessionBody {
    session_key: String,
    /// Optional compare-and-swap fence for clients that version `state`.
    /// A new session starts at revision one with expected revision zero.
    #[serde(default)]
    expected_state_revision: Option<u64>,
    #[serde(default)]
    title: Option<String>,
    #[serde(default)]
    participants: Option<Value>,
    #[serde(default)]
    state: Option<Value>,
    #[serde(default)]
    is_active: Option<bool>,
    #[serde(default, rename = "created_by")]
    _created_by: Option<String>,
}

#[derive(Debug, Deserialize)]
struct JoinThreadSessionBody {
    participant: String,
}

fn normalize_skill_ref(raw: &str) -> String {
    let value = raw.trim().to_ascii_lowercase();
    if value.is_empty() {
        return String::new();
    }
    if let Some(rest) = value.strip_prefix("skills/") {
        return rest
            .trim_end_matches("/skill.md")
            .trim_matches('/')
            .to_string();
    }
    value
        .trim_end_matches("/skill.md")
        .trim_matches('/')
        .to_string()
}

fn capability_csv_refs(capabilities: &Option<String>) -> Vec<String> {
    capabilities
        .as_ref()
        .map(|s| {
            s.split(',')
                .map(normalize_skill_ref)
                .filter(|s| !s.is_empty())
                .collect::<Vec<_>>()
        })
        .unwrap_or_default()
}

fn adapter_skill_refs(cfg: &Value) -> Vec<String> {
    cfg.get("paperclip")
        .and_then(|x| x.get("skills"))
        .and_then(|x| x.as_array())
        .map(|arr| {
            arr.iter()
                .filter_map(|v| v.as_str())
                .map(normalize_skill_ref)
                .filter(|s| !s.is_empty())
                .collect::<Vec<_>>()
        })
        .unwrap_or_default()
}

#[derive(Debug, Default, Deserialize)]
struct SkillBankQuery {
    #[serde(default)]
    include_body: Option<bool>,
    #[serde(default)]
    max_body_bytes: Option<usize>,
}

#[derive(Debug, Deserialize)]
struct SkillBankEntryQuery {
    slug: String,
}

async fn get_skill_bank(
    State(st): State<ConsoleState>,
    Path(company_id): Path<Uuid>,
    Query(q): Query<SkillBankQuery>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let Some(ref pool) = st.company_db else {
        return Err(no_db());
    };
    verify_company(pool, company_id).await?;

    let current_skills = sqlx::query_as::<_, CompanySkillBankRow>(
        r#"SELECT id, company_id, slug, name, description, body, skill_path, source, updated_at::text
           FROM company_skills
           WHERE company_id = $1
             AND source NOT LIKE 'hermes_bootstrap_disabled:%'
           ORDER BY lower(name), lower(slug)"#,
    )
    .bind(company_id)
    .fetch_all(pool)
    .await
    .map_err(|e| db_err("get_skill_bank_current", &e))?;

    let agents = sqlx::query_as::<_, AgentSkillUsageRow>(
        r#"SELECT name, capabilities, adapter_config
           FROM company_agents
           WHERE company_id = $1 AND status <> 'terminated'"#,
    )
    .bind(company_id)
    .fetch_all(pool)
    .await
    .map_err(|e| db_err("get_skill_bank_agents", &e))?;

    let mut refs_to_agents = std::collections::BTreeMap::<String, Vec<String>>::new();
    for agent in &agents {
        let refs = capability_csv_refs(&agent.capabilities)
            .into_iter()
            .chain(adapter_skill_refs(&agent.adapter_config.0));
        for rf in refs {
            refs_to_agents
                .entry(rf)
                .or_default()
                .push(agent.name.clone());
        }
    }

    let include_body = q.include_body.unwrap_or(false);
    let max_body_bytes = q
        .max_body_bytes
        .filter(|v| *v > 0)
        .unwrap_or(16_000)
        .min(200_000);
    let mut emitted_body_bytes = 0usize;

    let current_skill_values = current_skills
        .iter()
        .map(|skill| {
            let key = normalize_skill_ref(&skill.slug);
            let linked_agents = refs_to_agents.get(&key).cloned().unwrap_or_default();
            let category = skill_category_from_slug(&skill.slug);
            let body_value = if include_body && emitted_body_bytes < max_body_bytes {
                let remain = max_body_bytes.saturating_sub(emitted_body_bytes);
                let body = if skill.body.len() > remain {
                    crate::text_boundary::prefix(&skill.body, remain).to_string()
                } else {
                    skill.body.clone()
                };
                emitted_body_bytes += body.len();
                Value::String(body)
            } else {
                Value::Null
            };
            json!({
                "id": skill.id,
                "company_id": skill.company_id,
                "slug": skill.slug,
                "category": category,
                "name": skill.name,
                "description": skill.description,
                "body": body_value,
                "skill_path": skill.skill_path,
                "source": skill.source,
                "updated_at": skill.updated_at,
                "linked_agents": linked_agents,
                "linked_agent_count": linked_agents.len(),
            })
        })
        .collect::<Vec<_>>();

    let mut current_categories = std::collections::BTreeMap::<String, usize>::new();
    for skill in &current_skills {
        *current_categories
            .entry(skill_category_from_slug(&skill.slug))
            .or_insert(0) += 1;
    }

    let current_slugs = current_skills
        .iter()
        .map(|skill| normalize_skill_ref(&skill.slug))
        .collect::<Vec<_>>();

    let recommended_rows: Vec<(String, String, String, i64, Vec<String>)> = sqlx::query_as(
        r#"SELECT s.slug,
                  MIN(s.name) AS name,
                  MIN(s.description) AS description,
                  COUNT(DISTINCT s.company_id)::bigint AS company_count,
                  ARRAY_REMOVE(ARRAY_AGG(DISTINCT c.display_name), NULL) AS company_names
           FROM company_skills s
           JOIN companies c ON c.id = s.company_id
           WHERE s.company_id <> $1
             AND s.source NOT LIKE 'hermes_bootstrap_disabled:%'
             AND NOT (lower(s.slug) = ANY($2))
           GROUP BY s.slug
           ORDER BY company_count DESC, lower(MIN(s.name)), lower(s.slug)
           LIMIT 120"#,
    )
    .bind(company_id)
    .bind(&current_slugs)
    .fetch_all(pool)
    .await
    .map_err(|e| db_err("get_skill_bank_recommended", &e))?;

    let recommended = recommended_rows
        .into_iter()
        .map(|(slug, name, description, company_count, company_names)| {
            json!({
                "slug": slug,
                "category": skill_category_from_slug(&slug),
                "name": name,
                "description": description,
                "company_count": company_count,
                "company_names": company_names,
            })
        })
        .collect::<Vec<_>>();

    Ok(Json(json!({
        "current_skills": current_skill_values,
        "current_categories": current_categories,
        "include_body": include_body,
        "body_budget_bytes": max_body_bytes,
        "body_emitted_bytes": emitted_body_bytes,
        "recommended_skills": recommended,
        "active_agent_count": agents.len(),
        "connected_skill_refs": refs_to_agents,
    })))
}

async fn get_skill_bank_entry(
    State(st): State<ConsoleState>,
    Path(company_id): Path<Uuid>,
    Query(q): Query<SkillBankEntryQuery>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let Some(ref pool) = st.company_db else {
        return Err(no_db());
    };
    verify_company(pool, company_id).await?;
    let slug = normalize_skill_ref(&q.slug);
    if slug.is_empty() {
        return Err((
            StatusCode::BAD_REQUEST,
            Json(json!({ "error": "slug required" })),
        ));
    }
    let row = sqlx::query_as::<_, CompanySkillBankRow>(
        r#"SELECT id, company_id, slug, name, description, body, skill_path, source, updated_at::text
           FROM company_skills
           WHERE company_id = $1 AND lower(slug) = $2
           LIMIT 1"#,
    )
    .bind(company_id)
    .bind(slug.to_ascii_lowercase())
    .fetch_optional(pool)
    .await
    .map_err(|e| db_err("get_skill_bank_entry", &e))?;
    let Some(skill) = row else {
        return Err((
            StatusCode::NOT_FOUND,
            Json(json!({ "error": "skill not found" })),
        ));
    };
    Ok(Json(json!({
        "skill": {
            "id": skill.id,
            "company_id": skill.company_id,
            "slug": skill.slug,
            "category": skill_category_from_slug(&skill.slug),
            "name": skill.name,
            "description": skill.description,
            "body": skill.body,
            "skill_path": skill.skill_path,
            "source": skill.source,
            "updated_at": skill.updated_at,
        }
    })))
}

fn repo_root_guess() -> PathBuf {
    std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."))
}

#[allow(dead_code)]
#[derive(Debug, Deserialize)]
struct PromoteSkillProposalBody {
    slug: String,
    #[serde(default)]
    name: Option<String>,
    #[serde(default)]
    description: Option<String>,
    #[serde(default)]
    proposal_markdown: Option<String>,
    #[serde(default)]
    proposal_path: Option<String>,
    #[serde(default)]
    from_task_id: Option<Uuid>,
    #[serde(default)]
    actor: Option<String>,
    #[serde(default)]
    min_runs: Option<i64>,
}

async fn promote_skill_proposal_governed(
    State(st): State<ConsoleState>,
    Path(company_id): Path<Uuid>,
    _headers: HeaderMap,
    Extension(admission): Extension<super::http_api::VerifiedMutationAdmission>,
    Json(_body): Json<PromoteSkillProposalBody>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let Some(ref pool) = st.company_db else {
        return Err(no_db());
    };
    verify_company(pool, company_id).await?;
    admission.require_company(company_id)?;
    Err((
        StatusCode::CONFLICT,
        Json(json!({
            "error": "direct_skill_promotion_disabled",
            "message": "Skill activation requires an inert trace-to-skill proposal, exact re-run and held-out eval evidence, and an authenticated independent verifier",
            "proposal_endpoint": format!(
                "/api/company/companies/{company_id}/traces/:trace_id/skill-proposals"
            ),
            "verification_endpoint": format!(
                "/api/company/companies/{company_id}/trace-skill-promotions/:promotion_id/verify"
            ),
            "activation": "none",
        })),
    ))
}

fn collect_skill_markdowns(root: &StdPath, out: &mut Vec<PathBuf>) {
    let Ok(rd) = std::fs::read_dir(root) else {
        return;
    };
    for entry in rd.flatten() {
        let p = entry.path();
        if p.is_dir() {
            collect_skill_markdowns(&p, out);
        } else if p
            .file_name()
            .and_then(|n| n.to_str())
            .map(|n| n.eq_ignore_ascii_case("SKILL.md"))
            .unwrap_or(false)
        {
            out.push(p);
        }
    }
}

fn hermes_skill_paths(include_optional: bool) -> Vec<PathBuf> {
    let root = repo_root_guess();
    let mut files = Vec::new();
    let main = root.join(".claude/skills/hermes-main");
    if main.is_dir() {
        collect_skill_markdowns(&main, &mut files);
    }
    if include_optional {
        let optional = root.join(".claude/skills/hermes-optional");
        if optional.is_dir() {
            collect_skill_markdowns(&optional, &mut files);
        }
    }
    files
}

fn skill_slug_from_path(path: &StdPath) -> String {
    let mut parts = Vec::new();
    for c in path.components() {
        let s = c.as_os_str().to_string_lossy();
        if s == "hermes-main" || s == "hermes-optional" {
            parts.clear();
            continue;
        }
        if s.eq_ignore_ascii_case("SKILL.md") {
            break;
        }
        parts.push(s.to_string());
    }
    parts
        .into_iter()
        .filter(|s| !s.is_empty())
        .collect::<Vec<_>>()
        .join("/")
        .to_ascii_lowercase()
}

fn title_desc_from_body(slug: &str, body: &str) -> (String, String) {
    let title = body
        .lines()
        .find_map(|line| {
            line.strip_prefix("# ")
                .map(str::trim)
                .filter(|s| !s.is_empty())
        })
        .map(ToOwned::to_owned)
        .unwrap_or_else(|| {
            slug.split('/')
                .next_back()
                .unwrap_or("Hermes Skill")
                .replace('-', " ")
        });
    let description = body
        .lines()
        .map(str::trim)
        .find(|l| !l.is_empty() && !l.starts_with('#'))
        .unwrap_or("Imported Hermes skill")
        .to_string();
    (title, description)
}

async fn import_hermes_skills(
    State(st): State<ConsoleState>,
    Path(company_id): Path<Uuid>,
    headers: HeaderMap,
    Extension(admission): Extension<super::http_api::VerifiedMutationAdmission>,
    Json(body): Json<ImportHermesSkillsBody>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let Some(ref pool) = st.company_db else {
        return Err(no_db());
    };
    verify_company(pool, company_id).await?;
    let include_optional = body.include_optional.unwrap_or(true);
    let dry_run = body.dry_run.unwrap_or(false);
    let files = hermes_skill_paths(include_optional);
    if files.is_empty() {
        return Err((
            StatusCode::FAILED_DEPENDENCY,
            Json(
                json!({"error":"No Hermes skills found under .claude/skills/hermes-main or hermes-optional"}),
            ),
        ));
    }
    admission.require_company(company_id)?;
    let mut tx = pool
        .begin()
        .await
        .map_err(|e| db_err("import_hermes_skills.begin", &e))?;
    super::http_api::lock_mutation_authority_tx(
        &mut tx,
        company_id,
        super::work_package_governance::SCOPE_TOOLS,
    )
    .await?;
    let (actor, _) = super::http_api::revalidate_mutation_admission_tx(
        &mut tx,
        &headers,
        &admission,
        super::work_package_governance::SCOPE_TOOLS,
    )
    .await?;
    let mut imported = 0usize;
    let mut attempted = 0usize;
    for path in &files {
        let Ok(raw) = std::fs::read_to_string(path) else {
            continue;
        };
        let slug = skill_slug_from_path(path);
        if slug.is_empty() {
            continue;
        }
        attempted += 1;
        if dry_run {
            continue;
        }
        let (name, description) = title_desc_from_body(&slug, &raw);
        let skill_path = path.to_string_lossy().to_string();
        let result = sqlx::query(
            r#"INSERT INTO company_skills (company_id, slug, name, description, body, skill_path, source)
               VALUES ($1, $2, $3, $4, $5, $6, 'hermes_mirror')
               ON CONFLICT (company_id, slug) DO UPDATE
               SET name = EXCLUDED.name,
                   description = EXCLUDED.description,
                   body = EXCLUDED.body,
                   skill_path = EXCLUDED.skill_path,
                   source = EXCLUDED.source,
                   updated_at = NOW()"#,
        )
        .bind(company_id)
        .bind(&slug)
        .bind(name)
        .bind(description)
        .bind(raw)
        .bind(skill_path)
        .execute(&mut *tx)
        .await;
        result.map_err(|e| db_err("import_hermes_skills.upsert", &e))?;
        imported += 1;
    }
    let _ = sqlx::query(
        r#"INSERT INTO governance_events (company_id, actor, action, subject_type, subject_id, payload, severity)
           VALUES ($1, $2, 'import_hermes_skills', 'company', $3, $4, 'info')"#,
    )
    .bind(company_id)
    .bind(&actor)
    .bind(company_id.to_string())
    .bind(SqlxJson(json!({
        "include_optional": include_optional,
        "dry_run": dry_run,
        "files_discovered": files.len(),
        "attempted": attempted,
        "imported": imported,
    })))
    .execute(&mut *tx)
    .await
    .map_err(|e| db_err("import_hermes_skills.receipt", &e))?;
    tx.commit()
        .await
        .map_err(|e| db_err("import_hermes_skills.commit", &e))?;
    Ok(Json(json!({
        "ok": true,
        "include_optional": include_optional,
        "dry_run": dry_run,
        "files_discovered": files.len(),
        "attempted": attempted,
        "imported": imported,
    })))
}

fn normalize_memory_scope(v: Option<&str>) -> &'static str {
    match v.unwrap_or("shared").trim().to_ascii_lowercase().as_str() {
        "agent" => "agent",
        _ => "shared",
    }
}

fn normalize_memory_kind_for_import(v: Option<&str>) -> &'static str {
    match v.unwrap_or("note").trim().to_ascii_lowercase().as_str() {
        "fact" => "fact",
        "rule" => "rule",
        "procedure" => "procedure",
        "artifact" => "artifact",
        _ => "note",
    }
}

async fn export_agentskills_bundle(
    State(st): State<ConsoleState>,
    Path(company_id): Path<Uuid>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let Some(ref pool) = st.company_db else {
        return Err(no_db());
    };
    verify_company(pool, company_id).await?;
    let rows = sqlx::query_as::<_, CompanySkillBankRow>(
        r#"SELECT id, company_id, slug, name, description, body, skill_path, source, updated_at::text
           FROM company_skills
           WHERE company_id = $1
             AND source NOT LIKE 'hermes_bootstrap_disabled:%'
           ORDER BY lower(name), lower(slug)"#,
    )
    .bind(company_id)
    .fetch_all(pool)
    .await
    .map_err(|e| db_err("export_agentskills_bundle", &e))?;
    let skills = rows
        .into_iter()
        .map(|r| {
            let (prov_source, prov_pack) =
                if let Some(pack) = r.source.strip_prefix("hermes_bootstrap:") {
                    ("hermes_bootstrap".to_string(), Some(pack.to_string()))
                } else if let Some(pack) = r.source.strip_prefix("hermes_bootstrap_disabled:") {
                    (
                        "hermes_bootstrap_disabled".to_string(),
                        Some(pack.to_string()),
                    )
                } else {
                    (r.source.clone(), None)
                };
            json!({
                "slug": r.slug,
                "name": r.name,
                "description": r.description,
                "body": r.body,
                "provenance": {
                    "source": prov_source,
                    "pack": prov_pack
                }
            })
        })
        .collect::<Vec<_>>();
    Ok(Json(json!({
        "standard": "agentskills.io",
        "format_version": "2026-04-company-os-v1",
        "company_id": company_id,
        "skills": skills,
    })))
}

async fn import_agentskills_bundle(
    State(st): State<ConsoleState>,
    Path(company_id): Path<Uuid>,
    headers: HeaderMap,
    Extension(admission): Extension<super::http_api::VerifiedMutationAdmission>,
    Json(body): Json<ImportAgentSkillsBody>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let Some(ref pool) = st.company_db else {
        return Err(no_db());
    };
    verify_company(pool, company_id).await?;
    let dry_run = body.dry_run.unwrap_or(false);
    let overwrite = body.overwrite.unwrap_or(true);
    admission.require_company(company_id)?;
    let mut tx = pool
        .begin()
        .await
        .map_err(|e| db_err("import_agentskills_bundle.begin", &e))?;
    super::http_api::lock_mutation_authority_tx(
        &mut tx,
        company_id,
        super::work_package_governance::SCOPE_TOOLS,
    )
    .await?;
    let (actor, governance) = super::http_api::revalidate_mutation_admission_tx(
        &mut tx,
        &headers,
        &admission,
        super::work_package_governance::SCOPE_TOOLS,
    )
    .await?;
    let mut attempted = 0usize;
    let mut imported = 0usize;
    let mut rejected = 0usize;
    for skill in body.skills {
        let slug = skill.slug.trim().to_ascii_lowercase();
        let name = skill.name.trim().to_string();
        let body_md = skill.body.trim().to_string();
        if slug.is_empty() || name.is_empty() || body_md.is_empty() {
            rejected += 1;
            continue;
        }
        attempted += 1;
        if dry_run {
            continue;
        }
        let desc = skill
            .description
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or("Imported AgentSkill")
            .to_string();
        let prov_source = skill
            .provenance
            .as_ref()
            .and_then(|p| p.source.as_deref())
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or("agentskills_import")
            .to_string();
        let source = skill
            .provenance
            .as_ref()
            .and_then(|p| p.pack.as_deref())
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(|pack| format!("{prov_source}:{pack}"))
            .unwrap_or(prov_source);
        let skill_path = format!("agentskills://{slug}");
        let result = if overwrite {
            sqlx::query(
                r#"INSERT INTO company_skills (company_id, slug, name, description, body, skill_path, source)
                   VALUES ($1, $2, $3, $4, $5, $6, $7)
                   ON CONFLICT (company_id, slug) DO UPDATE
                   SET name = EXCLUDED.name,
                       description = EXCLUDED.description,
                       body = EXCLUDED.body,
                       skill_path = EXCLUDED.skill_path,
                       source = EXCLUDED.source,
                       updated_at = NOW()"#,
            )
            .bind(company_id)
            .bind(&slug)
            .bind(&name)
            .bind(desc)
            .bind(body_md)
            .bind(skill_path)
            .bind(source)
            .execute(&mut *tx)
            .await
        } else {
            sqlx::query(
                r#"INSERT INTO company_skills (company_id, slug, name, description, body, skill_path, source)
                   VALUES ($1, $2, $3, $4, $5, $6, $7)
                   ON CONFLICT (company_id, slug) DO NOTHING"#,
            )
            .bind(company_id)
            .bind(&slug)
            .bind(&name)
            .bind(desc)
            .bind(body_md)
            .bind(skill_path)
            .bind(source)
            .execute(&mut *tx)
            .await
        };
        result.map_err(|e| db_err("import_agentskills_bundle.upsert", &e))?;
        imported += 1;
    }
    super::tool_catalog::record_governed_receipt_tx(
        &mut tx,
        company_id,
        &actor,
        "agentskills_bundle_imported",
        "company",
        &company_id.to_string(),
        json!({"dry_run": dry_run, "overwrite": overwrite, "attempted": attempted, "imported": imported, "rejected": rejected}),
        &governance,
    )
    .await?;
    tx.commit()
        .await
        .map_err(|e| db_err("import_agentskills_bundle.commit", &e))?;
    Ok(Json(json!({
        "ok": true,
        "standard": "agentskills.io",
        "dry_run": dry_run,
        "overwrite": overwrite,
        "attempted": attempted,
        "imported": imported,
        "rejected": rejected
    })))
}

fn split_skill_frontmatter(raw: &str) -> (Option<String>, String) {
    let s = raw.trim_start();
    if !s.starts_with("---") {
        return (None, raw.to_string());
    }
    let rest = &s[3..];
    let Some(end) = rest.find("\n---") else {
        return (None, raw.to_string());
    };
    let yaml_part = rest[..end].trim().to_string();
    let body = rest[end + 4..].trim_start().to_string();
    (Some(yaml_part), body)
}

fn parse_agentskill_file(raw: &str) -> (AgentSkillFrontmatter, String) {
    let (yaml, body) = split_skill_frontmatter(raw);
    let fm = yaml
        .as_deref()
        .and_then(|y| serde_yaml::from_str::<AgentSkillFrontmatter>(y).ok())
        .unwrap_or_default();
    (fm, body)
}

fn derive_skill_name(slug: &str, fm: &AgentSkillFrontmatter) -> String {
    fm.name
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .or_else(|| fm.title.as_deref().map(str::trim).filter(|s| !s.is_empty()))
        .map(|s| s.to_string())
        .unwrap_or_else(|| slug.rsplit('/').next().unwrap_or("skill").replace('-', " "))
}

fn derive_skill_description(body: &str, fm: &AgentSkillFrontmatter) -> String {
    fm.description
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .or_else(|| {
            fm.summary
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
        })
        .map(|s| s.to_string())
        .unwrap_or_else(|| {
            body.lines()
                .map(str::trim)
                .find(|l| !l.is_empty() && !l.starts_with('#'))
                .unwrap_or("Imported AgentSkill from filesystem")
                .to_string()
        })
}

fn expand_tilde(input: &str) -> PathBuf {
    let trimmed = input.trim();
    if let Some(rest) = trimmed.strip_prefix("~/") {
        if let Ok(home) = std::env::var("HOME") {
            return PathBuf::from(home).join(rest);
        }
    }
    PathBuf::from(trimmed)
}

fn build_agentskill_body_with_meta(fm: &AgentSkillFrontmatter, body: &str) -> String {
    let meta = json!({
        "license": fm.license,
        "compatibility": fm.compatibility,
        "metadata": fm.metadata,
        "allowed_tools": fm.allowed_tools
    });
    let has_meta = meta
        .as_object()
        .map(|m| {
            m.get("license").and_then(Value::as_str).is_some()
                || m.get("compatibility").and_then(Value::as_str).is_some()
                || m.get("allowed_tools").and_then(Value::as_str).is_some()
                || m.get("metadata")
                    .and_then(Value::as_object)
                    .map(|x| !x.is_empty())
                    .unwrap_or(false)
        })
        .unwrap_or(false);
    if has_meta {
        format!("<!-- hsm-agentskills-meta {} -->\n\n{}", meta, body.trim())
    } else {
        body.trim().to_string()
    }
}

fn skill_category_from_slug(slug: &str) -> String {
    slug.split('/')
        .next()
        .unwrap_or("uncategorized")
        .trim()
        .to_ascii_lowercase()
}

async fn import_agentskills_from_fs(
    State(st): State<ConsoleState>,
    Path(company_id): Path<Uuid>,
    headers: HeaderMap,
    Extension(admission): Extension<super::http_api::VerifiedMutationAdmission>,
    Json(body): Json<ImportAgentSkillsFromFsBody>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let Some(ref pool) = st.company_db else {
        return Err(no_db());
    };
    verify_company(pool, company_id).await?;

    let dry_run = body.dry_run.unwrap_or(false);
    let overwrite = body.overwrite.unwrap_or(true);
    let include_env_roots = body.include_env_roots.unwrap_or(true);
    let source_tag = body
        .source_tag
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("agentskills_fs")
        .to_ascii_lowercase();
    let source = body
        .pack
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(|pack| format!("{source_tag}:{pack}"))
        .unwrap_or_else(|| source_tag.clone());

    let mut roots = Vec::<PathBuf>::new();
    if let Some(explicit) = body.roots.as_ref() {
        for raw in explicit {
            let p = expand_tilde(raw);
            if !p.as_os_str().is_empty() {
                roots.push(p);
            }
        }
    }
    if include_env_roots {
        roots.extend(external_skill_dir_roots_from_env());
    }
    if roots.is_empty() {
        return Err((
            StatusCode::BAD_REQUEST,
            Json(
                json!({"error":"roots required (or set include_env_roots=true with HSM_SKILL_EXTERNAL_DIRS)"}),
            ),
        ));
    }

    let mut scanned_roots = Vec::<String>::new();
    let mut missing_roots = Vec::<String>::new();
    let mut discovered_files = 0usize;
    let mut by_slug = std::collections::BTreeMap::<String, PathBuf>::new();
    for root in &roots {
        if !root.is_dir() {
            missing_roots.push(root.to_string_lossy().to_string());
            continue;
        }
        scanned_roots.push(root.to_string_lossy().to_string());
        if let Ok(entries) = enumerate_skill_md_under_root(root) {
            for (slug, path) in entries {
                discovered_files += 1;
                if slug.trim().is_empty() {
                    continue;
                }
                by_slug.entry(slug).or_insert(path);
            }
        }
    }

    let mut attempted = 0usize;
    let mut imported = 0usize;
    let mut rejected = 0usize;
    let mut categories = std::collections::BTreeMap::<String, usize>::new();
    admission.require_company(company_id)?;
    let mut tx = pool
        .begin()
        .await
        .map_err(|e| db_err("import_agentskills_from_fs.begin", &e))?;
    super::http_api::lock_mutation_authority_tx(
        &mut tx,
        company_id,
        super::work_package_governance::SCOPE_TOOLS,
    )
    .await?;
    let (actor, _) = super::http_api::revalidate_mutation_admission_tx(
        &mut tx,
        &headers,
        &admission,
        super::work_package_governance::SCOPE_TOOLS,
    )
    .await?;

    for (slug, path) in &by_slug {
        let raw = match std::fs::read_to_string(path) {
            Ok(v) => v,
            Err(_) => {
                rejected += 1;
                continue;
            }
        };
        let (fm, body_md_raw) = parse_agentskill_file(&raw);
        let body_md = build_agentskill_body_with_meta(&fm, &body_md_raw);
        if body_md.trim().is_empty() {
            rejected += 1;
            continue;
        }
        let name = derive_skill_name(slug, &fm);
        let description = derive_skill_description(&body_md, &fm);
        attempted += 1;
        *categories
            .entry(skill_category_from_slug(slug))
            .or_insert(0) += 1;
        if dry_run {
            continue;
        }
        let skill_path = path.to_string_lossy().to_string();
        let result = if overwrite {
            sqlx::query(
                r#"INSERT INTO company_skills (company_id, slug, name, description, body, skill_path, source)
                   VALUES ($1, $2, $3, $4, $5, $6, $7)
                   ON CONFLICT (company_id, slug) DO UPDATE
                   SET name = EXCLUDED.name,
                       description = EXCLUDED.description,
                       body = EXCLUDED.body,
                       skill_path = EXCLUDED.skill_path,
                       source = EXCLUDED.source,
                       updated_at = NOW()"#,
            )
            .bind(company_id)
            .bind(slug)
            .bind(name)
            .bind(description)
            .bind(body_md)
            .bind(skill_path)
            .bind(&source)
            .execute(&mut *tx)
            .await
        } else {
            sqlx::query(
                r#"INSERT INTO company_skills (company_id, slug, name, description, body, skill_path, source)
                   VALUES ($1, $2, $3, $4, $5, $6, $7)
                   ON CONFLICT (company_id, slug) DO NOTHING"#,
            )
            .bind(company_id)
            .bind(slug)
            .bind(name)
            .bind(description)
            .bind(body_md)
            .bind(skill_path)
            .bind(&source)
            .execute(&mut *tx)
            .await
        };
        result.map_err(|e| db_err("import_agentskills_from_fs.upsert", &e))?;
        imported += 1;
    }

    let _ = sqlx::query(
        r#"INSERT INTO governance_events (company_id, actor, action, subject_type, subject_id, payload, severity)
           VALUES ($1, $2, 'import_agentskills_from_fs', 'company', $3, $4, 'info')"#,
    )
    .bind(company_id)
    .bind(&actor)
    .bind(company_id.to_string())
    .bind(SqlxJson(json!({
        "dry_run": dry_run,
        "overwrite": overwrite,
        "source": source,
        "roots_scanned": scanned_roots,
        "roots_missing": missing_roots,
        "discovered_files": discovered_files,
        "unique_slugs": by_slug.len(),
        "attempted": attempted,
        "imported": imported,
        "rejected": rejected,
        "categories": categories
    })))
    .execute(&mut *tx)
    .await
    .map_err(|e| db_err("import_agentskills_from_fs.receipt", &e))?;
    tx.commit()
        .await
        .map_err(|e| db_err("import_agentskills_from_fs.commit", &e))?;

    Ok(Json(json!({
        "ok": true,
        "standard": "agentskills.io",
        "import_mode": "filesystem",
        "dry_run": dry_run,
        "overwrite": overwrite,
        "source": source,
        "roots_scanned": scanned_roots,
        "roots_missing": missing_roots,
        "discovered_files": discovered_files,
        "unique_slugs": by_slug.len(),
        "attempted": attempted,
        "imported": imported,
        "rejected": rejected,
        "categories": categories
    })))
}

async fn import_legacy_agent_data(
    State(st): State<ConsoleState>,
    Path(company_id): Path<Uuid>,
    headers: HeaderMap,
    Extension(admission): Extension<super::http_api::VerifiedMutationAdmission>,
    Json(body): Json<LegacyAgentDataImportBody>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let Some(ref pool) = st.company_db else {
        return Err(no_db());
    };
    verify_company(pool, company_id).await?;
    let source = body.source.trim().to_ascii_lowercase();
    if source.is_empty() {
        return Err((
            StatusCode::BAD_REQUEST,
            Json(json!({"error":"source is required"})),
        ));
    }
    let dry_run = body.dry_run.unwrap_or(true);
    let overwrite = body.overwrite_skills.unwrap_or(true);
    admission.require_company(company_id)?;
    let mut tx = pool
        .begin()
        .await
        .map_err(|e| db_err("import_legacy_agent_data.begin", &e))?;
    super::http_api::lock_mutation_authority_tx(
        &mut tx,
        company_id,
        super::work_package_governance::SCOPE_TOOLS,
    )
    .await?;
    let (actor, _) = super::http_api::revalidate_mutation_admission_tx(
        &mut tx,
        &headers,
        &admission,
        super::work_package_governance::SCOPE_TOOLS,
    )
    .await?;
    let mut imported_skills = 0usize;
    let mut imported_memories = 0usize;
    let mut memory_candidate_ids = Vec::new();
    if !dry_run {
        for skill in body.skills.iter() {
            let slug = skill.slug.trim().to_ascii_lowercase();
            let name = skill.name.trim().to_string();
            let body_md = skill.body.trim().to_string();
            if slug.is_empty() || name.is_empty() || body_md.is_empty() {
                continue;
            }
            let desc = skill
                .description
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .unwrap_or("Migrated skill")
                .to_string();
            let skill_source = format!("legacy_migration:{source}");
            let skill_path = format!("migration://{source}/{slug}");
            let result = if overwrite {
                sqlx::query(
                    r#"INSERT INTO company_skills (company_id, slug, name, description, body, skill_path, source)
                       VALUES ($1, $2, $3, $4, $5, $6, $7)
                       ON CONFLICT (company_id, slug) DO UPDATE
                       SET name = EXCLUDED.name,
                           description = EXCLUDED.description,
                           body = EXCLUDED.body,
                           skill_path = EXCLUDED.skill_path,
                           source = EXCLUDED.source,
                           updated_at = NOW()"#,
                )
                .bind(company_id)
                .bind(&slug)
                .bind(&name)
                .bind(desc)
                .bind(body_md)
                .bind(skill_path)
                .bind(skill_source)
                .execute(&mut *tx)
                .await
            } else {
                sqlx::query(
                    r#"INSERT INTO company_skills (company_id, slug, name, description, body, skill_path, source)
                       VALUES ($1, $2, $3, $4, $5, $6, $7)
                       ON CONFLICT (company_id, slug) DO NOTHING"#,
                )
                .bind(company_id)
                .bind(&slug)
                .bind(&name)
                .bind(desc)
                .bind(body_md)
                .bind(skill_path)
                .bind(skill_source)
                .execute(&mut *tx)
                .await
            };
            result.map_err(|e| db_err("import_legacy_agent_data.skill", &e))?;
            imported_skills += 1;
        }
        for mem in body.memories.iter() {
            let title = mem.title.trim();
            let body_text = mem.body.trim();
            if title.is_empty() || body_text.is_empty() {
                continue;
            }
            let mem_source = mem
                .source
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(|s| format!("legacy_migration:{source}:{s}"))
                .unwrap_or_else(|| format!("legacy_migration:{source}"));
            let scope = normalize_memory_scope(mem.scope.as_deref());
            let kind = normalize_memory_kind_for_import(mem.kind.as_deref());
            let mut mem_req = super::memory_arbitrator::MemoryWriteRequest::bundle_import(
                company_id,
                scope.to_string(),
                None,
                title.to_string(),
                body_text.to_string(),
                mem.tags.clone().unwrap_or_default(),
                mem_source,
                kind.to_string(),
                None,
                None,
            );
            mem_req.provenance.written_by = Some(actor.clone());
            match super::memory_arbitrator::write_memory_tx(&mut tx, &mut mem_req)
                .await
                .map_err(|e| db_err("import_legacy_agent_data.memory", &e))?
            {
                super::memory_arbitrator::MemoryWriteTxOutcome::Stored { .. } => {
                    imported_memories += 1;
                }
                super::memory_arbitrator::MemoryWriteTxOutcome::Denied { denial } => {
                    memory_candidate_ids.push(
                        super::memory_arbitrator::retain_memory_candidate_tx(&mut tx, &denial)
                            .await
                            .map_err(|e| db_err("import_legacy_agent_data.candidate", &e))?,
                    );
                }
            }
        }
        let _ = sqlx::query(
            r#"INSERT INTO governance_events (company_id, actor, action, subject_type, subject_id, payload, severity)
               VALUES ($1, $2, 'import_legacy_agent_data', 'company', $3, $4, 'info')"#,
        )
        .bind(company_id)
        .bind(&actor)
        .bind(company_id.to_string())
        .bind(SqlxJson(json!({
            "source": source,
            "skills": imported_skills,
            "memories": imported_memories,
            "memory_candidate_ids": memory_candidate_ids,
            "command_allowlist_count": body.command_allowlist.len(),
        })))
        .execute(&mut *tx)
        .await
        .map_err(|e| db_err("import_legacy_agent_data.receipt", &e))?;
    }
    tx.commit()
        .await
        .map_err(|e| db_err("import_legacy_agent_data.commit", &e))?;
    Ok(Json(json!({
        "ok": true,
        "dry_run": dry_run,
        "source": source,
        "skills_received": body.skills.len(),
        "memories_received": body.memories.len(),
        "command_allowlist_count": body.command_allowlist.len(),
        "skills_imported": imported_skills,
        "memories_imported": imported_memories,
        "memory_candidate_ids": memory_candidate_ids,
        "memories_retained_for_review": memory_candidate_ids.len()
    })))
}

async fn prune_bootstrap_skills(
    State(st): State<ConsoleState>,
    Path(company_id): Path<Uuid>,
    headers: HeaderMap,
    Extension(admission): Extension<super::http_api::VerifiedMutationAdmission>,
    Json(body): Json<PruneBootstrapSkillsBody>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let Some(ref pool) = st.company_db else {
        return Err(no_db());
    };
    verify_company(pool, company_id).await?;
    let dry_run = body.dry_run.unwrap_or(false);
    let mode = body
        .mode
        .as_deref()
        .unwrap_or("prune")
        .trim()
        .to_ascii_lowercase();
    if mode != "prune" && mode != "disable" {
        return Err((
            StatusCode::BAD_REQUEST,
            Json(json!({"error":"mode must be prune or disable"})),
        ));
    }
    let pack_norm = body
        .pack
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(|s| s.to_ascii_lowercase());
    let pack_source = pack_norm
        .as_ref()
        .map(|p| format!("hermes_bootstrap:{p}"))
        .unwrap_or_default();
    admission.require_company(company_id)?;
    let mut tx = pool
        .begin()
        .await
        .map_err(|e| db_err("prune_bootstrap_skills.begin", &e))?;
    super::http_api::lock_mutation_authority_tx(
        &mut tx,
        company_id,
        super::work_package_governance::SCOPE_TOOLS,
    )
    .await?;
    let (actor, governance) = super::http_api::revalidate_mutation_admission_tx(
        &mut tx,
        &headers,
        &admission,
        super::work_package_governance::SCOPE_TOOLS,
    )
    .await?;
    let count: i64 = if pack_norm.is_some() {
        sqlx::query_scalar(
            r#"SELECT COUNT(*) FROM company_skills
               WHERE company_id = $1 AND source = $2"#,
        )
        .bind(company_id)
        .bind(&pack_source)
        .fetch_one(&mut *tx)
        .await
        .map_err(|e| db_err("prune_bootstrap_count_pack", &e))?
    } else {
        sqlx::query_scalar(
            r#"SELECT COUNT(*) FROM company_skills
               WHERE company_id = $1
                 AND (source LIKE 'hermes_bootstrap:%'
                      OR source LIKE 'hermes_bootstrap_disabled:%')"#,
        )
        .bind(company_id)
        .fetch_one(&mut *tx)
        .await
        .map_err(|e| db_err("prune_bootstrap_count_all", &e))?
    };
    if !dry_run && count > 0 {
        if mode == "disable" {
            if pack_norm.is_some() {
                sqlx::query(
                    r#"UPDATE company_skills
                       SET source = REPLACE(source, 'hermes_bootstrap:', 'hermes_bootstrap_disabled:')
                       WHERE company_id = $1 AND source = $2"#,
                )
                .bind(company_id)
                .bind(&pack_source)
                .execute(&mut *tx)
                .await
                .map_err(|e| db_err("prune_bootstrap_disable_pack", &e))?;
            } else {
                sqlx::query(
                    r#"UPDATE company_skills
                       SET source = REPLACE(source, 'hermes_bootstrap:', 'hermes_bootstrap_disabled:')
                       WHERE company_id = $1 AND source LIKE 'hermes_bootstrap:%'"#,
                )
                .bind(company_id)
                .execute(&mut *tx)
                .await
                .map_err(|e| db_err("prune_bootstrap_disable_all", &e))?;
            }
        } else if pack_norm.is_some() {
            sqlx::query(
                r#"DELETE FROM company_skills
                   WHERE company_id = $1 AND source = $2"#,
            )
            .bind(company_id)
            .bind(&pack_source)
            .execute(&mut *tx)
            .await
            .map_err(|e| db_err("prune_bootstrap_delete_pack", &e))?;
        } else {
            sqlx::query(
                r#"DELETE FROM company_skills
                   WHERE company_id = $1
                     AND (source LIKE 'hermes_bootstrap:%'
                          OR source LIKE 'hermes_bootstrap_disabled:%')"#,
            )
            .bind(company_id)
            .execute(&mut *tx)
            .await
            .map_err(|e| db_err("prune_bootstrap_delete_all", &e))?;
        }
    }
    super::tool_catalog::record_governed_receipt_tx(
        &mut tx,
        company_id,
        &actor,
        "bootstrap_skills_pruned",
        "company",
        &company_id.to_string(),
        json!({"dry_run": dry_run, "mode": mode, "pack": pack_norm, "matched": count}),
        &governance,
    )
    .await?;
    tx.commit()
        .await
        .map_err(|e| db_err("prune_bootstrap_skills.commit", &e))?;
    Ok(Json(json!({
        "ok": true,
        "dry_run": dry_run,
        "mode": mode,
        "pack": pack_norm,
        "matched": count,
    })))
}

fn normalize_size_tier(v: &str) -> &'static str {
    match v.trim().to_ascii_lowercase().as_str() {
        "solo" | "small" | "single" => "solo",
        "team" | "smb" | "startup" => "team",
        "org" | "enterprise" | "large" => "org",
        _ => "solo",
    }
}

fn infer_business_model(company_slug: &str, display_name: &str) -> &'static str {
    let hay = format!(
        "{} {}",
        company_slug.to_ascii_lowercase(),
        display_name.to_ascii_lowercase()
    );
    if hay.contains("shop") || hay.contains("store") || hay.contains("commerce") {
        return "commerce";
    }
    if hay.contains("saas") || hay.contains("app") || hay.contains("software") {
        return "saas";
    }
    if hay.contains("media") || hay.contains("creator") || hay.contains("studio") {
        return "content";
    }
    if hay.contains("capital") || hay.contains("bank") || hay.contains("finance") {
        return "fintech";
    }
    "services"
}

fn default_channels_for_model(model: &str) -> Value {
    match model {
        "commerce" => json!(["email", "ads", "shop", "support"]),
        "saas" => json!(["email", "crm", "docs", "community"]),
        "content" => json!(["email", "video", "social", "ads"]),
        "fintech" => json!(["email", "risk", "support"]),
        _ => json!(["email", "support"]),
    }
}

async fn inferred_profile_row(
    pool: &sqlx::PgPool,
    company_id: Uuid,
) -> Result<CompanyProfileRow, (StatusCode, Json<Value>)> {
    let row: (String, String) =
        sqlx::query_as(r#"SELECT slug, display_name FROM companies WHERE id = $1"#)
            .bind(company_id)
            .fetch_optional(pool)
            .await
            .map_err(|e| db_err("inferred_profile_company", &e))?
            .ok_or((
                StatusCode::NOT_FOUND,
                Json(json!({"error":"company not found"})),
            ))?;
    let (slug, display_name) = row;
    let model = infer_business_model(&slug, &display_name);
    let agents_total: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM company_agents WHERE company_id = $1 AND status <> 'terminated'",
    )
    .bind(company_id)
    .fetch_one(pool)
    .await
    .map_err(|e| db_err("inferred_profile_agents_total", &e))?;
    let size_tier = if agents_total <= 4 {
        "solo"
    } else if agents_total <= 30 {
        "team"
    } else {
        "org"
    };
    Ok(CompanyProfileRow {
        company_id,
        industry: "general".to_string(),
        business_model: model.to_string(),
        channel_mix: SqlxJson(default_channels_for_model(model)),
        compliance_level: "standard".to_string(),
        size_tier: size_tier.to_string(),
        inferred: true,
        profile_source: "system_inference".to_string(),
        metadata: SqlxJson(json!({
            "inferred_from": { "slug": slug, "display_name": display_name, "agents_total": agents_total }
        })),
        created_at: chrono::Utc::now().to_rfc3339(),
        updated_at: chrono::Utc::now().to_rfc3339(),
    })
}

async fn get_company_profile(
    State(st): State<ConsoleState>,
    Path(company_id): Path<Uuid>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let Some(ref pool) = st.company_db else {
        return Err(no_db());
    };
    verify_company(pool, company_id).await?;
    let stored = sqlx::query_as::<_, CompanyProfileRow>(
        r#"SELECT company_id, industry, business_model, channel_mix, compliance_level, size_tier,
                  inferred, profile_source, metadata, created_at::text, updated_at::text
           FROM company_profiles
           WHERE company_id = $1"#,
    )
    .bind(company_id)
    .fetch_optional(pool)
    .await
    .map_err(|e| db_err("get_company_profile", &e))?;
    let profile = match stored {
        Some(p) => p,
        None => inferred_profile_row(pool, company_id).await?,
    };
    Ok(Json(json!({ "profile": profile })))
}

async fn put_company_profile(
    State(st): State<ConsoleState>,
    Path(company_id): Path<Uuid>,
    headers: HeaderMap,
    Extension(admission): Extension<super::http_api::VerifiedMutationAdmission>,
    Json(body): Json<PutCompanyProfileBody>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let Some(ref pool) = st.company_db else {
        return Err(no_db());
    };
    verify_company(pool, company_id).await?;
    let infer_defaults = body.infer_defaults.unwrap_or(false);
    let inferred = inferred_profile_row(pool, company_id).await?;
    let mut tx = pool.begin().await.map_err(|error| {
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "error": error.to_string() })),
        )
    })?;
    admission.require_company(company_id)?;
    super::http_api::lock_mutation_authority_tx(
        &mut tx,
        company_id,
        super::work_package_governance::SCOPE_POLICY,
    )
    .await?;
    let (actor, governance) = super::http_api::revalidate_mutation_admission_tx(
        &mut tx,
        &headers,
        &admission,
        super::work_package_governance::SCOPE_POLICY,
    )
    .await?;
    let row = sqlx::query_as::<_, CompanyProfileRow>(
        r#"INSERT INTO company_profiles
              (company_id, industry, business_model, channel_mix, compliance_level, size_tier, inferred, profile_source, metadata)
           VALUES
              ($1,$2,$3,$4::jsonb,$5,$6,$7,$8,$9::jsonb)
           ON CONFLICT (company_id) DO UPDATE
              SET industry = EXCLUDED.industry,
                  business_model = EXCLUDED.business_model,
                  channel_mix = EXCLUDED.channel_mix,
                  compliance_level = EXCLUDED.compliance_level,
                  size_tier = EXCLUDED.size_tier,
                  inferred = EXCLUDED.inferred,
                  profile_source = EXCLUDED.profile_source,
                  metadata = EXCLUDED.metadata,
                  updated_at = NOW()
           RETURNING company_id, industry, business_model, channel_mix, compliance_level, size_tier,
                     inferred, profile_source, metadata, created_at::text, updated_at::text"#,
    )
    .bind(company_id)
    .bind(
        body.industry
            .as_deref()
            .filter(|_| !infer_defaults)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or(&inferred.industry),
    )
    .bind(
        body.business_model
            .as_deref()
            .filter(|_| !infer_defaults)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or(&inferred.business_model),
    )
    .bind(SqlxJson(
        body.channel_mix
            .filter(|_| !infer_defaults)
            .unwrap_or_else(|| inferred.channel_mix.0.clone()),
    ))
    .bind(
        body.compliance_level
            .as_deref()
            .filter(|_| !infer_defaults)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or(&inferred.compliance_level),
    )
    .bind(normalize_size_tier(
        body.size_tier
            .as_deref()
            .filter(|_| !infer_defaults)
            .unwrap_or(&inferred.size_tier),
    ))
    .bind(body.inferred.unwrap_or(infer_defaults || inferred.inferred))
    .bind(
        body.profile_source
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or(if infer_defaults {
                "system_inference"
            } else {
                "operator_override"
            }),
    )
    .bind(SqlxJson(
        body.metadata
            .filter(|_| !infer_defaults)
            .unwrap_or_else(|| inferred.metadata.0.clone()),
    ))
    .fetch_one(&mut *tx)
    .await
    .map_err(|e| db_err("put_company_profile", &e))?;
    super::tool_catalog::record_governed_receipt_tx(
        &mut tx,
        company_id,
        &actor,
        "company_profile_upserted",
        "company_profile",
        &company_id.to_string(),
        json!({
            "profile_source": row.profile_source,
            "inferred": row.inferred,
        }),
        &governance,
    )
    .await?;
    tx.commit().await.map_err(|error| {
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "error": error.to_string() })),
        )
    })?;
    Ok(Json(json!({ "profile": row })))
}

#[derive(Debug, Deserialize, Default)]
struct PutDocumentProfileBody {
    document_profile: Value,
}

fn document_profile_response(company_id: Uuid, profile: Value, source: &str) -> Value {
    json!({
        "schema": DOCUMENT_PROFILE_RESPONSE_SCHEMA,
        "company_id": company_id,
        "document_profile": profile,
        "document_profile_source": source,
        "metadata_key": DOCUMENT_BRAND_PROFILE_METADATA_KEY,
    })
}

async fn get_document_profile(
    State(st): State<ConsoleState>,
    Path(company_id): Path<Uuid>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let Some(ref pool) = st.company_db else {
        return Err(no_db());
    };
    verify_company(pool, company_id).await?;
    let company: (String, SqlxJson<Value>) =
        sqlx::query_as("SELECT display_name, metadata FROM companies WHERE id = $1")
            .bind(company_id)
            .fetch_optional(pool)
            .await
            .map_err(|e| db_err("get_document_profile_company", &e))?
            .ok_or((
                StatusCode::NOT_FOUND,
                Json(json!({ "error": "company not found" })),
            ))?;
    let (company_display_name, company_metadata) = company;
    let stored: Option<(SqlxJson<Value>,)> =
        sqlx::query_as("SELECT metadata FROM company_profiles WHERE company_id = $1")
            .bind(company_id)
            .fetch_optional(pool)
            .await
            .map_err(|e| db_err("get_document_profile", &e))?;
    let (profile, source) = resolve_document_brand_profile_for_company(
        stored.as_ref().map(|row| row.0.as_ref()),
        Some(company_display_name.as_str()),
        Some(&company_metadata.0),
    );
    Ok(Json(document_profile_response(company_id, profile, source)))
}

async fn put_document_profile(
    State(st): State<ConsoleState>,
    Path(company_id): Path<Uuid>,
    headers: HeaderMap,
    Extension(admission): Extension<super::http_api::VerifiedMutationAdmission>,
    Json(body): Json<PutDocumentProfileBody>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let Some(ref pool) = st.company_db else {
        return Err(no_db());
    };
    verify_company(pool, company_id).await?;
    if let Err(error) = validate_document_brand_profile(&body.document_profile) {
        return Err((
            StatusCode::BAD_REQUEST,
            Json(json!({ "error": "invalid_document_profile", "details": error })),
        ));
    }
    let profile = profile_with_resolution_source(body.document_profile, "company_override");
    let mut tx = pool
        .begin()
        .await
        .map_err(|e| db_err("put_document_profile.begin", &e))?;
    admission.require_company(company_id)?;
    super::http_api::lock_mutation_authority_tx(
        &mut tx,
        company_id,
        super::work_package_governance::SCOPE_POLICY,
    )
    .await?;
    let (actor, governance) = super::http_api::revalidate_mutation_admission_tx(
        &mut tx,
        &headers,
        &admission,
        super::work_package_governance::SCOPE_POLICY,
    )
    .await?;
    let existing_metadata: Option<SqlxJson<Value>> = sqlx::query_scalar(
        "SELECT metadata FROM company_profiles WHERE company_id = $1 FOR UPDATE",
    )
    .bind(company_id)
    .fetch_optional(&mut *tx)
    .await
    .map_err(|e| db_err("put_document_profile.read_metadata", &e))?;
    let metadata = match existing_metadata
        .map(|value| value.0)
        .unwrap_or_else(|| json!({}))
    {
        Value::Object(mut object) => {
            object.insert(
                DOCUMENT_BRAND_PROFILE_METADATA_KEY.to_string(),
                profile.clone(),
            );
            Value::Object(object)
        }
        legacy => json!({
            "legacy_metadata": legacy,
            DOCUMENT_BRAND_PROFILE_METADATA_KEY: profile.clone(),
        }),
    };
    sqlx::query(
        r#"INSERT INTO company_profiles
              (company_id, metadata, inferred, profile_source)
           VALUES ($1, $2::jsonb, false, 'operator_override')
           ON CONFLICT (company_id) DO UPDATE
              SET metadata = EXCLUDED.metadata,
                  updated_at = NOW()"#,
    )
    .bind(company_id)
    .bind(SqlxJson(metadata))
    .execute(&mut *tx)
    .await
    .map_err(|e| db_err("put_document_profile.upsert", &e))?;
    super::tool_catalog::record_governed_receipt_tx(
        &mut tx,
        company_id,
        &actor,
        "company_document_profile_upserted",
        "company_document_profile",
        &company_id.to_string(),
        json!({
            "schema": DOCUMENT_BRAND_PROFILE_SCHEMA,
            "profile_id": profile.get("profile_id"),
            "profile_source": "company_override",
        }),
        &governance,
    )
    .await?;
    tx.commit()
        .await
        .map_err(|e| db_err("put_document_profile.commit", &e))?;
    Ok(Json(document_profile_response(
        company_id,
        profile,
        "company_override",
    )))
}

async fn get_workflow_packs(
    State(st): State<ConsoleState>,
    Path(company_id): Path<Uuid>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let Some(ref pool) = st.company_db else {
        return Err(no_db());
    };
    verify_company(pool, company_id).await?;
    let profile = match sqlx::query_as::<_, CompanyProfileRow>(
        r#"SELECT company_id, industry, business_model, channel_mix, compliance_level, size_tier,
                  inferred, profile_source, metadata, created_at::text, updated_at::text
           FROM company_profiles
           WHERE company_id = $1"#,
    )
    .bind(company_id)
    .fetch_optional(pool)
    .await
    .map_err(|e| db_err("get_workflow_packs_profile", &e))?
    {
        Some(p) => p,
        None => inferred_profile_row(pool, company_id).await?,
    };
    let model = profile.business_model.as_str();
    let size = profile.size_tier.as_str();
    let automation = match size {
        "org" => "semi_auto",
        "team" => "assisted_auto",
        _ => "approval_first",
    };
    let mut packs = vec![
        json!({"key":"email_ops","label":"Email Ops","default_risk":"medium","automation_limit":automation}),
        json!({"key":"support_triage","label":"Support Triage","default_risk":"low","automation_limit":automation}),
        json!({"key":"finance_ops","label":"Finance Ops","default_risk":"high","automation_limit":"approval_first"}),
    ];
    if model == "commerce" || model == "content" {
        packs.push(json!({"key":"growth_campaigns","label":"Growth Campaigns","default_risk":"medium","automation_limit":automation}));
    }
    if model == "commerce" {
        packs.push(json!({"key":"fulfillment_recovery","label":"Fulfillment Recovery","default_risk":"medium","automation_limit":automation}));
    }
    Ok(Json(json!({
        "company_id": company_id,
        "profile": profile,
        "workflow_packs": packs
    })))
}

async fn get_browser_providers(
    State(st): State<ConsoleState>,
    Path(company_id): Path<Uuid>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let Some(ref pool) = st.company_db else {
        return Err(no_db());
    };
    verify_company(pool, company_id).await?;

    let creds: Vec<(String, String)> = sqlx::query_as(
        "SELECT provider_key, masked_preview FROM company_credentials WHERE company_id = $1",
    )
    .bind(company_id)
    .fetch_all(pool)
    .await
    .map_err(|e| db_err("get_browser_providers", &e))?;
    let by_provider = creds
        .into_iter()
        .collect::<std::collections::HashMap<String, String>>();

    let firecrawl_base = std::env::var("FIRECRAWL_API_URL")
        .ok()
        .filter(|s| !s.trim().is_empty())
        .or_else(|| std::env::var("FIRECRAWL_API_BASE").ok())
        .unwrap_or_else(|| "https://api.firecrawl.dev/v1".to_string());
    let browser_use_base = std::env::var("BROWSER_USE_API_BASE")
        .ok()
        .filter(|s| !s.trim().is_empty())
        .unwrap_or_else(|| "https://api.browser-use.com/v1".to_string());

    Ok(Json(json!({
        "providers": [
            {
                "key": "firecrawl",
                "label": "Firecrawl Cloud",
                "kind": "cloud-browser-extract",
                "configured": by_provider.contains_key("firecrawl") || std::env::var("FIRECRAWL_API_KEY").ok().is_some(),
                "credential_preview": by_provider.get("firecrawl").cloned(),
                "api_base": firecrawl_base,
            },
            {
                "key": "browserbase",
                "label": "Browserbase",
                "kind": "cloud-browser-automation",
                "configured": by_provider.contains_key("browserbase") || std::env::var("BROWSERBASE_API_KEY").ok().is_some(),
                "credential_preview": by_provider.get("browserbase").cloned(),
                "api_base": "https://www.browserbase.com/v1",
            },
            {
                "key": "browser_use",
                "label": "Browser Use",
                "kind": "browser-provider",
                "configured": by_provider.contains_key("browser_use") || std::env::var("BROWSER_USE_API_KEY").ok().is_some(),
                "credential_preview": by_provider.get("browser_use").cloned(),
                "api_base": browser_use_base,
            },
            {
                "key": "xai",
                "label": "xAI",
                "kind": "llm-provider",
                "configured": by_provider.contains_key("xai") || std::env::var("XAI_API_KEY").ok().is_some(),
                "credential_preview": by_provider.get("xai").cloned(),
                "api_base": std::env::var("XAI_BASE_URL").ok().unwrap_or_else(|| "https://api.x.ai/v1".to_string()),
                "prompt_cache_enabled": std::env::var("HSM_XAI_PROMPT_CACHE").ok().as_deref() == Some("1"),
                "thinking_prefill_enabled": std::env::var("HSM_XAI_THINKING_PREFILL").ok().map(|s| !s.trim().is_empty()).unwrap_or(false),
            }
        ]
    })))
}

async fn list_connectors(
    State(st): State<ConsoleState>,
    Path(company_id): Path<Uuid>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let Some(ref pool) = st.company_db else {
        return Err(no_db());
    };
    verify_company(pool, company_id).await?;
    let rows = sqlx::query_as::<_, CompanyConnectorRow>(
        r#"SELECT id, company_id, connector_key, label, provider_key, base_url, auth_mode,
                  credential_provider_key, policy, status, last_success_at, last_failure_at, last_error,
                  metadata, created_at::text, updated_at::text
           FROM company_connectors
           WHERE company_id = $1
           ORDER BY lower(connector_key)"#,
    )
    .bind(company_id)
    .fetch_all(pool)
    .await
    .map_err(|e| db_err("list_connectors", &e))?;
    Ok(Json(json!({ "connectors": rows })))
}

async fn upsert_connector(
    State(st): State<ConsoleState>,
    Path(company_id): Path<Uuid>,
    headers: HeaderMap,
    Extension(admission): Extension<super::http_api::VerifiedMutationAdmission>,
    Json(body): Json<UpsertConnectorBody>,
) -> Result<(StatusCode, Json<Value>), (StatusCode, Json<Value>)> {
    let Some(ref pool) = st.company_db else {
        return Err(no_db());
    };
    verify_company(pool, company_id).await?;
    let connector_key = body.connector_key.trim().to_ascii_lowercase();
    let provider_key = body.provider_key.trim().to_ascii_lowercase();
    if connector_key.is_empty() || provider_key.is_empty() {
        return Err((
            StatusCode::BAD_REQUEST,
            Json(json!({"error":"connector_key and provider_key required"})),
        ));
    }
    let auth_mode = body
        .auth_mode
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("api_key");
    let mut tx = pool.begin().await.map_err(|error| {
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "error": error.to_string() })),
        )
    })?;
    admission.require_company(company_id)?;
    super::http_api::lock_mutation_authority_tx(
        &mut tx,
        company_id,
        super::work_package_governance::SCOPE_CONNECTORS,
    )
    .await?;
    let (actor, governance) = super::http_api::revalidate_mutation_admission_tx(
        &mut tx,
        &headers,
        &admission,
        super::work_package_governance::SCOPE_CONNECTORS,
    )
    .await?;
    let row = sqlx::query_as::<_, CompanyConnectorRow>(
        r#"INSERT INTO company_connectors
              (company_id, connector_key, label, provider_key, base_url, auth_mode, credential_provider_key, policy, metadata, status)
           VALUES
              ($1,$2,$3,$4,$5,$6,$7,$8::jsonb,$9::jsonb,'configured')
           ON CONFLICT (company_id, connector_key) DO UPDATE
              SET label = EXCLUDED.label,
                  provider_key = EXCLUDED.provider_key,
                  base_url = EXCLUDED.base_url,
                  auth_mode = EXCLUDED.auth_mode,
                  credential_provider_key = EXCLUDED.credential_provider_key,
                  policy = EXCLUDED.policy,
                  metadata = EXCLUDED.metadata,
                  updated_at = NOW()
           RETURNING id, company_id, connector_key, label, provider_key, base_url, auth_mode,
                     credential_provider_key, policy, status, last_success_at, last_failure_at, last_error,
                     metadata, created_at::text, updated_at::text"#,
    )
    .bind(company_id)
    .bind(&connector_key)
    .bind(body.label.as_deref().unwrap_or(&connector_key))
    .bind(&provider_key)
    .bind(body.base_url.as_deref())
    .bind(auth_mode)
    .bind(body.credential_provider_key.as_deref().map(|s| s.trim().to_ascii_lowercase()))
    .bind(SqlxJson(body.policy.unwrap_or_else(|| json!({}))))
    .bind(SqlxJson(body.metadata.unwrap_or_else(|| json!({}))))
    .fetch_one(&mut *tx)
    .await
    .map_err(|e| db_err("upsert_connector", &e))?;
    super::tool_catalog::record_governed_receipt_tx(
        &mut tx,
        company_id,
        &actor,
        "connector_upserted",
        "connector",
        &row.id.to_string(),
        json!({
            "connector_key": row.connector_key,
            "provider_key": row.provider_key,
            "status": row.status,
        }),
        &governance,
    )
    .await?;
    tx.commit().await.map_err(|error| {
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "error": error.to_string() })),
        )
    })?;
    Ok((StatusCode::CREATED, Json(json!({ "connector": row }))))
}

async fn patch_connector(
    State(st): State<ConsoleState>,
    Path((company_id, connector_id)): Path<(Uuid, Uuid)>,
    headers: HeaderMap,
    Extension(admission): Extension<super::http_api::VerifiedMutationAdmission>,
    Json(body): Json<PatchConnectorBody>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let Some(ref pool) = st.company_db else {
        return Err(no_db());
    };
    verify_company(pool, company_id).await?;
    admission.require_company(company_id)?;
    let mut tx = pool
        .begin()
        .await
        .map_err(|e| db_err("patch_connector.begin", &e))?;
    super::http_api::lock_mutation_authority_tx(
        &mut tx,
        company_id,
        super::work_package_governance::SCOPE_CONNECTORS,
    )
    .await?;
    let (actor, governance) = super::http_api::revalidate_mutation_admission_tx(
        &mut tx,
        &headers,
        &admission,
        super::work_package_governance::SCOPE_CONNECTORS,
    )
    .await?;
    let row = sqlx::query_as::<_, CompanyConnectorRow>(
        r#"UPDATE company_connectors
           SET status = COALESCE($3, status),
               last_error = COALESCE($4, last_error),
               policy = COALESCE($5::jsonb, policy),
               metadata = COALESCE($6::jsonb, metadata),
               last_success_at = CASE WHEN $3 = 'healthy' THEN NOW() ELSE last_success_at END,
               last_failure_at = CASE WHEN $3 = 'error' THEN NOW() ELSE last_failure_at END,
               updated_at = NOW()
           WHERE company_id = $1 AND id = $2
           RETURNING id, company_id, connector_key, label, provider_key, base_url, auth_mode,
                     credential_provider_key, policy, status, last_success_at, last_failure_at, last_error,
                     metadata, created_at::text, updated_at::text"#,
    )
    .bind(company_id)
    .bind(connector_id)
    .bind(body.status.as_deref())
    .bind(body.last_error.as_deref())
    .bind(body.policy.map(SqlxJson))
    .bind(body.metadata.map(SqlxJson))
    .fetch_optional(&mut *tx)
    .await
    .map_err(|e| db_err("patch_connector", &e))?;
    let Some(connector) = row else {
        return Err((
            StatusCode::NOT_FOUND,
            Json(json!({ "error": "connector not found" })),
        ));
    };
    super::tool_catalog::record_governed_receipt_tx(
        &mut tx,
        company_id,
        &actor,
        "connector_patched",
        "connector",
        &connector_id.to_string(),
        json!({"status": connector.status}),
        &governance,
    )
    .await?;
    tx.commit()
        .await
        .map_err(|e| db_err("patch_connector.commit", &e))?;
    Ok(Json(json!({ "connector": connector })))
}

async fn list_connector_templates(
    State(st): State<ConsoleState>,
    Query(q): Query<ConnectorTemplateQuery>,
) -> Json<Value> {
    let profile = if let (Some(pool), Some(company_id)) = (st.company_db.as_ref(), q.company_id) {
        sqlx::query_as::<_, CompanyProfileRow>(
            r#"SELECT company_id, industry, business_model, channel_mix, compliance_level, size_tier,
                      inferred, profile_source, metadata, created_at::text, updated_at::text
               FROM company_profiles
               WHERE company_id = $1"#,
        )
        .bind(company_id)
        .fetch_optional(pool)
        .await
        .ok()
        .flatten()
    } else {
        None
    };
    let size_tier = profile
        .as_ref()
        .map(|p| p.size_tier.as_str())
        .unwrap_or("solo");
    let business_model = profile
        .as_ref()
        .map(|p| p.business_model.as_str())
        .unwrap_or("services");
    let recommend = |category: &str, key: &str| -> &'static str {
        if category == "email" {
            return "must_have";
        }
        if size_tier == "solo" && category == "dev" {
            return "deferred";
        }
        if business_model == "commerce" && (category == "growth" || key.contains("ads")) {
            return "must_have";
        }
        if business_model == "content" && category == "video" {
            return "must_have";
        }
        "optional"
    };
    let mut rows = vec![
        // ── API-key / bearer connectors ──────────────────────────────────────
        json!({"key":"github","label":"GitHub","category":"dev","provider_key":"github","auth_mode":"bearer","native_runtime":"http", "recommendation": recommend("dev","github")}),
        json!({"key":"slack","label":"Slack","category":"comms","provider_key":"slack","auth_mode":"bearer","native_runtime":"mcp_or_http", "recommendation": recommend("comms","slack")}),
        json!({"key":"notion","label":"Notion","category":"knowledge","provider_key":"notion","auth_mode":"bearer","native_runtime":"mcp_or_http", "recommendation": recommend("knowledge","notion")}),
        json!({"key":"stripe","label":"Stripe","category":"finance","provider_key":"stripe","auth_mode":"bearer","native_runtime":"http", "recommendation": recommend("finance","stripe")}),
        json!({"key":"meta_ads","label":"Meta Ads","category":"growth","provider_key":"meta_ads","auth_mode":"bearer","native_runtime":"http", "recommendation": recommend("growth","meta_ads")}),
        json!({"key":"vimeo","label":"Vimeo","category":"video","provider_key":"vimeo","auth_mode":"bearer","native_runtime":"http", "recommendation": recommend("video","vimeo")}),
        // ── Email connectors ─────────────────────────────────────────────────
        json!({"key":"gmail_business","label":"Gmail","category":"email","provider_key":"gmail","auth_mode":"oauth2","native_runtime":"executor_mcp",
               "executor_namespace":"google_gmail","discovery_url":"https://www.googleapis.com/discovery/v1/apis/gmail/v1/rest",
               "recommendation": recommend("email","gmail_business")}),
        json!({"key":"microsoft_365_mail","label":"Microsoft 365 Mail","category":"email","provider_key":"microsoft_graph","auth_mode":"oauth2","native_runtime":"executor_mcp",
               "executor_namespace":"microsoft_mail","recommendation": recommend("email","microsoft_365_mail")}),
        json!({"key":"imap_smtp","label":"IMAP/SMTP","category":"email","provider_key":"imap_smtp","auth_mode":"password","native_runtime":"http", "recommendation": recommend("email","imap_smtp")}),
        // ── Google Workspace (Executor + Google Discovery) ───────────────────
        json!({"key":"google_drive","label":"Google Drive","category":"storage","provider_key":"google_drive","auth_mode":"oauth2","native_runtime":"executor_mcp",
               "executor_namespace":"google_drive","discovery_url":"https://www.googleapis.com/discovery/v1/apis/drive/v3/rest",
               "recommendation": recommend("storage","google_drive")}),
        json!({"key":"google_calendar","label":"Google Calendar","category":"productivity","provider_key":"google_calendar","auth_mode":"oauth2","native_runtime":"executor_mcp",
               "executor_namespace":"google_calendar","discovery_url":"https://www.googleapis.com/discovery/v1/apis/calendar/v3/rest",
               "recommendation": recommend("productivity","google_calendar")}),
        json!({"key":"google_sheets","label":"Google Sheets","category":"productivity","provider_key":"google_sheets","auth_mode":"oauth2","native_runtime":"executor_mcp",
               "executor_namespace":"google_sheets","discovery_url":"https://sheets.googleapis.com/$discovery/rest?version=v4",
               "recommendation": recommend("productivity","google_sheets")}),
        json!({"key":"google_docs","label":"Google Docs","category":"productivity","provider_key":"google_docs","auth_mode":"oauth2","native_runtime":"executor_mcp",
               "executor_namespace":"google_docs","discovery_url":"https://docs.googleapis.com/$discovery/rest?version=v1",
               "recommendation": recommend("productivity","google_docs")}),
        json!({"key":"google_slides","label":"Google Slides","category":"productivity","provider_key":"google_slides","auth_mode":"oauth2","native_runtime":"executor_mcp",
               "executor_namespace":"google_slides","discovery_url":"https://slides.googleapis.com/$discovery/rest?version=v1",
               "recommendation": recommend("productivity","google_slides")}),
        // ── Growth & video (OAuth, Executor-routed) ──────────────────────────
        json!({"key":"google_ads","label":"Google Ads","category":"growth","provider_key":"google_ads","auth_mode":"oauth2","native_runtime":"executor_mcp",
               "executor_namespace":"google_ads","discovery_url":"https://www.googleapis.com/discovery/v1/apis/adwords/v201809/rest",
               "recommendation": recommend("growth","google_ads")}),
        json!({"key":"google_analytics","label":"Google Analytics","category":"growth","provider_key":"google_analytics","auth_mode":"oauth2","native_runtime":"executor_mcp",
               "executor_namespace":"google_analytics","discovery_url":"https://www.googleapis.com/discovery/v1/apis/analytics/v3/rest",
               "recommendation": recommend("growth","google_analytics")}),
        json!({"key":"youtube","label":"YouTube","category":"video","provider_key":"youtube","auth_mode":"oauth2","native_runtime":"executor_mcp",
               "executor_namespace":"google_youtube_data","discovery_url":"https://www.googleapis.com/discovery/v1/apis/youtube/v3/rest",
               "recommendation": recommend("video","youtube")}),
        json!({"key":"tiktok_ads","label":"TikTok Ads","category":"growth","provider_key":"tiktok_ads","auth_mode":"oauth2","native_runtime":"http", "recommendation": recommend("growth","tiktok_ads")}),
        // ── Generic / custom ─────────────────────────────────────────────────
        json!({"key":"openapi","label":"Generic OpenAPI","category":"generic","provider_key":"openapi","auth_mode":"api_key","native_runtime":"tool_source", "recommendation": recommend("generic","openapi")}),
    ];

    // Account sign-in and its reviewed tool coverage share one identity list.
    for mut app in super::account_connectors::catalog_templates() {
        let key = app["key"].as_str().unwrap_or_default();
        let category = app["category"].as_str().unwrap_or("generic");
        app["recommendation"] = json!(recommend(category, key));
        if let Some(existing) = rows.iter_mut().find(|row| row["key"] == app["key"]) {
            *existing = app;
        } else {
            rows.push(app);
        }
    }

    // Append Google Discovery templates from executor_bridge (deduplication by key)
    {
        let existing_keys: std::collections::HashSet<String> = rows
            .iter()
            .filter_map(|r| r.get("key").and_then(|v| v.as_str()).map(|s| s.to_string()))
            .collect();
        for mut t in super::executor_bridge::google_discovery_templates() {
            let key = t
                .get("key")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .to_string();
            if existing_keys.contains(&key) {
                continue;
            }
            // Inject recommendation
            let cat = t
                .get("category")
                .and_then(|v| v.as_str())
                .unwrap_or("generic")
                .to_string();
            let rec = recommend(&cat, &key);
            t.as_object_mut()
                .unwrap()
                .insert("recommendation".to_string(), json!(rec));
            rows.push(t);
        }
    }

    if let Some(cat) = q
        .category
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        rows.retain(|r| {
            r.get("category")
                .and_then(|v| v.as_str())
                .map(|v| v.eq_ignore_ascii_case(cat))
                .unwrap_or(false)
        });
    }
    Json(json!({
        "templates": rows,
        "profile_context": profile.map(|p| json!({
            "company_id": p.company_id,
            "business_model": p.business_model,
            "size_tier": p.size_tier
        }))
    }))
}

async fn import_openapi_template(
    Json(body): Json<OpenApiImportBody>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let provider_key = body.provider_key.trim().to_ascii_lowercase();
    let connector_key = body.connector_key.trim().to_ascii_lowercase();
    let spec_url = body.spec_url.trim();
    if provider_key.is_empty() || connector_key.is_empty() || spec_url.is_empty() {
        return Err((
            StatusCode::BAD_REQUEST,
            Json(json!({"error":"provider_key, connector_key and spec_url are required"})),
        ));
    }
    let max_ops = body.max_operations.unwrap_or(24).clamp(1, 200);
    // SSRF guard: same policy as ingest_openapi_spec (openapi_connector.rs) --
    // public internet only, then pin the client to the vetted address so DNS
    // cannot be rebound between validation and dispatch.
    super::openapi_connector::is_safe_url(spec_url).map_err(|e| {
        (
            StatusCode::BAD_REQUEST,
            Json(json!({"error": format!("spec_url blocked: {e}")})),
        )
    })?;
    let client = super::openapi_connector::pinned_public_client(spec_url)
        .await
        .map_err(|e| {
            (
                StatusCode::BAD_REQUEST,
                Json(json!({"error": format!("spec_url blocked: {e}")})),
            )
        })?;
    let resp = client.get(spec_url).send().await.map_err(|_| {
        (
            StatusCode::BAD_GATEWAY,
            Json(json!({"error":"failed to fetch OpenAPI spec"})),
        )
    })?;
    if resp.status().is_redirection() {
        return Err((
            StatusCode::BAD_GATEWAY,
            Json(json!({"error": format!(
                "redirects are blocked by SSRF policy (HTTP {})",
                resp.status().as_u16()
            )})),
        ));
    }
    if !resp.status().is_success() {
        return Err((
            StatusCode::BAD_GATEWAY,
            Json(json!({"error": format!("OpenAPI fetch failed: {}", resp.status())})),
        ));
    }
    let val: Value = resp.json().await.map_err(|_| {
        (
            StatusCode::BAD_REQUEST,
            Json(json!({"error":"invalid OpenAPI JSON"})),
        )
    })?;
    let mut generated = Vec::new();
    if let Some(paths) = val.get("paths").and_then(|v| v.as_object()) {
        for (p, item) in paths {
            let Some(obj) = item.as_object() else {
                continue;
            };
            for method in ["get", "post", "put", "patch", "delete"] {
                if generated.len() >= max_ops {
                    break;
                }
                if let Some(op) = obj.get(method).and_then(|v| v.as_object()) {
                    let op_id = op
                        .get("operationId")
                        .and_then(|v| v.as_str())
                        .unwrap_or("operation");
                    generated.push(json!({
                        "name": format!("{}_{}", method, op_id).to_ascii_lowercase().replace('-', "_"),
                        "method": method.to_uppercase(),
                        "path": p,
                        "description": op.get("summary").and_then(|v| v.as_str()).unwrap_or("Imported from OpenAPI"),
                    }));
                }
            }
        }
    }
    Ok(Json(json!({
        "template": {
            "provider_key": provider_key,
            "connector_key": connector_key,
            "spec_url": spec_url,
            "imported_operations": generated.len(),
            "operations": generated
        }
    })))
}

async fn list_email_operator_queue(
    State(st): State<ConsoleState>,
    Path(company_id): Path<Uuid>,
    Query(q): Query<EmailOperatorQueueQuery>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let Some(ref pool) = st.company_db else {
        return Err(no_db());
    };
    verify_company(pool, company_id).await?;
    let status = q
        .status
        .as_deref()
        .unwrap_or("pending_approval")
        .trim()
        .to_ascii_lowercase();
    let rows = sqlx::query_as::<_, EmailOperatorQueueRow>(
        r#"SELECT id, company_id, connector_key, mailbox, thread_id, message_id, from_address, subject, body_text,
                  suggested_reply, suggested_by_agent, status, owner_decision, decided_by, decided_at, sent_at, metadata,
                  created_at::text, updated_at::text
           FROM company_email_operator_queue
           WHERE company_id = $1
             AND ($2 = 'all' OR status = $2)
           ORDER BY created_at DESC
           LIMIT 200"#,
    )
    .bind(company_id)
    .bind(status)
    .fetch_all(pool)
    .await
    .map_err(|e| db_err("list_email_operator_queue", &e))?;
    Ok(Json(json!({ "items": rows })))
}

async fn ingest_email_operator_item(
    State(st): State<ConsoleState>,
    Path(company_id): Path<Uuid>,
    headers: HeaderMap,
    Json(body): Json<IngestEmailOperatorBody>,
) -> Result<(StatusCode, Json<Value>), (StatusCode, Json<Value>)> {
    let Some(ref pool) = st.company_db else {
        return Err(no_db());
    };
    if body.mailbox.trim().is_empty()
        || body.from_address.trim().is_empty()
        || body.subject.trim().is_empty()
        || body.body_text.trim().is_empty()
    {
        return Err((
            StatusCode::BAD_REQUEST,
            Json(json!({"error":"mailbox, from_address, subject, and body_text are required"})),
        ));
    }
    let mut tx = pool
        .begin()
        .await
        .map_err(|e| db_err("ingest_email_operator_item.begin", &e))?;
    // Handler-owned admission (hsm-self-resolving-principal-admission-zwzy).
    super::http_api::lock_mutation_authority_tx(
        &mut tx,
        company_id,
        super::work_package_governance::SCOPE_CONNECTORS,
    )
    .await?;
    let (actor, governance) = super::tool_catalog::require_governed_principal_tx(
        &mut tx,
        company_id,
        &headers,
        super::work_package_governance::SCOPE_CONNECTORS,
    )
    .await?;
    let row = sqlx::query_as::<_, EmailOperatorQueueRow>(
        r#"INSERT INTO company_email_operator_queue
              (company_id, connector_key, mailbox, thread_id, message_id, from_address, subject, body_text, metadata, status)
           VALUES
              ($1,$2,$3,$4,$5,$6,$7,$8,$9::jsonb,'pending_draft')
           RETURNING id, company_id, connector_key, mailbox, thread_id, message_id, from_address, subject, body_text,
                     suggested_reply, suggested_by_agent, status, owner_decision, decided_by, decided_at, sent_at, metadata,
                     created_at::text, updated_at::text"#,
    )
    .bind(company_id)
    .bind(body.connector_key.as_deref().map(|s| s.trim().to_ascii_lowercase()))
    .bind(body.mailbox.trim())
    .bind(body.thread_id.as_deref())
    .bind(body.message_id.as_deref())
    .bind(body.from_address.trim())
    .bind(body.subject.trim())
    .bind(body.body_text.trim())
    .bind(SqlxJson(body.metadata.unwrap_or_else(|| json!({}))))
    .fetch_one(&mut *tx)
    .await
    .map_err(|e| db_err("ingest_email_operator_item", &e))?;
    super::tool_catalog::record_governed_receipt_tx(
        &mut tx,
        company_id,
        &actor,
        "email_operator_item_ingested",
        "email_operator_item",
        &row.id.to_string(),
        json!({"mailbox": row.mailbox, "status": row.status}),
        &governance,
    )
    .await?;
    tx.commit()
        .await
        .map_err(|e| db_err("ingest_email_operator_item.commit", &e))?;
    Ok((StatusCode::CREATED, Json(json!({ "item": row }))))
}

async fn propose_email_reply(
    State(st): State<ConsoleState>,
    Path(item_id): Path<Uuid>,
    headers: HeaderMap,
    Extension(admission): Extension<super::http_api::VerifiedMutationAdmission>,
    Json(body): Json<ProposeEmailReplyBody>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let Some(ref pool) = st.company_db else {
        return Err(no_db());
    };
    if body.suggested_reply.trim().is_empty() {
        return Err((
            StatusCode::BAD_REQUEST,
            Json(json!({"error":"suggested_reply required"})),
        ));
    }
    let company_id: Uuid =
        sqlx::query_scalar("SELECT company_id FROM company_email_operator_queue WHERE id=$1")
            .bind(item_id)
            .fetch_optional(pool)
            .await
            .map_err(|e| db_err("propose_email_reply.company", &e))?
            .ok_or_else(|| {
                (
                    StatusCode::NOT_FOUND,
                    Json(json!({"error":"email queue item not found"})),
                )
            })?;
    admission.require_company(company_id)?;
    let mut tx = pool
        .begin()
        .await
        .map_err(|e| db_err("propose_email_reply.begin", &e))?;
    super::http_api::lock_mutation_authority_tx(
        &mut tx,
        company_id,
        super::work_package_governance::SCOPE_CONNECTORS,
    )
    .await?;
    let (actor, governance) = super::http_api::revalidate_mutation_admission_tx(
        &mut tx,
        &headers,
        &admission,
        super::work_package_governance::SCOPE_CONNECTORS,
    )
    .await?;
    let locked_company: Option<Uuid> = sqlx::query_scalar(
        "SELECT company_id FROM company_email_operator_queue WHERE id=$1 AND company_id=$2 FOR UPDATE",
    )
    .bind(item_id)
    .bind(company_id)
    .fetch_optional(&mut *tx)
    .await
    .map_err(|e| db_err("propose_email_reply.lock", &e))?;
    if locked_company.is_none() {
        return Err((
            StatusCode::NOT_FOUND,
            Json(json!({"error":"email queue item not found"})),
        ));
    }
    let row = sqlx::query_as::<_, EmailOperatorQueueRow>(
        r#"UPDATE company_email_operator_queue
           SET suggested_reply = $2,
               suggested_by_agent = $3,
               status = 'pending_approval',
               updated_at = NOW()
           WHERE id = $1 AND company_id = $4
           RETURNING id, company_id, connector_key, mailbox, thread_id, message_id, from_address, subject, body_text,
                     suggested_reply, suggested_by_agent, status, owner_decision, decided_by, decided_at, sent_at, metadata,
                     created_at::text, updated_at::text"#,
    )
    .bind(item_id)
    .bind(body.suggested_reply.trim())
    .bind(&actor)
    .bind(company_id)
    .fetch_optional(&mut *tx)
    .await
    .map_err(|e| db_err("propose_email_reply", &e))?;
    let Some(item) = row else {
        return Err((
            StatusCode::NOT_FOUND,
            Json(json!({"error":"email queue item not found"})),
        ));
    };
    super::tool_catalog::record_governed_receipt_tx(
        &mut tx,
        company_id,
        &actor,
        "email_reply_proposed",
        "email_operator_item",
        &item_id.to_string(),
        json!({"status": item.status}),
        &governance,
    )
    .await?;
    tx.commit()
        .await
        .map_err(|e| db_err("propose_email_reply.commit", &e))?;
    Ok(Json(json!({ "item": item })))
}

async fn decide_email_reply(
    State(st): State<ConsoleState>,
    Path(item_id): Path<Uuid>,
    headers: HeaderMap,
    Extension(admission): Extension<super::http_api::VerifiedMutationAdmission>,
    Json(body): Json<DecideEmailReplyBody>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let Some(ref pool) = st.company_db else {
        return Err(no_db());
    };
    let decision =
        super::webauthn_api::normalize_email_decision(&body.decision).ok_or_else(|| {
            (
                StatusCode::BAD_REQUEST,
                Json(json!({"error":"decision must be approve|reject"})),
            )
        })?;
    let next_status = match decision {
        "approve" => "approved",
        "reject" => "rejected",
        _ => unreachable!("email decision was normalized"),
    };
    let reason = super::work_package_governance::redact_text(
        body.reason.as_deref().unwrap_or_default().trim(),
    );

    let company_id: Uuid =
        sqlx::query_scalar("SELECT company_id FROM company_email_operator_queue WHERE id=$1")
            .bind(item_id)
            .fetch_optional(pool)
            .await
            .map_err(|e| db_err("decide_email_reply.company", &e))?
            .ok_or_else(|| {
                (
                    StatusCode::NOT_FOUND,
                    Json(json!({"error":"email queue item not found"})),
                )
            })?;
    admission.require_company(company_id)?;
    let mut tx = pool
        .begin()
        .await
        .map_err(|e| db_err("decide_email_reply.begin", &e))?;
    super::http_api::lock_mutation_authority_tx(
        &mut tx,
        company_id,
        super::http_api::HUMAN_APPROVAL_SCOPE,
    )
    .await?;
    let (actor, governance) = super::http_api::revalidate_mutation_admission_tx(
        &mut tx,
        &headers,
        &admission,
        super::http_api::HUMAN_APPROVAL_SCOPE,
    )
    .await?;
    let Some(human_authority) = super::tool_call_approvals::active_human_decider_authority_tx(
        &mut tx,
        company_id,
        &actor,
        &governance,
    )
    .await
    .map_err(|error| db_err("email decision human authority", &error))?
    else {
        let refusal = super::tool_call_approvals::human_membership_required();
        drop(tx);
        super::http_worker::record_governance_refusal(
            &st,
            company_id,
            &actor,
            "email_reply_decision_refused",
            "email_operator_item",
            item_id.to_string(),
            refusal.0,
            &refusal.1 .0,
        )
        .await;
        return Err(refusal);
    };
    let effect_class = "communication_effect";
    let required_authority =
        super::agent_oversight::required_authority_for_effect_class(effect_class);
    if let Some(refusal) = super::agent_oversight::effect_authority_refusal(
        effect_class,
        &human_authority.role,
        "approving an email reply",
    ) {
        drop(tx);
        super::http_worker::record_governance_refusal(
            &st,
            company_id,
            &actor,
            "email_reply_decision_refused",
            "email_operator_item",
            item_id.to_string(),
            refusal.0,
            &refusal.1 .0,
        )
        .await;
        return Err(refusal);
    }
    let existing = sqlx::query_as::<_, EmailOperatorQueueRow>(
            r#"SELECT id, company_id, connector_key, mailbox, thread_id, message_id, from_address, subject, body_text,
                      suggested_reply, suggested_by_agent, status, owner_decision, decided_by, decided_at, sent_at, metadata,
                      created_at::text, updated_at::text
               FROM company_email_operator_queue WHERE id = $1 AND company_id = $2 FOR UPDATE"#,
        )
        .bind(item_id)
        .bind(company_id)
        .fetch_optional(&mut *tx)
        .await
        .map_err(|e| db_err("decide_email_reply_prefetch", &e))?;
    let Some(existing) = existing else {
        return Err((
            StatusCode::NOT_FOUND,
            Json(json!({"error":"email queue item not found"})),
        ));
    };
    if matches!(next_status, "approved") {
        if existing
            .suggested_reply
            .as_deref()
            .is_none_or(|draft| draft.trim().is_empty())
        {
            return Err((
                StatusCode::CONFLICT,
                Json(json!({"error":"email approval requires a suggested reply"})),
            ));
        }
        if let Some(agent) = existing.suggested_by_agent.as_deref() {
            super::separate_verifier::require_distinct_verifier(
                &actor,
                agent,
                "email_operator_approve",
            )?;
        }
    }
    let approval_payload = super::webauthn_api::email_decision_signing_payload(
        item_id,
        decision,
        &reason,
        &existing.status,
        existing.suggested_reply.as_deref(),
        &existing.updated_at,
    );
    let webauthn_assertion = super::webauthn_api::verify_human_approval_tx(
        &mut tx,
        company_id,
        &actor,
        body.webauthn_ceremony_id,
        body.webauthn_response.as_ref(),
        &approval_payload,
    )
    .await?;

    let row = sqlx::query_as::<_, EmailOperatorQueueRow>(
        r#"UPDATE company_email_operator_queue
           SET owner_decision = $2,
               decided_by = $3,
               decided_at = NOW(),
               status = $4,
               metadata = metadata || jsonb_build_object(
                   'decision_reason', COALESCE($5, ''),
                   'delivery_executed', FALSE
               ),
               updated_at = NOW()
           WHERE id = $1 AND company_id = $6
           RETURNING id, company_id, connector_key, mailbox, thread_id, message_id, from_address, subject, body_text,
                     suggested_reply, suggested_by_agent, status, owner_decision, decided_by, decided_at, sent_at, metadata,
                     created_at::text, updated_at::text"#,
    )
    .bind(item_id)
    .bind(decision)
    .bind(&actor)
    .bind(next_status)
    .bind(&reason)
    .bind(company_id)
    .fetch_optional(&mut *tx)
    .await
    .map_err(|e| db_err("decide_email_reply", &e))?;
    let Some(item) = row else {
        return Err((
            StatusCode::NOT_FOUND,
            Json(json!({"error":"email queue item not found"})),
        ));
    };
    super::tool_catalog::record_governed_receipt_tx(
        &mut tx,
        company_id,
        &actor,
        "email_reply_decided",
        "email_operator_item",
        &item_id.to_string(),
        json!({
            "decision":decision,
            "status":next_status,
            "delivery_executed":false,
            "reason":reason,
            "effect_class":effect_class,
            "required_authority":required_authority,
            "human_authority": {
                "principal_token_id": human_authority.token_id,
                "membership_id": human_authority.membership_id,
                "human_identity_id": human_authority.human_identity_id,
                "role": human_authority.role,
            },
            "approval_payload":approval_payload,
            "webauthn":webauthn_assertion
                .as_ref()
                .map(super::webauthn_api::assertion_receipt_evidence),
        }),
        &governance,
    )
    .await?;
    tx.commit()
        .await
        .map_err(|e| db_err("decide_email_reply.commit", &e))?;
    Ok(Json(json!({ "item": item })))
}

async fn get_operator_inbox(
    State(st): State<ConsoleState>,
    Path(company_id): Path<Uuid>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let Some(ref pool) = st.company_db else {
        return Err(no_db());
    };
    verify_company(pool, company_id).await?;
    let profile = match sqlx::query_as::<_, CompanyProfileRow>(
        r#"SELECT company_id, industry, business_model, channel_mix, compliance_level, size_tier,
                  inferred, profile_source, metadata, created_at::text, updated_at::text
           FROM company_profiles
           WHERE company_id = $1"#,
    )
    .bind(company_id)
    .fetch_optional(pool)
    .await
    .map_err(|e| db_err("get_operator_inbox_profile", &e))?
    {
        Some(p) => p,
        None => inferred_profile_row(pool, company_id).await?,
    };

    let tasks = sqlx::query_as::<_, OperatorInboxTaskRow>(
        r#"SELECT id, title, state, priority, requires_human, status_reason, created_at::text
           FROM tasks
           WHERE company_id = $1
             AND state NOT IN ('done','closed','cancelled')
             AND (requires_human OR state IN ('waiting_admin','blocked'))
           ORDER BY priority DESC, created_at DESC
           LIMIT 120"#,
    )
    .bind(company_id)
    .fetch_all(pool)
    .await
    .map_err(|e| db_err("get_operator_inbox_tasks", &e))?;

    let emails = sqlx::query_as::<_, EmailOperatorQueueRow>(
        r#"SELECT id, company_id, connector_key, mailbox, thread_id, message_id, from_address, subject, body_text,
                  suggested_reply, suggested_by_agent, status, owner_decision, decided_by, decided_at, sent_at, metadata,
                  created_at::text, updated_at::text
           FROM company_email_operator_queue
           WHERE company_id = $1
             AND status IN ('pending_draft','pending_approval')
           ORDER BY created_at DESC
           LIMIT 120"#,
    )
    .bind(company_id)
    .fetch_all(pool)
    .await
    .map_err(|e| db_err("get_operator_inbox_emails", &e))?;

    let failures = sqlx::query_as::<_, OperatorInboxFailureRow>(
        r#"SELECT id, failure_class, confidence, created_at::text
           FROM run_failure_events
           WHERE company_id = $1
             AND created_at >= NOW() - INTERVAL '14 days'
           ORDER BY created_at DESC
           LIMIT 120"#,
    )
    .bind(company_id)
    .fetch_all(pool)
    .await
    .map_err(|e| db_err("get_operator_inbox_failures", &e))?;

    let mut resilience_tx =
        company_os_core::database::begin_read_only_tenant_transaction(pool, company_id)
            .await
            .map_err(|e| db_err("get_operator_inbox_resilience_begin", &e))?;
    let resilience_alerts = sqlx::query_as::<_, OperatorInboxResilienceAlertRow>(
        r#"SELECT id,proposal_id,action,severity,title,body,
                  created_at::text,visible_until::text
             FROM company_resilience_operator_alerts
            WHERE company_id=$1 AND visible_until>transaction_timestamp()
            ORDER BY created_at DESC,id DESC
            LIMIT 120"#,
    )
    .bind(company_id)
    .fetch_all(&mut *resilience_tx)
    .await
    .map_err(|e| db_err("get_operator_inbox_resilience_alerts", &e))?;
    resilience_tx
        .commit()
        .await
        .map_err(|e| db_err("get_operator_inbox_resilience_commit", &e))?;

    let lanes = match profile.size_tier.as_str() {
        "org" => vec![
            json!({"id":"executive","label":"Executive decisions","item_kinds":["task","email"],"sla":"<4h"}),
            json!({"id":"risk","label":"Risk + reliability","item_kinds":["failure","resilience_alert"],"sla":"<24h"}),
        ],
        "team" => vec![
            json!({"id":"ops","label":"Ops approvals","item_kinds":["task"],"sla":"today"}),
            json!({"id":"support","label":"Customer responses","item_kinds":["email"],"sla":"today"}),
            json!({"id":"reliability","label":"Reliability follow-ups","item_kinds":["failure","resilience_alert"],"sla":"this week"}),
        ],
        _ => vec![
            json!({"id":"today","label":"Today","item_kinds":["task","email","failure","resilience_alert"],"sla":"today"}),
        ],
    };

    let mut merged = Vec::new();
    for t in &tasks {
        merged.push(json!({
            "kind":"task",
            "id": t.id,
            "title": t.title,
            "state": t.state,
            "priority": t.priority,
            "requires_human": t.requires_human,
            "status_reason": t.status_reason,
            "created_at": t.created_at
        }));
    }
    for e in &emails {
        merged.push(json!({
            "kind":"email",
            "id": e.id,
            "title": e.subject,
            "state": e.status,
            "priority": if e.suggested_reply.is_some() { 8 } else { 5 },
            "mailbox": e.mailbox,
            "from_address": e.from_address,
            "body_text": e.body_text,
            "suggested_reply": e.suggested_reply,
            "suggested_by_agent": e.suggested_by_agent,
            "created_at": e.created_at
        }));
    }
    for f in &failures {
        merged.push(json!({
            "kind":"failure",
            "id": f.id,
            "title": f.failure_class,
            "state":"needs_triage",
            "priority": (f.confidence * 10.0).round() as i32,
            "confidence": f.confidence,
            "created_at": f.created_at
        }));
    }
    for alert in &resilience_alerts {
        merged.push(json!({
            "kind":"resilience_alert",
            "id":alert.id,
            "proposal_id":alert.proposal_id,
            "action":alert.action,
            "title":alert.title,
            "body":alert.body,
            "state":"needs_operator_attention",
            "severity":alert.severity,
            "priority":match alert.severity.as_str() {
                "critical" => 100,
                "warning" => 75,
                _ => 50,
            },
            "created_at":alert.created_at,
            "visible_until":alert.visible_until
        }));
    }
    merged.sort_by(|a, b| {
        let pa = a.get("priority").and_then(|v| v.as_i64()).unwrap_or(0);
        let pb = b.get("priority").and_then(|v| v.as_i64()).unwrap_or(0);
        pb.cmp(&pa)
    });

    Ok(Json(json!({
        "company_id": company_id,
        "profile": profile,
        "lanes": lanes,
        "counts": {
            "tasks": tasks.len(),
            "emails": emails.len(),
            "failures": failures.len(),
            "resilience_alerts": resilience_alerts.len(),
            "total": merged.len(),
        },
        "items": merged
    })))
}

async fn list_thread_sessions(
    State(st): State<ConsoleState>,
    Path(company_id): Path<Uuid>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let Some(ref pool) = st.company_db else {
        return Err(no_db());
    };
    verify_company(pool, company_id).await?;
    let rows = sqlx::query_as::<_, SharedThreadSessionRow>(
        r#"SELECT id, company_id, session_key, title, participants, state, is_active, created_by,
                  created_at::text, updated_at::text
           FROM shared_thread_sessions
           WHERE company_id = $1
           ORDER BY updated_at DESC"#,
    )
    .bind(company_id)
    .fetch_all(pool)
    .await
    .map_err(|e| db_err("list_thread_sessions", &e))?;
    Ok(Json(json!({ "sessions": rows })))
}

async fn put_thread_session(
    State(st): State<ConsoleState>,
    headers: HeaderMap,
    Path(company_id): Path<Uuid>,
    Extension(admission): Extension<super::http_api::VerifiedMutationAdmission>,
    Json(body): Json<PutThreadSessionBody>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let Some(ref pool) = st.company_db else {
        return Err(no_db());
    };
    verify_company(pool, company_id).await?;
    let session_key = body.session_key.trim().to_ascii_lowercase();
    if session_key.is_empty() {
        return Err((
            StatusCode::BAD_REQUEST,
            Json(json!({ "error": "session_key required" })),
        ));
    }
    let participants = body.participants.unwrap_or_else(|| json!([]));
    let state = body.state.unwrap_or_else(|| json!({}));
    let mut tx = pool
        .begin()
        .await
        .map_err(|e| db_err("put_thread_session_begin", &e))?;
    admission.require_company(company_id)?;
    super::http_api::lock_mutation_authority_tx(
        &mut tx,
        company_id,
        super::work_package_governance::SCOPE_WORKSPACE_FILES,
    )
    .await?;
    let (actor, governance) = super::http_api::revalidate_mutation_admission_tx(
        &mut tx,
        &headers,
        &admission,
        super::work_package_governance::SCOPE_WORKSPACE_FILES,
    )
    .await?;
    if let Some(expected) = body.expected_state_revision {
        if expected
            .checked_add(1)
            .is_none_or(|next| state.get("revision").and_then(Value::as_u64) != Some(next))
        {
            return Err((
                StatusCode::BAD_REQUEST,
                Json(
                    json!({ "error": "state.revision must advance expected_state_revision by one" }),
                ),
            ));
        }
        let current: Option<(Uuid, SqlxJson<Value>)> = sqlx::query_as(
            "SELECT id,state FROM shared_thread_sessions WHERE company_id=$1 AND session_key=$2 FOR UPDATE",
        )
        .bind(company_id)
        .bind(&session_key)
        .fetch_optional(&mut *tx)
        .await
        .map_err(|error| db_err("thread session revision", &error))?;
        let matches = match current.as_ref() {
            None => expected == 0,
            Some((_, current_state)) => {
                current_state.0.get("revision").and_then(Value::as_u64) == Some(expected)
            }
        };
        if !matches {
            let current_revision = current.as_ref().and_then(|(_, current_state)| {
                current_state.0.get("revision").and_then(Value::as_u64)
            });
            if let Err(error) = tx.rollback().await {
                tracing::warn!(%company_id, %error, "thread session revision refusal rollback failed");
            }
            record_thread_session_revision_refusal(
                pool,
                company_id,
                &session_key,
                &actor,
                &governance,
            )
            .await;
            return Err((
                StatusCode::CONFLICT,
                Json(json!({
                    "error": "conversation changed in another window; reload it before continuing",
                    "code": "stale_thread_session_revision",
                    "reason_code": "stale_thread_session_revision",
                    "current_state_revision": current_revision,
                })),
            ));
        }
    }
    let row = sqlx::query_as::<_, SharedThreadSessionRow>(
        r#"INSERT INTO shared_thread_sessions
              (company_id, session_key, title, participants, state, is_active, created_by)
           VALUES
              ($1, $2, $3, $4::jsonb, $5::jsonb, $6, $7)
           ON CONFLICT (company_id, session_key) DO UPDATE
              SET title = EXCLUDED.title,
                  participants = EXCLUDED.participants,
                  state = EXCLUDED.state,
                  is_active = EXCLUDED.is_active,
                  updated_at = now()
           RETURNING id, company_id, session_key, title, participants, state, is_active, created_by,
                     created_at::text, updated_at::text"#,
    )
    .bind(company_id)
    .bind(&session_key)
    .bind(body.title.as_deref().unwrap_or(&session_key))
    .bind(SqlxJson(participants))
    .bind(SqlxJson(state))
    .bind(body.is_active.unwrap_or(true))
    .bind(&actor)
    .fetch_one(&mut *tx)
    .await
    .map_err(|e| db_err("put_thread_session", &e))?;
    super::tool_catalog::record_governed_receipt_tx(
        &mut tx,
        company_id,
        &actor,
        "thread_session_upserted",
        "shared_thread_session",
        &row.id.to_string(),
        json!({
            "session_key": row.session_key,
            "is_active": row.is_active,
        }),
        &governance,
    )
    .await?;
    tx.commit()
        .await
        .map_err(|e| db_err("put_thread_session_commit", &e))?;
    Ok(Json(json!({ "session": row })))
}

async fn record_thread_session_revision_refusal(
    pool: &sqlx::PgPool,
    company_id: Uuid,
    session_key: &str,
    actor: &str,
    governance: &Value,
) {
    let result = async {
        let mut tx = pool
            .begin()
            .await
            .map_err(|error| db_err("thread session refusal", &error))?;
        sqlx::query("SELECT company_set_tenant_context($1)")
            .bind(company_id)
            .execute(&mut *tx)
            .await
            .map_err(|error| db_err("thread session refusal tenant context", &error))?;
        super::tool_catalog::record_governed_receipt_tx(
            &mut tx,
            company_id,
            actor,
            "thread_session_update_refused",
            "shared_thread_session",
            session_key,
            json!({"reason_code": "stale_thread_session_revision"}),
            governance,
        )
        .await?;
        tx.commit()
            .await
            .map_err(|error| db_err("thread session refusal commit", &error))
    }
    .await;
    if let Err((status, _)) = result {
        tracing::warn!(%company_id, %status, "thread session revision refusal receipt failed");
    }
}

#[cfg(test)]
mod builder_session_revision_tests {
    use super::*;

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn builder_session_fence_preserves_newer_conversation_and_receipts_conflict(
        pool: sqlx::PgPool,
    ) {
        let company_id = sqlx::query_scalar::<_, Uuid>(
            "INSERT INTO companies(slug,display_name) VALUES($1,$1) RETURNING id",
        )
        .bind(format!("builder-session-{}", Uuid::new_v4()))
        .fetch_one(&pool)
        .await
        .unwrap();
        let bootstrap =
            super::super::work_package_api::bootstrap_owner_principal(&pool, company_id, true)
                .await
                .unwrap();
        let token = bootstrap["principal_token"].as_str().unwrap();
        let mut headers = HeaderMap::new();
        headers.insert(
            super::super::work_package_governance::PRINCIPAL_TOKEN_HEADER,
            token.parse().unwrap(),
        );
        headers.insert(
            super::super::http_api::PRINCIPAL_COMPANY_HEADER,
            company_id.to_string().parse().unwrap(),
        );
        let state = ConsoleState::new(
            std::path::PathBuf::from("/tmp/builder-session-test"),
            Some(pool.clone()),
        );
        let admission = super::super::http_api::VerifiedMutationAdmission {
            company_id,
            actor: "owner".into(),
            platform_authority: false,
        };
        let make_body = |expected: u64, request: &str| {
            serde_json::from_value::<PutThreadSessionBody>(json!({
                "session_key": "agent-builder:test",
                "expected_state_revision": expected,
                "state": {"revision": expected + 1, "session": {"request": request}},
            }))
            .unwrap()
        };
        for (revision, request) in [(0, "initial request"), (1, "clarified request")] {
            let Json(saved) = put_thread_session(
                State(state.clone()),
                headers.clone(),
                Path(company_id),
                Extension(admission.clone()),
                Json(make_body(revision, request)),
            )
            .await
            .unwrap();
            assert_eq!(saved["session"]["state"]["revision"], revision + 1);
        }
        let refused = put_thread_session(
            State(state),
            headers,
            Path(company_id),
            Extension(admission),
            Json(make_body(1, "stale overwrite")),
        )
        .await
        .expect_err("a stale window must not overwrite the clarified conversation");
        assert_eq!(refused.0, StatusCode::CONFLICT);
        assert_eq!(refused.1 .0["reason_code"], "stale_thread_session_revision");
        let stored: SqlxJson<Value> = sqlx::query_scalar("SELECT state FROM shared_thread_sessions WHERE company_id=$1 AND session_key='agent-builder:test'")
            .bind(company_id).fetch_one(&pool).await.unwrap();
        assert_eq!(stored.0["session"]["request"], "clarified request");
        assert_eq!(stored.0["revision"], 2);
        let receipt: String = sqlx::query_scalar("SELECT payload->>'reason_code' FROM governance_events WHERE company_id=$1 AND action='thread_session_update_refused' AND subject_id='agent-builder:test'")
            .bind(company_id).fetch_one(&pool).await.unwrap();
        assert_eq!(receipt, "stale_thread_session_revision");
    }
}

async fn post_join_thread_session(
    State(st): State<ConsoleState>,
    Path((company_id, session_key)): Path<(Uuid, String)>,
    headers: HeaderMap,
    Extension(admission): Extension<super::http_api::VerifiedMutationAdmission>,
    Json(body): Json<JoinThreadSessionBody>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let Some(ref pool) = st.company_db else {
        return Err(no_db());
    };
    verify_company(pool, company_id).await?;
    let participant = body.participant.trim();
    if participant.is_empty() {
        return Err((
            StatusCode::BAD_REQUEST,
            Json(json!({ "error": "participant required" })),
        ));
    }
    let mut tx = pool
        .begin()
        .await
        .map_err(|e| db_err("join_thread_session_begin", &e))?;
    admission.require_company(company_id)?;
    super::http_api::lock_mutation_authority_tx(
        &mut tx,
        company_id,
        super::work_package_governance::SCOPE_WORKSPACE_FILES,
    )
    .await?;
    let (actor, governance) = super::http_api::revalidate_mutation_admission_tx(
        &mut tx,
        &headers,
        &admission,
        super::work_package_governance::SCOPE_WORKSPACE_FILES,
    )
    .await?;
    let row = sqlx::query_as::<_, SharedThreadSessionRow>(
        r#"SELECT id, company_id, session_key, title, participants, state, is_active, created_by,
                  created_at::text, updated_at::text
           FROM shared_thread_sessions
           WHERE company_id = $1 AND session_key = $2
           FOR UPDATE"#,
    )
    .bind(company_id)
    .bind(session_key.trim().to_ascii_lowercase())
    .fetch_optional(&mut *tx)
    .await
    .map_err(|e| db_err("join_thread_session_select", &e))?;
    let Some(mut row) = row else {
        return Err((
            StatusCode::NOT_FOUND,
            Json(json!({ "error": "session not found" })),
        ));
    };
    let mut participants = row
        .participants
        .0
        .as_array()
        .cloned()
        .unwrap_or_default()
        .into_iter()
        .filter_map(|v| v.as_str().map(|s| s.to_string()))
        .collect::<Vec<_>>();
    if !participants
        .iter()
        .any(|p| p.eq_ignore_ascii_case(participant))
    {
        participants.push(participant.to_string());
    }
    row = sqlx::query_as::<_, SharedThreadSessionRow>(
        r#"UPDATE shared_thread_sessions
              SET participants = $3::jsonb,
                  updated_at = now()
           WHERE company_id = $1 AND session_key = $2
           RETURNING id, company_id, session_key, title, participants, state, is_active, created_by,
                     created_at::text, updated_at::text"#,
    )
    .bind(company_id)
    .bind(session_key.trim().to_ascii_lowercase())
    .bind(SqlxJson(json!(participants)))
    .fetch_one(&mut *tx)
    .await
    .map_err(|e| db_err("join_thread_session_update", &e))?;
    super::tool_catalog::record_governed_receipt_tx(
        &mut tx,
        company_id,
        &actor,
        "thread_session_joined",
        "shared_thread_session",
        &row.id.to_string(),
        json!({"participant": participant, "session_key": row.session_key}),
        &governance,
    )
    .await?;
    tx.commit()
        .await
        .map_err(|e| db_err("join_thread_session_commit", &e))?;
    Ok(Json(json!({ "session": row })))
}

#[cfg(test)]
mod email_mutation_authorization_tests {
    use super::*;
    use axum::body::Body;
    use axum::http::{Method, Request};
    use sqlx::PgPool;
    use tower::ServiceExt;

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn email_mutations_require_verified_principal(pool: PgPool) {
        let company_id: Uuid = sqlx::query_scalar(
            r#"INSERT INTO companies (slug,display_name,metadata)
               VALUES ('email-auth-routes','email-auth-routes',
                 jsonb_build_object('work_package_policy',jsonb_build_object(
                   'require_principal_token',true,'enforce_delegation',true)))
               RETURNING id"#,
        )
        .fetch_one(&pool)
        .await
        .unwrap();
        let item_id: Uuid = sqlx::query_scalar(
            r#"INSERT INTO company_email_operator_queue
               (company_id,mailbox,from_address,subject,body_text,status)
               VALUES($1,'ops@example.com','sender@example.com','subject','body','pending_draft')
               RETURNING id"#,
        )
        .bind(company_id)
        .fetch_one(&pool)
        .await
        .unwrap();
        let state = ConsoleState::new(
            std::path::PathBuf::from("/tmp/hsm-email-auth-routes"),
            Some(pool),
        );
        // Only the route whose handler owns its own authentication belongs in
        // this loop. `propose-reply` and `decision` take
        // `Extension<VerifiedMutationAdmission>`, so in production an
        // unauthenticated request is refused by the
        // `require_company_mutation_admission` middleware before the handler is
        // entered — a property of the composed console router, not of this
        // module's. Driving them here with no extension would only assert
        // axum's missing-extension 500, a wiring signal rather than a security
        // one. Their authorization is covered below, where an injected
        // admission lets the real scope check run and refuse.
        let cases = [(
            format!("/api/company/companies/{company_id}/email/operator-queue"),
            json!({
                "mailbox":"ops@example.com","from_address":"sender@example.com",
                "subject":"unauthorized","body_text":"body"
            }),
        )];
        for (uri, body) in cases {
            let response = router()
                .with_state(state.clone())
                .oneshot(
                    Request::builder()
                        .method(Method::POST)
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
            "INSERT INTO company_agents(company_id,name,role,status) VALUES($1,'email-worker','worker','active') RETURNING id",
        )
        .bind(company_id)
        .fetch_one(pool)
        .await
        .unwrap();
        let token = "hsmp_email_route_scope_test_token";
        sqlx::query(
            r#"INSERT INTO company_principal_tokens
               (company_id,principal,token_hash,created_by,principal_kind,principal_id)
               VALUES($1,'email-worker',$2,'owner','company_agent',$3)"#,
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
               VALUES($1,'owner','email-worker','company_os:memory',now()+interval '1 hour',
                      'company_agent',$2,'company_agent',$3) RETURNING id"#,
        )
        .bind(company_id)
        .bind(owner_id)
        .bind(worker_id)
        .fetch_one(pool)
        .await
        .unwrap();

        async fn post(
            state: ConsoleState,
            company_id: Uuid,
            actor: &str,
            uri: String,
            token: &str,
            body: Value,
        ) -> StatusCode {
            router()
                .layer(axum::Extension(
                    super::super::http_api::VerifiedMutationAdmission {
                        company_id,
                        actor: actor.to_string(),
                        platform_authority: false,
                    },
                ))
                .with_state(state)
                .oneshot(
                    Request::builder()
                        .method(Method::POST)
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

        let propose_uri = format!("/api/company/email/operator-queue/{item_id}/propose-reply");
        assert_eq!(
            post(
                state.clone(),
                company_id,
                "email-worker",
                propose_uri.clone(),
                token,
                json!({"suggested_reply":"wrong scope","agent_name":"forged-agent"}),
            )
            .await,
            StatusCode::FORBIDDEN
        );
        sqlx::query("UPDATE company_delegations SET action_scope=$2 WHERE id=$1")
            .bind(delegation_id)
            .bind(super::super::work_package_governance::SCOPE_CONNECTORS)
            .execute(pool)
            .await
            .unwrap();
        assert_eq!(
            post(
                state.clone(),
                company_id,
                "email-worker",
                propose_uri,
                token,
                json!({"suggested_reply":"scoped reply","agent_name":"forged-agent"}),
            )
            .await,
            StatusCode::OK
        );
        let proposed_by: String = sqlx::query_scalar(
            "SELECT suggested_by_agent FROM company_email_operator_queue WHERE id=$1",
        )
        .bind(item_id)
        .fetch_one(pool)
        .await
        .unwrap();
        assert_eq!(proposed_by, "email-worker");
        assert_eq!(
            post(
                state.clone(),
                company_id,
                "email-worker",
                format!("/api/company/email/operator-queue/{item_id}/decision"),
                token,
                json!({"decision":"reject","actor":"forged-owner"}),
            )
            .await,
            StatusCode::FORBIDDEN
        );
        let human = super::super::tool_call_approvals::seed_test_human_decision_authority(
            pool,
            company_id,
            "email-reviewer",
            "owner",
        )
        .await;
        assert_eq!(
            post(
                state.clone(),
                company_id,
                &human.actor,
                format!("/api/company/email/operator-queue/{item_id}/decision"),
                &human.principal_token,
                json!({"decision":"reject","actor":"forged-owner"}),
            )
            .await,
            StatusCode::OK
        );
        let decided_by: String =
            sqlx::query_scalar("SELECT decided_by FROM company_email_operator_queue WHERE id=$1")
                .bind(item_id)
                .fetch_one(pool)
                .await
                .unwrap();
        assert_eq!(decided_by, human.actor);

        let foreign_company_id: Uuid = sqlx::query_scalar(
            "INSERT INTO companies(slug,display_name) VALUES('email-auth-foreign','foreign') RETURNING id",
        )
        .fetch_one(pool)
        .await
        .unwrap();
        let foreign_item_id: Uuid = sqlx::query_scalar(
            r#"INSERT INTO company_email_operator_queue
               (company_id,mailbox,from_address,subject,body_text,status)
               VALUES($1,'ops@example.com','sender@example.com','foreign','body','pending_draft')
               RETURNING id"#,
        )
        .bind(foreign_company_id)
        .fetch_one(pool)
        .await
        .unwrap();
        assert_eq!(
            post(
                state,
                company_id,
                "email-worker",
                format!("/api/company/email/operator-queue/{foreign_item_id}/propose-reply"),
                token,
                json!({"suggested_reply":"cross tenant"}),
            )
            .await,
            // 403, not 401: the caller *is* authenticated, and reaching another
            // tenant's queue item is an authorization failure.
            // `VerifiedMutationAdmission::require_company` refuses it with
            // "mutation target belongs to a different company". The old 401
            // predates admission-carried tenancy, when this handler resolved
            // identity inline and treated a cross-tenant target as unauthenticated.
            StatusCode::FORBIDDEN
        );
    }
}
