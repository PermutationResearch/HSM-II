//! Company OS-native external adapter lane.
//!
//! This is not a Paperclip drop-in package contract. It is the local Company OS
//! contract for cost-safe external runners that can reuse `company_agents`
//! adapter rows, run events, skills, connector sessions, and the spend gateway.

use axum::{
    routing::{get, post},
    Json, Router,
};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use crate::console::ConsoleState;

pub const DEFAULT_CLAIM_GRACE_MS: u64 = 12_000;
pub const DEFAULT_BRIDGED_IDLE_TIMEOUT_MS: u64 = 600_000;
pub const DEFAULT_BRIDGED_MAX_MS: u64 = 3_600_000;
pub const DEFAULT_POLL_INTERVAL_MS: u64 = 1_500;

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum ExternalAdapterMode {
    Noop,
    Webhook,
    Bridged,
}

impl Default for ExternalAdapterMode {
    fn default() -> Self {
        Self::Noop
    }
}

#[derive(Clone, Debug, Default, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ExternalAdapterConfig {
    #[serde(default)]
    pub mode: ExternalAdapterMode,
    #[serde(default)]
    pub url: Option<String>,
    #[serde(default = "default_method")]
    pub method: String,
    #[serde(default)]
    pub headers: Value,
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

pub fn parse_config(raw: &Value) -> ExternalAdapterConfig {
    serde_json::from_value(raw.clone()).unwrap_or_default()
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

pub fn build_wake_plan(raw: &Value) -> ExternalAdapterWakePlan {
    let cfg = parse_config(raw);
    ExternalAdapterWakePlan {
        mode: cfg.mode.clone(),
        server_runs_model: false,
        emits_usage_or_cost: false,
        cost_usd: None,
        delivery_url: match cfg.mode {
            ExternalAdapterMode::Noop => None,
            ExternalAdapterMode::Webhook | ExternalAdapterMode::Bridged => non_empty(cfg.url),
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

fn has_auth_header(headers: &Value) -> bool {
    let Some(obj) = headers.as_object() else {
        return false;
    };
    obj.keys().any(|key| {
        let k = key.to_ascii_lowercase();
        k == "authorization"
            || k.contains("secret")
            || k.contains("token")
            || k.contains("signature")
            || k.starts_with("x-")
    })
}

pub fn diagnose_config(raw: &Value) -> ExternalAdapterDiagnostics {
    let cfg = parse_config(raw);
    let mut checks = Vec::new();
    checks.push(check(
        "external_cost_safe",
        "info",
        "External adapter wakes never run a Company OS server-side model and never emit usage/costUsd.",
        None,
    ));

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

    if has_auth_header(&cfg.headers) {
        checks.push(check(
            "external_webhook_authenticated",
            "info",
            "Webhook includes an auth-like header.",
            None,
        ));
    } else {
        checks.push(check(
            "external_webhook_unauthenticated",
            "warn",
            "Webhook URL is set without an auth header.",
            Some("Add Authorization or X-Webhook-Secret so only your runner can claim wakes."),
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
                    {"key": "headers", "type": "json", "visibleWhen": {"mode": ["webhook", "bridged"]}},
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
        "defaultWakePlan": build_wake_plan(&json!({"mode": "noop"})),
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
        "wakePlan": build_wake_plan(adapter_config),
    }))
}

pub fn router() -> Router<ConsoleState> {
    Router::new()
        .route("/api/company/external-adapter/contract", get(get_contract))
        .route(
            "/api/company/external-adapter/diagnose",
            post(post_diagnose),
        )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn noop_plan_is_cost_safe_and_has_no_usage() {
        let plan = build_wake_plan(&json!({"mode": "noop"}));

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
        }));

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
    }
}
