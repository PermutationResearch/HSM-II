//! Company OS-native external adapter lane.
//!
//! This is not a Paperclip drop-in package contract. It is the local Company OS
//! contract for cost-safe external runners that can reuse `company_agents`
//! adapter rows, run events, skills, connector sessions, and the spend gateway.

use axum::{
    extract::{Extension, Path, State},
    http::{HeaderMap, StatusCode},
    routing::{get, post},
    Json, Router,
};
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sqlx::types::Json as SqlxJson;
use sqlx::{PgPool, Postgres, Transaction};
use uuid::Uuid;

use crate::console::ConsoleState;

use super::no_db;
use super::run_execution_events::{self, AppendRunEventBody};
use super::run_status::RunStatus;

mod pi_durable;
mod snapshot_lane;

pub const DEFAULT_CLAIM_GRACE_MS: u64 = 12_000;
pub const DEFAULT_BRIDGED_IDLE_TIMEOUT_MS: u64 = 600_000;
pub const DEFAULT_BRIDGED_MAX_MS: u64 = 3_600_000;
pub const DEFAULT_POLL_INTERVAL_MS: u64 = 1_500;
const MAX_WAKE_RESPONSE_BYTES: usize = 64 * 1024;
const EXTERNAL_RECONCILE_INTERVAL: std::time::Duration = std::time::Duration::from_secs(30);
const CANCELLED_CLAIM_REASON: &str = "external_adapter_claim_cancel_requested";
/// Runner identity Company OS uses when it settles a stopped, unclaimed run.
const STOP_SETTLEMENT_RUNNER: &str = "company-os-stop";

#[derive(Debug)]
enum WakeSendError {
    Invalid(String),
    Internal(String),
    Ambiguous(String),
    NotFound(String),
}

impl WakeSendError {
    fn message(&self) -> &str {
        match self {
            Self::Invalid(message)
            | Self::Internal(message)
            | Self::Ambiguous(message)
            | Self::NotFound(message) => message,
        }
    }

    fn failure_kind(&self) -> WakeDeliveryFailureKind {
        match self {
            Self::Ambiguous(_) | Self::NotFound(_) => WakeDeliveryFailureKind::Ambiguous,
            Self::Invalid(_) | Self::Internal(_) => WakeDeliveryFailureKind::Definitive,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum WakeDeliveryFailureKind {
    Definitive,
    Ambiguous,
}

#[derive(Clone, Debug, Default, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum ExternalAdapterMode {
    #[default]
    Noop,
    Webhook,
    Bridged,
}

#[derive(Clone, Debug, Default, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ExternalAdapterConfig {
    #[serde(default)]
    pub runtime: Option<String>,
    #[serde(default)]
    pub provider: Option<String>,
    #[serde(default)]
    pub workspace_roots: Vec<String>,
    #[serde(default)]
    pub mode: ExternalAdapterMode,
    #[serde(default)]
    pub url: Option<String>,
    #[serde(default = "default_method")]
    pub method: String,
    #[serde(default)]
    pub headers: Value,
    #[serde(default)]
    pub credential_provider_key: Option<String>,
    #[serde(default)]
    pub credential_header: Option<String>,
    /// Declarative vault references for headers, query parameters, or JSON
    /// request fields. The referenced secret is resolved only during delivery.
    #[serde(default)]
    pub(crate) credential_bindings: Vec<super::credential_bindings::CredentialBinding>,
    #[serde(default)]
    pub payload_template: Value,
    #[serde(default)]
    pub timeout_ms: Option<u64>,
    #[serde(default)]
    pub claim_grace_ms: Option<u64>,
    #[serde(default)]
    pub bridged_timeout_ms: Option<u64>,
    #[serde(default)]
    pub bridged_max_ms: Option<u64>,
    #[serde(default)]
    pub poll_interval_ms: Option<u64>,
    #[serde(default)]
    pub model: Option<String>,
    #[serde(default)]
    pub effort: Option<String>,
    #[serde(default)]
    pub max_turns_per_run: Option<u64>,
    #[serde(default)]
    pub workspace_strategy: Value,
    #[serde(default)]
    pub instructions_file_path: Option<String>,
}

fn default_method() -> String {
    "POST".to_string()
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ExternalAdapterCapabilities {
    pub adapter_type: &'static str,
    pub company_os_native: bool,
    pub paperclip_drop_in: bool,
    pub supports_instructions_bundle: bool,
    pub supports_skills: bool,
    pub supports_local_agent_jwt: bool,
    pub requires_materialized_runtime_skills: bool,
    pub supports_model_profiles: bool,
    pub server_runs_model: bool,
    pub emits_usage_or_cost: bool,
}

pub fn capabilities() -> ExternalAdapterCapabilities {
    ExternalAdapterCapabilities {
        adapter_type: "external",
        company_os_native: true,
        paperclip_drop_in: false,
        supports_instructions_bundle: true,
        supports_skills: true,
        supports_local_agent_jwt: true,
        requires_materialized_runtime_skills: false,
        supports_model_profiles: false,
        server_runs_model: false,
        emits_usage_or_cost: false,
    }
}

#[derive(Clone, Debug, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct ExternalAdapterWakePlan {
    pub mode: ExternalAdapterMode,
    pub server_runs_model: bool,
    pub emits_usage_or_cost: bool,
    pub cost_usd: Option<f64>,
    pub delivery_url: Option<String>,
    pub method: String,
    pub timeout_ms: u64,
    pub claim_grace_ms: u64,
    pub bridged_timeout_ms: u64,
    pub bridged_max_ms: u64,
    pub poll_interval_ms: u64,
    pub summary: &'static str,
}

pub fn parse_config(raw: &Value) -> Result<ExternalAdapterConfig, serde_json::Error> {
    serde_json::from_value(raw.clone())
}

fn non_empty(value: Option<String>) -> Option<String> {
    value.and_then(|s| {
        let trimmed = s.trim();
        if trimmed.is_empty() {
            None
        } else {
            Some(trimmed.to_string())
        }
    })
}

fn build_wake_plan_from_config(cfg: &ExternalAdapterConfig) -> ExternalAdapterWakePlan {
    ExternalAdapterWakePlan {
        mode: cfg.mode.clone(),
        server_runs_model: false,
        emits_usage_or_cost: false,
        cost_usd: None,
        delivery_url: match cfg.mode {
            ExternalAdapterMode::Noop => None,
            ExternalAdapterMode::Webhook | ExternalAdapterMode::Bridged => {
                non_empty(cfg.url.clone())
            }
        },
        method: if cfg.method.trim().is_empty() {
            "POST".to_string()
        } else {
            cfg.method.trim().to_ascii_uppercase()
        },
        timeout_ms: cfg.timeout_ms.unwrap_or(0),
        claim_grace_ms: cfg.claim_grace_ms.unwrap_or(DEFAULT_CLAIM_GRACE_MS),
        bridged_timeout_ms: cfg
            .bridged_timeout_ms
            .unwrap_or(DEFAULT_BRIDGED_IDLE_TIMEOUT_MS),
        bridged_max_ms: cfg.bridged_max_ms.unwrap_or(DEFAULT_BRIDGED_MAX_MS),
        poll_interval_ms: cfg.poll_interval_ms.unwrap_or(DEFAULT_POLL_INTERVAL_MS),
        summary: "cost-safe external wake; no Company OS server-side model execution",
    }
}

pub fn build_wake_plan(raw: &Value) -> Result<ExternalAdapterWakePlan, serde_json::Error> {
    parse_config(raw).map(|cfg| build_wake_plan_from_config(&cfg))
}

#[derive(Clone, Debug, Serialize, PartialEq, Eq)]
pub struct ExternalAdapterDiagnosticCheck {
    pub code: String,
    pub level: String,
    pub message: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub hint: Option<String>,
}

#[derive(Clone, Debug, Serialize, PartialEq, Eq)]
pub struct ExternalAdapterDiagnostics {
    pub adapter_type: String,
    pub status: String,
    pub checks: Vec<ExternalAdapterDiagnosticCheck>,
}

fn check(
    code: &str,
    level: &str,
    message: &str,
    hint: Option<&str>,
) -> ExternalAdapterDiagnosticCheck {
    ExternalAdapterDiagnosticCheck {
        code: code.to_string(),
        level: level.to_string(),
        message: message.to_string(),
        hint: hint.map(ToString::to_string),
    }
}

fn summarize(checks: &[ExternalAdapterDiagnosticCheck]) -> String {
    if checks.iter().any(|c| c.level == "error") {
        "fail".to_string()
    } else if checks.iter().any(|c| c.level == "warn") {
        "warn".to_string()
    } else {
        "pass".to_string()
    }
}

fn has_credential_reference(cfg: &ExternalAdapterConfig) -> bool {
    !effective_credential_bindings(cfg)
        .unwrap_or_default()
        .is_empty()
}

fn effective_credential_bindings(
    cfg: &ExternalAdapterConfig,
) -> Result<Vec<super::credential_bindings::CredentialBinding>, String> {
    if !cfg.credential_bindings.is_empty() {
        if cfg
            .credential_provider_key
            .as_deref()
            .is_some_and(|value| !value.trim().is_empty())
            || cfg
                .credential_header
                .as_deref()
                .is_some_and(|value| !value.trim().is_empty())
        {
            return Err(
                "use credentialBindings or the legacy credentialProviderKey/credentialHeader fields, not both"
                    .to_string(),
            );
        }
        let bindings = cfg
            .credential_bindings
            .iter()
            .cloned()
            .map(super::credential_bindings::CredentialBinding::normalized)
            .collect::<Vec<_>>();
        super::credential_bindings::validate_bindings(&bindings)?;
        return Ok(bindings);
    }
    let provider_key = cfg
        .credential_provider_key
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty());
    let Some(provider_key) = provider_key else {
        if cfg
            .credential_header
            .as_deref()
            .is_some_and(|value| !value.trim().is_empty())
        {
            return Err("credentialHeader requires credentialProviderKey".to_string());
        }
        return Ok(Vec::new());
    };
    let header = cfg
        .credential_header
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .unwrap_or("Authorization")
        .to_string();
    let binding = super::credential_bindings::CredentialBinding {
        credential_provider_key: provider_key.to_ascii_lowercase(),
        target: super::credential_bindings::CredentialBindingTarget::Header {
            prefix: header
                .eq_ignore_ascii_case("authorization")
                .then(|| "Bearer ".to_string()),
            name: header,
        },
    };
    super::credential_bindings::validate_bindings(std::slice::from_ref(&binding))?;
    Ok(vec![binding])
}

fn static_wake_header_allowed(name: &str) -> bool {
    matches!(
        name.to_ascii_lowercase().as_str(),
        "accept" | "user-agent" | "x-hsm-event" | "x-hsm-schema"
    )
}

pub fn diagnose_config(raw: &Value) -> ExternalAdapterDiagnostics {
    let mut checks = Vec::new();
    checks.push(check(
        "external_cost_safe",
        "info",
        "External adapter wakes never run a Company OS server-side model and never emit usage/costUsd.",
        None,
    ));
    let cfg = match parse_config(raw) {
        Ok(cfg) => cfg,
        Err(_) => {
            checks.push(check(
                "external_config_shape_invalid",
                "error",
                "External adapter config has invalid field types or enum values.",
                Some("Use a documented mode and the documented JSON type for each config field."),
            ));
            return ExternalAdapterDiagnostics {
                adapter_type: "external".to_string(),
                status: summarize(&checks),
                checks,
            };
        }
    };

    if cfg.mode == ExternalAdapterMode::Noop {
        checks.push(check(
            "external_mode_noop",
            "info",
            "Mode is noop: wake returns immediately; work is done by an external runner.",
            None,
        ));
        return ExternalAdapterDiagnostics {
            adapter_type: "external".to_string(),
            status: summarize(&checks),
            checks,
        };
    }

    checks.push(check(
        match cfg.mode {
            ExternalAdapterMode::Webhook => "external_mode_webhook",
            ExternalAdapterMode::Bridged => "external_mode_bridged",
            ExternalAdapterMode::Noop => "external_mode_noop",
        },
        "info",
        match cfg.mode {
            ExternalAdapterMode::Webhook => "Mode is webhook: Company OS sends a wake notification then returns.",
            ExternalAdapterMode::Bridged => "Mode is bridged: Company OS sends a wake and mirrors runner progress under bounded timeouts.",
            ExternalAdapterMode::Noop => "Mode is noop.",
        },
        None,
    ));

    let Some(url_value) = cfg.url.as_ref().map(|s| s.trim()).filter(|s| !s.is_empty()) else {
        checks.push(check(
            "external_url_missing",
            "error",
            "Webhook/bridged mode requires adapterConfig.url.",
            Some("Set a http(s) wake endpoint or switch mode to noop."),
        ));
        return ExternalAdapterDiagnostics {
            adapter_type: "external".to_string(),
            status: summarize(&checks),
            checks,
        };
    };

    match reqwest::Url::parse(url_value) {
        Ok(url) => {
            if url.scheme() != "http" && url.scheme() != "https" {
                checks.push(check(
                    "external_url_protocol_invalid",
                    "error",
                    &format!("Unsupported URL protocol: {}", url.scheme()),
                    Some("Use http:// or https:// for external runner wake endpoints."),
                ));
            } else {
                checks.push(check(
                    "external_url_valid",
                    "info",
                    &format!("Configured endpoint: {url}"),
                    None,
                ));
            }
        }
        Err(_) => checks.push(check(
            "external_url_invalid",
            "error",
            &format!("Invalid URL: {url_value}"),
            None,
        )),
    }

    let wake_plan = build_wake_plan_from_config(&cfg);
    match validate_wake_request_config(&cfg, &wake_plan) {
        Ok(()) => checks.push(check(
            "external_request_shape_valid",
            "info",
            "Wake method and headers are valid HTTP request metadata.",
            None,
        )),
        Err(error) => checks.push(check(
            "external_request_shape_invalid",
            "error",
            &error.to_string(),
            Some("Use a valid HTTP method and string-valued HTTP header names and values."),
        )),
    }

    if has_credential_reference(&cfg) {
        checks.push(check(
            "external_webhook_authenticated",
            "info",
            "Webhook authentication uses a company-scoped vault reference.",
            None,
        ));
    } else {
        checks.push(check(
            "external_webhook_unauthenticated",
            "warn",
            "Webhook URL is set without an auth header.",
            Some("Set credentialProviderKey or credentialBindings to company connector vault references."),
        ));
    }

    ExternalAdapterDiagnostics {
        adapter_type: "external".to_string(),
        status: summarize(&checks),
        checks,
    }
}

pub fn config_schema_json() -> Value {
    json!({
        "adapterType": "external",
        "groups": [
            {
                "name": "Wake",
                "fields": [
                    {"key": "mode", "type": "select", "default": "noop", "options": ["noop", "webhook", "bridged"]},
                    {"key": "url", "type": "text", "visibleWhen": {"mode": ["webhook", "bridged"]}},
                    {"key": "method", "type": "text", "default": "POST", "visibleWhen": {"mode": ["webhook", "bridged"]}},
                    {"key": "headers", "type": "json", "description": "Allowlisted non-secret static headers only", "visibleWhen": {"mode": ["webhook", "bridged"]}},
                    {"key": "credentialProviderKey", "type": "text", "description": "Company connector vault reference", "visibleWhen": {"mode": ["webhook", "bridged"]}},
                    {"key": "credentialHeader", "type": "text", "default": "Authorization", "description": "Legacy header target for credentialProviderKey", "visibleWhen": {"mode": ["webhook", "bridged"]}},
                    {"key": "credentialBindings", "type": "json", "description": "Vault references mapped to header, query, or JSON Pointer targets", "visibleWhen": {"mode": ["webhook", "bridged"]}},
                    {"key": "payloadTemplate", "type": "json", "visibleWhen": {"mode": ["webhook", "bridged"]}},
                    {"key": "timeoutMs", "type": "number", "visibleWhen": {"mode": ["webhook", "bridged"]}},
                    {"key": "claimGraceMs", "type": "number", "default": DEFAULT_CLAIM_GRACE_MS, "visibleWhen": {"mode": ["bridged"]}},
                    {"key": "bridgedTimeoutMs", "type": "number", "default": DEFAULT_BRIDGED_IDLE_TIMEOUT_MS, "visibleWhen": {"mode": ["bridged"]}},
                    {"key": "bridgedMaxMs", "type": "number", "default": DEFAULT_BRIDGED_MAX_MS, "visibleWhen": {"mode": ["bridged"]}},
                    {"key": "pollIntervalMs", "type": "number", "default": DEFAULT_POLL_INTERVAL_MS, "visibleWhen": {"mode": ["bridged"]}}
                ]
            },
            {
                "name": "Runner",
                "fields": [
                    {"key": "model", "type": "text"},
                    {"key": "effort", "type": "select", "options": ["low", "medium", "high"]},
                    {"key": "maxTurnsPerRun", "type": "number"},
                    {"key": "workspaceStrategy", "type": "json"},
                    {"key": "instructionsFilePath", "type": "text", "managed": true}
                ]
            }
        ]
    })
}

async fn get_contract() -> Json<Value> {
    Json(json!({
        "schema": "hsm.company_os.external_adapter.v1",
        "capabilities": capabilities(),
        "configSchema": config_schema_json(),
        "defaultWakePlan": build_wake_plan(&json!({"mode": "noop"}))
            .expect("static noop external adapter config must be valid"),
        "notes": [
            "Company OS-native first; no Paperclip drop-in claim.",
            "External runner materializes desired skills and performs compute outside Company OS."
        ]
    }))
}

async fn post_diagnose(Json(body): Json<Value>) -> Json<Value> {
    let adapter_config = body
        .get("adapterConfig")
        .or_else(|| body.get("adapter_config"))
        .unwrap_or(&body);
    Json(json!({
        "diagnostics": diagnose_config(adapter_config),
        "wakePlan": build_wake_plan(adapter_config).ok(),
    }))
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ExternalWakeBody {
    #[serde(default)]
    pub task_id: Option<Uuid>,
    #[serde(default)]
    pub company_agent_id: Option<Uuid>,
    #[serde(default)]
    pub external_run_id: Option<String>,
    #[serde(default, alias = "adapter_config")]
    pub adapter_config: Option<Value>,
    #[serde(default)]
    pub actor: Option<String>,
    #[serde(default)]
    pub prompt: Option<String>,
    #[serde(default)]
    pub context: Option<Value>,
    #[serde(default)]
    pub instructions_bundle: Option<Value>,
    #[serde(default)]
    pub skills: Option<Value>,
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
struct RunnerEventBody {
    #[serde(default)]
    runner_id: Option<String>,
    #[serde(default)]
    message: Option<String>,
    #[serde(default)]
    status: Option<String>,
    #[serde(default)]
    progress: Option<f64>,
    #[serde(default)]
    summary: Option<String>,
    #[serde(default)]
    error: Option<String>,
    #[serde(default)]
    payload: Option<Value>,
}

#[derive(sqlx::FromRow)]
struct ExternalRunRow {
    id: Uuid,
    company_id: Uuid,
    task_id: Option<Uuid>,
    company_agent_id: Option<Uuid>,
    external_run_id: Option<String>,
    status: String,
    meta: SqlxJson<Value>,
}

#[derive(sqlx::FromRow)]
struct ReconcileRunRow {
    id: Uuid,
    company_id: Uuid,
    started_at: DateTime<Utc>,
    last_runner_event_at: Option<DateTime<Utc>>,
    claimed: bool,
    meta: SqlxJson<Value>,
}

#[derive(sqlx::FromRow)]
struct LockedReconcileRunRow {
    id: Uuid,
    company_id: Uuid,
    task_id: Option<Uuid>,
    started_at: DateTime<Utc>,
    meta: SqlxJson<Value>,
}

#[derive(sqlx::FromRow)]
struct ReconcileActivity {
    last_runner_event_at: Option<DateTime<Utc>>,
    claimed: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct ReconcileDecision {
    event_type: &'static str,
    phase: &'static str,
    summary: &'static str,
    reason: &'static str,
    elapsed_ms: u64,
    limit_ms: u64,
}

#[derive(Debug)]
enum ExternalMutationError {
    NotFound,
    Conflict(&'static str),
    Database(sqlx::Error),
}

#[derive(Debug)]
pub enum ExternalDispatchError {
    InvalidRequest(String),
    Conflict(String),
    AdmissionRefused(StatusCode, String),
    Internal(&'static str),
    Upstream(&'static str),
}

impl std::fmt::Display for ExternalDispatchError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::InvalidRequest(message)
            | Self::Conflict(message)
            | Self::AdmissionRefused(_, message) => formatter.write_str(message),
            Self::Internal(message) | Self::Upstream(message) => formatter.write_str(message),
        }
    }
}

impl std::error::Error for ExternalDispatchError {}

impl ExternalDispatchError {
    pub(super) fn status_code(&self) -> StatusCode {
        match self {
            Self::InvalidRequest(_) => StatusCode::BAD_REQUEST,
            Self::Conflict(_) => StatusCode::CONFLICT,
            Self::AdmissionRefused(status, _) => *status,
            Self::Internal(_) => StatusCode::INTERNAL_SERVER_ERROR,
            Self::Upstream(_) => StatusCode::BAD_GATEWAY,
        }
    }
}

fn dispatch_database_error(error: sqlx::Error, operation: &'static str) -> ExternalDispatchError {
    tracing::error!(
        target: "hsm.external_adapter",
        %error,
        %operation,
        "external adapter database operation failed"
    );
    ExternalDispatchError::Internal("external adapter database operation failed")
}

fn reconcile_database_error(
    error: sqlx::Error,
    operation: &'static str,
    company_id: Uuid,
    run_id: Option<Uuid>,
) -> ExternalDispatchError {
    tracing::error!(
        target: "hsm.external_adapter",
        %error,
        %operation,
        %company_id,
        ?run_id,
        "external adapter reconciliation database operation failed"
    );
    ExternalDispatchError::Internal("external adapter reconciliation failed")
}

impl From<sqlx::Error> for ExternalMutationError {
    fn from(error: sqlx::Error) -> Self {
        Self::Database(error)
    }
}

fn body_adapter_config(body: &ExternalWakeBody) -> Value {
    body.adapter_config.clone().unwrap_or_else(|| json!({}))
}

fn clean_opt_string(raw: &Option<String>) -> Option<String> {
    raw.as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
}

fn merge_payload_template(template: &Value, runtime: Value) -> Value {
    match (template, runtime) {
        (Value::Object(base), Value::Object(extra)) => {
            let mut merged = base.clone();
            for (k, v) in extra {
                merged.insert(k, v);
            }
            Value::Object(merged)
        }
        (_, runtime) => runtime,
    }
}

fn external_adapter_meta(
    adapter_config: &Value,
    wake_plan: &ExternalAdapterWakePlan,
    diagnostics: &ExternalAdapterDiagnostics,
    body: &ExternalWakeBody,
) -> Value {
    let wake_delivery_state = if wake_plan.mode == ExternalAdapterMode::Noop {
        "not_required"
    } else {
        "pending"
    };
    let mut meta = json!({
        "execution_mode": "external_adapter",
        "runner_completed": false,
        "execution_verified": false,
        "adapter_type": "external",
        "external_adapter": {
            "schema": "hsm.company_os.external_adapter.run.v1",
            "runner_completed": false,
            "execution_verified": false,
            "request_identity": external_wake_request_identity(adapter_config, wake_plan, body),
            "adapter_config": adapter_config,
            "wake_plan": wake_plan,
            "diagnostics": diagnostics,
            "wake_delivery_state": wake_delivery_state,
            "actor": clean_opt_string(&body.actor),
            "prompt": clean_opt_string(&body.prompt),
            "context": body.context.clone().unwrap_or_else(|| json!({})),
            "instructions_bundle": body.instructions_bundle.clone().unwrap_or(Value::Null),
            "skills": body.skills.clone().unwrap_or(Value::Null),
            "server_runs_model": false,
            "emits_usage_or_cost": false,
            "cost_usd": Value::Null,
        }
    });
    super::runtime_composition::attach_current_digest(&mut meta);
    meta
}

fn external_wake_request_identity(
    adapter_config: &Value,
    wake_plan: &ExternalAdapterWakePlan,
    body: &ExternalWakeBody,
) -> Value {
    let mut identity = json!({
        "adapter_config": adapter_config,
        "wake_plan": wake_plan,
        "actor": clean_opt_string(&body.actor),
        "prompt": clean_opt_string(&body.prompt),
        "context": body.context.clone().unwrap_or_else(|| json!({})),
        "instructions_bundle": body.instructions_bundle.clone().unwrap_or(Value::Null),
        "skills": body.skills.clone().unwrap_or(Value::Null),
    });
    if body.task_id.is_some() {
        let identity = identity
            .as_object_mut()
            .expect("external wake request identity is an object");
        identity.remove("actor");
        identity.insert("company_agent_id".to_string(), json!(body.company_agent_id));
    }
    identity
}

fn stored_external_wake_request_identity(run: &ExternalRunRow) -> Value {
    let mut identity = run
        .meta
        .0
        .pointer("/external_adapter/request_identity")
        .cloned()
        .unwrap_or_else(|| {
            let external = run
                .meta
                .0
                .get("external_adapter")
                .cloned()
                .unwrap_or_else(|| json!({}));
            json!({
                "adapter_config": external.get("adapter_config").cloned().unwrap_or_else(|| json!({})),
                "wake_plan": external.get("wake_plan").cloned().unwrap_or(Value::Null),
                "actor": external.get("actor").cloned().unwrap_or(Value::Null),
                "prompt": external.get("prompt").cloned().unwrap_or(Value::Null),
                "context": external.get("context").cloned().unwrap_or_else(|| json!({})),
                "instructions_bundle": external.get("instructions_bundle").cloned().unwrap_or(Value::Null),
                "skills": external.get("skills").cloned().unwrap_or(Value::Null),
            })
        });
    if run.task_id.is_some() {
        let identity = identity
            .as_object_mut()
            .expect("stored external wake request identity is an object");
        identity.remove("actor");
        identity.insert("company_agent_id".to_string(), json!(run.company_agent_id));
    }
    identity
}

fn ensure_existing_wake_matches_request(
    run: &ExternalRunRow,
    body: &ExternalWakeBody,
    request_identity: &Value,
) -> Result<(), ExternalDispatchError> {
    if run.task_id != body.task_id || run.company_agent_id != body.company_agent_id {
        return Err(ExternalDispatchError::Conflict(
            "external adapter idempotency key is bound to different run references".to_string(),
        ));
    }
    if stored_external_wake_request_identity(run) != *request_identity {
        return Err(ExternalDispatchError::Conflict(
            "external adapter idempotency key is bound to a different wake request".to_string(),
        ));
    }
    Ok(())
}

fn idempotent_wake_response(
    run: &ExternalRunRow,
    fallback_wake_plan: &ExternalAdapterWakePlan,
    fallback_diagnostics: &ExternalAdapterDiagnostics,
) -> Value {
    let wake_plan = run
        .meta
        .0
        .pointer("/external_adapter/wake_plan")
        .cloned()
        .unwrap_or_else(|| json!(fallback_wake_plan));
    let diagnostics = run
        .meta
        .0
        .pointer("/external_adapter/diagnostics")
        .cloned()
        .unwrap_or_else(|| json!(fallback_diagnostics));
    json!({
        "run": existing_to_json(run),
        "wakePlan": wake_plan,
        "diagnostics": diagnostics,
        "idempotent": true,
    })
}

fn mark_external_meta(mut meta: Value, patch: Value) -> Value {
    if !meta.is_object() {
        meta = json!({});
    }
    let mut external = meta
        .get("external_adapter")
        .cloned()
        .filter(|v| v.is_object())
        .unwrap_or_else(|| json!({}));
    if let (Some(obj), Some(patch_obj)) = (external.as_object_mut(), patch.as_object()) {
        for (k, v) in patch_obj {
            obj.insert(k.clone(), v.clone());
        }
    }
    // Completion acknowledges delivery of a result. Only a separate evaluator
    // can attest to its quality, never a patch from the runner or wake lane.
    external["execution_verified"] = json!(false);
    if let Some(obj) = meta.as_object_mut() {
        obj.insert(
            "runner_completed".to_string(),
            json!(external["runner_completed"] == true),
        );
        obj.insert("external_adapter".to_string(), external);
        obj.insert("execution_mode".to_string(), json!("external_adapter"));
        obj.insert("adapter_type".to_string(), json!("external"));
        obj.insert("execution_verified".to_string(), json!(false));
    }
    meta
}

fn meta_u64(meta: &Value, path: &[&str], default: u64) -> u64 {
    let mut cur = meta;
    for key in path {
        let Some(next) = cur.get(*key) else {
            return default;
        };
        cur = next;
    }
    cur.as_u64().unwrap_or(default)
}

fn elapsed_ms(now: DateTime<Utc>, since: DateTime<Utc>) -> u64 {
    now.signed_duration_since(since).num_milliseconds().max(0) as u64
}

fn classify_bridged_timeout(
    row: &ReconcileRunRow,
    now: DateTime<Utc>,
) -> Option<ReconcileDecision> {
    let claim_grace_ms = meta_u64(
        &row.meta.0,
        &["external_adapter", "wake_plan", "claim_grace_ms"],
        DEFAULT_CLAIM_GRACE_MS,
    );
    let idle_timeout_ms = meta_u64(
        &row.meta.0,
        &["external_adapter", "wake_plan", "bridged_timeout_ms"],
        DEFAULT_BRIDGED_IDLE_TIMEOUT_MS,
    );
    let max_lifetime_ms = meta_u64(
        &row.meta.0,
        &["external_adapter", "wake_plan", "bridged_max_ms"],
        DEFAULT_BRIDGED_MAX_MS,
    );

    let paused_ms = row.meta.0["pi_paused_ms"]
        .as_u64()
        .unwrap_or(0)
        .min(86_400_000);
    let lifetime_ms = elapsed_ms(now, row.started_at).saturating_sub(paused_ms);
    if lifetime_ms >= max_lifetime_ms {
        return Some(ReconcileDecision {
            event_type: "external_adapter_max_lifetime_timeout",
            phase: "reconcile",
            summary: "External bridged wake exceeded its maximum lifetime.",
            reason: "max_lifetime_timeout",
            elapsed_ms: lifetime_ms,
            limit_ms: max_lifetime_ms,
        });
    }

    if !row.claimed {
        let unclaimed_ms = elapsed_ms(now, row.started_at);
        if unclaimed_ms >= claim_grace_ms {
            return Some(ReconcileDecision {
                event_type: "external_adapter_claim_timeout",
                phase: "reconcile",
                summary: "External bridged wake timed out waiting for runner claim.",
                reason: "claim_timeout",
                elapsed_ms: unclaimed_ms,
                limit_ms: claim_grace_ms,
            });
        }
        return None;
    }

    let last_activity = row.last_runner_event_at.unwrap_or(row.started_at);
    let idle_ms = elapsed_ms(now, last_activity);
    if idle_ms >= idle_timeout_ms {
        return Some(ReconcileDecision {
            event_type: "external_adapter_idle_timeout",
            phase: "reconcile",
            summary: "External bridged wake timed out after runner silence.",
            reason: "idle_timeout",
            elapsed_ms: idle_ms,
            limit_ms: idle_timeout_ms,
        });
    }

    None
}

fn external_event_body(event_type: &str, phase: &str, payload: Value) -> AppendRunEventBody {
    AppendRunEventBody {
        event_type: event_type.to_string(),
        phase: Some(phase.to_string()),
        lane: Some("external_adapter".to_string()),
        backend: Some("external".to_string()),
        model: None,
        tool_name: None,
        duration_ms: None,
        error_code: None,
        fallback_reason: None,
        payload: Some(payload),
    }
}

async fn append_external_event_tx(
    tx: &mut Transaction<'_, Postgres>,
    run: &ExternalRunRow,
    body: &AppendRunEventBody,
) -> Result<run_execution_events::RunExecutionEventRow, sqlx::Error> {
    run_execution_events::append_guarded_tx(tx, run.id, run.company_id, run.task_id, body).await
}

/// Resolve the run's task without taking a run lock, then acquire the task
/// authority fence first. Every task-bound terminal adapter path must call
/// this before locking or updating the run.
async fn lock_external_task_for_run_tx(
    tx: &mut Transaction<'_, Postgres>,
    company_id: Uuid,
    run_id: Uuid,
) -> Result<Option<(Option<Uuid>, Option<String>)>, ExternalMutationError> {
    let resolved_task_id: Option<Option<Uuid>> =
        sqlx::query_scalar("SELECT task_id FROM agent_runs WHERE id=$1 AND company_id=$2")
            .bind(run_id)
            .bind(company_id)
            .fetch_optional(&mut **tx)
            .await?;
    let Some(resolved_task_id) = resolved_task_id else {
        return Ok(None);
    };
    let task_state = if let Some(task_id) = resolved_task_id {
        let state: Option<String> =
            sqlx::query_scalar("SELECT state FROM tasks WHERE company_id=$1 AND id=$2 FOR UPDATE")
                .bind(company_id)
                .bind(task_id)
                .fetch_optional(&mut **tx)
                .await?;
        Some(state.ok_or(ExternalMutationError::Conflict(
            "external adapter task no longer exists",
        ))?)
    } else {
        None
    };
    Ok(Some((resolved_task_id, task_state)))
}

/// Atomically release a failed task-bound adapter attempt. The task receipt
/// names both the exact run and the exact run-execution receipt that justified
/// reopening it; linked and unlinked tasks share the same retry semantics.
async fn settle_external_failure_task_tx(
    tx: &mut Transaction<'_, Postgres>,
    run: &ExternalRunRow,
    locked_task_state: Option<&str>,
    receipt: &run_execution_events::RunExecutionEventRow,
) -> Result<(), ExternalMutationError> {
    let Some(task_id) = run.task_id else {
        return Ok(());
    };
    if !matches!(run.status.as_str(), "error" | "cancelled") || receipt.run_id != run.id {
        return Err(ExternalMutationError::Database(sqlx::Error::Protocol(
            "external failure settlement lacks exact terminal run receipt".to_string(),
        )));
    }
    if locked_task_state != Some("in_progress") {
        return Err(ExternalMutationError::Conflict(
            "external adapter task is no longer in progress",
        ));
    }
    let updated = sqlx::query(
        r#"UPDATE tasks
           SET state='open',
               terminal_run_id=NULL,
               checked_out_by=NULL,
               checked_out_until=NULL,
               updated_at=now()
           WHERE company_id=$1 AND id=$2 AND state='in_progress'"#,
    )
    .bind(run.company_id)
    .bind(task_id)
    .execute(&mut **tx)
    .await?
    .rows_affected();
    if updated != 1 {
        return Err(ExternalMutationError::Conflict(
            "external adapter task changed during failure settlement",
        ));
    }
    let actor = run
        .meta
        .0
        .pointer("/external_adapter/actor")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .unwrap_or("external-adapter");
    sqlx::query(
        r#"INSERT INTO governance_events(
               company_id,actor,action,subject_type,subject_id,payload,severity,origin
           ) VALUES($1,$2,'task_run_failed','task',$3,$4,'warn','system')"#,
    )
    .bind(run.company_id)
    .bind(actor)
    .bind(task_id.to_string())
    .bind(SqlxJson(json!({
        "source":"external_adapter",
        "run_id":run.id,
        "run_status":run.status,
        "run_event_id":receipt.id,
        "run_event_seq":receipt.event_seq,
        "run_event_type":receipt.event_type,
        "task_state":"open",
    })))
    .execute(&mut **tx)
    .await?;
    Ok(())
}

async fn fetch_external_run_tx(
    tx: &mut Transaction<'_, Postgres>,
    company_id: Uuid,
    run_id: Uuid,
) -> Result<Option<ExternalRunRow>, sqlx::Error> {
    sqlx::query_as::<_, ExternalRunRow>(
        r#"SELECT id, company_id, task_id, company_agent_id, external_run_id, status, meta
           FROM agent_runs
           WHERE id = $1 AND company_id = $2
           FOR UPDATE"#,
    )
    .bind(run_id)
    .bind(company_id)
    .fetch_optional(&mut **tx)
    .await
}

async fn has_runner_receipt_tx(
    tx: &mut Transaction<'_, Postgres>,
    run_id: Uuid,
) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar(
        r#"SELECT EXISTS(
               SELECT 1
               FROM run_execution_events
               WHERE run_id = $1
                 AND event_type IN (
                     'external_adapter_runner_claimed',
                     'external_adapter_runner_progress',
                     'external_adapter_runner_completed',
                     'external_adapter_execution_settlement_pending'
                 )
           )"#,
    )
    .bind(run_id)
    .fetch_one(&mut **tx)
    .await
}

async fn ensure_wake_refs(
    pool: &PgPool,
    company_id: Uuid,
    body: &ExternalWakeBody,
) -> Result<(), ExternalDispatchError> {
    if let Some(task_id) = body.task_id {
        let ok: bool = sqlx::query_scalar(
            "SELECT EXISTS(SELECT 1 FROM tasks WHERE id = $1 AND company_id = $2)",
        )
        .bind(task_id)
        .bind(company_id)
        .fetch_one(pool)
        .await
        .map_err(|error| dispatch_database_error(error, "validate wake task reference"))?;
        if !ok {
            return Err(ExternalDispatchError::InvalidRequest(
                "task_id not in company".to_string(),
            ));
        }
    }
    if let Some(agent_id) = body.company_agent_id {
        let ok: bool = sqlx::query_scalar(
            "SELECT EXISTS(SELECT 1 FROM company_agents WHERE id = $1 AND company_id = $2)",
        )
        .bind(agent_id)
        .bind(company_id)
        .fetch_one(pool)
        .await
        .map_err(|error| dispatch_database_error(error, "validate wake agent reference"))?;
        if !ok {
            return Err(ExternalDispatchError::InvalidRequest(
                "company_agent_id not in company".to_string(),
            ));
        }
    }
    Ok(())
}

async fn canonical_task_bound_wake_actor(
    pool: &PgPool,
    company_id: Uuid,
    company_agent_id: Option<Uuid>,
) -> Result<Option<String>, ExternalDispatchError> {
    let Some(company_agent_id) = company_agent_id else {
        return Ok(None);
    };
    sqlx::query_scalar(
        r#"SELECT name
           FROM company_agents
           WHERE id=$1
             AND company_id=$2
             AND btrim(name) <> ''"#,
    )
    .bind(company_agent_id)
    .bind(company_id)
    .fetch_optional(pool)
    .await
    .map_err(|error| dispatch_database_error(error, "canonicalize task-bound wake actor"))
}

async fn load_external_run_by_external_id(
    pool: &PgPool,
    company_id: Uuid,
    external_run_id: &str,
    operation: &'static str,
) -> Result<Option<ExternalRunRow>, ExternalDispatchError> {
    sqlx::query_as::<_, ExternalRunRow>(
        r#"SELECT id, company_id, task_id, company_agent_id, external_run_id, status, meta
           FROM agent_runs
           WHERE company_id = $1
             AND external_system = 'external_adapter'
             AND external_run_id = $2"#,
    )
    .bind(company_id)
    .bind(external_run_id)
    .fetch_optional(pool)
    .await
    .map_err(|error| dispatch_database_error(error, operation))
}

async fn replay_exact_external_wake(
    pool: &PgPool,
    company_id: Uuid,
    external_run_id: &str,
    body: &ExternalWakeBody,
    request_identity: &Value,
    wake_plan: &ExternalAdapterWakePlan,
    diagnostics: &ExternalAdapterDiagnostics,
    operation: &'static str,
) -> Result<Option<Value>, ExternalDispatchError> {
    let Some(existing) =
        load_external_run_by_external_id(pool, company_id, external_run_id, operation).await?
    else {
        return Ok(None);
    };
    ensure_existing_wake_matches_request(&existing, body, request_identity)?;
    ensure_existing_wake_is_replayable(pool, &existing).await?;
    Ok(Some(idempotent_wake_response(
        &existing,
        wake_plan,
        diagnostics,
    )))
}

fn validate_wake_request_config(
    cfg: &ExternalAdapterConfig,
    wake_plan: &ExternalAdapterWakePlan,
) -> Result<(), ExternalDispatchError> {
    if cfg.mode == ExternalAdapterMode::Noop {
        return Ok(());
    }

    reqwest::Method::from_bytes(wake_plan.method.as_bytes()).map_err(|_| {
        ExternalDispatchError::InvalidRequest("invalid external adapter wake method".to_string())
    })?;
    let delivery_url = wake_plan.delivery_url.as_deref().ok_or_else(|| {
        ExternalDispatchError::InvalidRequest(
            "external adapter wake URL is required for webhook/bridged mode".to_string(),
        )
    })?;
    let parsed_url = crate::tools::security::validate_outbound_url(delivery_url)
        .map_err(ExternalDispatchError::InvalidRequest)?;
    if parsed_url.query_pairs().any(|(name, _)| {
        let name = name.to_ascii_lowercase();
        [
            "token",
            "secret",
            "key",
            "signature",
            "password",
            "credential",
            "bearer",
        ]
        .iter()
        .any(|marker| name.contains(marker))
    }) {
        return Err(ExternalDispatchError::InvalidRequest(
            "credential-shaped URL query parameters are forbidden; use a vault reference"
                .to_string(),
        ));
    }
    let credential_bindings =
        effective_credential_bindings(cfg).map_err(ExternalDispatchError::InvalidRequest)?;
    if !credential_bindings.is_empty() && parsed_url.scheme() != "https" {
        return Err(ExternalDispatchError::InvalidRequest(
            "credential-bearing external adapter wakes require HTTPS".to_string(),
        ));
    }
    if !cfg.headers.is_null() && !cfg.headers.is_object() {
        return Err(ExternalDispatchError::InvalidRequest(
            "external adapter wake headers must be an object of string values".to_string(),
        ));
    }
    for (name, value) in cfg.headers.as_object().into_iter().flatten() {
        reqwest::header::HeaderName::from_bytes(name.as_bytes()).map_err(|_| {
            ExternalDispatchError::InvalidRequest(
                "invalid external adapter wake header name".to_string(),
            )
        })?;
        let Some(value) = value.as_str() else {
            return Err(ExternalDispatchError::InvalidRequest(
                "external adapter wake headers must be an object of string values".to_string(),
            ));
        };
        reqwest::header::HeaderValue::from_str(value).map_err(|_| {
            ExternalDispatchError::InvalidRequest(
                "invalid external adapter wake header value".to_string(),
            )
        })?;
        if !static_wake_header_allowed(name) {
            return Err(ExternalDispatchError::InvalidRequest(format!(
                "external adapter static header {name:?} is not allowlisted; authentication headers require a vault reference"
            )));
        }
        if credential_bindings.iter().any(|binding| {
            matches!(
                &binding.target,
                super::credential_bindings::CredentialBindingTarget::Header { name: target, .. }
                    if target.eq_ignore_ascii_case(name)
            )
        }) {
            return Err(ExternalDispatchError::InvalidRequest(
                "a credential header cannot overwrite a configured static wake header".to_string(),
            ));
        }
    }
    for binding in &credential_bindings {
        match &binding.target {
            super::credential_bindings::CredentialBindingTarget::Query { name }
                if parsed_url
                    .query_pairs()
                    .any(|(existing, _)| existing == name.as_str()) =>
            {
                return Err(ExternalDispatchError::InvalidRequest(
                    "credential query target conflicts with an existing URL parameter".into(),
                ));
            }
            super::credential_bindings::CredentialBindingTarget::JsonField { .. }
                if matches!(wake_plan.method.as_str(), "GET" | "HEAD") =>
            {
                return Err(ExternalDispatchError::InvalidRequest(
                    "JSON credential fields require a request body".into(),
                ));
            }
            _ => {}
        }
    }
    Ok(())
}

async fn maybe_send_wake(
    pool: &PgPool,
    company_id: Uuid,
    cfg: &ExternalAdapterConfig,
    wake_plan: &ExternalAdapterWakePlan,
    run: &ExternalRunRow,
    body: &ExternalWakeBody,
) -> Result<Option<Value>, WakeSendError> {
    if cfg.mode == ExternalAdapterMode::Noop {
        return Ok(None);
    }
    let Some(url) = wake_plan.delivery_url.as_deref() else {
        return Ok(None);
    };
    let timeout = if wake_plan.timeout_ms == 0 {
        10_000
    } else {
        wake_plan.timeout_ms.clamp(1_000, 120_000)
    };
    let (client, governed_url) = crate::tools::security::governed_outbound_client(url)
        .await
        .map_err(WakeSendError::Invalid)?;
    let method = reqwest::Method::from_bytes(wake_plan.method.as_bytes())
        .map_err(|error| WakeSendError::Invalid(format!("invalid wake method: {error}")))?;
    let runtime_payload = json!({
        "schema": "hsm.company_os.external_adapter.wake.v1",
        "company_id": run.company_id,
        "run_id": run.id,
        "task_id": run.task_id,
        "company_agent_id": run.company_agent_id,
        "external_run_id": run.external_run_id,
        "actor": clean_opt_string(&body.actor),
        "prompt": clean_opt_string(&body.prompt),
        "context": body.context.clone().unwrap_or_else(|| json!({})),
        "instructions_bundle": body.instructions_bundle.clone().unwrap_or(Value::Null),
        "approval_continuation": pi_durable::enabled(cfg) && body.instructions_bundle.as_ref().and_then(|b|b.get("approval_continuation")).and_then(Value::as_bool).unwrap_or(false),
        "skills": body.skills.clone().unwrap_or(Value::Null),
        "wake_plan": wake_plan,
    });
    let mut payload = merge_payload_template(&cfg.payload_template, runtime_payload);
    let mut delivery_url = governed_url.to_string();
    let credential_bindings = effective_credential_bindings(cfg).map_err(WakeSendError::Invalid)?;
    let mut binding_headers = Vec::new();
    let mut resolved_secrets = Vec::new();
    if pi_durable::enabled(cfg) {
        if let Some(binding) = body
            .instructions_bundle
            .as_ref()
            .and_then(|bundle| bundle.get("run_binding"))
        {
            for field in ["payload", "signature"] {
                if let Some(value) = binding.get(field).and_then(Value::as_str) {
                    resolved_secrets.push(value.to_owned());
                }
            }
        }
    }
    for binding in &credential_bindings {
        let authorized =
            super::openapi_connector::generic_connector_credential_authorized_for_agent(
                pool,
                company_id,
                &binding.credential_provider_key,
                url,
                run.company_agent_id,
            )
            .await
            .map_err(|_| WakeSendError::Internal("credential authorization failed".to_string()))?;
        if !authorized {
            return Err(WakeSendError::Invalid(
                "company credential is missing or not granted to this agent".to_string(),
            ));
        }
        let secret = super::openapi_connector::resolve_credential(
            pool,
            company_id,
            &binding.credential_provider_key,
            url,
            run.company_agent_id,
        )
        .await
        .map_err(|_| WakeSendError::Internal("credential lookup failed".to_string()))?
        .ok_or_else(|| {
            WakeSendError::Invalid(
                "company credential is missing or not authorized for this wake origin".to_string(),
            )
        })?;
        resolved_secrets.push(secret.clone());
        super::credential_bindings::apply_binding_value(
            binding,
            &secret,
            &mut delivery_url,
            &mut payload,
            &mut binding_headers,
        )
        .map_err(WakeSendError::Invalid)?;
    }
    let mut req = client
        .request(method.clone(), delivery_url)
        .timeout(std::time::Duration::from_millis(timeout));
    if let Some(headers) = cfg.headers.as_object() {
        for (key, value) in headers {
            if let Some(v) = value.as_str() {
                req = req.header(key.as_str(), v);
            }
        }
    }
    for (name, value) in binding_headers {
        req = req.header(name, value);
    }
    if method != reqwest::Method::GET && method != reqwest::Method::HEAD {
        req = req.json(&payload);
    }
    let response = req.send().await.map_err(|error| {
        if error.is_builder() {
            WakeSendError::Invalid("invalid external adapter wake request".to_string())
        } else {
            WakeSendError::Ambiguous("external adapter transport failed".to_string())
        }
    })?;
    let status = response.status();
    let text = super::openapi_connector::read_response_capped(response, MAX_WAKE_RESPONSE_BYTES)
        .await
        .map_err(WakeSendError::Ambiguous)?;
    let redacted_text = super::credential_bindings::redact_bound_secrets(
        &super::work_package_governance::redact_text(&text),
        &resolved_secrets,
    );
    if status == reqwest::StatusCode::NOT_FOUND
        && pi_durable::enabled(cfg)
        && method == reqwest::Method::GET
    {
        return Err(WakeSendError::NotFound(
            "Pi has no persisted submission for this run".into(),
        ));
    }
    if !status.is_success() {
        return Err(WakeSendError::Ambiguous(format!(
            "wake endpoint HTTP {}: {}",
            status.as_u16(),
            redacted_text.chars().take(500).collect::<String>()
        )));
    }
    let mut delivery = json!({
        "url": url,
        "method": wake_plan.method,
        "status": status.as_u16(),
        "response_preview": redacted_text.chars().take(1000).collect::<String>(),
    });
    if pi_durable::enabled(cfg) {
        let result: Value = serde_json::from_str(&redacted_text)
            .map_err(|_| WakeSendError::Ambiguous("Pi returned invalid JSON".into()))?;
        delivery["pi_result"] = json!({
            "status":result.get("status"), "requestId":result.get("requestId"),
            "answer":result.get("answer"), "reason":result.get("reason"),
            "approval_request_ids":result.get("approval_request_ids").and_then(Value::as_array)
                .filter(|ids| !ids.is_empty() && ids.len() <= 16 && ids.iter().all(|id| id.as_str().is_some_and(|id| Uuid::parse_str(id).is_ok()))),
        });
        // Pi grants are private transport authority. Keep only result fields,
        // even if a broken endpoint echoes its authenticated wake envelope.
        delivery["response_preview"] = delivery["pi_result"]
            .to_string()
            .chars()
            .take(1000)
            .collect::<String>()
            .into();
    }
    Ok(Some(delivery))
}

async fn settle_wake_failure(
    pool: &PgPool,
    company_id: Uuid,
    run_id: Uuid,
    wake_error: &str,
    failure_kind: WakeDeliveryFailureKind,
) -> Result<(), ExternalMutationError> {
    let mut tx = pool.begin().await?;
    let Some((resolved_task_id, locked_task_state)) =
        lock_external_task_for_run_tx(&mut tx, company_id, run_id).await?
    else {
        return Err(ExternalMutationError::NotFound);
    };
    let Some(run) = fetch_external_run_tx(&mut tx, company_id, run_id).await? else {
        return Err(ExternalMutationError::NotFound);
    };
    if run.task_id != resolved_task_id {
        return Err(ExternalMutationError::Conflict(
            "external adapter run task changed during wake failure settlement",
        ));
    }
    if run.meta.0.get("execution_mode").and_then(Value::as_str) != Some("external_adapter") {
        return Err(ExternalMutationError::Conflict(
            "run is not an external adapter run",
        ));
    }
    let has_runner_receipt = has_runner_receipt_tx(&mut tx, run.id).await?;
    let preserve_execution_state = failure_kind == WakeDeliveryFailureKind::Ambiguous
        || run.status != "running"
        || has_runner_receipt;
    let wake_delivery_state = if has_runner_receipt {
        "confirmed_by_runner"
    } else if failure_kind == WakeDeliveryFailureKind::Ambiguous {
        "unknown"
    } else {
        "failed"
    };
    let mut meta_patch = json!({
        "wake_error": wake_error,
        "wake_delivery_state": wake_delivery_state,
        "wake_delivery_failure_kind": match failure_kind {
            WakeDeliveryFailureKind::Definitive => "definitive",
            WakeDeliveryFailureKind::Ambiguous => "ambiguous",
        },
        "last_event": "wake_failed",
    });
    if !preserve_execution_state {
        if let Some(patch) = meta_patch.as_object_mut() {
            patch.insert("terminal_status".to_string(), json!("error"));
            patch.insert("execution_verified".to_string(), json!(false));
        }
    }
    let meta = mark_external_meta(run.meta.0.clone(), meta_patch);
    let updated = if !preserve_execution_state {
        sqlx::query_as::<_, ExternalRunRow>(
            r#"UPDATE agent_runs
               SET status = 'error', summary = $3, finished_at = now(), meta = $4
               WHERE id = $1
                 AND company_id = $2
                 AND external_system = 'external_adapter'
                 AND status = 'running'
                 AND meta->>'execution_mode' = 'external_adapter'
                 AND meta #>> '{external_adapter,wake_delivery_state}' = 'pending'
               RETURNING id, company_id, task_id, company_agent_id, external_run_id, status, meta"#,
        )
        .bind(run.id)
        .bind(run.company_id)
        .bind("External adapter wake failed.")
        .bind(SqlxJson(meta))
        .fetch_optional(&mut *tx)
        .await?
    } else {
        sqlx::query_as::<_, ExternalRunRow>(
            r#"UPDATE agent_runs
               SET meta = $4
               WHERE id = $1
                 AND company_id = $2
                 AND status = $3
                 AND external_system = 'external_adapter'
                 AND meta->>'execution_mode' = 'external_adapter'
                 AND meta #>> '{external_adapter,wake_delivery_state}' = 'pending'
               RETURNING id, company_id, task_id, company_agent_id, external_run_id, status, meta"#,
        )
        .bind(run.id)
        .bind(run.company_id)
        .bind(&run.status)
        .bind(SqlxJson(meta))
        .fetch_optional(&mut *tx)
        .await?
    }
    .ok_or(ExternalMutationError::Conflict(
        "external adapter run changed before wake failure settlement",
    ))?;
    let event_body = external_event_body(
        "external_adapter_wake_failed",
        "wake",
        json!({
            "error": wake_error,
            "delivery_outcome": wake_delivery_state,
        }),
    );
    let receipt = append_external_event_tx(&mut tx, &updated, &event_body).await?;
    if !preserve_execution_state {
        settle_external_failure_task_tx(&mut tx, &updated, locked_task_state.as_deref(), &receipt)
            .await?;
    }
    tx.commit().await?;
    run_execution_events::record_reputation_after_commit(
        pool,
        updated.id,
        updated.company_id,
        updated.task_id,
        &event_body,
    )
    .await;
    Ok(())
}

async fn ensure_existing_wake_is_replayable(
    pool: &PgPool,
    run: &ExternalRunRow,
) -> Result<(), ExternalDispatchError> {
    let mode = run
        .meta
        .0
        .pointer("/external_adapter/wake_plan/mode")
        .and_then(Value::as_str);
    if mode == Some("noop") {
        return Ok(());
    }
    match run
        .meta
        .0
        .pointer("/external_adapter/wake_delivery_state")
        .and_then(Value::as_str)
    {
        Some("sent")
        | Some("failed")
        | Some("not_required")
        | Some("confirmed_by_runner")
        | Some("timed_out") => return Ok(()),
        Some("pending") => {
            return Err(ExternalDispatchError::Conflict(
                "external adapter wake delivery proof is pending".to_string(),
            ));
        }
        Some("unknown") => {
            return Err(ExternalDispatchError::Conflict(
                "external adapter wake delivery outcome is unknown".to_string(),
            ));
        }
        _ => {}
    }

    let terminal_delivery_receipt_exists: bool = sqlx::query_scalar(
        r#"SELECT EXISTS(
               SELECT 1 FROM run_execution_events
               WHERE run_id = $1
                 AND company_id = $2
                 AND task_id IS NOT DISTINCT FROM $3
                 AND event_type IN (
                     'external_adapter_wake_sent',
                     'external_adapter_wake_failed'
                 )
           )"#,
    )
    .bind(run.id)
    .bind(run.company_id)
    .bind(run.task_id)
    .fetch_one(pool)
    .await
    .map_err(|error| dispatch_database_error(error, "inspect wake delivery receipts"))?;
    if terminal_delivery_receipt_exists {
        Ok(())
    } else {
        Err(ExternalDispatchError::Conflict(
            "external adapter wake delivery proof is pending".to_string(),
        ))
    }
}

async fn record_wake_sent(
    pool: &PgPool,
    company_id: Uuid,
    run_id: Uuid,
    delivery_payload: Value,
) -> Result<ExternalRunRow, ExternalMutationError> {
    let mut tx = pool.begin().await?;
    let Some((resolved_task_id, _locked_task_state)) =
        lock_external_task_for_run_tx(&mut tx, company_id, run_id).await?
    else {
        return Err(ExternalMutationError::NotFound);
    };
    let Some(run) = fetch_external_run_tx(&mut tx, company_id, run_id).await? else {
        return Err(ExternalMutationError::NotFound);
    };
    if run.task_id != resolved_task_id {
        return Err(ExternalMutationError::Conflict(
            "external adapter run task changed before wake delivery receipt",
        ));
    }
    if run.meta.0.get("execution_mode").and_then(Value::as_str) != Some("external_adapter") {
        return Err(ExternalMutationError::Conflict(
            "run is not an external adapter run",
        ));
    }
    let delivery_state = run
        .meta
        .0
        .pointer("/external_adapter/wake_delivery_state")
        .and_then(Value::as_str);
    if delivery_state != Some("pending") {
        return Err(ExternalMutationError::Conflict(
            "external adapter wake delivery is not pending",
        ));
    }

    let meta = mark_external_meta(
        run.meta.0.clone(),
        json!({
            "wake_delivery_state": "sent",
            "last_event": "wake_sent",
            "last_event_payload": delivery_payload,
        }),
    );
    let updated = sqlx::query_as::<_, ExternalRunRow>(
        r#"UPDATE agent_runs
           SET meta = $3
           WHERE id = $1
             AND company_id = $2
             AND external_system = 'external_adapter'
             AND meta->>'execution_mode' = 'external_adapter'
             AND meta #>> '{external_adapter,wake_delivery_state}' = 'pending'
           RETURNING id, company_id, task_id, company_agent_id, external_run_id, status, meta"#,
    )
    .bind(run.id)
    .bind(run.company_id)
    .bind(SqlxJson(meta))
    .fetch_optional(&mut *tx)
    .await?
    .ok_or(ExternalMutationError::Conflict(
        "external adapter run changed before wake delivery receipt",
    ))?;
    let event_body = external_event_body("external_adapter_wake_sent", "wake", delivery_payload);
    append_external_event_tx(&mut tx, &updated, &event_body).await?;
    tx.commit().await?;
    run_execution_events::record_reputation_after_commit(
        pool,
        updated.id,
        updated.company_id,
        updated.task_id,
        &event_body,
    )
    .await;
    Ok(updated)
}

pub async fn dispatch_external_wake(
    pool: &PgPool,
    company_id: Uuid,
    body: ExternalWakeBody,
) -> Result<Value, ExternalDispatchError> {
    dispatch_external_wake_with_admission(None, pool, company_id, body, None).await
}

/// Request-facing wake path. The optional state parameter keeps this helper
/// visible to the mutation inventory as the handler-owned transaction seam;
/// worker/test callers use the public wrapper above without HTTP admission.
async fn dispatch_external_wake_with_admission(
    state: Option<&ConsoleState>,
    pool: &PgPool,
    company_id: Uuid,
    body: ExternalWakeBody,
    admission: Option<(&HeaderMap, &super::http_api::VerifiedMutationAdmission)>,
) -> Result<Value, ExternalDispatchError> {
    let pi_runtime = body_adapter_config(&body)["runtime"] == "pi_durable";
    let task_id = body.task_id;
    let result =
        dispatch_external_wake_with_admission_inner(state, pool, company_id, body, admission).await;
    if pi_runtime {
        if let Err(error) = &result {
            if error.status_code().is_client_error() {
                pi_durable::record_dispatch_refusal(pool, company_id, task_id, error).await;
            }
        }
    }
    result
}

async fn dispatch_external_wake_with_admission_inner(
    _state: Option<&ConsoleState>,
    pool: &PgPool,
    company_id: Uuid,
    mut body: ExternalWakeBody,
    admission: Option<(&HeaderMap, &super::http_api::VerifiedMutationAdmission)>,
) -> Result<Value, ExternalDispatchError> {
    let adapter_config = body_adapter_config(&body);
    let mut cfg = parse_config(&adapter_config).map_err(|_| {
        ExternalDispatchError::InvalidRequest("invalid external adapter config shape".to_string())
    })?;
    pi_durable::configure(&mut cfg);
    let wake_plan = build_wake_plan_from_config(&cfg);
    validate_wake_request_config(&cfg, &wake_plan)?;
    let diagnostics = diagnose_config(&adapter_config);
    if diagnostics.status == "fail" {
        return Err(ExternalDispatchError::InvalidRequest(format!(
            "external adapter config failed diagnostics: {:?}",
            diagnostics.checks
        )));
    }
    if body.task_id.is_none() {
        // Notification-only wakes retain their original validation ordering:
        // invalid references refuse even when an explicit replay key exists.
        ensure_wake_refs(pool, company_id, &body).await?;
    } else {
        // Caller-authored actor text is never task execution authority or
        // attribution. Canonicalize it before every replay-identity lookup;
        // fresh creation re-resolves and locks the active row below.
        body.actor =
            canonical_task_bound_wake_actor(pool, company_id, body.company_agent_id).await?;
    }
    let mut request_identity = external_wake_request_identity(&adapter_config, &wake_plan, &body);
    let explicit_ext_run_id = clean_opt_string(&body.external_run_id);
    let base_ext_run_id = explicit_ext_run_id.clone().unwrap_or_else(|| {
        format!(
            "external-wake:{}",
            body.task_id
                .map(|id| id.to_string())
                .unwrap_or_else(|| Uuid::new_v4().to_string())
        )
    });

    let ext_run_id = if explicit_ext_run_id.is_some() {
        if let Some(response) = replay_exact_external_wake(
            pool,
            company_id,
            &base_ext_run_id,
            &body,
            &request_identity,
            &wake_plan,
            &diagnostics,
            "lookup explicit wake idempotency key",
        )
        .await?
        {
            return Ok(response);
        }
        base_ext_run_id
    } else if body.task_id.is_some() {
        let latest = sqlx::query_as::<_, ExternalRunRow>(
            r#"SELECT id, company_id, task_id, company_agent_id, external_run_id, status, meta
               FROM agent_runs
               WHERE company_id = $1
                 AND external_system = 'external_adapter'
                 AND (external_run_id = $2 OR external_run_id LIKE $2 || ':rerun:%')
               ORDER BY started_at DESC, id DESC
               LIMIT 1"#,
        )
        .bind(company_id)
        .bind(&base_ext_run_id)
        .fetch_optional(pool)
        .await
        .map_err(|error| dispatch_database_error(error, "lookup implicit wake idempotency key"))?;

        match latest {
            Some(existing) if existing.status == "running" => {
                ensure_existing_wake_matches_request(&existing, &body, &request_identity)?;
                ensure_existing_wake_is_replayable(pool, &existing).await?;
                return Ok(idempotent_wake_response(
                    &existing,
                    &wake_plan,
                    &diagnostics,
                ));
            }
            Some(existing) => {
                ensure_existing_wake_is_replayable(pool, &existing).await?;
                format!("{base_ext_run_id}:rerun:{}", existing.id)
            }
            None => base_ext_run_id,
        }
    } else {
        base_ext_run_id
    };

    let mut tx = company_os_core::database::begin_tenant_transaction(pool, company_id)
        .await
        .map_err(|error| dispatch_database_error(error, "begin wake creation transaction"))?;
    let mut authenticated_admission: Option<(String, Value)> = None;
    if let Some((headers, admission)) = admission {
        super::http_api::lock_mutation_authority_tx(
            &mut tx,
            admission.company_id,
            super::work_package_governance::SCOPE_CONNECTORS,
        )
        .await
        .map_err(|_| ExternalDispatchError::Internal("external wake authority lock failed"))?;
        let (actor, governance) = super::http_api::revalidate_mutation_admission_tx(
            &mut tx,
            headers,
            admission,
            super::work_package_governance::SCOPE_CONNECTORS,
        )
        .await
        .map_err(|(status, body)| {
            if status.is_client_error() {
                let reason = body
                    .0
                    .get("reason_code")
                    .or_else(|| body.0.get("code"))
                    .and_then(Value::as_str)
                    .filter(|code| {
                        code.len() <= 96
                            && code.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')
                    })
                    .unwrap_or("external_wake_admission_refused");
                ExternalDispatchError::AdmissionRefused(status, reason.to_owned())
            } else {
                ExternalDispatchError::Internal("external wake admission failed")
            }
        })?;
        if admission.company_id != company_id {
            return Err(ExternalDispatchError::Conflict(
                "external wake company binding changed during admission".to_string(),
            ));
        }
        authenticated_admission = Some((actor, governance));
    }
    if let Some(task_id) = body.task_id {
        let Some(company_agent_id) = body.company_agent_id else {
            return Err(ExternalDispatchError::Conflict(
                "task-bound external wake requires an active company_agent_id".to_string(),
            ));
        };
        let task_exists =
            super::task_admission::lock_task_admission_scope_tx(&mut tx, company_id, task_id)
                .await
                .map_err(|error| dispatch_database_error(error, "lock task-bound external wake"))?;
        if !task_exists {
            return Err(ExternalDispatchError::Conflict(
                "task-bound external wake requires an existing company task".to_string(),
            ));
        }
        // Resolve an advisory name without retaining an agent-row lock. The
        // exact row is locked and revalidated only after dependency admission
        // and the company policy mutex, preserving the canonical lock order.
        let resolved_agent_name: Option<String> = sqlx::query_scalar(
            r#"SELECT name
               FROM company_agents
               WHERE id=$1
                 AND company_id=$2
                 AND status='active'
                 AND btrim(name) <> ''"#,
        )
        .bind(company_agent_id)
        .bind(company_id)
        .fetch_optional(&mut *tx)
        .await
        .map_err(|error| {
            dispatch_database_error(error, "resolve task-bound external wake agent")
        })?;
        let Some(resolved_agent_name) = resolved_agent_name else {
            return Err(ExternalDispatchError::Conflict(
                "task-bound external wake requires an active company_agent_id".to_string(),
            ));
        };
        let refusal = super::task_admission::check_checkout_admission_tx(
            &mut tx,
            company_id,
            task_id,
            &resolved_agent_name,
        )
        .await
        .map_err(|error| dispatch_database_error(error, "admit task-bound external wake"))?
        .err();
        if let Some(refusal) = refusal {
            tx.rollback().await.map_err(|error| {
                dispatch_database_error(error, "roll back refused task-bound external wake")
            })?;
            if let Some(response) = replay_exact_external_wake(
                pool,
                company_id,
                &ext_run_id,
                &body,
                &request_identity,
                &wake_plan,
                &diagnostics,
                "lookup concurrently admitted external wake",
            )
            .await?
            {
                return Ok(response);
            }
            return Err(ExternalDispatchError::Conflict(format!(
                "external task admission refused: {}",
                refusal.code()
            )));
        }
        body.actor = Some(resolved_agent_name.clone());
        request_identity = external_wake_request_identity(&adapter_config, &wake_plan, &body);

        if let Some(reason) = super::company_capacity::admission_refusal(
            super::company_capacity::lock_company_capacity_tx(&mut tx, company_id, task_id)
                .await
                .map_err(|error| dispatch_database_error(error, "admit external wake capacity"))?,
        ) {
            return Err(ExternalDispatchError::Conflict(format!(
                "external task admission refused: {reason}"
            )));
        }
        if super::company_capacity::authoritative_running_task_exists_tx(
            &mut tx, company_id, task_id,
        )
        .await
        .map_err(|error| dispatch_database_error(error, "guard external wake task authority"))?
        {
            tx.rollback().await.map_err(|error| {
                dispatch_database_error(error, "roll back occupied task-bound external wake")
            })?;
            if let Some(response) = replay_exact_external_wake(
                pool,
                company_id,
                &ext_run_id,
                &body,
                &request_identity,
                &wake_plan,
                &diagnostics,
                "lookup concurrently admitted authoritative wake",
            )
            .await?
            {
                return Ok(response);
            }
            return Err(ExternalDispatchError::Conflict(
                "external task admission refused: authoritative_execution_running".to_string(),
            ));
        }
        let locked_agent_name: Option<String> = sqlx::query_scalar(
            r#"SELECT name
               FROM company_agents
               WHERE id=$1 AND company_id=$2 AND status='active' AND name=$3
                 AND btrim(name) <> ''
               FOR SHARE"#,
        )
        .bind(company_agent_id)
        .bind(company_id)
        .bind(&resolved_agent_name)
        .fetch_optional(&mut *tx)
        .await
        .map_err(|error| dispatch_database_error(error, "lock task-bound external wake agent"))?;
        if locked_agent_name.is_none() {
            return Err(ExternalDispatchError::Conflict(
                "task-bound external wake agent changed during admission".to_string(),
            ));
        }
        snapshot_lane::reset_for_external_admission(&mut tx, company_id, task_id).await?;
    }

    let meta = external_adapter_meta(&adapter_config, &wake_plan, &diagnostics, &body);
    let inserted = sqlx::query_as::<_, ExternalRunRow>(
        r#"INSERT INTO agent_runs
           (company_id, task_id, company_agent_id, external_run_id, external_system, status, summary, meta)
           VALUES ($1, $2, $3, $4, 'external_adapter', 'running', $5, $6)
           RETURNING id, company_id, task_id, company_agent_id, external_run_id, status, meta"#,
    )
    .bind(company_id)
    .bind(body.task_id)
    .bind(body.company_agent_id)
    .bind(&ext_run_id)
    .bind("External adapter wake created; waiting for runner.")
    .bind(SqlxJson(meta))
    .fetch_one(&mut *tx)
    .await;
    let run = match inserted {
        Ok(run) => run,
        Err(sqlx::Error::Database(error)) if error.code().as_deref() == Some("23505") => {
            tx.rollback().await.map_err(|error| {
                dispatch_database_error(error, "roll back duplicate wake creation")
            })?;
            if let Some(response) = replay_exact_external_wake(
                pool,
                company_id,
                &ext_run_id,
                &body,
                &request_identity,
                &wake_plan,
                &diagnostics,
                "load duplicate wake",
            )
            .await?
            {
                return Ok(response);
            }
            return Err(ExternalDispatchError::Conflict(
                "external adapter duplicate wake disappeared before replay".to_string(),
            ));
        }
        Err(error) => {
            return Err(dispatch_database_error(
                error,
                "insert external adapter wake run",
            ));
        }
    };

    super::effective_guardrails::resolve_and_seal_existing_run_tx(
        &mut tx,
        company_id,
        run.id,
        run.task_id,
        None,
    )
    .await
    .map_err(|error| dispatch_database_error(error, "seal external adapter wake guardrails"))?;

    pi_durable::bind_tx(&mut tx, company_id, &run, &cfg, &mut body).await?;

    if let Some(task_id) = run.task_id {
        let actor = clean_opt_string(&body.actor).ok_or_else(|| {
            ExternalDispatchError::Conflict(
                "task-bound external wake has no resolved execution actor".to_string(),
            )
        })?;
        let activated = sqlx::query(
            r#"UPDATE tasks
               SET state='in_progress',
                   terminal_run_id=NULL,
                   checked_out_by=$3,
                   checked_out_until=GREATEST(
                       COALESCE(checked_out_until, now()),
                       now() + interval '5 minutes'
                   ),
                   updated_at=now()
               WHERE company_id=$1 AND id=$2
                 AND state IN ('open','in_progress')
                 AND (checked_out_by IS NULL OR lower(checked_out_by)=lower($3))"#,
        )
        .bind(company_id)
        .bind(task_id)
        .bind(actor)
        .execute(&mut *tx)
        .await
        .map_err(|error| dispatch_database_error(error, "activate external wake task"))?
        .rows_affected();
        if activated != 1 {
            return Err(ExternalDispatchError::Conflict(
                "external task changed before wake activation".to_string(),
            ));
        }
        super::flywheel_outcome_lineage::bind_authoritative_run_tx(
            &mut tx, company_id, task_id, run.id,
        )
        .await
        .map_err(|error| dispatch_database_error(error, "bind external wake outcome lineage"))?;
    }

    let creation_event = external_event_body(
        "external_adapter_wake_created",
        "wake",
        json!({
            "wake_plan": wake_plan,
            "diagnostics": diagnostics,
            "server_runs_model": false,
            "emits_usage_or_cost": false,
        }),
    );
    append_external_event_tx(&mut tx, &run, &creation_event)
        .await
        .map_err(|error| {
            tracing::error!(
                target: "hsm.external_adapter",
                %company_id,
                run_id = %run.id,
                %error,
                "wake creation receipt transaction failed"
            );
            ExternalDispatchError::Internal("external adapter wake creation receipt failed")
        })?;
    if let Some((actor, governance)) = authenticated_admission.as_ref() {
        let launch_principal =
            super::work_package_governance::principal_identity_ref_tx(&mut tx, company_id, actor)
                .await
                .map_err(|error| {
                    dispatch_database_error(error, "resolve external wake launch principal")
                })?;
        let launch =
            company_os_core::run_launch::launch_record(&company_os_core::run_launch::LaunchFacts {
                actor: actor.as_str(),
                principal_ref_kind: launch_principal.map(|(kind, _)| kind),
                bootstrap_owner: actor.as_str()
                    == super::work_package_governance::BOOTSTRAP_OWNER_PRINCIPAL,
                platform_authority: admission
                    .is_some_and(|(_, admission)| admission.platform_authority),
                surface: "external_adapter",
                governance,
            });
        super::tool_catalog::record_governed_receipt_tx(
            &mut tx,
            company_id,
            actor,
            "external_adapter_wake_created",
            "agent_run",
            &run.id.to_string(),
            json!({
                "external_run_id": run.external_run_id,
                "task_id": run.task_id,
                "wake_plan": wake_plan,
                "diagnostics": diagnostics,
                "launch": launch,
            }),
            governance,
        )
        .await
        .map_err(|_| {
            ExternalDispatchError::Internal("external adapter wake governance receipt failed")
        })?;
    }
    tx.commit().await.map_err(|error| {
        tracing::error!(
            target: "hsm.external_adapter",
            %company_id,
            run_id = %run.id,
            %error,
            "wake creation transaction commit failed"
        );
        ExternalDispatchError::Internal("external adapter wake creation commit failed")
    })?;

    match maybe_send_wake(pool, company_id, &cfg, &wake_plan, &run, &body).await {
        Ok(delivery) => {
            let response_run = if let Some(delivery_payload) = delivery.as_ref() {
                record_wake_sent(pool, company_id, run.id, delivery_payload.clone())
                    .await
                    .map_err(|error| {
                        if let ExternalMutationError::Database(ref database_error) = error {
                            tracing::error!(
                                target: "hsm.external_adapter",
                                %company_id,
                                run_id = %run.id,
                                error = %database_error,
                                "wake delivery succeeded but its receipt transaction failed"
                            );
                        } else {
                            tracing::warn!(
                                target: "hsm.external_adapter",
                                %company_id,
                                run_id = %run.id,
                                ?error,
                                "wake delivery succeeded but its receipt was fenced"
                            );
                        }
                        ExternalDispatchError::Internal(
                            "external adapter wake delivery receipt failed",
                        )
                    })?
            } else {
                run
            };
            Ok(json!({
                "run": existing_to_json(&response_run),
                "wakePlan": wake_plan,
                "diagnostics": diagnostics,
                "delivery": delivery,
                "idempotent": false,
            }))
        }
        Err(error) => {
            settle_wake_failure(
                pool,
                company_id,
                run.id,
                error.message(),
                error.failure_kind(),
            )
            .await
            .map_err(|settlement_error| {
                match settlement_error {
                    ExternalMutationError::Database(ref database_error) => tracing::error!(
                        target: "hsm.external_adapter",
                        %company_id,
                        run_id = %run.id,
                        error = %database_error,
                        "wake failure receipt transaction failed"
                    ),
                    ExternalMutationError::NotFound => tracing::error!(
                        target: "hsm.external_adapter",
                        %company_id,
                        run_id = %run.id,
                        "wake failure settlement lost its run"
                    ),
                    ExternalMutationError::Conflict(reason) => tracing::warn!(
                        target: "hsm.external_adapter",
                        %company_id,
                        run_id = %run.id,
                        %reason,
                        "wake failure settlement was fenced by a newer state"
                    ),
                }
                ExternalDispatchError::Internal("external adapter wake failure settlement failed")
            })?;
            match error {
                WakeSendError::Invalid(message) => {
                    Err(ExternalDispatchError::InvalidRequest(message))
                }
                WakeSendError::Ambiguous(_) | WakeSendError::NotFound(_) => Err(
                    ExternalDispatchError::Upstream("external adapter wake failed"),
                ),
                WakeSendError::Internal(_) => Err(ExternalDispatchError::Internal(
                    "external adapter wake client failed",
                )),
            }
        }
    }
}

fn existing_to_json(run: &ExternalRunRow) -> Value {
    let meta = if run.status == "settlement_pending" {
        json!({
            "execution_mode":"external_adapter",
            "external_close_required":true,
            "result_withheld_until_settlement":true,
        })
    } else {
        run.meta.0.clone()
    };
    json!({
        "id": run.id,
        "company_id": run.company_id,
        "task_id": run.task_id,
        "company_agent_id": run.company_agent_id,
        "external_run_id": run.external_run_id,
        "external_system": "external_adapter",
        "status": run.status,
        "meta": meta,
    })
}

async fn fetch_reconcile_run_tx(
    tx: &mut Transaction<'_, Postgres>,
    company_id: Uuid,
    run_id: Uuid,
) -> Result<Option<LockedReconcileRunRow>, sqlx::Error> {
    sqlx::query_as::<_, LockedReconcileRunRow>(
        r#"SELECT ar.id, ar.company_id, ar.task_id, ar.started_at, ar.meta
           FROM agent_runs ar
           WHERE ar.id = $1
             AND ar.company_id = $2
             AND ar.external_system = 'external_adapter'
             AND ar.status = 'running'
             AND ar.meta->>'execution_mode' = 'external_adapter'
             AND ar.meta #>> '{external_adapter,wake_plan,mode}' = 'bridged'
           FOR UPDATE OF ar"#,
    )
    .bind(run_id)
    .bind(company_id)
    .fetch_optional(&mut **tx)
    .await
}

async fn fetch_reconcile_activity_tx(
    tx: &mut Transaction<'_, Postgres>,
    run_id: Uuid,
) -> Result<ReconcileActivity, sqlx::Error> {
    sqlx::query_as::<_, ReconcileActivity>(
        r#"SELECT
               MAX(ts) FILTER (
                   WHERE event_type IN (
                       'external_adapter_runner_claimed',
                       'external_adapter_runner_progress'
                   )
               ) AS last_runner_event_at,
               COALESCE(
                   bool_or(event_type IN (
                       'external_adapter_runner_claimed',
                       'external_adapter_runner_progress'
                   )),
                   false
               ) AS claimed
           FROM run_execution_events
           WHERE run_id = $1"#,
    )
    .bind(run_id)
    .fetch_one(&mut **tx)
    .await
}

/// Transaction-bound core of `settle_reconcile_candidate`, so an admitted route can settle a
/// candidate in the same transaction that revalidated its authority. The caller commits and is
/// then responsible for the post-commit reputation effect, which is why the returned tuple
/// carries the event body.
async fn settle_reconcile_candidate_tx(
    tx: &mut Transaction<'_, Postgres>,
    company_id: Uuid,
    run_id: Uuid,
) -> Result<Option<(ExternalRunRow, ReconcileDecision, AppendRunEventBody)>, sqlx::Error> {
    let Some((resolved_task_id, locked_task_state)) =
        lock_external_task_for_run_tx(tx, company_id, run_id)
            .await
            .map_err(|error| match error {
                ExternalMutationError::Database(error) => error,
                ExternalMutationError::NotFound => sqlx::Error::RowNotFound,
                ExternalMutationError::Conflict(reason) => {
                    sqlx::Error::Protocol(reason.to_string())
                }
            })?
    else {
        return Ok(None);
    };
    let Some(locked) = fetch_reconcile_run_tx(tx, company_id, run_id).await? else {
        return Ok(None);
    };
    if locked.task_id != resolved_task_id {
        return Err(sqlx::Error::Protocol(
            "external adapter run task changed during timeout settlement".to_string(),
        ));
    }
    let mut approval_wait_refused = false;
    if let Some(pause) = locked.meta.0.get("pi_approval_pause") {
        let actor = pause["actor"].as_str().unwrap_or("");
        match pi_durable::approval_pause::decision_tx(
            tx,
            company_id,
            locked.id,
            locked.task_id,
            actor,
            pause,
        )
        .await?
        {
            pi_durable::approval_pause::Decision::Pending
            | pi_durable::approval_pause::Decision::Approved => return Ok(None),
            pi_durable::approval_pause::Decision::Refused => approval_wait_refused = true,
        }
    }
    let activity = fetch_reconcile_activity_tx(tx, locked.id).await?;
    let row = ReconcileRunRow {
        id: locked.id,
        company_id: locked.company_id,
        started_at: locked.started_at,
        last_runner_event_at: activity.last_runner_event_at,
        claimed: activity.claimed,
        meta: locked.meta,
    };
    let decision = if approval_wait_refused {
        Some(ReconcileDecision {
            event_type: "pi_durable_approval_wait_refused",
            phase: "reconcile",
            summary: "Pi approval was rejected, expired or no longer bound to this run.",
            reason: "approval_wait_refused",
            elapsed_ms: elapsed_ms(Utc::now(), row.started_at),
            limit_ms: 86_400_000,
        })
    } else {
        classify_bridged_timeout(&row, Utc::now())
    };
    let Some(decision) = decision else {
        return Ok(None);
    };
    let payload = json!({
        "reason": decision.reason,
        "elapsed_ms": decision.elapsed_ms,
        "limit_ms": decision.limit_ms,
        "started_at": row.started_at,
        "last_runner_event_at": row.last_runner_event_at,
        "claimed": row.claimed,
    });
    let mut meta_patch = json!({
        "last_event": decision.event_type,
        "last_event_payload": payload,
        "reconcile_reason": decision.reason,
        "terminal_status": "error",
        "execution_verified": false,
    });
    if matches!(
        row.meta
            .0
            .pointer("/external_adapter/wake_delivery_state")
            .and_then(Value::as_str),
        Some("pending" | "unknown")
    ) {
        if let Some(patch) = meta_patch.as_object_mut() {
            patch.insert("wake_delivery_state".to_string(), json!("timed_out"));
        }
    }
    let meta = mark_external_meta(row.meta.0.clone(), meta_patch);
    let updated = sqlx::query_as::<_, ExternalRunRow>(
        r#"UPDATE agent_runs
           SET status = 'error', summary = $3, finished_at = now(), meta = $4
           WHERE id = $1
             AND company_id = $2
             AND external_system = 'external_adapter'
             AND status = 'running'
             AND meta->>'execution_mode' = 'external_adapter'
             AND meta #>> '{external_adapter,wake_plan,mode}' = 'bridged'
           RETURNING id, company_id, task_id, company_agent_id, external_run_id, status, meta"#,
    )
    .bind(row.id)
    .bind(row.company_id)
    .bind(decision.summary)
    .bind(SqlxJson(meta))
    .fetch_optional(&mut **tx)
    .await?
    .ok_or(sqlx::Error::RowNotFound)?;
    let event_body = external_event_body(decision.event_type, decision.phase, payload);
    let receipt = append_external_event_tx(tx, &updated, &event_body).await?;
    settle_external_failure_task_tx(tx, &updated, locked_task_state.as_deref(), &receipt)
        .await
        .map_err(|error| match error {
            ExternalMutationError::Database(error) => error,
            ExternalMutationError::NotFound => sqlx::Error::RowNotFound,
            ExternalMutationError::Conflict(reason) => sqlx::Error::Protocol(reason.to_string()),
        })?;
    Ok(Some((updated, decision, event_body)))
}

/// Pool wrapper preserving the pre-split contract for the background reconciliation loop.
async fn settle_reconcile_candidate(
    pool: &PgPool,
    company_id: Uuid,
    run_id: Uuid,
) -> Result<Option<(ExternalRunRow, ReconcileDecision)>, sqlx::Error> {
    let mut tx = pool.begin().await?;
    let Some((updated, decision, event_body)) =
        settle_reconcile_candidate_tx(&mut tx, company_id, run_id).await?
    else {
        return Ok(None);
    };
    tx.commit().await?;
    run_execution_events::record_reputation_after_commit(
        pool,
        updated.id,
        updated.company_id,
        updated.task_id,
        &event_body,
    )
    .await;
    Ok(Some((updated, decision)))
}

/// Candidate selection for bridged reconciliation, shared by the background loop and the
/// admitted HTTP route so both settle exactly the same population.
async fn bridged_reconcile_candidates(
    pool: &PgPool,
    company_id: Uuid,
) -> Result<Vec<Uuid>, ExternalDispatchError> {
    sqlx::query_scalar::<_, Uuid>(
        r#"SELECT ar.id
           FROM agent_runs ar
           WHERE ar.company_id = $1
             AND ar.external_system = 'external_adapter'
             AND ar.status = 'running'
             AND ar.meta->>'execution_mode' = 'external_adapter'
             AND ar.meta #>> '{external_adapter,wake_plan,mode}' = 'bridged'
           ORDER BY ar.started_at ASC
           LIMIT 500"#,
    )
    .bind(company_id)
    .fetch_all(pool)
    .await
    .map_err(|error| {
        reconcile_database_error(
            error,
            "list bridged reconciliation candidates",
            company_id,
            None,
        )
    })
}

pub async fn reconcile_bridged_runs(
    pool: &PgPool,
    company_id: Uuid,
) -> Result<Value, ExternalDispatchError> {
    let now = Utc::now();
    let run_ids = bridged_reconcile_candidates(pool, company_id).await?;

    let mut reconciled = Vec::new();
    for run_id in run_ids {
        match pi_durable::reconcile(pool, company_id, run_id).await {
            Ok(true) => {
                reconciled.push(json!({"run_id":run_id,"event":"pi_durable_completed"}));
                continue;
            }
            Ok(false) => {}
            Err(error) => {
                // A unavailable Worker must never prevent canonical timeout
                // settlement, or strand the other admitted runs in this tenant.
                tracing::warn!(target: "hsm.external_adapter", %company_id, %run_id, ?error,
                    "Pi result poll failed; retaining canonical timeout reconciliation");
            }
        }
        if let Some((updated, decision)) = settle_reconcile_candidate(pool, company_id, run_id)
            .await
            .map_err(|error| {
                reconcile_database_error(
                    error,
                    "settle bridged reconciliation candidate",
                    company_id,
                    Some(run_id),
                )
            })?
        {
            reconciled.push(json!({
                "run": existing_to_json(&updated),
                "event": decision.event_type,
                "reason": decision.reason,
            }));
        }
    }

    let count = reconciled.len();
    Ok(json!({
        "checked_at": now,
        "reconciled": reconciled,
        "count": count,
    }))
}

/// Reconcile every tenant that currently has a running bridged external run.
/// This is the scheduler entry point; the company-scoped HTTP endpoint remains
/// an operator aid, not the only way stale runs reach a terminal state.
pub async fn reconcile_all_bridged_runs(pool: &PgPool) -> Result<u64, ExternalDispatchError> {
    let company_ids = sqlx::query_scalar::<_, Uuid>(
        r#"SELECT DISTINCT company_id
           FROM agent_runs
           WHERE external_system = 'external_adapter'
             AND status = 'running'
             AND meta->>'execution_mode' = 'external_adapter'
             AND meta #>> '{external_adapter,wake_plan,mode}' = 'bridged'
           ORDER BY company_id
           LIMIT 500"#,
    )
    .fetch_all(pool)
    .await
    .map_err(|error| {
        reconcile_database_error(
            error,
            "list external-adapter reconciliation tenants",
            Uuid::nil(),
            None,
        )
    })?;

    let mut reconciled = 0_u64;
    for company_id in company_ids {
        let result = reconcile_bridged_runs(pool, company_id).await?;
        reconciled =
            reconciled.saturating_add(result.get("count").and_then(Value::as_u64).unwrap_or(0));
    }
    Ok(reconciled)
}

fn external_reconciler_enabled() -> bool {
    std::env::var("HSM_EXTERNAL_ADAPTER_RECONCILE")
        .map(|value| value.trim() != "0")
        .unwrap_or(true)
}

/// Start the fail-soft stale bridged-run reconciler. Runs immediately and then
/// every 30 seconds; set `HSM_EXTERNAL_ADAPTER_RECONCILE=0` to disable it.
pub fn start_external_adapter_reconciler(pool: PgPool) -> Option<tokio::task::JoinHandle<()>> {
    if !external_reconciler_enabled() {
        tracing::info!(
            target: "hsm.external_adapter",
            "external adapter reconciler disabled via HSM_EXTERNAL_ADAPTER_RECONCILE=0"
        );
        return None;
    }
    Some(super::worker_supervisor::spawn_supervised_loop(
        "external-adapter-reconciler",
        move || {
            let pool = pool.clone();
            async move {
                loop {
                    match reconcile_all_bridged_runs(&pool).await {
                        Ok(count) => {
                            super::worker_supervisor::heartbeat("external-adapter-reconciler");
                            if count > 0 {
                                tracing::info!(
                                    target: "hsm.external_adapter",
                                    count,
                                    "scheduled external adapter reconciliation settled stale run(s)"
                                );
                            }
                        }
                        Err(error) => {
                            super::worker_supervisor::tick_failed(
                                "external-adapter-reconciler",
                                "external_adapter_reconcile_tick_failed",
                            );
                            tracing::warn!(
                                target: "hsm.external_adapter",
                                %error,
                                "scheduled external adapter reconciliation tick failed"
                            );
                        }
                    }
                    tokio::time::sleep(EXTERNAL_RECONCILE_INTERVAL).await;
                }
            }
        },
    ))
}

async fn post_wake(
    State(st): State<ConsoleState>,
    Path(company_id): Path<Uuid>,
    headers: HeaderMap,
    Extension(admission): Extension<super::http_api::VerifiedMutationAdmission>,
    Json(mut body): Json<ExternalWakeBody>,
) -> Result<(StatusCode, Json<Value>), (StatusCode, Json<Value>)> {
    let Some(ref pool) = st.company_db else {
        return Err(no_db());
    };
    // The repair dispatch planner provides only selected IDs. Keep registered
    // adapter configuration and credential references inside the server; the
    // unchanged ordinary wake admission still authorizes this execution.
    if body.adapter_config.is_none() {
        if let Some(agent) = body.company_agent_id {
            let mut tx = company_os_core::database::begin_tenant_transaction(pool, company_id)
                .await
                .map_err(|error| {
                    (
                        StatusCode::INTERNAL_SERVER_ERROR,
                        Json(json!({"error":error.to_string()})),
                    )
                })?;
            let config: Option<Value> = sqlx::query_scalar("SELECT adapter_config FROM company_agents WHERE company_id=$1 AND id=$2 AND status='active' AND adapter_type='external'")
                .bind(company_id).bind(agent).fetch_optional(&mut *tx).await.map_err(|error| (StatusCode::INTERNAL_SERVER_ERROR, Json(json!({"error":error.to_string()}))))?;
            body.adapter_config = Some(config.ok_or_else(|| (StatusCode::CONFLICT, Json(json!({"error":"active registered external builder configuration required"}))))?);
            tx.commit().await.map_err(|error| {
                (
                    StatusCode::INTERNAL_SERVER_ERROR,
                    Json(json!({"error":error.to_string()})),
                )
            })?;
        }
    }
    let response = dispatch_external_wake_with_admission(
        Some(&st),
        pool,
        company_id,
        body,
        Some((&headers, &admission)),
    )
    .await
    .map_err(|error| {
        let status = error.status_code();
        (status, Json(json!({ "error": error.to_string() })))
    })?;
    let status = if response.get("idempotent").and_then(|v| v.as_bool()) == Some(true) {
        StatusCode::OK
    } else {
        StatusCode::CREATED
    };
    Ok((status, Json(response)))
}

/// The admitted route owns the per-candidate transaction rather than delegating to
/// `reconcile_bridged_runs`, so the authority lock and the revalidated admission live in the same
/// transaction that settles the run. Batching every candidate into one transaction would instead
/// hold the company authority lock across an unbounded settlement loop.
async fn post_reconcile(
    State(st): State<ConsoleState>,
    Path(company_id): Path<Uuid>,
    headers: HeaderMap,
    Extension(admission): Extension<super::http_api::VerifiedMutationAdmission>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let Some(ref pool) = st.company_db else {
        return Err(no_db());
    };
    admission.require_company(company_id)?;
    let dispatch_err = |error: ExternalDispatchError| {
        let status = error.status_code();
        (status, Json(json!({ "error": error.to_string() })))
    };
    let now = Utc::now();
    let run_ids = bridged_reconcile_candidates(pool, company_id)
        .await
        .map_err(dispatch_err)?;

    let mut reconciled = Vec::new();
    for run_id in run_ids {
        let mut tx = pool.begin().await.map_err(|error| {
            dispatch_err(reconcile_database_error(
                error,
                "begin bridged reconciliation settlement",
                company_id,
                Some(run_id),
            ))
        })?;
        super::http_api::lock_mutation_authority_tx(
            &mut tx,
            company_id,
            super::work_package_governance::SCOPE_CONNECTORS,
        )
        .await?;
        super::http_api::revalidate_mutation_admission_tx(
            &mut tx,
            &headers,
            &admission,
            super::work_package_governance::SCOPE_CONNECTORS,
        )
        .await?;
        let settled = settle_reconcile_candidate_tx(&mut tx, company_id, run_id)
            .await
            .map_err(|error| {
                dispatch_err(reconcile_database_error(
                    error,
                    "settle bridged reconciliation candidate",
                    company_id,
                    Some(run_id),
                ))
            })?;
        let Some((updated, decision, event_body)) = settled else {
            continue;
        };
        tx.commit().await.map_err(|error| {
            dispatch_err(reconcile_database_error(
                error,
                "commit bridged reconciliation settlement",
                company_id,
                Some(run_id),
            ))
        })?;
        run_execution_events::record_reputation_after_commit(
            pool,
            updated.id,
            updated.company_id,
            updated.task_id,
            &event_body,
        )
        .await;
        reconciled.push(json!({
            "run": existing_to_json(&updated),
            "event": decision.event_type,
            "reason": decision.reason,
        }));
    }

    let count = reconciled.len();
    Ok(Json(json!({
        "checked_at": now,
        "reconciled": reconciled,
        "count": count,
    })))
}

async fn post_claim(
    State(st): State<ConsoleState>,
    Path((company_id, run_id)): Path<(Uuid, Uuid)>,
    headers: HeaderMap,
    Extension(admission): Extension<super::http_api::VerifiedMutationAdmission>,
    Json(body): Json<RunnerEventBody>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    runner_event(st, &headers, &admission, company_id, run_id, "claim", body).await
}

async fn post_progress(
    State(st): State<ConsoleState>,
    Path((company_id, run_id)): Path<(Uuid, Uuid)>,
    headers: HeaderMap,
    Extension(admission): Extension<super::http_api::VerifiedMutationAdmission>,
    Json(body): Json<RunnerEventBody>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    runner_event(
        st, &headers, &admission, company_id, run_id, "progress", body,
    )
    .await
}

async fn post_complete(
    State(st): State<ConsoleState>,
    Path((company_id, run_id)): Path<(Uuid, Uuid)>,
    headers: HeaderMap,
    Extension(admission): Extension<super::http_api::VerifiedMutationAdmission>,
    Json(body): Json<RunnerEventBody>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    runner_event(
        st, &headers, &admission, company_id, run_id, "complete", body,
    )
    .await
}

/// Transaction-bound core of `apply_runner_event`.
///
/// Returns the updated row together with the event body so the caller can run the post-commit
/// reputation side effect, which must NOT run inside the transaction: it uses its own
/// connection and would observe uncommitted state.
async fn apply_runner_event_tx(
    tx: &mut Transaction<'_, Postgres>,
    company_id: Uuid,
    run_id: Uuid,
    kind: &str,
    body: RunnerEventBody,
) -> Result<(ExternalRunRow, AppendRunEventBody), ExternalMutationError> {
    let (event_type, phase) = match kind {
        "claim" => ("external_adapter_runner_claimed", "claim"),
        "progress" => ("external_adapter_runner_progress", "progress"),
        "complete" => ("external_adapter_runner_completed", "complete"),
        _ => {
            return Err(ExternalMutationError::Conflict(
                "unsupported external runner event",
            ));
        }
    };
    let runner_id =
        clean_opt_string(&body.runner_id).unwrap_or_else(|| "external-runner".to_string());
    let payload = json!({
        "runner_id": runner_id,
        "message": clean_opt_string(&body.message),
        "status": clean_opt_string(&body.status),
        "progress": body.progress,
        "summary": clean_opt_string(&body.summary),
        "error": clean_opt_string(&body.error),
        "payload": body.payload.clone().unwrap_or_else(|| json!({})),
    });
    let mut status = "running".to_string();
    let mut summary = clean_opt_string(&body.summary).or_else(|| clean_opt_string(&body.message));
    let finished = kind == "complete";
    let mut meta_patch = json!({
        "last_runner_id": runner_id,
        "last_event": kind,
        "last_event_payload": payload,
    });
    if kind == "claim" {
        summary.get_or_insert_with(|| "External runner claimed wake.".to_string());
    } else if kind == "progress" {
        summary.get_or_insert_with(|| "External runner reported progress.".to_string());
    } else {
        let normalized = clean_opt_string(&body.status)
            .unwrap_or_else(|| {
                if body.error.is_some() {
                    "error".to_string()
                } else {
                    "success".to_string()
                }
            })
            .to_ascii_lowercase();
        status = match normalized.as_str() {
            "success" | "succeeded" | "done" | "complete" | "completed" => "success".to_string(),
            "cancelled" | "canceled" => "cancelled".to_string(),
            _ => "error".to_string(),
        };
        summary.get_or_insert_with(|| {
            if status == "success" {
                "External runner completed successfully.".to_string()
            } else {
                clean_opt_string(&body.error)
                    .unwrap_or_else(|| "External runner failed.".to_string())
            }
        });
        if let Some(obj) = meta_patch.as_object_mut() {
            obj.insert("terminal_status".to_string(), json!(status));
            obj.insert("runner_completed".to_string(), json!(true));
        }
    }

    let Some((resolved_task_id, locked_task_state)) =
        lock_external_task_for_run_tx(&mut *tx, company_id, run_id).await?
    else {
        return Err(ExternalMutationError::NotFound);
    };
    let Some(run) = fetch_external_run_tx(&mut *tx, company_id, run_id).await? else {
        return Err(ExternalMutationError::NotFound);
    };
    if run.task_id != resolved_task_id {
        return Err(ExternalMutationError::Conflict(
            "external adapter run task changed during settlement",
        ));
    }
    if run.meta.0.get("execution_mode").and_then(Value::as_str) != Some("external_adapter") {
        return Err(ExternalMutationError::Conflict(
            "run is not an external adapter run",
        ));
    }
    if run.status != "running" {
        return Err(ExternalMutationError::Conflict(
            "external adapter run is no longer running",
        ));
    }
    // Cancellation leaves a run in `running` while already-dispatched effects
    // settle. It must nevertheless fence a fresh runner claim under this lock.
    // Progress and completion stay accepted so a stopped runner can settle;
    // their responses carry `cancel_requested` instead.
    if kind == "claim" && run_cancel_requested_tx(tx, company_id, run_id).await? {
        return Err(ExternalMutationError::Conflict(CANCELLED_CLAIM_REASON));
    }
    let claimed_by = run
        .meta
        .0
        .pointer("/external_adapter/claim_runner_id")
        .and_then(Value::as_str);
    if kind == "claim" && claimed_by.is_some() {
        return Err(ExternalMutationError::Conflict(
            "external adapter run is already claimed",
        ));
    }
    if kind != "claim" && claimed_by.is_some_and(|owner| owner != runner_id) {
        return Err(ExternalMutationError::Conflict(
            "external adapter runner does not own this claim",
        ));
    }
    if kind == "claim" {
        meta_patch
            .as_object_mut()
            .expect("external runner metadata patch is an object")
            .insert("claim_runner_id".to_string(), json!(&runner_id));
    }

    // A repair builder finishes its execution at human handoff. The later
    // deterministic verifier owns the task's external close settlement.
    let repair_builder: bool = if finished && status == "success" {
        sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM company_world_repair_episodes WHERE company_id=$1 AND task_id=$2 AND verifier_run_id IS DISTINCT FROM $3 AND stage NOT IN ('closed','disposition'))")
            .bind(company_id).bind(resolved_task_id).bind(run_id).fetch_one(&mut **tx).await?
    } else {
        false
    };
    let has_linked_bead: bool = if finished && status == "success" && !repair_builder {
        sqlx::query_scalar(
            r#"SELECT EXISTS(
                   SELECT 1 FROM bead_task_correlations
                   WHERE company_id=$1 AND task_id=$2 AND phase='linked'
               )"#,
        )
        .bind(company_id)
        .bind(resolved_task_id)
        .fetch_one(&mut **tx)
        .await?
    } else {
        false
    };
    let projected_status = if has_linked_bead {
        "settlement_pending"
    } else {
        status.as_str()
    };
    // Terminality comes from `RunStatus::is_finished`, not from a second
    // spelling of the rule. Unnameable statuses are not finished, so a status
    // this lane cannot name never stamps `finished_at`.
    let projected_finished = RunStatus::parse(projected_status).is_some_and(RunStatus::is_finished);
    if has_linked_bead {
        if let Some(patch) = meta_patch.as_object_mut() {
            patch.insert("terminal_status".to_string(), json!("settlement_pending"));
            patch.insert("execution_verified".to_string(), json!(false));
            patch.insert("external_close_required".to_string(), json!(true));
        }
    }

    if run
        .meta
        .0
        .pointer("/external_adapter/wake_delivery_state")
        .and_then(Value::as_str)
        == Some("unknown")
    {
        if let Some(patch) = meta_patch.as_object_mut() {
            patch.insert(
                "wake_delivery_state".to_string(),
                json!("confirmed_by_runner"),
            );
        }
    }
    let meta = mark_external_meta(run.meta.0.clone(), meta_patch);
    // Append the receipt BEFORE the transition it records.
    //
    // When this event settles a linked bead the run moves to
    // `settlement_pending`, and `ensure_append_allowed_tx` refuses every append
    // on a run already in that state. Writing the receipt afterwards therefore
    // made the settlement unable to record the very transition it was
    // performing, and the whole linked-completion path failed with
    // `run_events_settlement_pending`.
    //
    // Ordering the append first keeps that guard fully intact rather than
    // carving an exception through it: the guard re-reads the run's *live*
    // status under `FOR UPDATE`, so a runner event arriving at a run that was
    // already `settlement_pending` is still refused. Both statements share this
    // transaction, so the receipt and the status change remain atomic to every
    // reader, and the task row was already locked above, preserving the
    // task-before-run lock order.
    let event_body = if has_linked_bead {
        external_event_body(
            "external_adapter_execution_settlement_pending",
            "settlement_pending",
            json!({
                "runner_id":runner_id,
                "status":"settlement_pending",
                "external_close_required":true,
                "result_withheld_until_settlement":true,
            }),
        )
    } else {
        external_event_body(event_type, phase, payload)
    };
    let receipt = append_external_event_tx(&mut *tx, &run, &event_body).await?;
    let updated = if finished {
        sqlx::query_as::<_, ExternalRunRow>(
            // `finished_at` is decided by `RunStatus::is_finished` and bound as
            // $6. The SQL deliberately does not know which statuses are terminal.
            r#"UPDATE agent_runs
               SET status = $3,
                   summary = COALESCE($4, summary),
                   finished_at = CASE WHEN $6::boolean THEN now() ELSE NULL END,
                   meta = $5
               WHERE id = $1
                 AND company_id = $2
                 AND external_system = 'external_adapter'
                 AND status = 'running'
                 AND meta->>'execution_mode' = 'external_adapter'
               RETURNING id, company_id, task_id, company_agent_id, external_run_id, status, meta"#,
        )
        .bind(run.id)
        .bind(run.company_id)
        .bind(projected_status)
        .bind(summary)
        .bind(SqlxJson(meta))
        .bind(projected_finished)
        .fetch_optional(&mut **tx)
        .await?
    } else {
        sqlx::query_as::<_, ExternalRunRow>(
            r#"UPDATE agent_runs
               SET summary = COALESCE($3, summary), meta = $4
               WHERE id = $1
                 AND company_id = $2
                 AND external_system = 'external_adapter'
                 AND status = 'running'
                 AND meta->>'execution_mode' = 'external_adapter'
               RETURNING id, company_id, task_id, company_agent_id, external_run_id, status, meta"#,
        )
        .bind(run.id)
        .bind(run.company_id)
        .bind(summary)
        .bind(SqlxJson(meta))
        .fetch_optional(&mut **tx)
        .await?
    }
    .ok_or(ExternalMutationError::Conflict(
        "external adapter run changed before runner event settlement",
    ))?;
    if finished && status == "success" {
        stage_external_success_tx(&mut *tx, &updated).await?;
    } else if finished {
        settle_external_failure_task_tx(&mut *tx, &updated, locked_task_state.as_deref(), &receipt)
            .await?;
    }
    Ok((updated, event_body))
}

/// Whether an operator stop has been recorded for this run.
async fn run_cancel_requested_tx(
    tx: &mut Transaction<'_, Postgres>,
    company_id: Uuid,
    run_id: Uuid,
) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT cancel_requested_at IS NOT NULL FROM agent_runs WHERE id=$1 AND company_id=$2",
    )
    .bind(run_id)
    .bind(company_id)
    .fetch_one(&mut **tx)
    .await
}

/// Pool-based wrapper retained for callers that own no transaction, including the cross-lane
/// snapshot regression tests. Begins, delegates to the core, commits, then runs the post-commit
/// reputation side effect.
#[cfg_attr(not(test), allow(dead_code))]
async fn apply_runner_event(
    pool: &PgPool,
    company_id: Uuid,
    run_id: Uuid,
    kind: &str,
    body: RunnerEventBody,
) -> Result<ExternalRunRow, ExternalMutationError> {
    let mut tx = pool.begin().await?;
    sqlx::query("SELECT company_set_tenant_context($1)")
        .bind(company_id)
        .execute(&mut *tx)
        .await?;
    let (updated, event_body) =
        match apply_runner_event_tx(&mut tx, company_id, run_id, kind, body).await {
            Ok(result) => result,
            Err(error) => {
                // A receipt in the failed transaction would roll back with the claim.
                drop(tx);
                if matches!(
                    &error,
                    ExternalMutationError::Conflict(CANCELLED_CLAIM_REASON)
                ) {
                    record_cancelled_claim_refusal(pool, company_id, run_id).await;
                    settle_cancelled_unclaimed_run(pool, company_id, run_id).await;
                }
                return Err(error);
            }
        };
    tx.commit().await?;
    if updated.status != "settlement_pending" {
        run_execution_events::record_reputation_after_commit(
            pool,
            updated.id,
            updated.company_id,
            updated.task_id,
            &event_body,
        )
        .await;
    }
    Ok(updated)
}

/// A runner whose claim is refused for a stop never started work, so nothing
/// remains in flight. Without this the run stays `running` for good: every
/// later claim is refused, and only bridged runs are ever reconciled. A run
/// another runner already claimed fails the ownership check inside
/// `apply_runner_event_tx` and is left for that runner to settle.
async fn settle_cancelled_unclaimed_run(pool: &PgPool, company_id: Uuid, run_id: Uuid) {
    let body = RunnerEventBody {
        runner_id: Some(STOP_SETTLEMENT_RUNNER.to_string()),
        status: Some("cancelled".to_string()),
        summary: Some("Stopped before any runner claimed the wake.".to_string()),
        ..RunnerEventBody::default()
    };
    let settled = async {
        let mut tx = pool.begin().await?;
        sqlx::query("SELECT company_set_tenant_context($1)")
            .bind(company_id)
            .execute(&mut *tx)
            .await?;
        apply_runner_event_tx(&mut tx, company_id, run_id, "complete", body).await?;
        tx.commit().await?;
        Ok::<(), ExternalMutationError>(())
    }
    .await;
    // No reputation receipt: an operator stop says nothing about the agent.
    match settled {
        Ok(()) | Err(ExternalMutationError::Conflict(_)) => {}
        Err(ExternalMutationError::NotFound) => {
            tracing::warn!(%company_id, %run_id, "cancelled external run disappeared before stop settlement")
        }
        Err(ExternalMutationError::Database(error)) => {
            tracing::warn!(%company_id, %run_id, %error, "cancelled external run stop settlement failed")
        }
    }
}

async fn record_cancelled_claim_refusal(pool: &PgPool, company_id: Uuid, run_id: Uuid) {
    let task_id: Result<Option<Option<Uuid>>, _> =
        sqlx::query_scalar("SELECT task_id FROM agent_runs WHERE id=$1 AND company_id=$2")
            .bind(run_id)
            .bind(company_id)
            .fetch_optional(pool)
            .await;
    match task_id {
        Ok(Some(Some(task_id))) => {
            if let Err(error) = super::execution_log::append(
                pool,
                task_id,
                company_id,
                "dispatch_refused",
                "external-adapter-admission",
                json!({
                    "reason": CANCELLED_CLAIM_REASON,
                    "http_status": StatusCode::CONFLICT.as_u16(),
                    "run_id": run_id,
                    "event": "claim",
                }),
            )
            .await
            {
                tracing::warn!(%company_id, %run_id, %error, "external claim refusal receipt append failed");
            }
        }
        Ok(Some(None)) => {
            if let Err(error) = sqlx::query(
                r#"INSERT INTO governance_events
                   (company_id,actor,action,subject_type,subject_id,payload,severity,origin)
                   VALUES($1,'external-adapter-admission','external_adapter_claim_refused',
                          'run',$2,$3,'warning','system')"#,
            )
            .bind(company_id)
            .bind(run_id.to_string())
            .bind(SqlxJson(json!({
                "reason": CANCELLED_CLAIM_REASON,
                "http_status": StatusCode::CONFLICT.as_u16(),
                "run_id": run_id,
            })))
            .execute(pool)
            .await
            {
                tracing::warn!(%company_id, %run_id, %error, "external claim governance refusal receipt append failed");
            }
        }
        Ok(None) => {
            tracing::warn!(%company_id, %run_id, "cancelled external run disappeared before refusal receipt")
        }
        Err(error) => {
            tracing::warn!(%company_id, %run_id, %error, "cancelled external run lookup for refusal receipt failed")
        }
    }
}

async fn stage_external_success_tx(
    tx: &mut Transaction<'_, Postgres>,
    run: &ExternalRunRow,
) -> Result<(), ExternalMutationError> {
    let Some(task_id) = run.task_id else {
        return Ok(());
    };
    let task_state: Option<String> =
        sqlx::query_scalar("SELECT state FROM tasks WHERE company_id=$1 AND id=$2 FOR UPDATE")
            .bind(run.company_id)
            .bind(task_id)
            .fetch_optional(&mut **tx)
            .await?;
    if task_state.as_deref() != Some("in_progress") {
        return Err(ExternalMutationError::Conflict(
            "external adapter task is no longer in progress",
        ));
    }
    // External runs never own the native/manual telemetry identity. Clear any
    // pre-upgrade or unsupported late projection under the task authority
    // lock before close_pending validates the exact external result.
    snapshot_lane::clear_for_external_settlement(tx, run.company_id, task_id).await?;
    let has_linked_bead: bool = sqlx::query_scalar(
        r#"SELECT EXISTS(
               SELECT 1 FROM bead_task_correlations
               WHERE company_id=$1 AND task_id=$2 AND phase='linked'
           )"#,
    )
    .bind(run.company_id)
    .bind(task_id)
    .fetch_one(&mut **tx)
    .await?;
    let actor = run
        .meta
        .0
        .pointer("/external_adapter/actor")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .unwrap_or("external-adapter");
    let repair_builder =
        super::world_http::park_repair_builder_tx(tx, run.company_id, task_id, run.id).await?;
    if has_linked_bead && !repair_builder {
        super::bead_correlation::stamp_linked_successes_tx(
            tx,
            run.company_id,
            task_id,
            run.id,
            actor,
        )
        .await?;
    }
    let staged_state = if repair_builder {
        "blocked"
    } else if has_linked_bead {
        "close_pending"
    } else {
        "in_progress"
    };
    let updated = sqlx::query(
        r#"UPDATE tasks
           SET state=$3,
               terminal_run_id=CASE WHEN $3='close_pending' THEN $4 ELSE NULL END,
               checked_out_by=NULL,
               checked_out_until=NULL,
               updated_at=now()
           WHERE company_id=$1 AND id=$2 AND state='in_progress'"#,
    )
    .bind(run.company_id)
    .bind(task_id)
    .bind(staged_state)
    .bind(run.id)
    .execute(&mut **tx)
    .await?
    .rows_affected();
    if updated != 1 {
        return Err(ExternalMutationError::Conflict(
            "external adapter task changed during terminal staging",
        ));
    }
    if !has_linked_bead && !repair_builder {
        let settlement = super::task_terminal_settlement::settle_task_terminal_tx(
            tx,
            run.company_id,
            task_id,
            super::task_terminal_settlement::TerminalTaskState::Done,
            Some(run.id),
        )
        .await?;
        if let Err(refusal) = settlement {
            return Err(ExternalMutationError::Database(sqlx::Error::Protocol(
                format!(
                    "unlinked external terminal settlement refused: {}",
                    refusal.code()
                ),
            )));
        }
    }
    sqlx::query(
        r#"INSERT INTO governance_events(
               company_id,actor,action,subject_type,subject_id,payload,severity,origin
           ) VALUES($1,$2,$3,'task',$4,$5,'info','system')"#,
    )
    .bind(run.company_id)
    .bind(actor)
    .bind(if repair_builder { "world_repair_builder_handoff" } else if has_linked_bead {
        "task_close_pending"
    } else {
        "task_completed"
    })
    .bind(task_id.to_string())
    .bind(SqlxJson(json!({
        "source":"external_adapter",
        "run_id":run.id,
        "status":run.status,
        "task_state":if repair_builder { "blocked" } else if has_linked_bead { "close_pending" } else { "done" },
        "external_close_required":has_linked_bead && !repair_builder,
    })))
    .execute(&mut **tx)
    .await?;
    Ok(())
}

async fn runner_event(
    st: ConsoleState,
    headers: &HeaderMap,
    admission: &super::http_api::VerifiedMutationAdmission,
    company_id: Uuid,
    run_id: Uuid,
    kind: &str,
    body: RunnerEventBody,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let Some(ref pool) = st.company_db else {
        return Err(no_db());
    };
    let mut event_type = match kind {
        "claim" => "external_adapter_runner_claimed",
        "progress" => "external_adapter_runner_progress",
        "complete" => "external_adapter_runner_completed",
        _ => "external_adapter_runner_event",
    };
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
    super::http_api::revalidate_mutation_admission_tx(
        &mut tx,
        headers,
        admission,
        super::work_package_governance::SCOPE_CONNECTORS,
    )
    .await?;
    let (updated, runner_event_body) = match apply_runner_event_tx(
        &mut tx, company_id, run_id, kind, body,
    )
    .await
    {
        Ok(result) => result,
        Err(error) => {
            drop(tx);
            if matches!(
                &error,
                ExternalMutationError::Conflict(CANCELLED_CLAIM_REASON)
            ) {
                record_cancelled_claim_refusal(pool, company_id, run_id).await;
                settle_cancelled_unclaimed_run(pool, company_id, run_id).await;
            }
            return Err(match error {
                ExternalMutationError::NotFound => (
                    StatusCode::NOT_FOUND,
                    Json(json!({ "error": "run not found" })),
                ),
                ExternalMutationError::Conflict(reason) => {
                    (StatusCode::CONFLICT, Json(json!({ "error": reason })))
                }
                ExternalMutationError::Database(error) => {
                    tracing::error!(
                        target: "hsm.external_adapter",
                        %company_id,
                        %run_id,
                        %kind,
                        %error,
                        "runner event receipt transaction failed"
                    );
                    (
                        StatusCode::INTERNAL_SERVER_ERROR,
                        Json(
                            json!({ "error": "external adapter runner event transaction failed" }),
                        ),
                    )
                }
            });
        }
    };
    // The only stop signal an external runner receives: it reads this on
    // every accepted progress or completion and should stop starting work.
    let cancel_requested = run_cancel_requested_tx(&mut tx, company_id, run_id)
        .await
        .map_err(|error| {
            (
                StatusCode::INTERNAL_SERVER_ERROR,
                Json(json!({ "error": error.to_string() })),
            )
        })?;
    tx.commit().await.map_err(|error| {
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "error": error.to_string() })),
        )
    })?;
    // Post-commit only: this uses its own connection and must not observe uncommitted state.
    if updated.status != "settlement_pending" {
        run_execution_events::record_reputation_after_commit(
            pool,
            updated.id,
            updated.company_id,
            updated.task_id,
            &runner_event_body,
        )
        .await;
    }
    if updated.status == "settlement_pending" {
        event_type = "external_adapter_execution_settlement_pending";
    }

    Ok(Json(json!({
        "run": existing_to_json(&updated),
        "event": event_type,
        "cancel_requested": cancel_requested,
    })))
}

pub fn router() -> Router<ConsoleState> {
    Router::new()
        .route("/api/company/external-adapter/contract", get(get_contract))
        .route(
            "/api/company/external-adapter/diagnose",
            post(post_diagnose),
        )
        .route(
            "/api/company/companies/:company_id/external-adapter/wake",
            post(post_wake),
        )
        .route(
            "/api/company/companies/:company_id/external-adapter/reconcile",
            post(post_reconcile),
        )
        .route(
            "/api/company/companies/:company_id/agent-runs/:run_id/external-adapter/claim",
            post(post_claim),
        )
        .route(
            "/api/company/companies/:company_id/agent-runs/:run_id/external-adapter/progress",
            post(post_progress),
        )
        .route(
            "/api/company/companies/:company_id/agent-runs/:run_id/external-adapter/complete",
            post(post_complete),
        )
}

#[cfg(test)]
mod tests {
    use super::*;

    mod cross_lane_snapshot_regression_tests;
    mod task_authority_tests;
    mod test_support;
    use test_support::{
        reject_external_event, reject_external_governance_action, settle_wake_claim,
    };

    async fn seed_wake_task(pool: &PgPool, slug: &str) -> (Uuid, Uuid) {
        let company_id: Uuid = sqlx::query_scalar(
            "INSERT INTO companies (slug, display_name) VALUES ($1, $1) RETURNING id",
        )
        .bind(slug)
        .fetch_one(pool)
        .await
        .expect("seed company");
        let task_id: Uuid = sqlx::query_scalar(
            "INSERT INTO tasks (company_id, title, state, priority, display_number) VALUES ($1, 'External wake', 'open', 0, 1) RETURNING id",
        )
        .bind(company_id)
        .fetch_one(pool)
        .await
        .expect("seed task");
        sqlx::query(
            "INSERT INTO company_agents(id,company_id,name,role,status) VALUES($1,$2,'external-worker','worker','active')",
        )
        .bind(task_id)
        .bind(company_id)
        .execute(pool)
        .await
        .expect("seed active external company agent");
        sqlx::query(
            "INSERT INTO company_autonomy_policies(company_id,autonomy_enabled,kill_switch,max_concurrent_runs,daily_budget_usd) VALUES($1,true,false,8,100)",
        )
        .bind(company_id)
        .execute(pool)
        .await
        .expect("seed bounded enabled capacity for dispatch fixture");
        (company_id, task_id)
    }

    async fn link_wake_task(pool: &PgPool, company_id: Uuid, task_id: Uuid, bead_id: &str) {
        sqlx::query(
            r#"INSERT INTO bead_task_correlations(
                   company_id,bead_id,task_id,phase,provenance,created_by
               ) VALUES($1,$2,$3,'linked','test','test')"#,
        )
        .bind(company_id)
        .bind(bead_id)
        .bind(task_id)
        .execute(pool)
        .await
        .expect("link external wake task");
    }
    async fn seed_overdue_bridged_run(pool: &PgPool, company_id: Uuid, task_id: Uuid) -> Uuid {
        sqlx::query("UPDATE tasks SET state='in_progress', checked_out_by='external-worker', checked_out_until=now() + interval '5 minutes' WHERE company_id=$1 AND id=$2")
            .bind(company_id)
            .bind(task_id)
            .execute(pool)
            .await
            .expect("activate overdue bridged task");
        sqlx::query_scalar(
            r#"INSERT INTO agent_runs (
                   company_id, task_id, external_run_id, external_system, status, summary,
                   started_at, meta
               ) VALUES (
                   $1, $2, $3, 'external_adapter', 'running', 'Waiting for bridged runner',
                   now() - interval '5 seconds', $4
               ) RETURNING id"#,
        )
        .bind(company_id)
        .bind(task_id)
        .bind(format!("external-overdue-{task_id}"))
        .bind(SqlxJson(json!({
            "execution_mode": "external_adapter",
            "execution_verified": false,
            "adapter_type": "external",
            "external_adapter": {
                "wake_delivery_state": "unknown",
                "wake_plan": {
                    "mode": "bridged",
                    "claim_grace_ms": 10,
                    "bridged_timeout_ms": 100_000,
                    "bridged_max_ms": 100_000
                }
            }
        })))
        .fetch_one(pool)
        .await
        .expect("seed overdue bridged run")
    }

    fn noop_wake(task_id: Uuid) -> ExternalWakeBody {
        ExternalWakeBody {
            task_id: Some(task_id),
            company_agent_id: Some(task_id),
            adapter_config: Some(json!({"mode": "noop"})),
            ..ExternalWakeBody::default()
        }
    }

    fn runner_progress(message: &str) -> RunnerEventBody {
        RunnerEventBody {
            runner_id: Some("runner-test".to_string()),
            message: Some(message.to_string()),
            progress: Some(0.5),
            ..RunnerEventBody::default()
        }
    }

    fn runner_complete(status: &str) -> RunnerEventBody {
        RunnerEventBody {
            runner_id: Some("runner-test".to_string()),
            status: Some(status.to_string()),
            summary: Some(format!("runner completed with {status}")),
            ..RunnerEventBody::default()
        }
    }

    fn bridged_reconcile_row(
        now: DateTime<Utc>,
        started_age_ms: i64,
        last_runner_age_ms: Option<i64>,
        claimed: bool,
    ) -> ReconcileRunRow {
        ReconcileRunRow {
            id: Uuid::nil(),
            company_id: Uuid::nil(),
            started_at: now - chrono::Duration::milliseconds(started_age_ms),
            last_runner_event_at: last_runner_age_ms
                .map(|age| now - chrono::Duration::milliseconds(age)),
            claimed,
            meta: SqlxJson(json!({
                "execution_mode": "external_adapter",
                "external_adapter": {
                    "wake_plan": {
                        "mode": "bridged",
                        "claim_grace_ms": 1_000,
                        "bridged_timeout_ms": 2_000,
                        "bridged_max_ms": 5_000
                    }
                }
            })),
        }
    }

    #[test]
    fn noop_plan_is_cost_safe_and_has_no_usage() {
        let plan = build_wake_plan(&json!({"mode": "noop"})).expect("valid noop config");

        assert_eq!(plan.mode, ExternalAdapterMode::Noop);
        assert!(!plan.server_runs_model);
        assert!(!plan.emits_usage_or_cost);
        assert_eq!(plan.cost_usd, None);
        assert_eq!(plan.delivery_url, None);
    }

    #[test]
    fn bridged_defaults_are_bounded() {
        let plan = build_wake_plan(&json!({
            "mode": "bridged",
            "url": "https://runner.example/wake"
        }))
        .expect("valid bridged config");

        assert_eq!(plan.mode, ExternalAdapterMode::Bridged);
        assert_eq!(plan.claim_grace_ms, DEFAULT_CLAIM_GRACE_MS);
        assert_eq!(plan.bridged_timeout_ms, DEFAULT_BRIDGED_IDLE_TIMEOUT_MS);
        assert_eq!(plan.bridged_max_ms, DEFAULT_BRIDGED_MAX_MS);
        assert_eq!(plan.poll_interval_ms, DEFAULT_POLL_INTERVAL_MS);
        assert_eq!(
            plan.delivery_url.as_deref(),
            Some("https://runner.example/wake")
        );
    }

    #[test]
    fn diagnostics_reject_invalid_urls_and_warn_without_auth() {
        let missing = diagnose_config(&json!({"mode": "webhook"}));
        assert_eq!(missing.status, "fail");
        assert!(missing
            .checks
            .iter()
            .any(|check| check.code == "external_url_missing"));

        let invalid = diagnose_config(&json!({"mode": "webhook", "url": "file:///tmp/wake"}));
        assert_eq!(invalid.status, "fail");
        assert!(invalid
            .checks
            .iter()
            .any(|check| check.code == "external_url_protocol_invalid"));

        let unauth =
            diagnose_config(&json!({"mode": "webhook", "url": "https://runner.example/wake"}));
        assert_eq!(unauth.status, "warn");
        assert!(unauth
            .checks
            .iter()
            .any(|check| check.code == "external_webhook_unauthenticated"));

        let malformed_header = diagnose_config(&json!({
            "mode": "webhook",
            "url": "https://runner.example/wake",
            "headers": {"x-runner": "unsafe\r\nvalue"}
        }));
        assert_eq!(malformed_header.status, "fail");
        assert!(malformed_header
            .checks
            .iter()
            .any(|check| check.code == "external_request_shape_invalid"));

        let malformed_type = diagnose_config(&json!({
            "mode": "webhook",
            "url": "https://runner.example/wake",
            "timeoutMs": "not-a-number"
        }));
        assert_eq!(malformed_type.status, "fail");
        assert!(malformed_type
            .checks
            .iter()
            .any(|check| check.code == "external_config_shape_invalid"));
    }

    #[test]
    fn wake_request_validation_rejects_malformed_method_and_headers() {
        let invalid_method = json!({
            "mode": "webhook",
            "url": "https://runner.example/wake",
            "method": "POST BAD"
        });
        let method_error = validate_wake_request_config(
            &parse_config(&invalid_method).expect("typed method config"),
            &build_wake_plan(&invalid_method).expect("typed method wake plan"),
        )
        .expect_err("malformed HTTP method must fail before dispatch");
        assert_eq!(
            method_error.to_string(),
            "invalid external adapter wake method"
        );

        let invalid_name = json!({
            "mode": "webhook",
            "url": "https://runner.example/wake",
            "headers": {"bad header": "value"}
        });
        let name_error = validate_wake_request_config(
            &parse_config(&invalid_name).expect("typed header-name config"),
            &build_wake_plan(&invalid_name).expect("typed header-name wake plan"),
        )
        .expect_err("malformed header name must fail before dispatch");
        assert_eq!(
            name_error.to_string(),
            "invalid external adapter wake header name"
        );

        let invalid_value = json!({
            "mode": "webhook",
            "url": "https://runner.example/wake",
            "headers": {"x-runner": "unsafe\r\nvalue"}
        });
        let value_error = validate_wake_request_config(
            &parse_config(&invalid_value).expect("typed header-value config"),
            &build_wake_plan(&invalid_value).expect("typed header-value wake plan"),
        )
        .expect_err("malformed header value must fail before dispatch");
        assert_eq!(
            value_error.to_string(),
            "invalid external adapter wake header value"
        );
    }

    #[test]
    fn wake_security_requires_governed_urls_and_vault_referenced_credentials() {
        let embedded = json!({
            "mode": "webhook",
            "url": "https://operator:secret@runner.example/wake"
        });
        let embedded_error = validate_wake_request_config(
            &parse_config(&embedded).unwrap(),
            &build_wake_plan(&embedded).unwrap(),
        )
        .expect_err("URL credentials must be rejected");
        assert!(embedded_error.to_string().contains("vault reference"));

        let inline_header = json!({
            "mode": "webhook",
            "url": "https://runner.example/wake",
            "headers": {"Authorization": "Bearer inline-secret"}
        });
        let inline_error = validate_wake_request_config(
            &parse_config(&inline_header).unwrap(),
            &build_wake_plan(&inline_header).unwrap(),
        )
        .expect_err("inline authentication headers must be rejected");
        assert!(inline_error.to_string().contains("vault reference"));

        let insecure_vault = json!({
            "mode": "webhook",
            "url": "http://93.184.216.34/wake",
            "credentialProviderKey": "runner"
        });
        let insecure_error = validate_wake_request_config(
            &parse_config(&insecure_vault).unwrap(),
            &build_wake_plan(&insecure_vault).unwrap(),
        )
        .expect_err("credential-bearing traffic must require HTTPS");
        assert!(insecure_error.to_string().contains("require HTTPS"));

        let governed = json!({
            "mode": "webhook",
            "url": "https://93.184.216.34/wake",
            "headers": {"Accept": "application/json", "X-HSM-Event": "wake"},
            "credentialProviderKey": "runner",
            "credentialHeader": "X-Webhook-Secret"
        });
        validate_wake_request_config(
            &parse_config(&governed).unwrap(),
            &build_wake_plan(&governed).unwrap(),
        )
        .expect("vault reference plus allowlisted static headers is valid");
    }

    #[test]
    fn external_callback_metadata_cannot_mint_verification() {
        let meta = mark_external_meta(
            json!({"execution_mode": "external_adapter"}),
            json!({"execution_verified": true, "runner_completed": true, "terminal_status": "success"}),
        );
        for view in [&meta, &meta["external_adapter"]] {
            assert_eq!(view["execution_verified"], false, "{view}");
            assert_eq!(view["runner_completed"], true, "{view}");
        }
        assert_eq!(meta["external_adapter"]["terminal_status"], "success");
    }

    #[test]
    fn dispatch_errors_preserve_http_failure_class() {
        assert_eq!(
            ExternalDispatchError::InvalidRequest("bad config".to_string()).status_code(),
            StatusCode::BAD_REQUEST
        );
        assert_eq!(
            ExternalDispatchError::Conflict("pending proof".to_string()).status_code(),
            StatusCode::CONFLICT
        );
        assert_eq!(
            ExternalDispatchError::Internal("receipt failed").status_code(),
            StatusCode::INTERNAL_SERVER_ERROR
        );
        assert_eq!(
            ExternalDispatchError::Upstream("wake failed").status_code(),
            StatusCode::BAD_GATEWAY
        );

        let reconciliation_error = reconcile_database_error(
            sqlx::Error::RowNotFound,
            "test reconciliation mapping",
            Uuid::nil(),
            Some(Uuid::nil()),
        );
        assert_eq!(
            reconciliation_error.status_code(),
            StatusCode::INTERNAL_SERVER_ERROR
        );
        assert_eq!(
            reconciliation_error.to_string(),
            "external adapter reconciliation failed"
        );
    }

    #[test]
    fn classify_bridged_timeout_marks_unclaimed_runs_after_claim_grace() {
        let now = Utc::now();
        let row = bridged_reconcile_row(now, 1_500, None, false);

        let decision = classify_bridged_timeout(&row, now).expect("claim timeout");

        assert_eq!(decision.event_type, "external_adapter_claim_timeout");
        assert_eq!(decision.reason, "claim_timeout");
        assert_eq!(decision.limit_ms, 1_000);
    }

    #[test]
    fn classify_bridged_timeout_marks_claimed_runs_after_idle_timeout() {
        let now = Utc::now();
        let row = bridged_reconcile_row(now, 3_000, Some(2_500), true);

        let decision = classify_bridged_timeout(&row, now).expect("idle timeout");

        assert_eq!(decision.event_type, "external_adapter_idle_timeout");
        assert_eq!(decision.reason, "idle_timeout");
        assert_eq!(decision.limit_ms, 2_000);
    }

    #[test]
    fn classify_bridged_timeout_prefers_max_lifetime_over_idle_timeout() {
        let now = Utc::now();
        let row = bridged_reconcile_row(now, 6_000, Some(2_500), true);

        let decision = classify_bridged_timeout(&row, now).expect("max lifetime timeout");

        assert_eq!(decision.event_type, "external_adapter_max_lifetime_timeout");
        assert_eq!(decision.reason, "max_lifetime_timeout");
        assert_eq!(decision.limit_ms, 5_000);
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn terminal_external_adapter_run_does_not_suppress_rerun(pool: PgPool) {
        let (company_id, task_id) = seed_wake_task(&pool, "external-terminal-rerun").await;
        let first = dispatch_external_wake(&pool, company_id, noop_wake(task_id))
            .await
            .expect("dispatch first wake");
        let first_run_id = first["run"]["id"]
            .as_str()
            .and_then(|value| Uuid::parse_str(value).ok())
            .expect("first run id");
        let first_external_run_id = first["run"]["external_run_id"]
            .as_str()
            .expect("first external run id")
            .to_string();
        sqlx::query("UPDATE agent_runs SET status = 'success', finished_at = now() WHERE id = $1")
            .bind(first_run_id)
            .execute(&pool)
            .await
            .expect("finish first run");

        let rerun = dispatch_external_wake(&pool, company_id, noop_wake(task_id))
            .await
            .expect("dispatch rerun wake");
        let rerun_id = rerun["run"]["id"]
            .as_str()
            .and_then(|value| Uuid::parse_str(value).ok())
            .expect("rerun id");
        let rerun_external_id = rerun["run"]["external_run_id"]
            .as_str()
            .expect("rerun external run id");

        assert_eq!(rerun["idempotent"], false);
        assert_ne!(rerun_id, first_run_id);
        assert_ne!(rerun_external_id, first_external_run_id);
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn active_external_adapter_run_remains_idempotent(pool: PgPool) {
        let (company_id, task_id) = seed_wake_task(&pool, "external-active-idempotency").await;
        let first = dispatch_external_wake(&pool, company_id, noop_wake(task_id))
            .await
            .expect("dispatch first wake");
        let replay = dispatch_external_wake(&pool, company_id, noop_wake(task_id))
            .await
            .expect("dispatch idempotent replay");

        assert_eq!(first["idempotent"], false);
        assert_eq!(replay["idempotent"], true);
        assert_eq!(replay["run"]["id"], first["run"]["id"]);
        assert_eq!(
            replay["run"]["external_run_id"],
            first["run"]["external_run_id"]
        );
        let run_id = first["run"]["id"]
            .as_str()
            .and_then(|value| Uuid::parse_str(value).ok())
            .expect("external adapter run id");
        let contract = company_os_core::guardrail_contract::load_effective_guardrails(
            &pool, company_id, run_id,
        )
        .await
        .expect("load external adapter guardrails")
        .expect("external adapter admission must seal guardrails");
        let meta_digest: String = sqlx::query_scalar(
            "SELECT meta->>'effective_guardrail_digest' FROM agent_runs WHERE company_id=$1 AND id=$2",
        )
        .bind(company_id)
        .bind(run_id)
        .fetch_one(&pool)
        .await
        .expect("external adapter guardrail digest metadata");
        assert_eq!(meta_digest, contract.digest);
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn task_bound_wake_actor_is_canonicalized_before_persistence_and_replay(pool: PgPool) {
        let (company_id, task_id) = seed_wake_task(&pool, "external-canonical-task-actor").await;
        let external_run_id = "external-canonical-task-actor-key";
        let mut first_body = noop_wake(task_id);
        first_body.external_run_id = Some(external_run_id.to_string());
        first_body.actor = Some("forged-client-actor".to_string());

        let first = dispatch_external_wake(&pool, company_id, first_body)
            .await
            .expect("dispatch task-bound wake with canonical actor");
        assert_eq!(first["idempotent"], false);
        assert_eq!(
            first["run"]["meta"]["external_adapter"]["actor"],
            "external-worker"
        );
        assert_eq!(
            first["run"]["meta"]["external_adapter"]["request_identity"]["company_agent_id"],
            json!(task_id)
        );
        assert!(first["run"]["meta"]["external_adapter"]["request_identity"]
            .get("actor")
            .is_none());

        sqlx::query("UPDATE company_agents SET name='renamed-external-worker' WHERE id=$1")
            .bind(task_id)
            .execute(&pool)
            .await
            .expect("rename active company agent");

        let mut replay_body = noop_wake(task_id);
        replay_body.external_run_id = Some(external_run_id.to_string());
        replay_body.actor = Some("different-forged-client-actor".to_string());
        let replay = dispatch_external_wake(&pool, company_id, replay_body)
            .await
            .expect("caller actor text cannot alter canonical replay identity");
        assert_eq!(replay["idempotent"], true);
        assert_eq!(replay["run"]["id"], first["run"]["id"]);
        assert_eq!(
            replay["run"]["meta"]["external_adapter"]["actor"], "external-worker",
            "the original attested actor remains a run metadata snapshot"
        );
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn taskless_wake_validates_references_before_explicit_replay(pool: PgPool) {
        let (company_id, company_agent_id) =
            seed_wake_task(&pool, "external-taskless-reference-order").await;
        let external_run_id = "external-taskless-reference-order-key";
        let first = dispatch_external_wake(
            &pool,
            company_id,
            ExternalWakeBody {
                company_agent_id: Some(company_agent_id),
                external_run_id: Some(external_run_id.to_string()),
                adapter_config: Some(json!({"mode": "noop"})),
                actor: Some("notification-source".to_string()),
                ..ExternalWakeBody::default()
            },
        )
        .await
        .expect("dispatch taskless notification wake");
        assert_eq!(first["idempotent"], false);

        let invalid_replay = dispatch_external_wake(
            &pool,
            company_id,
            ExternalWakeBody {
                company_agent_id: Some(Uuid::new_v4()),
                external_run_id: Some(external_run_id.to_string()),
                adapter_config: Some(json!({"mode": "noop"})),
                actor: Some("notification-source".to_string()),
                ..ExternalWakeBody::default()
            },
        )
        .await
        .expect_err("taskless invalid reference must refuse before replay lookup");
        assert_eq!(invalid_replay.status_code(), StatusCode::BAD_REQUEST);
        assert_eq!(
            invalid_replay.to_string(),
            "company_agent_id not in company"
        );
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn fresh_task_bound_wake_requires_active_company_agent(pool: PgPool) {
        let (missing_company_id, missing_task_id) =
            seed_wake_task(&pool, "external-missing-company-agent").await;
        let missing = dispatch_external_wake(
            &pool,
            missing_company_id,
            ExternalWakeBody {
                task_id: Some(missing_task_id),
                adapter_config: Some(json!({"mode": "noop"})),
                ..ExternalWakeBody::default()
            },
        )
        .await
        .expect_err("missing company agent must refuse");
        assert_eq!(missing.status_code(), StatusCode::CONFLICT);
        assert_eq!(
            missing.to_string(),
            "task-bound external wake requires an active company_agent_id"
        );

        let (inactive_company_id, inactive_task_id) =
            seed_wake_task(&pool, "external-inactive-company-agent").await;
        sqlx::query("UPDATE company_agents SET status='inactive' WHERE id=$1")
            .bind(inactive_task_id)
            .execute(&pool)
            .await
            .expect("deactivate external company agent");
        let inactive =
            dispatch_external_wake(&pool, inactive_company_id, noop_wake(inactive_task_id))
                .await
                .expect_err("inactive company agent must refuse");
        assert_eq!(inactive.status_code(), StatusCode::CONFLICT);
        assert_eq!(
            inactive.to_string(),
            "task-bound external wake requires an active company_agent_id"
        );

        for company_id in [missing_company_id, inactive_company_id] {
            let run_count: i64 = sqlx::query_scalar(
                "SELECT count(*) FROM agent_runs WHERE company_id=$1 AND external_system='external_adapter'",
            )
            .bind(company_id)
            .fetch_one(&pool)
            .await
            .expect("count refused external runs");
            assert_eq!(run_count, 0);
        }
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn linked_task_bound_wake_requires_settled_external_claim(pool: PgPool) {
        let (company_id, task_id) = seed_wake_task(&pool, "external-linked-claim-admission").await;
        let bead_id = "hsm-external-linked-claim-admission";
        link_wake_task(&pool, company_id, task_id, bead_id).await;

        let unsettled = dispatch_external_wake(&pool, company_id, noop_wake(task_id))
            .await
            .expect_err("unsettled linked task must refuse execution");
        assert_eq!(unsettled.status_code(), StatusCode::CONFLICT);
        assert_eq!(
            unsettled.to_string(),
            "external task admission refused: external_claim_unsettled"
        );
        let refused_runs: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM agent_runs WHERE company_id=$1 AND external_system='external_adapter'",
        )
        .bind(company_id)
        .fetch_one(&pool)
        .await
        .expect("count unsettled external runs");
        assert_eq!(refused_runs, 0);

        settle_wake_claim(&pool, company_id, task_id, bead_id).await;
        let admitted = dispatch_external_wake(&pool, company_id, noop_wake(task_id))
            .await
            .expect("settled linked task is admitted");
        assert_eq!(admitted["idempotent"], false);
        assert_eq!(admitted["run"]["company_agent_id"], json!(task_id));
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn analytical_binding_failure_cannot_block_live_external_dispatch(pool: PgPool) {
        let (company_id, task_id) = seed_wake_task(&pool, "external-lineage-binding-fault").await;
        let bead_id = "bead-external-lineage-binding-fault";
        link_wake_task(&pool, company_id, task_id, bead_id).await;
        settle_wake_claim(&pool, company_id, task_id, bead_id).await;
        sqlx::query(
            r#"CREATE OR REPLACE FUNCTION company_flywheel_bind_authoritative_run(
                   p_company_id UUID,p_task_id UUID,p_run_id UUID,p_claim_operation_id UUID
               ) RETURNS BOOLEAN LANGUAGE plpgsql SECURITY DEFINER
               SET search_path=pg_catalog,public AS $$
               BEGIN RAISE EXCEPTION 'injected analytical binding failure'; END $$"#,
        )
        .execute(&pool)
        .await
        .unwrap();

        let admitted = dispatch_external_wake(&pool, company_id, noop_wake(task_id))
            .await
            .expect("analytical failure is isolated from external dispatch");
        let run_id = Uuid::parse_str(admitted["run"]["id"].as_str().unwrap()).unwrap();
        let persisted: bool = sqlx::query_scalar(
            "SELECT EXISTS(SELECT 1 FROM agent_runs WHERE company_id=$1 AND id=$2 \
             AND external_system='external_adapter' AND status='running')",
        )
        .bind(company_id)
        .bind(run_id)
        .fetch_one(&pool)
        .await
        .unwrap();
        assert!(persisted);
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn concurrent_identical_task_bound_wakes_replay_one_run(pool: PgPool) {
        let (company_id, task_id) =
            seed_wake_task(&pool, "external-concurrent-identical-admission").await;
        let barrier = std::sync::Arc::new(tokio::sync::Barrier::new(3));
        let spawn_dispatch = |barrier: std::sync::Arc<tokio::sync::Barrier>| {
            let pool = pool.clone();
            tokio::spawn(async move {
                barrier.wait().await;
                dispatch_external_wake(&pool, company_id, noop_wake(task_id)).await
            })
        };
        let first = spawn_dispatch(barrier.clone());
        let second = spawn_dispatch(barrier.clone());
        barrier.wait().await;
        let first = first
            .await
            .expect("first concurrent wake joins")
            .expect("first concurrent wake succeeds");
        let second = second
            .await
            .expect("second concurrent wake joins")
            .expect("second concurrent wake succeeds");

        assert_eq!(first["run"]["id"], second["run"]["id"]);
        let replay_flags = [
            first["idempotent"].as_bool(),
            second["idempotent"].as_bool(),
        ];
        assert_eq!(
            replay_flags
                .iter()
                .filter(|flag| **flag == Some(false))
                .count(),
            1
        );
        assert_eq!(
            replay_flags
                .iter()
                .filter(|flag| **flag == Some(true))
                .count(),
            1
        );
        let run_count: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM agent_runs WHERE company_id=$1 AND task_id=$2 AND external_system='external_adapter'",
        )
        .bind(company_id)
        .bind(task_id)
        .fetch_one(&pool)
        .await
        .expect("count concurrent external runs");
        assert_eq!(run_count, 1);
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn active_idempotency_rejects_changed_wake_identity(pool: PgPool) {
        let (company_id, task_id) = seed_wake_task(&pool, "external-active-identity").await;
        let explicit_key = "external-active-identity-key";
        let mut first_body = noop_wake(task_id);
        first_body.external_run_id = Some(explicit_key.to_string());
        dispatch_external_wake(&pool, company_id, first_body)
            .await
            .expect("dispatch explicit wake");

        let changed_explicit = dispatch_external_wake(
            &pool,
            company_id,
            ExternalWakeBody {
                task_id: Some(task_id),
                company_agent_id: Some(task_id),
                external_run_id: Some(explicit_key.to_string()),
                adapter_config: Some(json!({
                    "mode": "webhook",
                    "url": "https://runner.invalid/changed"
                })),
                ..ExternalWakeBody::default()
            },
        )
        .await;

        let (implicit_company_id, implicit_task_id) =
            seed_wake_task(&pool, "external-active-implicit-identity").await;
        dispatch_external_wake(&pool, implicit_company_id, noop_wake(implicit_task_id))
            .await
            .expect("dispatch implicit wake");
        let changed_implicit = dispatch_external_wake(
            &pool,
            implicit_company_id,
            ExternalWakeBody {
                task_id: Some(implicit_task_id),
                company_agent_id: Some(implicit_task_id),
                adapter_config: Some(json!({
                    "mode": "bridged",
                    "url": "https://runner.invalid/changed"
                })),
                ..ExternalWakeBody::default()
            },
        )
        .await;

        assert!(
            changed_explicit.is_err(),
            "explicit key must bind immutable wake identity"
        );
        assert!(
            changed_implicit.is_err(),
            "active implicit wake must bind immutable identity"
        );
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn wake_created_receipt_failure_rolls_back_run_creation(pool: PgPool) {
        let (company_id, task_id) =
            seed_wake_task(&pool, "external-created-receipt-rollback").await;
        reject_external_event(&pool, "external_adapter_wake_created").await;

        let result = dispatch_external_wake(&pool, company_id, noop_wake(task_id)).await;

        assert!(
            result.is_err(),
            "dispatch must propagate wake-created receipt failure"
        );
        let run_count: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM agent_runs WHERE company_id=$1 AND external_system='external_adapter'",
        )
        .bind(company_id)
        .fetch_one(&pool)
        .await
        .expect("count external runs");
        assert_eq!(
            run_count, 0,
            "run creation and its proof receipt must be atomic"
        );
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn malformed_wake_headers_do_not_create_a_run(pool: PgPool) {
        let (company_id, task_id) = seed_wake_task(&pool, "external-malformed-wake-headers").await;
        let result = dispatch_external_wake(
            &pool,
            company_id,
            ExternalWakeBody {
                task_id: Some(task_id),
                company_agent_id: Some(task_id),
                adapter_config: Some(json!({
                    "mode": "webhook",
                    "url": "https://runner.example/wake",
                    "headers": {"x-runner": "unsafe\r\nvalue"}
                })),
                ..ExternalWakeBody::default()
            },
        )
        .await;

        let error = result.expect_err("malformed header must fail before persistence");
        assert_eq!(error.status_code(), StatusCode::BAD_REQUEST);
        assert_eq!(
            error.to_string(),
            "invalid external adapter wake header value"
        );
        let run_count: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM agent_runs WHERE company_id=$1 AND external_system='external_adapter'",
        )
        .bind(company_id)
        .fetch_one(&pool)
        .await
        .expect("count external runs");
        assert_eq!(run_count, 0, "invalid request must not strand a run");
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn malformed_typed_wake_config_does_not_create_a_run(pool: PgPool) {
        let (company_id, task_id) =
            seed_wake_task(&pool, "external-malformed-typed-wake-config").await;
        let result = dispatch_external_wake(
            &pool,
            company_id,
            ExternalWakeBody {
                task_id: Some(task_id),
                company_agent_id: Some(task_id),
                adapter_config: Some(json!({
                    "mode": "webhook",
                    "url": "https://runner.example/wake",
                    "timeoutMs": "not-a-number"
                })),
                ..ExternalWakeBody::default()
            },
        )
        .await;

        let error = result.expect_err("typed config error must fail before persistence");
        assert_eq!(error.status_code(), StatusCode::BAD_REQUEST);
        assert_eq!(error.to_string(), "invalid external adapter config shape");
        let run_count: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM agent_runs WHERE company_id=$1 AND external_system='external_adapter'",
        )
        .bind(company_id)
        .fetch_one(&pool)
        .await
        .expect("count external runs");
        assert_eq!(run_count, 0, "malformed config must not strand a run");
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn progress_receipt_failure_rolls_back_run_mutation(pool: PgPool) {
        let (company_id, task_id) =
            seed_wake_task(&pool, "external-progress-receipt-rollback").await;
        let dispatched = dispatch_external_wake(&pool, company_id, noop_wake(task_id))
            .await
            .expect("dispatch wake");
        let run_id = Uuid::parse_str(dispatched["run"]["id"].as_str().expect("run id"))
            .expect("valid run id");
        let before: (String, SqlxJson<Value>, i64) =
            sqlx::query_as("SELECT summary, meta, next_event_seq FROM agent_runs WHERE id=$1")
                .bind(run_id)
                .fetch_one(&pool)
                .await
                .expect("load initial run state");
        reject_external_event(&pool, "external_adapter_runner_progress").await;

        let result = apply_runner_event(
            &pool,
            company_id,
            run_id,
            "progress",
            runner_progress("uncommitted progress"),
        )
        .await;

        assert!(
            result.is_err(),
            "runner mutation must propagate receipt failure"
        );
        let after: (String, SqlxJson<Value>, i64) =
            sqlx::query_as("SELECT summary, meta, next_event_seq FROM agent_runs WHERE id=$1")
                .bind(run_id)
                .fetch_one(&pool)
                .await
                .expect("load rolled-back run state");
        assert_eq!(
            after, before,
            "progress state must roll back with its receipt"
        );
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn claim_receipt_failure_rolls_back_run_mutation_and_sequence(pool: PgPool) {
        let (company_id, task_id) = seed_wake_task(&pool, "external-claim-receipt-rollback").await;
        let dispatched = dispatch_external_wake(&pool, company_id, noop_wake(task_id))
            .await
            .expect("dispatch wake");
        let run_id = Uuid::parse_str(dispatched["run"]["id"].as_str().expect("run id"))
            .expect("valid run id");
        let before: (String, SqlxJson<Value>, i64) =
            sqlx::query_as("SELECT summary, meta, next_event_seq FROM agent_runs WHERE id=$1")
                .bind(run_id)
                .fetch_one(&pool)
                .await
                .expect("load initial run state");
        reject_external_event(&pool, "external_adapter_runner_claimed").await;

        let result = apply_runner_event(
            &pool,
            company_id,
            run_id,
            "claim",
            RunnerEventBody {
                runner_id: Some("runner-test".to_string()),
                ..RunnerEventBody::default()
            },
        )
        .await;

        assert!(
            result.is_err(),
            "claim mutation must propagate receipt failure"
        );
        let after: (String, SqlxJson<Value>, i64) =
            sqlx::query_as("SELECT summary, meta, next_event_seq FROM agent_runs WHERE id=$1")
                .bind(run_id)
                .fetch_one(&pool)
                .await
                .expect("load rolled-back run state");
        assert_eq!(after, before, "claim state and sequence must roll back");
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn cancelled_external_run_refuses_new_claim_with_task_receipt(pool: PgPool) {
        let (company_id, task_id) = seed_wake_task(&pool, "external-cancelled-claim").await;
        let dispatched = dispatch_external_wake(&pool, company_id, noop_wake(task_id))
            .await
            .expect("dispatch wake");
        let run_id = Uuid::parse_str(dispatched["run"]["id"].as_str().expect("run id"))
            .expect("valid run id");
        sqlx::query(
            "UPDATE agent_runs SET cancel_requested_at=clock_timestamp(), cancel_requested_by='test-operator' WHERE company_id=$1 AND id=$2",
        )
        .bind(company_id)
        .bind(run_id)
        .execute(&pool)
        .await
        .expect("record durable cancellation");

        let result = apply_runner_event(
            &pool,
            company_id,
            run_id,
            "claim",
            RunnerEventBody {
                runner_id: Some("runner-after-stop".to_string()),
                ..RunnerEventBody::default()
            },
        )
        .await;
        assert!(
            matches!(
                result,
                Err(ExternalMutationError::Conflict(CANCELLED_CLAIM_REASON))
            ),
            "durable cancellation must refuse a fresh claim"
        );
        let meta: SqlxJson<Value> =
            sqlx::query_scalar("SELECT meta FROM agent_runs WHERE company_id=$1 AND id=$2")
                .bind(company_id)
                .bind(run_id)
                .fetch_one(&pool)
                .await
                .expect("load run metadata");
        assert!(
            meta.0
                .pointer("/external_adapter/claim_runner_id")
                .is_none(),
            "refused claim must not acquire ownership"
        );
        let receipt: Value = sqlx::query_scalar(
            "SELECT payload FROM task_events WHERE company_id=$1 AND task_id=$2 AND event_type='dispatch_refused' ORDER BY seq DESC LIMIT 1",
        )
        .bind(company_id)
        .bind(task_id)
        .fetch_one(&pool)
        .await
        .expect("durable claim refusal receipt");
        assert_eq!(receipt["reason"], CANCELLED_CLAIM_REASON);
        assert_eq!(receipt["run_id"], run_id.to_string());
        let (status, finished): (String, bool) = sqlx::query_as(
            "SELECT status, finished_at IS NOT NULL FROM agent_runs WHERE company_id=$1 AND id=$2",
        )
        .bind(company_id)
        .bind(run_id)
        .fetch_one(&pool)
        .await
        .expect("load stopped run");
        assert_eq!(
            (status.as_str(), finished),
            ("cancelled", true),
            "a stopped run that no runner claimed must settle, not stay running"
        );
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn stop_settlement_leaves_a_claimed_run_to_its_runner(pool: PgPool) {
        let (company_id, task_id) = seed_wake_task(&pool, "external-cancelled-owned").await;
        let dispatched = dispatch_external_wake(&pool, company_id, noop_wake(task_id))
            .await
            .expect("dispatch wake");
        let run_id = Uuid::parse_str(dispatched["run"]["id"].as_str().expect("run id"))
            .expect("valid run id");
        apply_runner_event(
            &pool,
            company_id,
            run_id,
            "claim",
            RunnerEventBody {
                runner_id: Some("runner-owner".to_string()),
                ..RunnerEventBody::default()
            },
        )
        .await
        .expect("owner claims before the stop");
        sqlx::query(
            "UPDATE agent_runs SET cancel_requested_at=clock_timestamp(), cancel_requested_by='test-operator' WHERE company_id=$1 AND id=$2",
        )
        .bind(company_id)
        .bind(run_id)
        .execute(&pool)
        .await
        .expect("record durable cancellation");

        let late = apply_runner_event(
            &pool,
            company_id,
            run_id,
            "claim",
            RunnerEventBody {
                runner_id: Some("runner-late".to_string()),
                ..RunnerEventBody::default()
            },
        )
        .await;
        assert!(matches!(
            late,
            Err(ExternalMutationError::Conflict(CANCELLED_CLAIM_REASON))
        ));
        let status: String =
            sqlx::query_scalar("SELECT status FROM agent_runs WHERE company_id=$1 AND id=$2")
                .bind(company_id)
                .bind(run_id)
                .fetch_one(&pool)
                .await
                .expect("load owned run");
        assert_eq!(
            status, "running",
            "the owning runner may have work in flight; it settles the run"
        );
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn stopped_external_run_tells_the_runner_and_still_settles(pool: PgPool) {
        use axum::body::{to_bytes, Body};
        use axum::http::Request;
        use tower::ServiceExt;

        let (company_id, task_id) = seed_wake_task(&pool, "external-stop-signal").await;
        let dispatched = dispatch_external_wake(&pool, company_id, noop_wake(task_id))
            .await
            .expect("dispatch wake");
        let run_id = Uuid::parse_str(dispatched["run"]["id"].as_str().expect("run id"))
            .expect("valid run id");
        let owner = "external-stop-signal-owner";
        let owner_id: Uuid = sqlx::query_scalar(
            "INSERT INTO company_agents(company_id,name,role,status) VALUES($1,$2,'owner','active') RETURNING id",
        )
        .bind(company_id)
        .bind(owner)
        .fetch_one(&pool)
        .await
        .expect("seed owner");
        let token = "hsmp_external_stop_signal";
        sqlx::query(
            r#"INSERT INTO company_principal_tokens
               (company_id,principal,token_hash,created_by,principal_kind,principal_id)
               VALUES($1,$2,$3,'test','company_agent',$4)"#,
        )
        .bind(company_id)
        .bind(owner)
        .bind(super::super::work_package_governance::hash_principal_token(
            token,
        ))
        .bind(owner_id)
        .execute(&pool)
        .await
        .expect("seed owner token");
        let state = ConsoleState::new(
            std::path::PathBuf::from("/tmp/hsm-external-stop-signal"),
            Some(pool.clone()),
        );
        let post = |event: &'static str, body: Value| {
            let state = state.clone();
            async move {
                let response = router()
                    .layer(Extension(super::super::http_api::VerifiedMutationAdmission {
                        company_id,
                        actor: owner.to_string(),
                        platform_authority: false,
                    }))
                    .with_state(state)
                    .oneshot(
                        Request::builder()
                            .method("POST")
                            .uri(format!(
                                "/api/company/companies/{company_id}/agent-runs/{run_id}/external-adapter/{event}"
                            ))
                            .header("content-type", "application/json")
                            .header(
                                super::super::work_package_governance::PRINCIPAL_TOKEN_HEADER,
                                token,
                            )
                            .body(Body::from(body.to_string()))
                            .unwrap(),
                    )
                    .await
                    .unwrap();
                let status = response.status();
                let bytes = to_bytes(response.into_body(), usize::MAX).await.unwrap();
                (status, serde_json::from_slice::<Value>(&bytes).unwrap())
            }
        };

        let (status, claimed) = post("claim", json!({"runnerId": "runner-01"})).await;
        assert_eq!(status, StatusCode::OK, "{claimed}");
        assert_eq!(
            claimed["cancel_requested"], false,
            "a live run is not stopped"
        );

        sqlx::query(
            "UPDATE agent_runs SET cancel_requested_at=clock_timestamp(), cancel_requested_by='test-operator' WHERE company_id=$1 AND id=$2",
        )
        .bind(company_id)
        .bind(run_id)
        .execute(&pool)
        .await
        .expect("record durable cancellation");

        let (status, progressed) = post(
            "progress",
            json!({"runnerId": "runner-01", "progress": 0.5}),
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{progressed}");
        assert_eq!(
            progressed["cancel_requested"], true,
            "a stopped runner must learn of the stop on its next report"
        );

        let (status, completed) = post(
            "complete",
            json!({"runnerId": "runner-01", "status": "cancelled"}),
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{completed}");
        assert_eq!(completed["cancel_requested"], true);
        let run_status: String =
            sqlx::query_scalar("SELECT status FROM agent_runs WHERE company_id=$1 AND id=$2")
                .bind(company_id)
                .bind(run_id)
                .fetch_one(&pool)
                .await
                .expect("load run status");
        assert_eq!(run_status, "cancelled", "the stop must not strand the run");
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn simultaneous_runner_claims_choose_one_owner_and_fence_duplicate_completion(
        pool: PgPool,
    ) {
        let (company_id, task_id) = seed_wake_task(&pool, "external-exclusive-claim").await;
        let dispatched = dispatch_external_wake(&pool, company_id, noop_wake(task_id))
            .await
            .expect("dispatch wake");
        let run_id = Uuid::parse_str(dispatched["run"]["id"].as_str().expect("run id"))
            .expect("valid run id");

        let claim_a = apply_runner_event(
            &pool,
            company_id,
            run_id,
            "claim",
            RunnerEventBody {
                runner_id: Some("runner-a".to_string()),
                ..RunnerEventBody::default()
            },
        );
        let claim_b = apply_runner_event(
            &pool,
            company_id,
            run_id,
            "claim",
            RunnerEventBody {
                runner_id: Some("runner-b".to_string()),
                ..RunnerEventBody::default()
            },
        );
        let (result_a, result_b) = tokio::join!(claim_a, claim_b);
        assert_ne!(
            result_a.is_ok(),
            result_b.is_ok(),
            "exactly one claim must win"
        );
        let winner = if result_a.is_ok() {
            "runner-a"
        } else {
            "runner-b"
        };
        let loser = if winner == "runner-a" {
            "runner-b"
        } else {
            "runner-a"
        };

        let claim_state: (Option<String>, i64) = sqlx::query_as(
            r#"SELECT meta #>> '{external_adapter,claim_runner_id}',
                      (SELECT count(*) FROM run_execution_events
                       WHERE run_id=$1 AND event_type='external_adapter_runner_claimed')
               FROM agent_runs WHERE id=$1"#,
        )
        .bind(run_id)
        .fetch_one(&pool)
        .await
        .expect("load exclusive claim");
        assert_eq!(claim_state, (Some(winner.to_string()), 1));

        let losing_completion = apply_runner_event(
            &pool,
            company_id,
            run_id,
            "complete",
            RunnerEventBody {
                runner_id: Some(loser.to_string()),
                status: Some("success".to_string()),
                ..RunnerEventBody::default()
            },
        )
        .await;
        assert!(losing_completion.is_err(), "losing runner must be fenced");

        apply_runner_event(
            &pool,
            company_id,
            run_id,
            "complete",
            RunnerEventBody {
                runner_id: Some(winner.to_string()),
                status: Some("success".to_string()),
                ..RunnerEventBody::default()
            },
        )
        .await
        .expect("claim owner completes");
        let duplicate = apply_runner_event(
            &pool,
            company_id,
            run_id,
            "complete",
            RunnerEventBody {
                runner_id: Some(winner.to_string()),
                status: Some("success".to_string()),
                ..RunnerEventBody::default()
            },
        )
        .await;
        assert!(duplicate.is_err(), "completion is single shot");

        let completion_count: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM run_execution_events WHERE run_id=$1 AND event_type='external_adapter_runner_completed'",
        )
        .bind(run_id)
        .fetch_one(&pool)
        .await
        .expect("count completion receipts");
        assert_eq!(completion_count, 1);
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn completion_receipt_failure_rolls_back_terminal_state(pool: PgPool) {
        let (company_id, task_id) =
            seed_wake_task(&pool, "external-complete-receipt-rollback").await;
        let dispatched = dispatch_external_wake(&pool, company_id, noop_wake(task_id))
            .await
            .expect("dispatch wake");
        let run_id = Uuid::parse_str(dispatched["run"]["id"].as_str().expect("run id"))
            .expect("valid run id");
        let before: (SqlxJson<Value>, i64) =
            sqlx::query_as("SELECT meta, next_event_seq FROM agent_runs WHERE id=$1")
                .bind(run_id)
                .fetch_one(&pool)
                .await
                .expect("load initial metadata");
        reject_external_event(&pool, "external_adapter_runner_completed").await;

        let result = apply_runner_event(
            &pool,
            company_id,
            run_id,
            "complete",
            runner_complete("success"),
        )
        .await;

        assert!(
            result.is_err(),
            "terminal mutation must propagate receipt failure"
        );
        let state: (String, Option<DateTime<Utc>>, SqlxJson<Value>, i64) = sqlx::query_as(
            "SELECT status, finished_at, meta, next_event_seq FROM agent_runs WHERE id=$1",
        )
        .bind(run_id)
        .fetch_one(&pool)
        .await
        .expect("load rolled-back terminal state");
        assert_eq!(state, ("running".to_string(), None, before.0, before.1));
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn task_failure_receipt_failure_rolls_back_run_event_and_checkout(pool: PgPool) {
        let (company_id, task_id) =
            seed_wake_task(&pool, "external-task-failure-receipt-rollback").await;
        let dispatched = dispatch_external_wake(&pool, company_id, noop_wake(task_id))
            .await
            .expect("dispatch wake");
        let run_id = Uuid::parse_str(dispatched["run"]["id"].as_str().expect("run id"))
            .expect("valid run id");
        reject_external_governance_action(&pool, "task_run_failed").await;

        let result = apply_runner_event(
            &pool,
            company_id,
            run_id,
            "complete",
            runner_complete("error"),
        )
        .await;

        assert!(result.is_err(), "task receipt failure must propagate");
        let state: (
            String,
            Option<DateTime<Utc>>,
            i64,
            String,
            Option<String>,
            bool,
        ) = sqlx::query_as(
            r#"SELECT run.status,run.finished_at,
                          count(receipt.id) FILTER (
                              WHERE receipt.event_type='external_adapter_runner_completed'
                          ),task.state,task.checked_out_by,task.checked_out_until IS NOT NULL
                   FROM agent_runs run
                   JOIN tasks task ON task.company_id=run.company_id AND task.id=run.task_id
                   LEFT JOIN run_execution_events receipt ON receipt.run_id=run.id
                   WHERE run.id=$1
                   GROUP BY run.status,run.finished_at,task.state,task.checked_out_by,
                            task.checked_out_until"#,
        )
        .bind(run_id)
        .fetch_one(&pool)
        .await
        .expect("load rolled-back exact failure settlement");
        assert_eq!(
            state,
            (
                "running".to_string(),
                None,
                0,
                "in_progress".to_string(),
                Some("external-worker".to_string()),
                true,
            )
        );
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn wake_failure_receipt_failure_rolls_back_terminal_state(pool: PgPool) {
        let (company_id, task_id) =
            seed_wake_task(&pool, "external-wake-failure-receipt-rollback").await;
        let external_run_id = "wake-failure-receipt-rollback";
        let dispatched = dispatch_external_wake(
            &pool,
            company_id,
            ExternalWakeBody {
                task_id: Some(task_id),
                company_agent_id: Some(task_id),
                external_run_id: Some(external_run_id.to_string()),
                adapter_config: Some(json!({"mode": "noop"})),
                ..ExternalWakeBody::default()
            },
        )
        .await
        .expect("dispatch wake");
        let run_id = Uuid::parse_str(dispatched["run"]["id"].as_str().expect("run id"))
            .expect("valid run id");
        sqlx::query(
            r#"UPDATE agent_runs
               SET meta = jsonb_set(
                   jsonb_set(meta, '{external_adapter,wake_plan,mode}', '"webhook"'::jsonb),
                   '{external_adapter,wake_delivery_state}',
                   '"pending"'::jsonb
               )
               WHERE id=$1"#,
        )
        .bind(run_id)
        .execute(&pool)
        .await
        .expect("model definitive delivery failure");
        reject_external_event(&pool, "external_adapter_wake_failed").await;

        let result = settle_wake_failure(
            &pool,
            company_id,
            run_id,
            "HTTP 400",
            WakeDeliveryFailureKind::Definitive,
        )
        .await;

        assert!(result.is_err(), "wake failure receipt error must propagate");
        let state: (String, Option<DateTime<Utc>>, i64, i64) = sqlx::query_as(
            r#"SELECT ar.status, ar.finished_at, ar.next_event_seq,
                      count(ree.id) FILTER (WHERE ree.event_type='external_adapter_wake_failed')
               FROM agent_runs ar
               LEFT JOIN run_execution_events ree ON ree.run_id=ar.id
               WHERE ar.company_id=$1 AND ar.external_run_id=$2
               GROUP BY ar.status, ar.finished_at, ar.next_event_seq"#,
        )
        .bind(company_id)
        .bind(external_run_id)
        .fetch_one(&pool)
        .await
        .expect("load wake-failure run");
        assert_eq!(state, ("running".to_string(), None, 1, 0));
        let task: (String, Option<String>, bool) = sqlx::query_as(
            "SELECT state,checked_out_by,checked_out_until IS NOT NULL FROM tasks WHERE id=$1",
        )
        .bind(task_id)
        .fetch_one(&pool)
        .await
        .expect("load rolled-back wake task");
        assert_eq!(
            task,
            (
                "in_progress".to_string(),
                Some("external-worker".to_string()),
                true
            ),
            "run receipt failure must also roll back task failure settlement"
        );
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn missing_wake_sent_receipt_is_not_hidden_by_idempotent_retry(pool: PgPool) {
        let (company_id, task_id) = seed_wake_task(&pool, "external-sent-receipt-pending").await;
        let external_run_id = "wake-sent-receipt-pending";
        let body = ExternalWakeBody {
            task_id: Some(task_id),
            company_agent_id: Some(task_id),
            external_run_id: Some(external_run_id.to_string()),
            ..ExternalWakeBody::default()
        };
        let dispatched = dispatch_external_wake(&pool, company_id, body.clone())
            .await
            .expect("seed wake without network delivery");
        let run_id = Uuid::parse_str(dispatched["run"]["id"].as_str().expect("run id"))
            .expect("valid run id");
        sqlx::query(
            r#"UPDATE agent_runs
               SET meta = jsonb_set(
                   jsonb_set(meta, '{external_adapter,wake_plan,mode}', '"webhook"'::jsonb),
                   '{external_adapter,wake_delivery_state}',
                   '"pending"'::jsonb
               )
               WHERE id=$1"#,
        )
        .bind(run_id)
        .execute(&pool)
        .await
        .expect("model successful transport awaiting durable receipt");
        reject_external_event(&pool, "external_adapter_wake_sent").await;

        let first = record_wake_sent(
            &pool,
            company_id,
            run_id,
            json!({"status": 200, "response_preview": "{}"}),
        )
        .await;
        let retry = dispatch_external_wake(&pool, company_id, body).await;

        assert!(first.is_err(), "sent receipt failure must propagate");
        assert!(
            retry.is_err(),
            "pending delivery proof must not become idempotent success"
        );
        let state: (String, Option<String>, i64) = sqlx::query_as(
            r#"SELECT status,
                      meta #>> '{external_adapter,wake_delivery_state}',
                      next_event_seq
               FROM agent_runs
               WHERE company_id=$1 AND external_run_id=$2"#,
        )
        .bind(company_id)
        .bind(external_run_id)
        .fetch_one(&pool)
        .await
        .expect("load pending wake run");
        assert_eq!(
            state,
            ("running".to_string(), Some("pending".to_string()), 1)
        );
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn wake_sent_receipt_preserves_fast_runner_terminal_state(pool: PgPool) {
        let (company_id, task_id) = seed_wake_task(&pool, "external-sent-after-complete").await;
        let dispatched = dispatch_external_wake(&pool, company_id, noop_wake(task_id))
            .await
            .expect("dispatch wake");
        let run_id = Uuid::parse_str(dispatched["run"]["id"].as_str().expect("run id"))
            .expect("valid run id");
        sqlx::query(
            r#"UPDATE agent_runs
               SET meta = jsonb_set(
                   jsonb_set(meta, '{external_adapter,wake_plan,mode}', '"webhook"'::jsonb),
                   '{external_adapter,wake_delivery_state}',
                   '"pending"'::jsonb
               )
               WHERE id=$1"#,
        )
        .bind(run_id)
        .execute(&pool)
        .await
        .expect("model webhook delivery pending");
        apply_runner_event(
            &pool,
            company_id,
            run_id,
            "complete",
            runner_complete("success"),
        )
        .await
        .expect("fast runner completes");

        record_wake_sent(
            &pool,
            company_id,
            run_id,
            json!({"status": 200, "response_preview": "{}"}),
        )
        .await
        .expect("sent receipt commits after terminal callback");

        let state: (String, bool, bool, Option<String>, i64) = sqlx::query_as(
            r#"SELECT ar.status,
                      (ar.meta->>'runner_completed')::boolean,
                      (ar.meta->>'execution_verified')::boolean,
                      ar.meta #>> '{external_adapter,wake_delivery_state}',
                      count(ree.id) FILTER (WHERE ree.event_type='external_adapter_wake_sent')
               FROM agent_runs ar
               LEFT JOIN run_execution_events ree ON ree.run_id=ar.id
               WHERE ar.id=$1
               GROUP BY ar.status, ar.meta"#,
        )
        .bind(run_id)
        .fetch_one(&pool)
        .await
        .expect("load terminal delivery state");
        assert_eq!(
            state,
            (
                "success".to_string(),
                true,
                false,
                Some("sent".to_string()),
                1
            )
        );
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn terminal_pending_delivery_proof_blocks_explicit_and_implicit_replay(pool: PgPool) {
        let (company_id, task_id) = seed_wake_task(&pool, "external-terminal-pending-proof").await;
        let dispatched = dispatch_external_wake(&pool, company_id, noop_wake(task_id))
            .await
            .expect("dispatch wake");
        let run_id = Uuid::parse_str(dispatched["run"]["id"].as_str().expect("run id"))
            .expect("valid run id");
        let external_run_id = dispatched["run"]["external_run_id"]
            .as_str()
            .expect("external run id")
            .to_string();
        sqlx::query(
            r#"UPDATE agent_runs
               SET meta = jsonb_set(
                   jsonb_set(meta, '{external_adapter,wake_plan,mode}', '"webhook"'::jsonb),
                   '{external_adapter,wake_delivery_state}',
                   '"pending"'::jsonb
               )
               WHERE id=$1"#,
        )
        .bind(run_id)
        .execute(&pool)
        .await
        .expect("model webhook delivery pending");
        apply_runner_event(
            &pool,
            company_id,
            run_id,
            "complete",
            runner_complete("success"),
        )
        .await
        .expect("fast runner completes");
        reject_external_event(&pool, "external_adapter_wake_sent").await;

        let receipt = record_wake_sent(
            &pool,
            company_id,
            run_id,
            json!({"status": 200, "response_preview": "{}"}),
        )
        .await;
        let explicit_replay = dispatch_external_wake(
            &pool,
            company_id,
            ExternalWakeBody {
                task_id: Some(task_id),
                company_agent_id: Some(task_id),
                external_run_id: Some(external_run_id),
                adapter_config: Some(json!({
                    "mode": "webhook",
                    "url": "https://runner.invalid/wake"
                })),
                ..ExternalWakeBody::default()
            },
        )
        .await;
        let implicit_replay = dispatch_external_wake(
            &pool,
            company_id,
            ExternalWakeBody {
                task_id: Some(task_id),
                company_agent_id: Some(task_id),
                adapter_config: Some(json!({
                    "mode": "webhook",
                    "url": "https://runner.invalid/wake"
                })),
                ..ExternalWakeBody::default()
            },
        )
        .await;

        assert!(receipt.is_err(), "sent receipt failure must roll back");
        assert!(
            explicit_replay.is_err(),
            "explicit replay must surface pending proof"
        );
        assert!(
            implicit_replay.is_err(),
            "implicit replay must not create a rerun"
        );
        let state: (String, Option<String>, i64, i64) = sqlx::query_as(
            r#"SELECT ar.status,
                      ar.meta #>> '{external_adapter,wake_delivery_state}',
                      ar.next_event_seq,
                      count(sibling.id)
               FROM agent_runs ar
               JOIN agent_runs sibling
                 ON sibling.company_id=ar.company_id
                AND sibling.external_system='external_adapter'
               WHERE ar.id=$1
               GROUP BY ar.status, ar.meta, ar.next_event_seq"#,
        )
        .bind(run_id)
        .fetch_one(&pool)
        .await
        .expect("load pending terminal run");
        assert_eq!(
            state,
            ("success".to_string(), Some("pending".to_string()), 2, 1)
        );
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn wake_failure_receipt_preserves_independent_terminal_state(pool: PgPool) {
        let (company_id, task_id) = seed_wake_task(&pool, "external-failure-after-complete").await;
        let dispatched = dispatch_external_wake(&pool, company_id, noop_wake(task_id))
            .await
            .expect("dispatch wake");
        let run_id = Uuid::parse_str(dispatched["run"]["id"].as_str().expect("run id"))
            .expect("valid run id");
        sqlx::query(
            r#"UPDATE agent_runs
               SET meta = jsonb_set(
                   jsonb_set(meta, '{external_adapter,wake_plan,mode}', '"bridged"'::jsonb),
                   '{external_adapter,wake_delivery_state}',
                   '"pending"'::jsonb
               )
               WHERE id=$1"#,
        )
        .bind(run_id)
        .execute(&pool)
        .await
        .expect("model bridged delivery pending");
        apply_runner_event(
            &pool,
            company_id,
            run_id,
            "complete",
            runner_complete("success"),
        )
        .await
        .expect("independent runner completes");

        settle_wake_failure(
            &pool,
            company_id,
            run_id,
            "connection reset",
            WakeDeliveryFailureKind::Definitive,
        )
        .await
        .expect("wake failure receipt commits without rewriting terminal result");

        let state: (String, bool, bool, Option<String>, i64) = sqlx::query_as(
            r#"SELECT ar.status,
                      (ar.meta->>'runner_completed')::boolean,
                      (ar.meta->>'execution_verified')::boolean,
                      ar.meta #>> '{external_adapter,wake_delivery_state}',
                      count(ree.id) FILTER (WHERE ree.event_type='external_adapter_wake_failed')
               FROM agent_runs ar
               LEFT JOIN run_execution_events ree ON ree.run_id=ar.id
               WHERE ar.id=$1
               GROUP BY ar.status, ar.meta"#,
        )
        .bind(run_id)
        .fetch_one(&pool)
        .await
        .expect("load terminal wake-failure state");
        assert_eq!(
            state,
            (
                "success".to_string(),
                true,
                false,
                Some("confirmed_by_runner".to_string()),
                1
            )
        );
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn wake_failure_receipt_preserves_claimed_running_work(pool: PgPool) {
        let (company_id, task_id) = seed_wake_task(&pool, "external-failure-after-claim").await;
        let dispatched = dispatch_external_wake(&pool, company_id, noop_wake(task_id))
            .await
            .expect("dispatch wake");
        let run_id = Uuid::parse_str(dispatched["run"]["id"].as_str().expect("run id"))
            .expect("valid run id");
        sqlx::query(
            r#"UPDATE agent_runs
               SET meta = jsonb_set(
                   jsonb_set(meta, '{external_adapter,wake_plan,mode}', '"bridged"'::jsonb),
                   '{external_adapter,wake_delivery_state}',
                   '"pending"'::jsonb
               )
               WHERE id=$1"#,
        )
        .bind(run_id)
        .execute(&pool)
        .await
        .expect("model bridged delivery pending");
        apply_runner_event(
            &pool,
            company_id,
            run_id,
            "claim",
            RunnerEventBody {
                runner_id: Some("accepted-before-reset".to_string()),
                ..RunnerEventBody::default()
            },
        )
        .await
        .expect("runner claims wake");

        settle_wake_failure(
            &pool,
            company_id,
            run_id,
            "response reset",
            WakeDeliveryFailureKind::Ambiguous,
        )
        .await
        .expect("wake failure receipt preserves claimed work");

        let state: (String, Option<String>, i64, i64) = sqlx::query_as(
            r#"SELECT ar.status,
                      ar.meta #>> '{external_adapter,wake_delivery_state}',
                      count(ree.id) FILTER (WHERE ree.event_type='external_adapter_runner_claimed'),
                      count(ree.id) FILTER (WHERE ree.event_type='external_adapter_wake_failed')
               FROM agent_runs ar
               LEFT JOIN run_execution_events ree ON ree.run_id=ar.id
               WHERE ar.id=$1
               GROUP BY ar.status, ar.meta"#,
        )
        .bind(run_id)
        .fetch_one(&pool)
        .await
        .expect("load claimed wake-failure state");
        assert_eq!(
            state,
            (
                "running".to_string(),
                Some("confirmed_by_runner".to_string()),
                1,
                1
            )
        );
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn ambiguous_delivery_failure_keeps_run_open_for_delayed_callback(pool: PgPool) {
        let (company_id, task_id) = seed_wake_task(&pool, "external-ambiguous-delayed-claim").await;
        let dispatched = dispatch_external_wake(&pool, company_id, noop_wake(task_id))
            .await
            .expect("dispatch wake");
        let run_id = Uuid::parse_str(dispatched["run"]["id"].as_str().expect("run id"))
            .expect("valid run id");
        sqlx::query(
            r#"UPDATE agent_runs
               SET meta = jsonb_set(
                   jsonb_set(meta, '{external_adapter,wake_plan,mode}', '"bridged"'::jsonb),
                   '{external_adapter,wake_delivery_state}',
                   '"pending"'::jsonb
               )
               WHERE id=$1"#,
        )
        .bind(run_id)
        .execute(&pool)
        .await
        .expect("model bridged delivery pending");

        settle_wake_failure(
            &pool,
            company_id,
            run_id,
            "response timeout",
            WakeDeliveryFailureKind::Ambiguous,
        )
        .await
        .expect("commit ambiguous delivery proof");
        apply_runner_event(
            &pool,
            company_id,
            run_id,
            "claim",
            RunnerEventBody {
                runner_id: Some("delayed-callback".to_string()),
                ..RunnerEventBody::default()
            },
        )
        .await
        .expect("delayed callback remains admissible");

        let state: (String, Option<String>, i64) = sqlx::query_as(
            r#"SELECT ar.status,
                      ar.meta #>> '{external_adapter,wake_delivery_state}',
                      count(ree.id) FILTER (WHERE ree.event_type='external_adapter_runner_claimed')
               FROM agent_runs ar
               LEFT JOIN run_execution_events ree ON ree.run_id=ar.id
               WHERE ar.id=$1
               GROUP BY ar.status, ar.meta"#,
        )
        .bind(run_id)
        .fetch_one(&pool)
        .await
        .expect("load ambiguous delivery state");
        assert_eq!(
            state,
            (
                "running".to_string(),
                Some("confirmed_by_runner".to_string()),
                1
            )
        );
        apply_runner_event(
            &pool,
            company_id,
            run_id,
            "complete",
            RunnerEventBody {
                runner_id: Some("delayed-callback".to_string()),
                status: Some("success".to_string()),
                ..RunnerEventBody::default()
            },
        )
        .await
        .expect("confirmed runner completes");
        let completed_state: String = sqlx::query_scalar("SELECT state FROM tasks WHERE id=$1")
            .bind(task_id)
            .fetch_one(&pool)
            .await
            .unwrap();
        assert_eq!(completed_state, "done");
        sqlx::query("UPDATE tasks SET state='open' WHERE id=$1")
            .bind(task_id)
            .execute(&pool)
            .await
            .expect("explicitly reopen completed task for successor run");
        let rerun = dispatch_external_wake(&pool, company_id, noop_wake(task_id))
            .await
            .expect("confirmed terminal run permits implicit successor");
        assert_ne!(rerun["run"]["id"], dispatched["run"]["id"]);
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn proven_wake_failure_allows_implicit_rerun(pool: PgPool) {
        let (company_id, task_id) = seed_wake_task(&pool, "external-proven-failure-rerun").await;
        let dispatched = dispatch_external_wake(&pool, company_id, noop_wake(task_id))
            .await
            .expect("dispatch wake");
        let run_id = Uuid::parse_str(dispatched["run"]["id"].as_str().expect("run id"))
            .expect("valid run id");
        sqlx::query(
            r#"UPDATE agent_runs
               SET meta = jsonb_set(
                   jsonb_set(meta, '{external_adapter,wake_plan,mode}', '"webhook"'::jsonb),
                   '{external_adapter,wake_delivery_state}',
                   '"pending"'::jsonb
               )
               WHERE id=$1"#,
        )
        .bind(run_id)
        .execute(&pool)
        .await
        .expect("model webhook delivery pending");
        settle_wake_failure(
            &pool,
            company_id,
            run_id,
            "connection refused",
            WakeDeliveryFailureKind::Definitive,
        )
        .await
        .expect("commit proven wake failure");

        let task: (String, Option<String>, Option<DateTime<Utc>>, i64) = sqlx::query_as(
            r#"SELECT task.state,task.checked_out_by,task.checked_out_until,
                      count(governance.id) FILTER (
                          WHERE governance.action='task_run_failed'
                            AND governance.payload->>'run_id'=$2::text
                            AND governance.payload->>'run_event_type'='external_adapter_wake_failed'
                            AND EXISTS (
                                SELECT 1 FROM run_execution_events receipt
                                WHERE receipt.id=(governance.payload->>'run_event_id')::uuid
                                  AND receipt.run_id=$2
                                  AND receipt.event_type='external_adapter_wake_failed'
                            )
                      )
               FROM tasks task
               LEFT JOIN governance_events governance
                 ON governance.company_id=task.company_id
                AND governance.subject_type='task'
                AND governance.subject_id=task.id::text
               WHERE task.id=$1
               GROUP BY task.state,task.checked_out_by,task.checked_out_until"#,
        )
        .bind(task_id)
        .bind(run_id)
        .fetch_one(&pool)
        .await
        .expect("load definitive failure settlement");
        assert_eq!(task, ("open".to_string(), None, None, 1));

        let rerun = dispatch_external_wake(&pool, company_id, noop_wake(task_id))
            .await
            .expect("proven failure permits implicit rerun");
        let rerun_id = Uuid::parse_str(rerun["run"]["id"].as_str().expect("rerun id"))
            .expect("valid rerun id");

        assert_ne!(rerun_id, run_id);
        assert_eq!(rerun["idempotent"], false);
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn successful_completion_records_delivery_without_verification(pool: PgPool) {
        let (company_id, task_id) = seed_wake_task(&pool, "external-complete-verified").await;
        let dispatched = dispatch_external_wake(&pool, company_id, noop_wake(task_id))
            .await
            .expect("dispatch wake");
        let run_id = Uuid::parse_str(dispatched["run"]["id"].as_str().expect("run id"))
            .expect("valid run id");

        apply_runner_event(
            &pool,
            company_id,
            run_id,
            "complete",
            runner_complete("success"),
        )
        .await
        .expect("successful completion commits");

        let verification: (bool, bool, bool, bool) = sqlx::query_as(
            r#"SELECT
                 (meta->>'runner_completed')::boolean,
                 (meta #>> '{external_adapter,runner_completed}')::boolean,
                 (meta->>'execution_verified')::boolean,
                 (meta #>> '{external_adapter,execution_verified}')::boolean
               FROM agent_runs WHERE id=$1"#,
        )
        .bind(run_id)
        .fetch_one(&pool)
        .await
        .expect("load verification metadata");
        assert_eq!(verification, (true, true, false, false));
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn runner_error_and_cancelled_reopen_task_with_exact_receipts(pool: PgPool) {
        for (index, terminal_status) in ["error", "cancelled"].into_iter().enumerate() {
            let slug = format!("external-runner-{terminal_status}-settlement");
            let (company_id, task_id) = seed_wake_task(&pool, &slug).await;
            let dispatched = dispatch_external_wake(&pool, company_id, noop_wake(task_id))
                .await
                .expect("dispatch external wake");
            let run_id = Uuid::parse_str(dispatched["run"]["id"].as_str().expect("run id"))
                .expect("valid run id");

            let completed = apply_runner_event(
                &pool,
                company_id,
                run_id,
                "complete",
                runner_complete(terminal_status),
            )
            .await
            .expect("settle failed runner completion");
            assert_eq!(completed.status, terminal_status);

            let task: (String, Option<String>, Option<DateTime<Utc>>, i64) = sqlx::query_as(
                r#"SELECT task.state,task.checked_out_by,task.checked_out_until,
                          count(governance.id) FILTER (
                              WHERE governance.action='task_run_failed'
                                AND governance.payload->>'run_id'=$2::text
                                AND governance.payload->>'run_status'=$3
                                AND governance.payload->>'run_event_type'='external_adapter_runner_completed'
                                AND EXISTS (
                                    SELECT 1 FROM run_execution_events receipt
                                    WHERE receipt.id=(governance.payload->>'run_event_id')::uuid
                                      AND receipt.run_id=$2
                                      AND receipt.event_type='external_adapter_runner_completed'
                                )
                          )
                   FROM tasks task
                   LEFT JOIN governance_events governance
                     ON governance.company_id=task.company_id
                    AND governance.subject_type='task'
                    AND governance.subject_id=task.id::text
                   WHERE task.id=$1
                   GROUP BY task.state,task.checked_out_by,task.checked_out_until"#,
            )
            .bind(task_id)
            .bind(run_id)
            .bind(terminal_status)
            .fetch_one(&pool)
            .await
            .unwrap_or_else(|error| panic!("load runner failure settlement {index}: {error}"));
            assert_eq!(task, ("open".to_string(), None, None, 1));
        }
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn linked_success_stages_exact_close_pending_instead_of_terminal_task(pool: PgPool) {
        let (company_id, task_id) = seed_wake_task(&pool, "external-linked-close-pending").await;
        let bead_id = "hsm-external-linked-close-pending";
        link_wake_task(&pool, company_id, task_id, bead_id).await;
        settle_wake_claim(&pool, company_id, task_id, bead_id).await;
        let dispatched = dispatch_external_wake(&pool, company_id, noop_wake(task_id))
            .await
            .expect("dispatch linked external wake");
        let run_id = Uuid::parse_str(dispatched["run"]["id"].as_str().expect("run id"))
            .expect("valid run id");

        apply_runner_event(
            &pool,
            company_id,
            run_id,
            "complete",
            runner_complete("success"),
        )
        .await
        .expect("linked completion stages external close");

        let task: (String, Option<Uuid>, i64) = sqlx::query_as(
            "SELECT state,terminal_run_id,terminal_generation FROM tasks WHERE id=$1",
        )
        .bind(task_id)
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(task.0, "close_pending");
        assert_eq!(task.1, Some(run_id));
        assert_eq!(task.2, 1);
        let run: (String, Option<DateTime<Utc>>) =
            sqlx::query_as("SELECT status,finished_at FROM agent_runs WHERE id=$1")
                .bind(run_id)
                .fetch_one(&pool)
                .await
                .unwrap();
        assert_eq!(run, ("settlement_pending".into(), None));
        let pending_event: (String, String, SqlxJson<Value>) = sqlx::query_as(
            r#"SELECT event_type,phase,payload
               FROM run_execution_events
               WHERE run_id=$1
               ORDER BY event_seq DESC LIMIT 1"#,
        )
        .bind(run_id)
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(
            (pending_event.0.as_str(), pending_event.1.as_str()),
            (
                "external_adapter_execution_settlement_pending",
                "settlement_pending"
            )
        );
        assert_eq!(pending_event.2 .0["status"], "settlement_pending");
        assert_eq!(pending_event.2 .0["result_withheld_until_settlement"], true);
        assert!(pending_event.2 .0.get("summary").is_none());
        assert!(pending_event.2 .0.get("message").is_none());
        assert!(pending_event.2 .0.get("payload").is_none());
        let completion_count: i64 = sqlx::query_scalar(
            r#"SELECT count(*) FROM bead_task_correlations
               WHERE company_id=$1 AND task_id=$2 AND bead_id=$3
                 AND run_id=$4 AND phase='completed' AND outcome='success'"#,
        )
        .bind(company_id)
        .bind(task_id)
        .bind(bead_id)
        .bind(run_id)
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(completion_count, 1);
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn reconciliation_receipt_failure_rolls_back_timeout_state(pool: PgPool) {
        let (company_id, task_id) =
            seed_wake_task(&pool, "external-reconcile-receipt-rollback").await;
        let run_id = seed_overdue_bridged_run(&pool, company_id, task_id).await;
        reject_external_event(&pool, "external_adapter_claim_timeout").await;

        let result = settle_reconcile_candidate(&pool, company_id, run_id).await;

        assert!(
            result.is_err(),
            "timeout mutation must propagate receipt failure"
        );
        let api_error = reconcile_bridged_runs(&pool, company_id)
            .await
            .expect_err("reconciliation receipt failure must reach the API boundary");
        assert_eq!(
            api_error.to_string(),
            "external adapter reconciliation failed",
            "database details must not cross the API boundary"
        );
        assert_eq!(api_error.status_code(), StatusCode::INTERNAL_SERVER_ERROR);
        let state: (String, Option<DateTime<Utc>>, i64, i64) = sqlx::query_as(
            r#"SELECT ar.status, ar.finished_at, ar.next_event_seq, count(ree.id)
               FROM agent_runs ar
               LEFT JOIN run_execution_events ree ON ree.run_id=ar.id
               WHERE ar.id=$1
               GROUP BY ar.status, ar.finished_at, ar.next_event_seq"#,
        )
        .bind(run_id)
        .fetch_one(&pool)
        .await
        .expect("load reconciled run state");
        assert_eq!(state, ("running".to_string(), None, 0, 0));
        let task: (String, Option<String>, bool) = sqlx::query_as(
            "SELECT state,checked_out_by,checked_out_until IS NOT NULL FROM tasks WHERE id=$1",
        )
        .bind(task_id)
        .fetch_one(&pool)
        .await
        .expect("load rolled-back reconciled task");
        assert_eq!(
            task,
            (
                "in_progress".to_string(),
                Some("external-worker".to_string()),
                true
            )
        );
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn reconciliation_resolves_unknown_delivery_for_implicit_rerun(pool: PgPool) {
        let (company_id, task_id) = seed_wake_task(&pool, "external-reconcile-unknown-rerun").await;
        let run_id = seed_overdue_bridged_run(&pool, company_id, task_id).await;

        let settled = settle_reconcile_candidate(&pool, company_id, run_id)
            .await
            .expect("reconciliation succeeds")
            .expect("overdue run settles");
        assert_eq!(settled.0.status, "error");
        assert_eq!(
            settled
                .0
                .meta
                .0
                .pointer("/external_adapter/wake_delivery_state"),
            Some(&json!("timed_out"))
        );

        let rerun = dispatch_external_wake(&pool, company_id, noop_wake(task_id))
            .await
            .expect("timed-out proof permits implicit successor");
        assert_ne!(rerun["run"]["id"], json!(run_id));
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn scheduled_reconciliation_scans_tenants_without_operator_post(pool: PgPool) {
        let (company_id, task_id) =
            seed_wake_task(&pool, "external-scheduled-reconciliation").await;
        let run_id = seed_overdue_bridged_run(&pool, company_id, task_id).await;

        assert_eq!(reconcile_all_bridged_runs(&pool).await.unwrap(), 1);
        let status: String = sqlx::query_scalar("SELECT status FROM agent_runs WHERE id=$1")
            .bind(run_id)
            .fetch_one(&pool)
            .await
            .unwrap();
        assert_eq!(status, "error");
        let timeout_events: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM run_execution_events WHERE run_id=$1 AND event_type='external_adapter_claim_timeout'",
        )
        .bind(run_id)
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(timeout_events, 1);
        let task: (String, Option<String>, Option<DateTime<Utc>>, i64) = sqlx::query_as(
            r#"SELECT task.state,task.checked_out_by,task.checked_out_until,
                      count(governance.id) FILTER (
                          WHERE governance.action='task_run_failed'
                            AND governance.payload->>'run_id'=$2::text
                            AND governance.payload->>'run_event_type'='external_adapter_claim_timeout'
                            AND EXISTS (
                                SELECT 1 FROM run_execution_events receipt
                                WHERE receipt.id=(governance.payload->>'run_event_id')::uuid
                                  AND receipt.run_id=$2
                                  AND receipt.event_type='external_adapter_claim_timeout'
                            )
                      )
               FROM tasks task
               LEFT JOIN governance_events governance
                 ON governance.company_id=task.company_id
                AND governance.subject_type='task'
                AND governance.subject_id=task.id::text
               WHERE task.id=$1
               GROUP BY task.state,task.checked_out_by,task.checked_out_until"#,
        )
        .bind(task_id)
        .bind(run_id)
        .fetch_one(&pool)
        .await
        .expect("load reconciled task settlement");
        assert_eq!(task, ("open".to_string(), None, None, 1));
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn reconciliation_rechecks_receipts_after_waiting_for_run_lock(pool: PgPool) {
        let (company_id, task_id) =
            seed_wake_task(&pool, "external-reconcile-post-lock-recheck").await;
        let run_id = seed_overdue_bridged_run(&pool, company_id, task_id).await;
        let mut claim_tx = pool.begin().await.expect("begin claim transaction");
        let run = fetch_external_run_tx(&mut claim_tx, company_id, run_id)
            .await
            .expect("lock run for claim")
            .expect("run exists");
        let claim_body = external_event_body(
            "external_adapter_runner_claimed",
            "claim",
            json!({"runner_id": "runner-before-timeout"}),
        );
        append_external_event_tx(&mut claim_tx, &run, &claim_body)
            .await
            .expect("stage claim receipt");

        let settle_pool = pool.clone();
        let settle = tokio::spawn(async move {
            settle_reconcile_candidate(&settle_pool, company_id, run_id).await
        });
        let wait_deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(2);
        loop {
            let waiter_count: i64 = sqlx::query_scalar(
                r#"SELECT count(*)
                   FROM pg_stat_activity
                   WHERE datname = current_database()
                     AND wait_event_type = 'Lock'
                     AND query LIKE '%FOR UPDATE%'"#,
            )
            .fetch_one(&pool)
            .await
            .expect("inspect lock waiters");
            if waiter_count > 0 {
                break;
            }
            assert!(
                tokio::time::Instant::now() < wait_deadline,
                "reconciliation must reach the run lock before claim commit"
            );
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
        claim_tx
            .commit()
            .await
            .expect("commit claim before reconciliation continues");

        let settled = settle
            .await
            .expect("reconciliation task must not panic")
            .expect("reconciliation query succeeds");
        assert!(
            settled.is_none(),
            "fresh claim must cancel stale timeout decision"
        );
        let state: (String, i64, i64) = sqlx::query_as(
            r#"SELECT ar.status,
                      count(ree.id) FILTER (WHERE ree.event_type='external_adapter_runner_claimed'),
                      count(ree.id) FILTER (WHERE ree.event_type LIKE 'external_adapter_%_timeout')
               FROM agent_runs ar
               LEFT JOIN run_execution_events ree ON ree.run_id=ar.id
               WHERE ar.id=$1
               GROUP BY ar.status"#,
        )
        .bind(run_id)
        .fetch_one(&pool)
        .await
        .expect("load post-recheck state");
        assert_eq!(state, ("running".to_string(), 1, 0));
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn fresh_progress_without_claim_prevents_claim_timeout(pool: PgPool) {
        let (company_id, task_id) = seed_wake_task(&pool, "external-reconcile-progress-only").await;
        let run_id = seed_overdue_bridged_run(&pool, company_id, task_id).await;
        let mut progress_tx = pool
            .begin()
            .await
            .expect("begin progress receipt transaction");
        let run = fetch_external_run_tx(&mut progress_tx, company_id, run_id)
            .await
            .expect("lock run for progress")
            .expect("run exists");
        let progress_body = external_event_body(
            "external_adapter_runner_progress",
            "progress",
            json!({"message": "runner is already active"}),
        );
        append_external_event_tx(&mut progress_tx, &run, &progress_body)
            .await
            .expect("stage progress receipt");
        progress_tx.commit().await.expect("commit progress receipt");

        let settled = settle_reconcile_candidate(&pool, company_id, run_id)
            .await
            .expect("reconciliation query succeeds");
        assert!(
            settled.is_none(),
            "fresh progress proves runner activity even without a separate claim receipt"
        );
        let state: (String, i64, i64) = sqlx::query_as(
            r#"SELECT ar.status,
                      count(ree.id) FILTER (WHERE ree.event_type='external_adapter_runner_progress'),
                      count(ree.id) FILTER (WHERE ree.event_type LIKE 'external_adapter_%_timeout')
               FROM agent_runs ar
               LEFT JOIN run_execution_events ree ON ree.run_id=ar.id
               WHERE ar.id=$1
               GROUP BY ar.status"#,
        )
        .bind(run_id)
        .fetch_one(&pool)
        .await
        .expect("load progress-only reconciliation state");
        assert_eq!(state, ("running".to_string(), 1, 0));
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn runner_terminalization_is_single_shot(pool: PgPool) {
        let (company_id, task_id) = seed_wake_task(&pool, "external-terminal-single-shot").await;
        let dispatched = dispatch_external_wake(&pool, company_id, noop_wake(task_id))
            .await
            .expect("dispatch wake");
        let run_id = Uuid::parse_str(dispatched["run"]["id"].as_str().expect("run id"))
            .expect("valid run id");

        let first = apply_runner_event(
            &pool,
            company_id,
            run_id,
            "complete",
            runner_complete("success"),
        )
        .await
        .expect("first completion commits");
        let first_state: (String, Option<DateTime<Utc>>, String, SqlxJson<Value>, i64) =
            sqlx::query_as(
                "SELECT status, finished_at, summary, meta, next_event_seq FROM agent_runs WHERE id=$1",
            )
            .bind(run_id)
            .fetch_one(&pool)
            .await
            .expect("snapshot first terminal state");
        assert_eq!(first.status, "success");
        let replay = apply_runner_event(
            &pool,
            company_id,
            run_id,
            "complete",
            runner_complete("error"),
        )
        .await;

        assert!(
            replay.is_err(),
            "terminal run must reject completion replay"
        );
        let stored: (String, Option<DateTime<Utc>>, String, SqlxJson<Value>, i64) = sqlx::query_as(
            "SELECT status, finished_at, summary, meta, next_event_seq FROM agent_runs WHERE id=$1",
        )
        .bind(run_id)
        .fetch_one(&pool)
        .await
        .expect("load terminal run after replay");
        assert_eq!(
            stored, first_state,
            "terminal replay must not mutate any run state"
        );
        let receipt_count: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM run_execution_events WHERE run_id=$1 AND event_type='external_adapter_runner_completed'",
        )
        .bind(run_id)
        .fetch_one(&pool)
        .await
        .expect("count completion receipts");
        assert_eq!(receipt_count, 1);
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn progress_after_terminal_does_not_resurrect_run(pool: PgPool) {
        let (company_id, task_id) = seed_wake_task(&pool, "external-progress-after-terminal").await;
        let dispatched = dispatch_external_wake(&pool, company_id, noop_wake(task_id))
            .await
            .expect("dispatch wake");
        let run_id = Uuid::parse_str(dispatched["run"]["id"].as_str().expect("run id"))
            .expect("valid run id");
        apply_runner_event(
            &pool,
            company_id,
            run_id,
            "complete",
            runner_complete("success"),
        )
        .await
        .expect("complete run");

        let progress = apply_runner_event(
            &pool,
            company_id,
            run_id,
            "progress",
            runner_progress("too late"),
        )
        .await;

        assert!(progress.is_err(), "late progress must be fenced");
        let stored: (String, i64) = sqlx::query_as(
            r#"SELECT ar.status,
                      count(ree.id) FILTER (WHERE ree.event_type='external_adapter_runner_progress')
               FROM agent_runs ar
               LEFT JOIN run_execution_events ree ON ree.run_id=ar.id
               WHERE ar.id=$1
               GROUP BY ar.status"#,
        )
        .bind(run_id)
        .fetch_one(&pool)
        .await
        .expect("load run after late progress");
        assert_eq!(stored, ("success".to_string(), 0));
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn settlement_pending_rejects_external_event_without_event_or_sequence_side_effect(
        pool: PgPool,
    ) {
        let (company_id, task_id) = seed_wake_task(&pool, "external-settlement-pending").await;
        let run_id = seed_overdue_bridged_run(&pool, company_id, task_id).await;
        sqlx::query("UPDATE agent_runs SET status='settlement_pending' WHERE id=$1")
            .bind(run_id)
            .execute(&pool)
            .await
            .expect("mark external run settlement pending");

        let run = ExternalRunRow {
            id: run_id,
            company_id,
            task_id: Some(task_id),
            company_agent_id: None,
            external_run_id: Some("external-settlement-pending".into()),
            status: "settlement_pending".into(),
            meta: SqlxJson(json!({})),
        };
        let body = external_event_body(
            "external_adapter_settlement_probe",
            "settlement",
            json!({"probe": true}),
        );
        let mut tx = pool
            .begin()
            .await
            .expect("begin external append transaction");
        let result = append_external_event_tx(&mut tx, &run, &body).await;
        assert!(matches!(
            result,
            Err(sqlx::Error::Protocol(ref code))
                if code == "run_events_settlement_pending"
        ));
        tx.commit()
            .await
            .expect("commit rejected external append transaction");

        let state: (i64, i64) = sqlx::query_as(
            r#"SELECT (SELECT count(*) FROM run_execution_events WHERE run_id=$1),
                      (SELECT next_event_seq FROM agent_runs WHERE id=$1)"#,
        )
        .bind(run_id)
        .fetch_one(&pool)
        .await
        .expect("inspect guarded external append side effects");
        assert_eq!(state, (0, 0));
    }
}
