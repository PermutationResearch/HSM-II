//! Company OS-native external adapter lane.
//!
//! This is not a Paperclip drop-in package contract. It is the local Company OS
//! contract for cost-safe external runners that can reuse `company_agents`
//! adapter rows, run events, skills, connector sessions, and the spend gateway.

use axum::{
    extract::{Path, State},
    http::StatusCode,
    routing::{get, post},
    Json, Router,
};
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sqlx::types::Json as SqlxJson;
use sqlx::PgPool;
use uuid::Uuid;

use crate::console::ConsoleState;

use super::no_db;
use super::run_execution_events::{self, AppendRunEventBody};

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
    task_id: Option<Uuid>,
    company_agent_id: Option<Uuid>,
    external_run_id: Option<String>,
    status: String,
    started_at: DateTime<Utc>,
    last_runner_event_at: Option<DateTime<Utc>>,
    claimed: bool,
    meta: SqlxJson<Value>,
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
    json!({
        "execution_mode": "external_adapter",
        "execution_verified": false,
        "adapter_type": "external",
        "external_adapter": {
            "schema": "hsm.company_os.external_adapter.run.v1",
            "adapter_config": adapter_config,
            "wake_plan": wake_plan,
            "diagnostics": diagnostics,
            "actor": clean_opt_string(&body.actor),
            "prompt": clean_opt_string(&body.prompt),
            "context": body.context.clone().unwrap_or_else(|| json!({})),
            "instructions_bundle": body.instructions_bundle.clone().unwrap_or(Value::Null),
            "skills": body.skills.clone().unwrap_or(Value::Null),
            "server_runs_model": false,
            "emits_usage_or_cost": false,
            "cost_usd": Value::Null,
        }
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
    if let Some(obj) = meta.as_object_mut() {
        obj.insert("external_adapter".to_string(), external);
        obj.insert("execution_mode".to_string(), json!("external_adapter"));
        obj.insert("adapter_type".to_string(), json!("external"));
    }
    meta
}

fn external_run_from_reconcile(row: &ReconcileRunRow) -> ExternalRunRow {
    ExternalRunRow {
        id: row.id,
        company_id: row.company_id,
        task_id: row.task_id,
        company_agent_id: row.company_agent_id,
        external_run_id: row.external_run_id.clone(),
        status: row.status.clone(),
        meta: row.meta.clone(),
    }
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

    let lifetime_ms = elapsed_ms(now, row.started_at);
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

async fn append_external_event(
    pool: &PgPool,
    run: &ExternalRunRow,
    event_type: &str,
    phase: &str,
    payload: Value,
) {
    let _ = run_execution_events::append(
        pool,
        run.id,
        run.company_id,
        run.task_id,
        &AppendRunEventBody {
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
        },
    )
    .await;
}

async fn fetch_external_run(
    pool: &PgPool,
    company_id: Uuid,
    run_id: Uuid,
) -> Result<Option<ExternalRunRow>, sqlx::Error> {
    sqlx::query_as::<_, ExternalRunRow>(
        r#"SELECT id, company_id, task_id, company_agent_id, external_run_id, status, meta
           FROM agent_runs
           WHERE id = $1 AND company_id = $2"#,
    )
    .bind(run_id)
    .bind(company_id)
    .fetch_optional(pool)
    .await
}

async fn ensure_wake_refs(
    pool: &PgPool,
    company_id: Uuid,
    body: &ExternalWakeBody,
) -> Result<(), String> {
    if let Some(task_id) = body.task_id {
        let ok: bool = sqlx::query_scalar(
            "SELECT EXISTS(SELECT 1 FROM tasks WHERE id = $1 AND company_id = $2)",
        )
        .bind(task_id)
        .bind(company_id)
        .fetch_one(pool)
        .await
        .map_err(|e| e.to_string())?;
        if !ok {
            return Err("task_id not in company".to_string());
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
        .map_err(|e| e.to_string())?;
        if !ok {
            return Err("company_agent_id not in company".to_string());
        }
    }
    Ok(())
}

async fn maybe_send_wake(
    cfg: &ExternalAdapterConfig,
    wake_plan: &ExternalAdapterWakePlan,
    run: &ExternalRunRow,
    body: &ExternalWakeBody,
) -> Result<Option<Value>, String> {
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
    let client = reqwest::Client::builder()
        .timeout(std::time::Duration::from_millis(timeout))
        .redirect(reqwest::redirect::Policy::none())
        .build()
        .map_err(|e| e.to_string())?;
    let method = reqwest::Method::from_bytes(wake_plan.method.as_bytes())
        .map_err(|e| format!("invalid wake method: {e}"))?;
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
        "skills": body.skills.clone().unwrap_or(Value::Null),
        "wake_plan": wake_plan,
    });
    let payload = merge_payload_template(&cfg.payload_template, runtime_payload);
    let mut req = client.request(method.clone(), url);
    if let Some(headers) = cfg.headers.as_object() {
        for (key, value) in headers {
            if let Some(v) = value.as_str() {
                req = req.header(key.as_str(), v);
            }
        }
    }
    if method != reqwest::Method::GET && method != reqwest::Method::HEAD {
        req = req.json(&payload);
    }
    let response = req.send().await.map_err(|e| e.to_string())?;
    let status = response.status();
    let text = response.text().await.unwrap_or_default();
    if !status.is_success() {
        return Err(format!(
            "wake endpoint HTTP {}: {}",
            status.as_u16(),
            text.chars().take(500).collect::<String>()
        ));
    }
    Ok(Some(json!({
        "url": url,
        "method": wake_plan.method,
        "status": status.as_u16(),
        "response_preview": text.chars().take(1000).collect::<String>(),
    })))
}

pub async fn dispatch_external_wake(
    pool: &PgPool,
    company_id: Uuid,
    body: ExternalWakeBody,
) -> Result<Value, String> {
    ensure_wake_refs(pool, company_id, &body).await?;
    let adapter_config = body_adapter_config(&body);
    let diagnostics = diagnose_config(&adapter_config);
    if diagnostics.status == "fail" {
        return Err(format!(
            "external adapter config failed diagnostics: {:?}",
            diagnostics.checks
        ));
    }
    let cfg = parse_config(&adapter_config);
    let wake_plan = build_wake_plan(&adapter_config);
    let ext_run_id = clean_opt_string(&body.external_run_id).unwrap_or_else(|| {
        format!(
            "external-wake:{}",
            body.task_id
                .map(|id| id.to_string())
                .unwrap_or_else(|| Uuid::new_v4().to_string())
        )
    });

    if let Some(existing) = sqlx::query_as::<_, ExternalRunRow>(
        r#"SELECT id, company_id, task_id, company_agent_id, external_run_id, status, meta
           FROM agent_runs
           WHERE company_id = $1 AND external_system = 'external_adapter' AND external_run_id = $2"#,
    )
    .bind(company_id)
    .bind(&ext_run_id)
    .fetch_optional(pool)
    .await
    .map_err(|e| e.to_string())?
    {
        return Ok(json!({
            "run": existing_to_json(&existing),
            "wakePlan": wake_plan,
            "diagnostics": diagnostics,
            "idempotent": true,
        }));
    }

    let meta = external_adapter_meta(&adapter_config, &wake_plan, &diagnostics, &body);
    let run = sqlx::query_as::<_, ExternalRunRow>(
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
    .fetch_one(pool)
    .await
    .map_err(|e| e.to_string())?;

    append_external_event(
        pool,
        &run,
        "external_adapter_wake_created",
        "wake",
        json!({
            "wake_plan": wake_plan,
            "diagnostics": diagnostics,
            "server_runs_model": false,
            "emits_usage_or_cost": false,
        }),
    )
    .await;

    match maybe_send_wake(&cfg, &wake_plan, &run, &body).await {
        Ok(delivery) => {
            if let Some(delivery_payload) = delivery.as_ref() {
                append_external_event(
                    pool,
                    &run,
                    "external_adapter_wake_sent",
                    "wake",
                    delivery_payload.clone(),
                )
                .await;
            }
            Ok(json!({
                "run": existing_to_json(&run),
                "wakePlan": wake_plan,
                "diagnostics": diagnostics,
                "delivery": delivery,
                "idempotent": false,
            }))
        }
        Err(error) => {
            append_external_event(
                pool,
                &run,
                "external_adapter_wake_failed",
                "wake",
                json!({ "error": error }),
            )
            .await;
            let meta = mark_external_meta(run.meta.0.clone(), json!({ "wake_error": error }));
            let _ = sqlx::query(
                "UPDATE agent_runs SET status = 'error', summary = $2, finished_at = now(), meta = $3 WHERE id = $1",
            )
            .bind(run.id)
            .bind("External adapter wake failed.")
            .bind(SqlxJson(meta))
            .execute(pool)
            .await;
            Err("external adapter wake failed".to_string())
        }
    }
}

fn existing_to_json(run: &ExternalRunRow) -> Value {
    json!({
        "id": run.id,
        "company_id": run.company_id,
        "task_id": run.task_id,
        "company_agent_id": run.company_agent_id,
        "external_run_id": run.external_run_id,
        "external_system": "external_adapter",
        "status": run.status,
        "meta": run.meta.0,
    })
}

pub async fn reconcile_bridged_runs(pool: &PgPool, company_id: Uuid) -> Result<Value, String> {
    let now = Utc::now();
    let rows = sqlx::query_as::<_, ReconcileRunRow>(
        r#"SELECT ar.id, ar.company_id, ar.task_id, ar.company_agent_id, ar.external_run_id,
                  ar.status, ar.started_at, ar.meta,
                  (
                    SELECT MAX(ree.ts)
                    FROM run_execution_events ree
                    WHERE ree.run_id = ar.id
                      AND ree.event_type IN (
                        'external_adapter_runner_claimed',
                        'external_adapter_runner_progress'
                      )
                  ) AS last_runner_event_at,
                  EXISTS (
                    SELECT 1
                    FROM run_execution_events ree
                    WHERE ree.run_id = ar.id
                      AND ree.event_type = 'external_adapter_runner_claimed'
                  ) AS claimed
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
    .map_err(|e| e.to_string())?;

    let mut reconciled = Vec::new();
    for row in rows {
        let Some(decision) = classify_bridged_timeout(&row, now) else {
            continue;
        };
        let run = external_run_from_reconcile(&row);
        let payload = json!({
            "reason": decision.reason,
            "elapsed_ms": decision.elapsed_ms,
            "limit_ms": decision.limit_ms,
            "started_at": row.started_at,
            "last_runner_event_at": row.last_runner_event_at,
            "claimed": row.claimed,
        });
        append_external_event(
            pool,
            &run,
            decision.event_type,
            decision.phase,
            payload.clone(),
        )
        .await;
        let meta = mark_external_meta(
            row.meta.0.clone(),
            json!({
                "last_event": decision.event_type,
                "last_event_payload": payload,
                "reconcile_reason": decision.reason,
                "terminal_status": "error",
                "execution_verified": false,
            }),
        );
        let updated = sqlx::query_as::<_, ExternalRunRow>(
            r#"UPDATE agent_runs
               SET status = 'error', summary = $2, finished_at = now(), meta = $3
               WHERE id = $1 AND status = 'running'
               RETURNING id, company_id, task_id, company_agent_id, external_run_id, status, meta"#,
        )
        .bind(row.id)
        .bind(decision.summary)
        .bind(SqlxJson(meta))
        .fetch_optional(pool)
        .await
        .map_err(|e| e.to_string())?;

        if let Some(updated) = updated {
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

async fn post_wake(
    State(st): State<ConsoleState>,
    Path(company_id): Path<Uuid>,
    Json(body): Json<ExternalWakeBody>,
) -> Result<(StatusCode, Json<Value>), (StatusCode, Json<Value>)> {
    let Some(ref pool) = st.company_db else {
        return Err(no_db());
    };
    let response = dispatch_external_wake(pool, company_id, body)
        .await
        .map_err(|e| (StatusCode::BAD_REQUEST, Json(json!({ "error": e }))))?;
    let status = if response.get("idempotent").and_then(|v| v.as_bool()) == Some(true) {
        StatusCode::OK
    } else {
        StatusCode::CREATED
    };
    Ok((status, Json(response)))
}

async fn post_reconcile(
    State(st): State<ConsoleState>,
    Path(company_id): Path<Uuid>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let Some(ref pool) = st.company_db else {
        return Err(no_db());
    };
    let response = reconcile_bridged_runs(pool, company_id)
        .await
        .map_err(|e| {
            (
                StatusCode::INTERNAL_SERVER_ERROR,
                Json(json!({ "error": e })),
            )
        })?;
    Ok(Json(response))
}

async fn post_claim(
    State(st): State<ConsoleState>,
    Path((company_id, run_id)): Path<(Uuid, Uuid)>,
    Json(body): Json<RunnerEventBody>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    runner_event(st, company_id, run_id, "claim", body).await
}

async fn post_progress(
    State(st): State<ConsoleState>,
    Path((company_id, run_id)): Path<(Uuid, Uuid)>,
    Json(body): Json<RunnerEventBody>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    runner_event(st, company_id, run_id, "progress", body).await
}

async fn post_complete(
    State(st): State<ConsoleState>,
    Path((company_id, run_id)): Path<(Uuid, Uuid)>,
    Json(body): Json<RunnerEventBody>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    runner_event(st, company_id, run_id, "complete", body).await
}

async fn runner_event(
    st: ConsoleState,
    company_id: Uuid,
    run_id: Uuid,
    kind: &str,
    body: RunnerEventBody,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let Some(ref pool) = st.company_db else {
        return Err(no_db());
    };
    let Some(run) = fetch_external_run(pool, company_id, run_id)
        .await
        .map_err(|e| {
            (
                StatusCode::INTERNAL_SERVER_ERROR,
                Json(json!({ "error": e.to_string() })),
            )
        })?
    else {
        return Err((
            StatusCode::NOT_FOUND,
            Json(json!({ "error": "run not found" })),
        ));
    };
    if run.meta.0.get("execution_mode").and_then(|v| v.as_str()) != Some("external_adapter") {
        return Err((
            StatusCode::CONFLICT,
            Json(json!({ "error": "run is not an external adapter run" })),
        ));
    }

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
    let (event_type, phase) = match kind {
        "claim" => ("external_adapter_runner_claimed", "claim"),
        "progress" => ("external_adapter_runner_progress", "progress"),
        "complete" => ("external_adapter_runner_completed", "complete"),
        _ => ("external_adapter_runner_event", "event"),
    };
    append_external_event(pool, &run, event_type, phase, payload.clone()).await;

    let mut status = run.status.clone();
    let mut summary = clean_opt_string(&body.summary).or_else(|| clean_opt_string(&body.message));
    let mut finished = false;
    let mut meta_patch = json!({
        "last_runner_id": runner_id,
        "last_event": kind,
        "last_event_payload": payload,
    });
    if kind == "claim" {
        summary.get_or_insert_with(|| "External runner claimed wake.".to_string());
    } else if kind == "progress" {
        summary.get_or_insert_with(|| "External runner reported progress.".to_string());
    } else if kind == "complete" {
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
        finished = true;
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
            obj.insert("execution_verified".to_string(), json!(status == "success"));
        }
    }
    let meta = mark_external_meta(run.meta.0.clone(), meta_patch);
    let updated = if finished {
        sqlx::query_as::<_, ExternalRunRow>(
            r#"UPDATE agent_runs
               SET status = $2, summary = COALESCE($3, summary), finished_at = now(), meta = $4
               WHERE id = $1
               RETURNING id, company_id, task_id, company_agent_id, external_run_id, status, meta"#,
        )
        .bind(run.id)
        .bind(&status)
        .bind(summary)
        .bind(SqlxJson(meta))
        .fetch_one(pool)
        .await
    } else {
        sqlx::query_as::<_, ExternalRunRow>(
            r#"UPDATE agent_runs
               SET status = 'running', summary = COALESCE($2, summary), meta = $3
               WHERE id = $1
               RETURNING id, company_id, task_id, company_agent_id, external_run_id, status, meta"#,
        )
        .bind(run.id)
        .bind(summary)
        .bind(SqlxJson(meta))
        .fetch_one(pool)
        .await
    }
    .map_err(|e| {
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "error": e.to_string() })),
        )
    })?;

    Ok(Json(
        json!({ "run": existing_to_json(&updated), "event": event_type }),
    ))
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

    fn bridged_reconcile_row(
        now: DateTime<Utc>,
        started_age_ms: i64,
        last_runner_age_ms: Option<i64>,
        claimed: bool,
    ) -> ReconcileRunRow {
        ReconcileRunRow {
            id: Uuid::nil(),
            company_id: Uuid::nil(),
            task_id: None,
            company_agent_id: None,
            external_run_id: Some("external-test".to_string()),
            status: "running".to_string(),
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
}
