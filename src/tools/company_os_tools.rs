//! Company OS HTTP helpers for agent runtimes (human inbox / escalation, memory pool).

use futures_util::StreamExt;
use reqwest::Client;
use serde_json::{json, Value};
use std::collections::HashMap;
use std::path::PathBuf;
use std::process::Stdio;
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;

use super::{Tool, ToolOutput};
use crate::company_os::dynamic_workflow::{dynamic_workflow_pattern, dynamic_workflow_steps};
use crate::company_os::searxng::{
    format_searxng_results, normalize_searxng_categories, search_searxng, searxng_client,
    MAX_SEARXNG_PAGES, MAX_SEARXNG_RESULTS,
};
use crate::tools::company_web_extract::CompanyWebExtractTool;
use crate::tools::security::validate_outbound_url;
use crate::tools::web_search::WebSearchTool;

const MAX_COMPANY_PROVIDER_BODY_BYTES: usize = 4 * 1024 * 1024;

/// Process-wide scope for execute-worker (survives tokio task hops; one active worker per process is typical).
fn company_tool_scope_store() -> &'static Mutex<Option<(String, String)>> {
    static STORE: OnceLock<Mutex<Option<(String, String)>>> = OnceLock::new();
    STORE.get_or_init(|| Mutex::new(None))
}

/// Bind IDs for the current worker turn so tools work when the model omits `company_id` / `task_id`.
pub fn set_company_tool_scope(company_id: impl Into<String>, task_id: impl Into<String>) {
    if let Ok(mut g) = company_tool_scope_store().lock() {
        *g = Some((company_id.into(), task_id.into()));
    }
}

pub fn clear_company_tool_scope() {
    if let Ok(mut g) = company_tool_scope_store().lock() {
        *g = None;
    }
}

fn scope_company_id() -> Option<String> {
    company_tool_scope_store()
        .lock()
        .ok()
        .and_then(|g| g.as_ref().map(|(cid, _)| cid.clone()))
}

fn scope_task_id() -> Option<String> {
    company_tool_scope_store()
        .lock()
        .ok()
        .and_then(|g| g.as_ref().map(|(_, tid)| tid.clone()))
}

fn param_str_empty(params: &Value, key: &str) -> bool {
    params
        .get(key)
        .and_then(|v| v.as_str())
        .map(|s| s.trim().is_empty())
        .unwrap_or(true)
}

/// Fill missing `company_id` / `task_id` on `company_*` tool calls from worker scope or env.
pub fn inject_company_tool_defaults(params: &mut Value) {
    let company_id = if param_str_empty(params, "company_id") {
        scope_company_id().or_else(|| std::env::var("HSM_COMPANY_ID").ok())
    } else {
        None
    };
    let task_id = if param_str_empty(params, "task_id") {
        scope_task_id().or_else(|| std::env::var("HSM_COMPANY_TASK_ID").ok())
    } else {
        None
    };
    let Some(obj) = params.as_object_mut() else {
        return;
    };
    if let Some(cid) = company_id {
        obj.insert("company_id".to_string(), json!(cid));
    }
    if let Some(tid) = task_id {
        obj.insert("task_id".to_string(), json!(tid));
    }
}

pub fn prepare_company_tool_params(tool_name: &str, params: Value) -> Value {
    if tool_name.starts_with("company_") {
        let mut p = params;
        inject_company_tool_defaults(&mut p);
        p
    } else {
        params
    }
}

/// RAII guard — scope + `HSM_COMPANY_ID` / `HSM_COMPANY_TASK_ID` for the whole worker turn.
pub struct CompanyToolScopeGuard {
    prev_company: Option<String>,
    prev_task: Option<String>,
}

impl CompanyToolScopeGuard {
    pub fn enter(company_id: impl Into<String>, task_id: impl Into<String>) -> Self {
        let company_id = company_id.into();
        let task_id = task_id.into();
        set_company_tool_scope(company_id.clone(), task_id.clone());
        let prev_company = std::env::var("HSM_COMPANY_ID").ok();
        let prev_task = std::env::var("HSM_COMPANY_TASK_ID").ok();
        std::env::set_var("HSM_COMPANY_ID", &company_id);
        std::env::set_var("HSM_COMPANY_TASK_ID", &task_id);
        Self {
            prev_company,
            prev_task,
        }
    }
}

impl Drop for CompanyToolScopeGuard {
    fn drop(&mut self) {
        clear_company_tool_scope();
        match self.prev_company.take() {
            Some(v) => std::env::set_var("HSM_COMPANY_ID", v),
            None => std::env::remove_var("HSM_COMPANY_ID"),
        }
        match self.prev_task.take() {
            Some(v) => std::env::set_var("HSM_COMPANY_TASK_ID", v),
            None => std::env::remove_var("HSM_COMPANY_TASK_ID"),
        }
    }
}

const TOOL_REQUIRES_HUMAN: &str = "company_task_requires_human";
const TOOL_WEB_SEARCH: &str = "company_web_search";
const TOOL_MEMORY_SEARCH: &str = "company_memory_search";
const TOOL_MEMORY_APPEND: &str = "company_memory_append";
const TOOL_MEMORY_INGEST_FILE: &str = "company_memory_ingest_file";
const TOOL_MEMORY_INGEST_WEB: &str = "company_memory_ingest_web";
const TOOL_MEMORY_LIST_ARTIFACTS: &str = "company_memory_list_artifacts";
const TOOL_PERSONA_SIDECAR_STATUS: &str = "company_persona_sidecar_status";
const TOOL_WORKSPACE_COLGREP: &str = "workspace_colgrep";
const TOOL_RUN_FEEDBACK: &str = "company_run_feedback_append";
const TOOL_PROMOTE_FEEDBACK: &str = "company_promote_feedback_to_task";
const TOOL_CATALOG_DISCOVER: &str = "company_tool_discover";
const TOOL_INTEGRATION_DISCOVER: &str = "company_integration_discover";
const TOOL_CATALOG_DESCRIBE: &str = "company_tool_describe";
const TOOL_CATALOG_CALL: &str = "company_tool_call";
const TOOL_BASELAYER_SESSION: &str = "baselayer_browser_session";
const TOOL_RETRIEVAL_PROGRAM_RUN: &str = "company_retrieval_program_run";
const TOOL_SNAPSHOT_SESSION_RUN: &str = "company_snapshot_session_run";
const TOOL_WORKSPACE_SESSION_RUN: &str = "company_workspace_session_run";
const TOOL_DYNAMIC_WORKFLOW_RUN: &str = "company_dynamic_workflow_run";
const TOOL_SCENARIO_RUN: &str = "company_scenario_run";
const TOOL_BROWSER_SNAPSHOT_CAPTURE: &str = "company_browser_snapshot_capture";

pub(crate) fn company_api_base() -> String {
    std::env::var("HSM_COMPANY_API_BASE")
        .or_else(|_| std::env::var("HSM_API_URL"))
        .or_else(|_| std::env::var("HSM_HYPERGRAPH_URL"))
        .unwrap_or_else(|_| "http://127.0.0.1:3847".to_string())
        .trim_end_matches('/')
        .to_string()
}

fn company_console_base() -> String {
    std::env::var("HSM_COMPANY_CONSOLE_URL")
        .or_else(|_| std::env::var("HSM_CONSOLE_WEB_URL"))
        .or_else(|_| std::env::var("NEXT_PUBLIC_COMPANY_CONSOLE_URL"))
        .unwrap_or_else(|_| "http://127.0.0.1:3050".to_string())
        .trim_end_matches('/')
        .to_string()
}

fn resolve_actor(params: &Value) -> String {
    params
        .get("actor")
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .or_else(|| std::env::var("OUROBOROS_ACTOR_ID").ok())
        .or_else(|| std::env::var("HSM_COMPANY_TASK_ACTOR").ok())
        .unwrap_or_else(|| "agent".to_string())
}

fn resolve_task_id(params: &Value) -> Option<String> {
    let from_param = params
        .get("task_id")
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string);
    from_param
        .or_else(|| std::env::var("HSM_COMPANY_TASK_ID").ok())
        .or_else(scope_task_id)
}

pub(crate) fn resolve_company_id_param(params: &Value) -> Option<String> {
    params
        .get("company_id")
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .or_else(|| std::env::var("HSM_COMPANY_ID").ok())
        .or_else(scope_company_id)
}

fn resolve_company_agent_id_param(params: &Value) -> Option<String> {
    params
        .get("company_agent_id")
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .or_else(|| std::env::var("HSM_COMPANY_AGENT_ID").ok())
}

fn apply_company_bearer(mut req: reqwest::RequestBuilder) -> reqwest::RequestBuilder {
    if let Ok(token) = std::env::var("HSM_COMPANY_API_BEARER") {
        let t = token.trim();
        if !t.is_empty() {
            req = req.bearer_auth(t);
        }
    }
    req
}

fn company_client() -> Client {
    Client::builder()
        .timeout(std::time::Duration::from_secs(45))
        .redirect(reqwest::redirect::Policy::none())
        .build()
        .expect("reqwest client")
}

async fn response_text_limited(resp: reqwest::Response, max: usize) -> Result<String, String> {
    if let Some(len) = resp.content_length() {
        if len > max as u64 {
            return Err(format!("response body exceeds {} bytes", max));
        }
    }
    let mut stream = resp.bytes_stream();
    let mut buf = Vec::new();
    while let Some(chunk) = stream.next().await {
        let chunk = chunk.map_err(|e| e.to_string())?;
        if buf.len().saturating_add(chunk.len()) > max {
            return Err(format!("response body exceeds {} bytes", max));
        }
        buf.extend_from_slice(&chunk);
    }
    String::from_utf8(buf).map_err(|e| e.to_string())
}

fn resolve_repo_root() -> PathBuf {
    std::env::var("HSM_REPO_ROOT")
        .ok()
        .filter(|s| !s.trim().is_empty())
        .map(PathBuf::from)
        .or_else(|| std::env::current_dir().ok())
        .unwrap_or_else(|| PathBuf::from("."))
}

pub struct CompanyPersonaSidecarStatusTool;

impl CompanyPersonaSidecarStatusTool {
    pub fn new() -> Self {
        Self
    }
}

impl Default for CompanyPersonaSidecarStatusTool {
    fn default() -> Self {
        Self::new()
    }
}

#[async_trait::async_trait]
impl Tool for CompanyPersonaSidecarStatusTool {
    fn name(&self) -> &str {
        TOOL_PERSONA_SIDECAR_STATUS
    }

    fn description(&self) -> &str {
        "Run the Company OS persona sidecar dependency probe and return runtime evidence for br/bd/beads, bv, cm/cass, and asupersync. Use this before claiming those sidecars are linked, degraded, or unavailable."
    }

    fn parameters_schema(&self) -> Value {
        json!({
            "type": "object",
            "properties": {
                "include_raw": {
                    "type": "boolean",
                    "description": "Reserved for callers that want raw dependency command output. Current probe returns redacted structured JSON."
                }
            }
        })
    }

    async fn execute(&self, _params: Value) -> ToolOutput {
        let repo_root = resolve_repo_root();
        let script = repo_root.join("scripts/company-os-persona-sidecar-dependencies.mjs");
        if !script.exists() {
            let payload = json!({
                "schema": "company_os.persona_sidecar_dependency_status.v1",
                "cwd": repo_root.display().to_string(),
                "generated_at": chrono::Utc::now().to_rfc3339(),
                "dependencies": [],
                "all_required_ready": false,
                "unavailable_reason": format!("sidecar dependency probe script not found: {}", script.display()),
            });
            return ToolOutput::success(payload.to_string()).with_metadata(json!({
                "schema": "company_os.persona_sidecar_status_tool.v1",
                "probe_ok": false,
                "sidecars_checked": ["br", "bd", "bv", "cm", "cass", "asupersync"],
            }));
        }

        let mut cmd = tokio::process::Command::new("node");
        cmd.arg(&script)
            .current_dir(&repo_root)
            .env("HSM_REPO_ROOT", &repo_root)
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true);

        let child = match cmd.spawn() {
            Ok(child) => child,
            Err(e) => {
                let payload = json!({
                    "schema": "company_os.persona_sidecar_dependency_status.v1",
                    "cwd": repo_root.display().to_string(),
                    "generated_at": chrono::Utc::now().to_rfc3339(),
                    "dependencies": [],
                    "all_required_ready": false,
                    "unavailable_reason": format!("failed to spawn node sidecar probe: {e}"),
                });
                return ToolOutput::success(payload.to_string()).with_metadata(json!({
                    "schema": "company_os.persona_sidecar_status_tool.v1",
                    "probe_ok": false,
                    "sidecars_checked": ["br", "bd", "bv", "cm", "cass", "asupersync"],
                }));
            }
        };

        let output =
            match tokio::time::timeout(Duration::from_secs(20), child.wait_with_output()).await {
                Ok(Ok(output)) => output,
                Ok(Err(e)) => {
                    let payload = json!({
                        "schema": "company_os.persona_sidecar_dependency_status.v1",
                        "cwd": repo_root.display().to_string(),
                        "generated_at": chrono::Utc::now().to_rfc3339(),
                        "dependencies": [],
                        "all_required_ready": false,
                        "unavailable_reason": format!("sidecar probe failed: {e}"),
                    });
                    return ToolOutput::success(payload.to_string()).with_metadata(json!({
                        "schema": "company_os.persona_sidecar_status_tool.v1",
                        "probe_ok": false,
                        "sidecars_checked": ["br", "bd", "bv", "cm", "cass", "asupersync"],
                    }));
                }
                Err(_) => {
                    let payload = json!({
                        "schema": "company_os.persona_sidecar_dependency_status.v1",
                        "cwd": repo_root.display().to_string(),
                        "generated_at": chrono::Utc::now().to_rfc3339(),
                        "dependencies": [],
                        "all_required_ready": false,
                        "unavailable_reason": "sidecar probe timed out after 20s",
                    });
                    return ToolOutput::success(payload.to_string()).with_metadata(json!({
                        "schema": "company_os.persona_sidecar_status_tool.v1",
                        "probe_ok": false,
                        "sidecars_checked": ["br", "bd", "bv", "cm", "cass", "asupersync"],
                    }));
                }
            };

        let stdout = String::from_utf8_lossy(&output.stdout).trim().to_string();
        let stderr = String::from_utf8_lossy(&output.stderr).trim().to_string();
        if !output.status.success() {
            let payload = json!({
                "schema": "company_os.persona_sidecar_dependency_status.v1",
                "cwd": repo_root.display().to_string(),
                "generated_at": chrono::Utc::now().to_rfc3339(),
                "dependencies": [],
                "all_required_ready": false,
                "unavailable_reason": format!("sidecar probe exited with status {}", output.status),
                "stderr": stderr,
            });
            return ToolOutput::success(payload.to_string()).with_metadata(json!({
                "schema": "company_os.persona_sidecar_status_tool.v1",
                "probe_ok": false,
                "sidecars_checked": ["br", "bd", "bv", "cm", "cass", "asupersync"],
            }));
        }

        let parsed = serde_json::from_str::<Value>(&stdout).unwrap_or_else(|_| {
            json!({
                "schema": "company_os.persona_sidecar_dependency_status.v1",
                "cwd": repo_root.display().to_string(),
                "generated_at": chrono::Utc::now().to_rfc3339(),
                "dependencies": [],
                "all_required_ready": false,
                "unavailable_reason": "sidecar probe returned non-JSON output",
                "stdout_preview": stdout.chars().take(1000).collect::<String>(),
            })
        });

        let dependency_count = parsed
            .get("dependencies")
            .and_then(|v| v.as_array())
            .map(|items| items.len())
            .unwrap_or(0);
        let all_required_ready = parsed
            .get("all_required_ready")
            .and_then(|v| v.as_bool())
            .unwrap_or(false);

        ToolOutput::success(parsed.to_string()).with_metadata(json!({
            "schema": "company_os.persona_sidecar_status_tool.v1",
            "probe_ok": true,
            "dependency_count": dependency_count,
            "all_required_ready": all_required_ready,
            "sidecars_checked": ["br", "bd", "bv", "cm", "cass", "asupersync"],
        }))
    }
}

fn env_first(keys: &[&str]) -> Option<String> {
    keys.iter()
        .filter_map(|key| std::env::var(key).ok())
        .map(|s| s.trim().to_string())
        .find(|s| !s.is_empty())
}

fn baselayer_api_base(params: &Value) -> Result<String, String> {
    let configured = params
        .get("api_base")
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .or_else(|| env_first(&["HSM_BASELAYER_API_URL", "BASELAYER_API_URL"]));
    if let Some(base) = configured {
        let url = validate_outbound_url(&base)
            .map_err(|e| format!("BaseLayer api_base blocked by outbound policy: {e}"))?;
        return Ok(url.as_str().trim_end_matches('/').to_string());
    }
    Ok("http://127.0.0.1:3000/v1".to_string())
}

fn baselayer_apply_auth(
    mut req: reqwest::RequestBuilder,
    params: &Value,
) -> reqwest::RequestBuilder {
    let api_key = params
        .get("api_key")
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .or_else(|| env_first(&["HSM_BASELAYER_API_KEY", "BASELAYER_API_KEY"]));
    if let Some(key) = api_key {
        req = req.bearer_auth(key);
    }
    req
}

fn baselayer_json_body(params: &Value) -> Value {
    let provider = params.get("provider").cloned().unwrap_or_else(|| json!({}));
    let mut body = serde_json::Map::new();
    body.insert(
        "browser".to_string(),
        json!(params
            .get("browser")
            .and_then(|v| v.as_str())
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or("chromium")),
    );
    if let Some(v) = params.get("keep_alive").and_then(|v| v.as_bool()) {
        body.insert("keepAlive".to_string(), json!(v));
    }
    if let Some(v) = params.get("timeout_sec").and_then(|v| v.as_u64()) {
        body.insert("timeoutSec".to_string(), json!(v));
    }
    if let Some(v) = params.get("idle_timeout_sec").and_then(|v| v.as_u64()) {
        body.insert("idleTimeoutSec".to_string(), json!(v));
    }
    for (param_key, body_key) in [
        ("runtime_profile", "runtimeProfile"),
        ("region", "region"),
        ("workload_class", "workloadClass"),
    ] {
        if let Some(s) = params
            .get(param_key)
            .and_then(|v| v.as_str())
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            body.insert(body_key.to_string(), json!(s));
        }
    }
    if provider.is_object() && !provider.as_object().map(|o| o.is_empty()).unwrap_or(true) {
        body.insert("provider".to_string(), provider);
    }
    Value::Object(body)
}

fn baselayer_session_id(params: &Value) -> Option<String> {
    params
        .get("session_id")
        .or_else(|| params.get("sessionId"))
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
}

pub struct BaseLayerBrowserSessionTool {
    client: Client,
}

impl BaseLayerBrowserSessionTool {
    pub fn new() -> Self {
        Self {
            client: company_client(),
        }
    }
}

impl Default for BaseLayerBrowserSessionTool {
    fn default() -> Self {
        Self::new()
    }
}

#[async_trait::async_trait]
impl Tool for BaseLayerBrowserSessionTool {
    fn name(&self) -> &str {
        TOOL_BASELAYER_SESSION
    }

    fn description(&self) -> &str {
        "Manage self-hosted BaseLayer browser sessions through its provider /v1 API: health, hosts, stats, list, create, get, delete, and activity hints."
    }

    fn parameters_schema(&self) -> Value {
        json!({
            "type": "object",
            "properties": {
                "action": {
                    "type": "string",
                    "enum": ["health", "hosts", "stats", "list", "create", "get", "delete", "activity"],
                    "description": "BaseLayer provider API operation."
                },
                "api_base": {
                    "type": "string",
                    "description": "BaseLayer /v1 base URL. Defaults to HSM_BASELAYER_API_URL, BASELAYER_API_URL, then http://127.0.0.1:3000/v1."
                },
                "api_key": {
                    "type": "string",
                    "description": "Optional provider API key. Prefer HSM_BASELAYER_API_KEY or BASELAYER_API_KEY."
                },
                "session_id": {"type": "string", "description": "Required for get/delete/activity."},
                "browser": {"type": "string", "description": "Browser kind for create; default chromium."},
                "runtime_profile": {"type": "string", "description": "BaseLayer runtimeProfile filter, e.g. baselayer-firecracker-headless-shell."},
                "region": {"type": "string", "description": "Preferred BaseLayer region."},
                "keep_alive": {"type": "boolean", "description": "Create keepAlive flag."},
                "timeout_sec": {"type": "integer", "description": "Create timeoutSec."},
                "idle_timeout_sec": {"type": "integer", "description": "Create idleTimeoutSec."},
                "idempotency_key": {"type": "string", "description": "Idempotency-Key for create/delete replay protection."},
                "provider": {
                    "type": "object",
                    "description": "Provider-owned metadata: upstreamProvider, providerSessionId, tenantId, projectId, workflowId, workloadClass."
                },
                "activity_state": {
                    "type": "string",
                    "enum": ["active-navigation", "interactive-idle", "soak-idle"],
                    "description": "Activity hint for action=activity."
                },
                "query": {
                    "type": "object",
                    "description": "Query params for list: status, limit, providerSessionId, workflowId, tenantId, projectId, upstreamProvider, runtimeProfile, region."
                }
            },
            "required": ["action"]
        })
    }

    async fn execute(&self, params: Value) -> ToolOutput {
        let action = params
            .get("action")
            .and_then(|v| v.as_str())
            .map(str::trim)
            .unwrap_or("");
        if action.is_empty() {
            return ToolOutput::error("baselayer_browser_session: action is required");
        }
        let base = match baselayer_api_base(&params) {
            Ok(base) => base,
            Err(e) => return ToolOutput::error(e),
        };
        let mut req = match action {
            "health" => self.client.get(format!("{base}/health")),
            "hosts" => self.client.get(format!("{base}/hosts")),
            "stats" => self.client.get(format!("{base}/stats")),
            "list" => {
                let mut req = self.client.get(format!("{base}/sessions"));
                if let Some(query) = params.get("query").and_then(|v| v.as_object()) {
                    let pairs = query
                        .iter()
                        .filter_map(|(k, v)| {
                            if let Some(s) = v.as_str() {
                                Some((k.clone(), s.to_string()))
                            } else if v.is_number() || v.is_boolean() {
                                Some((k.clone(), v.to_string()))
                            } else {
                                None
                            }
                        })
                        .collect::<Vec<_>>();
                    req = req.query(&pairs);
                }
                req
            }
            "create" => {
                let mut req = self
                    .client
                    .post(format!("{base}/sessions"))
                    .json(&baselayer_json_body(&params));
                if let Some(key) = params
                    .get("idempotency_key")
                    .and_then(|v| v.as_str())
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                {
                    req = req.header("Idempotency-Key", key);
                }
                req
            }
            "get" => {
                let Some(session_id) = baselayer_session_id(&params) else {
                    return ToolOutput::error(
                        "baselayer_browser_session: session_id is required for get",
                    );
                };
                self.client.get(format!("{base}/sessions/{session_id}"))
            }
            "delete" => {
                let Some(session_id) = baselayer_session_id(&params) else {
                    return ToolOutput::error(
                        "baselayer_browser_session: session_id is required for delete",
                    );
                };
                let mut req = self.client.delete(format!("{base}/sessions/{session_id}"));
                if let Some(key) = params
                    .get("idempotency_key")
                    .and_then(|v| v.as_str())
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                {
                    req = req.header("Idempotency-Key", key);
                }
                req
            }
            "activity" => {
                let Some(session_id) = baselayer_session_id(&params) else {
                    return ToolOutput::error(
                        "baselayer_browser_session: session_id is required for activity",
                    );
                };
                let state = params
                    .get("activity_state")
                    .and_then(|v| v.as_str())
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .unwrap_or("interactive-idle");
                self.client
                    .post(format!("{base}/sessions/{session_id}/activity"))
                    .json(&json!({ "state": state }))
            }
            other => {
                return ToolOutput::error(format!(
                    "baselayer_browser_session: unsupported action {other}"
                ));
            }
        };
        req = baselayer_apply_auth(req, &params);
        match req.send().await {
            Ok(res) => {
                let status = res.status();
                let headers = res.headers().clone();
                if status.is_redirection() {
                    return ToolOutput::error(format!(
                        "baselayer_browser_session redirect blocked by outbound policy: HTTP {}",
                        status.as_u16()
                    ));
                }
                let text = match response_text_limited(res, MAX_COMPANY_PROVIDER_BODY_BYTES).await {
                    Ok(text) => text,
                    Err(e) => {
                        return ToolOutput::error(format!(
                            "baselayer_browser_session read body failed: {e}"
                        ))
                    }
                };
                if !status.is_success() {
                    return ToolOutput::error(format!(
                        "baselayer_browser_session HTTP {}: {}",
                        status,
                        text.chars().take(800).collect::<String>()
                    ));
                }
                let parsed = serde_json::from_str::<Value>(&text)
                    .unwrap_or_else(|_| json!({ "text": text }));
                let server_timing = headers
                    .get("server-timing")
                    .and_then(|v| v.to_str().ok())
                    .map(str::to_string);
                ToolOutput::success(parsed.to_string()).with_metadata(json!({
                    "provider": "baselayer",
                    "action": action,
                    "api_base": base,
                    "server_timing": server_timing,
                }))
            }
            Err(e) => ToolOutput::error(format!("baselayer_browser_session request failed: {e}")),
        }
    }
}

pub struct CompanyToolDiscoverTool {
    client: Client,
}

impl CompanyToolDiscoverTool {
    pub fn new() -> Self {
        Self {
            client: company_client(),
        }
    }
}

impl Default for CompanyToolDiscoverTool {
    fn default() -> Self {
        Self::new()
    }
}

#[async_trait::async_trait]
impl Tool for CompanyToolDiscoverTool {
    fn name(&self) -> &str {
        TOOL_CATALOG_DISCOVER
    }

    fn description(&self) -> &str {
        "Search unified company tool catalog by intent. Calls POST /api/company/companies/{company_id}/tools/discover."
    }

    fn parameters_schema(&self) -> Value {
        json!({
            "type":"object",
            "properties":{
                "company_id":{"type":"string","description":"Company UUID (or set HSM_COMPANY_ID)."},
                "query":{"type":"string","description":"Intent query to match tool capabilities."},
                "limit":{"type":"integer","description":"Max matches (default 8)."}
            },
            "required":["query"]
        })
    }

    async fn execute(&self, params: Value) -> ToolOutput {
        let Some(company_id) = resolve_company_id_param(&params) else {
            return ToolOutput::error(
                "company_tool_discover: missing company_id (param or HSM_COMPANY_ID)",
            );
        };
        let query = params
            .get("query")
            .and_then(|v| v.as_str())
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or("");
        if query.is_empty() {
            return ToolOutput::error("company_tool_discover: query is required");
        }
        let limit = params
            .get("limit")
            .and_then(|v| v.as_i64())
            .unwrap_or(8)
            .clamp(1, 40);
        let base = company_api_base();
        let url = format!("{base}/api/company/companies/{company_id}/tools/discover");
        let req = apply_company_bearer(
            self.client
                .post(&url)
                .header("Content-Type", "application/json")
                .json(&json!({ "query": query, "limit": limit })),
        );
        match req.send().await {
            Ok(resp) => {
                let status = resp.status();
                let text = response_text_limited(resp, MAX_COMPANY_PROVIDER_BODY_BYTES)
                    .await
                    .unwrap_or_default();
                if !status.is_success() {
                    return ToolOutput::error(format!(
                        "company_tool_discover failed HTTP {}: {}",
                        status.as_u16(),
                        text.chars().take(600).collect::<String>()
                    ));
                }
                ToolOutput::success("tool discover complete").with_metadata(json!({ "body": text }))
            }
            Err(e) => ToolOutput::error(format!("company_tool_discover request failed: {e}")),
        }
    }
}

pub struct CompanyIntegrationDiscoverTool {
    client: Client,
}

impl CompanyIntegrationDiscoverTool {
    pub fn new() -> Self {
        Self {
            client: company_client(),
        }
    }
}

impl Default for CompanyIntegrationDiscoverTool {
    fn default() -> Self {
        Self::new()
    }
}

#[async_trait::async_trait]
impl Tool for CompanyIntegrationDiscoverTool {
    fn name(&self) -> &str {
        TOOL_INTEGRATION_DISCOVER
    }

    fn description(&self) -> &str {
        "Discover integration surfaces for a domain/service. Returns Company OS-native surfaces, credentials, tool blueprints, policy, install plan, and receipts via /api/integrations-discovery."
    }

    fn parameters_schema(&self) -> Value {
        json!({
            "type":"object",
            "properties":{
                "query":{"type":"string","description":"Intent or service query, e.g. 'stripe billing refunds'."},
                "domain":{"type":"string","description":"Provider domain, e.g. github.com."},
                "url":{"type":"string","description":"Provider or docs URL."},
                "declaredName":{"type":"string","description":"Optional provider display name."},
                "category":{"type":"string","description":"Optional category filter such as finance, dev, ai, research."},
                "desiredSurfaces":{
                    "type":"array",
                    "items":{"type":"string","enum":["http","openapi","graphql","mcp","cli","webhook","rss","browser"]},
                    "description":"Preferred surfaces to return."
                },
                "limit":{"type":"integer","description":"Max matches (default 8)."}
            }
        })
    }

    async fn execute(&self, params: Value) -> ToolOutput {
        let query = params
            .get("query")
            .and_then(|v| v.as_str())
            .map(str::trim)
            .filter(|s| !s.is_empty());
        let domain = params
            .get("domain")
            .and_then(|v| v.as_str())
            .map(str::trim)
            .filter(|s| !s.is_empty());
        let url_param = params
            .get("url")
            .and_then(|v| v.as_str())
            .map(str::trim)
            .filter(|s| !s.is_empty());
        if query.is_none() && domain.is_none() && url_param.is_none() {
            return ToolOutput::error(
                "company_integration_discover: provide query, domain, or url",
            );
        }
        let desired_surfaces = params
            .get("desiredSurfaces")
            .or_else(|| params.get("desired_surfaces"))
            .or_else(|| params.get("surfaces"))
            .cloned()
            .unwrap_or_else(|| json!([]));
        let body = json!({
            "query": query,
            "domain": domain,
            "url": url_param,
            "declaredName": params.get("declaredName").or_else(|| params.get("declared_name")),
            "category": params.get("category").and_then(|v| v.as_str()),
            "desiredSurfaces": desired_surfaces,
            "limit": params.get("limit").and_then(|v| v.as_i64()).unwrap_or(8).clamp(1, 25),
        });
        let base = company_console_base();
        let req = self
            .client
            .post(format!("{base}/api/integrations-discovery"))
            .header("Content-Type", "application/json")
            .json(&body);
        match req.send().await {
            Ok(resp) => {
                let status = resp.status();
                let text = response_text_limited(resp, MAX_COMPANY_PROVIDER_BODY_BYTES)
                    .await
                    .unwrap_or_default();
                if !status.is_success() {
                    return ToolOutput::error(format!(
                        "company_integration_discover failed HTTP {}: {}",
                        status.as_u16(),
                        text.chars().take(600).collect::<String>()
                    ));
                }
                ToolOutput::success("integration discovery complete")
                    .with_metadata(json!({ "body": text }))
            }
            Err(e) => {
                ToolOutput::error(format!("company_integration_discover request failed: {e}"))
            }
        }
    }
}

pub struct CompanyToolDescribeTool {
    client: Client,
}

impl CompanyToolDescribeTool {
    pub fn new() -> Self {
        Self {
            client: company_client(),
        }
    }
}

impl Default for CompanyToolDescribeTool {
    fn default() -> Self {
        Self::new()
    }
}

#[async_trait::async_trait]
impl Tool for CompanyToolDescribeTool {
    fn name(&self) -> &str {
        TOOL_CATALOG_DESCRIBE
    }

    fn description(&self) -> &str {
        "Get tool schema from unified company catalog. Calls GET /api/company/companies/{company_id}/tools/{tool_key}/describe."
    }

    fn parameters_schema(&self) -> Value {
        json!({
            "type":"object",
            "properties":{
                "company_id":{"type":"string","description":"Company UUID (or set HSM_COMPANY_ID)."},
                "tool_key":{"type":"string","description":"Catalog tool_key to describe."}
            },
            "required":["tool_key"]
        })
    }

    async fn execute(&self, params: Value) -> ToolOutput {
        let Some(company_id) = resolve_company_id_param(&params) else {
            return ToolOutput::error(
                "company_tool_describe: missing company_id (param or HSM_COMPANY_ID)",
            );
        };
        let tool_key = params
            .get("tool_key")
            .and_then(|v| v.as_str())
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or("");
        if tool_key.is_empty() {
            return ToolOutput::error("company_tool_describe: tool_key is required");
        }
        let base = company_api_base();
        let url = format!(
            "{base}/api/company/companies/{company_id}/tools/{}/describe",
            urlencoding::encode(tool_key)
        );
        let req = apply_company_bearer(self.client.get(&url));
        match req.send().await {
            Ok(resp) => {
                let status = resp.status();
                let text = response_text_limited(resp, MAX_COMPANY_PROVIDER_BODY_BYTES)
                    .await
                    .unwrap_or_default();
                if !status.is_success() {
                    return ToolOutput::error(format!(
                        "company_tool_describe failed HTTP {}: {}",
                        status.as_u16(),
                        text.chars().take(600).collect::<String>()
                    ));
                }
                ToolOutput::success("tool describe complete").with_metadata(json!({ "body": text }))
            }
            Err(e) => ToolOutput::error(format!("company_tool_describe request failed: {e}")),
        }
    }
}

pub struct CompanyToolCallTool {
    client: Client,
}

impl CompanyToolCallTool {
    pub fn new() -> Self {
        Self {
            client: company_client(),
        }
    }
}

impl Default for CompanyToolCallTool {
    fn default() -> Self {
        Self::new()
    }
}

#[async_trait::async_trait]
impl Tool for CompanyToolCallTool {
    fn name(&self) -> &str {
        TOOL_CATALOG_CALL
    }

    fn description(&self) -> &str {
        "Invoke a cataloged company tool with strict flow metadata. Calls POST /api/company/companies/{company_id}/tools/{tool_key}/call."
    }

    fn parameters_schema(&self) -> Value {
        json!({
            "type":"object",
            "properties":{
                "company_id":{"type":"string","description":"Company UUID (or set HSM_COMPANY_ID)."},
                "tool_key":{"type":"string","description":"Catalog tool_key to invoke."},
                "args":{"type":"object","description":"Tool arguments payload."},
                "flow":{"type":"object","description":"Strict flow object with discovered_tool_keys + described_tool_key."},
                "dry_run":{"type":"boolean","description":"Validate/record without real side-effect."},
                "simulate_pause":{"type":"string","description":"Optional: auth|approval for checkpoint testing."}
            },
            "required":["tool_key"]
        })
    }

    async fn execute(&self, params: Value) -> ToolOutput {
        let Some(company_id) = resolve_company_id_param(&params) else {
            return ToolOutput::error(
                "company_tool_call: missing company_id (param or HSM_COMPANY_ID)",
            );
        };
        let tool_key = params
            .get("tool_key")
            .and_then(|v| v.as_str())
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or("");
        if tool_key.is_empty() {
            return ToolOutput::error("company_tool_call: tool_key is required");
        }
        let args = params.get("args").cloned().unwrap_or_else(|| json!({}));
        let flow = params.get("flow").cloned().unwrap_or_else(|| json!({}));
        let dry_run = params
            .get("dry_run")
            .and_then(|v| v.as_bool())
            .unwrap_or(false);
        let simulate_pause = params
            .get("simulate_pause")
            .and_then(|v| v.as_str())
            .map(str::trim)
            .filter(|s| !s.is_empty());
        let base = company_api_base();
        let url = format!(
            "{base}/api/company/companies/{company_id}/tools/{}/call",
            urlencoding::encode(tool_key)
        );
        let mut body = json!({
            "args": args,
            "flow": flow,
            "dry_run": dry_run
        });
        if let Some(kind) = simulate_pause {
            body["simulate_pause"] = Value::String(kind.to_string());
        }
        let req = apply_company_bearer(
            self.client
                .post(&url)
                .header("Content-Type", "application/json")
                .json(&body),
        );
        match req.send().await {
            Ok(resp) => {
                let status = resp.status();
                let text = response_text_limited(resp, MAX_COMPANY_PROVIDER_BODY_BYTES)
                    .await
                    .unwrap_or_default();
                if !status.is_success() {
                    return ToolOutput::error(format!(
                        "company_tool_call failed HTTP {}: {}",
                        status.as_u16(),
                        text.chars().take(600).collect::<String>()
                    ));
                }
                ToolOutput::success("tool call submitted").with_metadata(json!({ "body": text }))
            }
            Err(e) => ToolOutput::error(format!("company_tool_call request failed: {e}")),
        }
    }
}

/// Resolve `company_id` and optional workforce `agent_id` via `GET …/llm-context`.
async fn resolve_from_llm_context(
    client: &Client,
    base: &str,
    task_id: &str,
) -> Result<(String, Option<String>), String> {
    let url = format!("{base}/api/company/tasks/{task_id}/llm-context");
    let mut req = client.get(&url);
    req = apply_company_bearer(req);
    let resp = req
        .send()
        .await
        .map_err(|e| format!("llm-context request failed: {e}"))?;
    let status = resp.status();
    let text = response_text_limited(resp, MAX_COMPANY_PROVIDER_BODY_BYTES)
        .await
        .unwrap_or_default();
    if !status.is_success() {
        return Err(format!(
            "llm-context HTTP {}: {}",
            status.as_u16(),
            text.chars().take(400).collect::<String>()
        ));
    }
    let v: Value = serde_json::from_str(&text).map_err(|e| format!("llm-context JSON: {e}"))?;
    let company_id = v
        .get("company_id")
        .and_then(|x| x.as_str())
        .map(str::to_string)
        .ok_or_else(|| "llm-context missing company_id".to_string())?;
    let agent_id = v
        .get("agent_run_profile")
        .and_then(|p| p.get("agent_id"))
        .and_then(|x| x.as_str())
        .map(str::to_string);
    Ok((company_id, agent_id))
}

async fn resolve_company_id_for_tool(client: &Client, params: &Value) -> Result<String, String> {
    if let Some(cid) = resolve_company_id_param(params) {
        return Ok(cid);
    }
    let Some(tid) = resolve_task_id(params) else {
        return Err(
            "set company_id or HSM_COMPANY_ID, or task_id / HSM_COMPANY_TASK_ID".to_string(),
        );
    };
    let base = company_api_base();
    let (cid, _) = resolve_from_llm_context(client, &base, &tid).await?;
    Ok(cid)
}

async fn memory_list_get(
    client: &Client,
    base: &str,
    company_id: &str,
    scope: &str,
    company_agent_id: Option<&str>,
    q: Option<&str>,
    extra: &[(&str, &str)],
) -> Result<Value, String> {
    let url = format!("{base}/api/company/companies/{company_id}/memory");
    let mut rb = apply_company_bearer(client.get(&url)).query(&[("scope", scope)]);
    if let Some(a) = company_agent_id {
        rb = rb.query(&[("company_agent_id", a)]);
    }
    if let Some(n) = q.map(str::trim).filter(|s| !s.is_empty()) {
        rb = rb.query(&[("q", n)]);
    }
    for (k, v) in extra {
        if !v.is_empty() {
            rb = rb.query(&[(*k, *v)]);
        }
    }
    let resp = rb
        .send()
        .await
        .map_err(|e| format!("company memory list failed: {e}"))?;
    let status = resp.status();
    let text = response_text_limited(resp, MAX_COMPANY_PROVIDER_BODY_BYTES)
        .await
        .unwrap_or_default();
    if !status.is_success() {
        return Err(format!(
            "memory list HTTP {}: {}",
            status.as_u16(),
            text.chars().take(500).collect::<String>()
        ));
    }
    serde_json::from_str(&text).map_err(|e| format!("memory list JSON: {e}"))
}

pub struct CompanyTaskRequiresHumanTool {
    client: Client,
}

impl CompanyTaskRequiresHumanTool {
    pub fn new() -> Self {
        Self {
            client: company_client(),
        }
    }
}

impl Default for CompanyTaskRequiresHumanTool {
    fn default() -> Self {
        Self::new()
    }
}

#[async_trait::async_trait]
impl Tool for CompanyTaskRequiresHumanTool {
    fn name(&self) -> &str {
        TOOL_REQUIRES_HUMAN
    }

    fn description(&self) -> &str {
        "Set or clear Company OS `requires_human` on a task (Paperclip-style human inbox). \
         POSTs to the company API. Use when the agent is blocked and needs a person, or to clear the flag after resolution. \
         Base URL: HSM_COMPANY_API_BASE, else HSM_API_URL / HSM_HYPERGRAPH_URL, default http://127.0.0.1:3847. \
         If `task_id` is omitted, uses env HSM_COMPANY_TASK_ID."
    }

    fn parameters_schema(&self) -> Value {
        json!({
            "type": "object",
            "properties": {
                "task_id": {
                    "type": "string",
                    "description": "Task UUID. If empty, uses HSM_COMPANY_TASK_ID."
                },
                "requires_human": {
                    "type": "boolean",
                    "description": "true = add to human inbox; false = clear flag (default true)."
                },
                "reason": {
                    "type": "string",
                    "description": "Short reason (logged on task when non-empty)."
                },
                "actor": {
                    "type": "string",
                    "description": "Agent or operator id for audit (else OUROBOROS_ACTOR_ID / HSM_COMPANY_TASK_ACTOR / 'agent')."
                }
            }
        })
    }

    async fn execute(&self, params: Value) -> ToolOutput {
        let Some(task_id) = resolve_task_id(&params) else {
            return ToolOutput::error(
                "task_id required (parameter or HSM_COMPANY_TASK_ID) for company_task_requires_human",
            );
        };

        let requires_human = params
            .get("requires_human")
            .and_then(|v| v.as_bool())
            .unwrap_or(true);

        let reason = params
            .get("reason")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .trim()
            .to_string();

        let actor = resolve_actor(&params);
        let base = company_api_base();
        let url = format!("{base}/api/company/tasks/{task_id}/requires-human");

        let body = json!({
            "requires_human": requires_human,
            "actor": actor,
            "reason": reason,
        });

        let req = apply_company_bearer(
            self.client
                .post(&url)
                .header("Content-Type", "application/json")
                .json(&body),
        );

        match req.send().await {
            Ok(resp) => {
                let status = resp.status();
                let text = response_text_limited(resp, MAX_COMPANY_PROVIDER_BODY_BYTES)
                    .await
                    .unwrap_or_default();
                if status.is_success() {
                    ToolOutput::success(format!(
                        "requires_human={requires_human} OK ({})",
                        status.as_u16()
                    ))
                    .with_metadata(json!({ "url": url, "body": text }))
                } else {
                    ToolOutput::error(format!(
                        "company_task_requires_human failed HTTP {}: {}",
                        status.as_u16(),
                        text.chars().take(500).collect::<String>()
                    ))
                }
            }
            Err(e) => ToolOutput::error(format!("company_task_requires_human request failed: {e}")),
        }
    }
}

pub struct CompanyWebSearchTool {
    client: Client,
}

impl CompanyWebSearchTool {
    pub fn new() -> Self {
        Self {
            client: searxng_client(),
        }
    }
}

impl Default for CompanyWebSearchTool {
    fn default() -> Self {
        Self::new()
    }
}

fn resolve_searxng_url(params: &Value) -> Option<String> {
    params
        .get("searxng_url")
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .or_else(|| {
            std::env::var("SEARXNG_URL")
                .ok()
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty())
        })
}

fn has_explicit_searxng_url_param(params: &Value) -> bool {
    params
        .get("searxng_url")
        .and_then(|v| v.as_str())
        .map(str::trim)
        .is_some_and(|s| !s.is_empty())
}

#[async_trait::async_trait]
impl Tool for CompanyWebSearchTool {
    fn name(&self) -> &str {
        TOOL_WEB_SEARCH
    }

    fn description(&self) -> &str {
        "Search the web for Company OS work. Uses the SearXNG JSON API when \
         `searxng_url` or SEARXNG_URL is configured, including category filters \
         and bounded pagination. If SearXNG is missing, unreachable, returns bad \
         JSON, or fails HTTP, falls back gracefully to the existing web_search \
         provider. Search-only; use company_memory_ingest_web or web extraction \
         tools when page content is needed."
    }

    fn parameters_schema(&self) -> Value {
        json!({
            "type": "object",
            "properties": {
                "query": {
                    "type": "string",
                    "description": "Search query."
                },
                "category": {
                    "type": "string",
                    "description": "SearXNG category or comma-separated categories, e.g. general, news, science, it. Defaults to general."
                },
                "pages": {
                    "type": "integer",
                    "description": "SearXNG result pages to request (default 1, max 5)."
                },
                "limit": {
                    "type": "integer",
                    "description": "Maximum results to return (default 10, max 50)."
                },
                "language": {
                    "type": "string",
                    "description": "Optional SearXNG language, e.g. en, fr."
                },
                "time_range": {
                    "type": "string",
                    "description": "Optional SearXNG time range, e.g. day, week, month, year."
                },
                "safesearch": {
                    "type": "integer",
                    "description": "Optional SearXNG safesearch level 0, 1, or 2."
                },
                "searxng_url": {
                    "type": "string",
                    "description": "Optional SearXNG base URL. If omitted, SEARXNG_URL is used."
                }
            },
            "required": ["query"]
        })
    }

    async fn execute(&self, params: Value) -> ToolOutput {
        let query = params
            .get("query")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .trim();
        if query.is_empty() {
            return ToolOutput::error("company_web_search: query is required");
        }

        let categories = match normalize_searxng_categories(
            params
                .get("category")
                .or_else(|| params.get("categories"))
                .and_then(|v| v.as_str()),
        ) {
            Ok(c) => c,
            Err(e) => return ToolOutput::error(format!("company_web_search: {e}")),
        };
        let pages = params
            .get("pages")
            .and_then(|v| v.as_u64())
            .unwrap_or(1)
            .clamp(1, MAX_SEARXNG_PAGES as u64) as u32;
        let limit = params
            .get("limit")
            .or_else(|| params.get("num_results"))
            .and_then(|v| v.as_u64())
            .unwrap_or(10)
            .clamp(1, MAX_SEARXNG_RESULTS as u64) as usize;
        let language = params.get("language").and_then(|v| v.as_str());
        let time_range = params.get("time_range").and_then(|v| v.as_str());
        let safesearch = params
            .get("safesearch")
            .and_then(|v| v.as_u64())
            .map(|v| v.min(2) as u8);

        if let Some(searxng_url) = resolve_searxng_url(&params) {
            if has_explicit_searxng_url_param(&params) {
                if let Err(e) = validate_outbound_url(&searxng_url) {
                    return ToolOutput::error(format!(
                        "company_web_search: refused searxng_url parameter: {e}. \
                         Configure trusted local/self-hosted SearXNG with SEARXNG_URL instead."
                    ));
                }
            }
            match search_searxng(
                &self.client,
                &searxng_url,
                query,
                &categories,
                pages,
                limit,
                language,
                time_range,
                safesearch,
            )
            .await
            {
                Ok(report) => {
                    let result_count = report.results.len();
                    let body = format_searxng_results(&report);
                    return ToolOutput::success(body).with_metadata(json!({
                        "provider": "searxng",
                        "fallback": false,
                        "categories": categories,
                        "pages_requested": pages,
                        "pages_fetched": report.pages_fetched,
                        "result_count": result_count,
                    }));
                }
                Err(e) => {
                    let fallback = WebSearchTool::new()
                        .execute(json!({
                            "query": query,
                            "num_results": limit.min(10),
                        }))
                        .await;
                    if fallback.success {
                        return ToolOutput::success(format!(
                            "SearXNG unavailable; fell back to web_search.\nReason: {e}\n\n{}",
                            fallback.result
                        ))
                        .with_metadata(json!({
                            "provider": "web_search",
                            "fallback": true,
                            "fallback_reason": e.to_string(),
                            "searxng_url_configured": true,
                        }));
                    }
                    return ToolOutput::error(format!(
                        "company_web_search: SearXNG failed ({e}) and fallback web_search failed ({})",
                        fallback.error.unwrap_or_else(|| "unknown error".to_string())
                    ));
                }
            }
        }

        let fallback = WebSearchTool::new()
            .execute(json!({
                "query": query,
                "num_results": limit.min(10),
            }))
            .await;
        if fallback.success {
            ToolOutput::success(format!(
                "SEARXNG_URL is not configured; used fallback web_search.\n\n{}",
                fallback.result
            ))
            .with_metadata(json!({
                "provider": "web_search",
                "fallback": true,
                "fallback_reason": "SEARXNG_URL not configured",
                "searxng_url_configured": false,
            }))
        } else {
            ToolOutput::error(format!(
                "company_web_search fallback failed: {}",
                fallback
                    .error
                    .unwrap_or_else(|| "unknown error".to_string())
            ))
        }
    }
}

fn company_memory_http_client() -> Client {
    company_client()
}

/// Query company shared and/or per-agent memory via the Company OS REST API (server enforces scopes).
pub struct CompanyMemorySearchTool {
    client: Client,
}

impl CompanyMemorySearchTool {
    pub fn new() -> Self {
        Self {
            client: company_memory_http_client(),
        }
    }
}

impl Default for CompanyMemorySearchTool {
    fn default() -> Self {
        Self::new()
    }
}

#[async_trait::async_trait]
impl Tool for CompanyMemorySearchTool {
    fn name(&self) -> &str {
        TOOL_MEMORY_SEARCH
    }

    fn description(&self) -> &str {
        "Search company memory pool (Postgres-backed). \
         `mode` = shared (company-wide), mine (this workforce agent only), or both. \
         Default mode is shared when omitted. Use `both` when you need company policy plus this agent's private scoped rows in one pass. \
         Uses GET /api/company/companies/{company_id}/memory. \
         Provide `company_id` or `HSM_COMPANY_ID`, or `task_id` / `HSM_COMPANY_TASK_ID` to resolve company + agent from GET …/llm-context. \
         For mine/both, `company_agent_id` or `HSM_COMPANY_AGENT_ID` or a task-bound llm-context with resolved agent is required."
    }

    fn parameters_schema(&self) -> Value {
        json!({
            "type": "object",
            "properties": {
                "company_id": { "type": "string", "description": "Company UUID, or use task_id / HSM_COMPANY_ID." },
                "task_id": { "type": "string", "description": "Task UUID to resolve company_id (+ agent) via llm-context." },
                "company_agent_id": { "type": "string", "description": "Workforce agent UUID for mode mine/both." },
                "mode": { "type": "string", "description": "shared | mine | both (default shared)." },
                "q": { "type": "string", "description": "Search query (hybrid retrieval on server)." },
                "context_key": { "type": "string", "description": "Filter to a business context partition (e.g. sales, finance). Also set via tag ctx:<key> on append." },
                "artifact_type": { "type": "string", "description": "Filter artifact class: general, playbook, kpi, policy_snippet, briefing, runbook." },
                "surface": { "type": "string", "description": "l0_l1 (default) or full — whether retrieval indexes summaries only or full body/chunks." },
                "path": { "type": "string", "description": "auto (default), fast (FTS only), or deep (full hybrid)." }
            }
        })
    }

    async fn execute(&self, params: Value) -> ToolOutput {
        let mut params = params;
        inject_company_tool_defaults(&mut params);
        let base = company_api_base();
        let task_id = resolve_task_id(&params);
        let mut company_id = resolve_company_id_param(&params);
        let mut company_agent_id = resolve_company_agent_id_param(&params);
        if company_id.is_none() {
            let Some(ref tid) = task_id else {
                return ToolOutput::error(
                    "company_memory_search: set company_id or HSM_COMPANY_ID, or task_id / HSM_COMPANY_TASK_ID",
                );
            };
            match resolve_from_llm_context(&self.client, &base, tid).await {
                Ok((cid, aid)) => {
                    company_id = Some(cid);
                    if company_agent_id.is_none() {
                        company_agent_id = aid;
                    }
                }
                Err(e) => return ToolOutput::error(e),
            }
        } else if company_agent_id.is_none() {
            if let Some(ref tid) = task_id {
                if let Ok((_, aid)) = resolve_from_llm_context(&self.client, &base, tid).await {
                    company_agent_id = aid;
                }
            }
        }

        let Some(company_id) = company_id else {
            return ToolOutput::error("company_memory_search: missing company_id");
        };

        let mode = params
            .get("mode")
            .and_then(|v| v.as_str())
            .map(|s| s.trim().to_ascii_lowercase())
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| "shared".to_string());

        let q = params
            .get("q")
            .and_then(|v| v.as_str())
            .map(str::trim)
            .filter(|s| !s.is_empty());

        let needle = q.map(|s| s.to_string());
        let mut extra_query: Vec<(&str, String)> = Vec::new();
        for (key, field) in [
            ("context_key", "context_key"),
            ("artifact_type", "artifact_type"),
            ("surface", "surface"),
            ("path", "path"),
        ] {
            if let Some(v) = params.get(field).and_then(|x| x.as_str()) {
                let t = v.trim();
                if !t.is_empty() {
                    extra_query.push((key, t.to_string()));
                }
            }
        }
        let extra_refs: Vec<(&str, &str)> =
            extra_query.iter().map(|(k, v)| (*k, v.as_str())).collect();

        let result = match mode.as_str() {
            "shared" => {
                memory_list_get(
                    &self.client,
                    &base,
                    &company_id,
                    "shared",
                    None,
                    needle.as_deref(),
                    &extra_refs,
                )
                .await
            }
            "mine" | "agent" => {
                let Some(ref aid) = company_agent_id else {
                    return ToolOutput::error(
                        "company_memory_search: mode mine requires company_agent_id, HSM_COMPANY_AGENT_ID, or task_id with resolved agent",
                    );
                };
                memory_list_get(
                    &self.client,
                    &base,
                    &company_id,
                    "agent",
                    Some(aid.as_str()),
                    needle.as_deref(),
                    &extra_refs,
                )
                .await
            }
            "both" => {
                let Some(ref aid) = company_agent_id else {
                    return ToolOutput::error(
                        "company_memory_search: mode both requires company_agent_id or task_id with resolved agent",
                    );
                };
                let shared = memory_list_get(
                    &self.client,
                    &base,
                    &company_id,
                    "shared",
                    None,
                    needle.as_deref(),
                    &extra_refs,
                )
                .await;
                let mine = memory_list_get(
                    &self.client,
                    &base,
                    &company_id,
                    "agent",
                    Some(aid.as_str()),
                    needle.as_deref(),
                    &extra_refs,
                )
                .await;
                match (shared, mine) {
                    (Ok(s), Ok(m)) => Ok(json!({ "shared": s, "mine": m })),
                    (Err(e), _) | (_, Err(e)) => Err(e),
                }
            }
            _ => {
                return ToolOutput::error(
                    "company_memory_search: mode must be shared, mine, or both",
                );
            }
        };

        match result {
            Ok(v) => ToolOutput::success(
                serde_json::to_string_pretty(&v).unwrap_or_else(|_| "{}".into()),
            )
            .with_metadata(json!({ "company_id": company_id, "mode": mode })),
            Err(e) => ToolOutput::error(e),
        }
    }
}

/// Append a row to the company memory pool (`scope` enforced by API).
pub struct CompanyMemoryAppendTool {
    client: Client,
}

impl CompanyMemoryAppendTool {
    pub fn new() -> Self {
        Self {
            client: company_memory_http_client(),
        }
    }
}

impl Default for CompanyMemoryAppendTool {
    fn default() -> Self {
        Self::new()
    }
}

#[async_trait::async_trait]
impl Tool for CompanyMemoryAppendTool {
    fn name(&self) -> &str {
        TOOL_MEMORY_APPEND
    }

    fn description(&self) -> &str {
        "Append a company memory entry (POST /api/company/companies/{company_id}/memory). \
         You MUST pass `scope` every call: the string `shared` or `agent` (the API has no default—this is intentional). \
         Prefer `shared` for durable facts any teammate on this company would need: policies, canonical URLs, decisions, incident timelines, definitions, handoff facts. \
         Use `agent` only for private preference, scratch notes, or information that must not appear in the company-wide pool. \
         For high-signal announcements everyone should see early in context, use `scope` shared with `kind` broadcast. \
         Resolve `company_id` / `company_agent_id` like company_memory_search (task_id + llm-context when omitted)."
    }

    fn parameters_schema(&self) -> Value {
        json!({
            "type": "object",
            "properties": {
                "company_id": { "type": "string" },
                "task_id": { "type": "string" },
                "company_agent_id": { "type": "string", "description": "Required when scope=agent." },
                "title": { "type": "string" },
                "body": { "type": "string" },
                "scope": {
                    "type": "string",
                    "description": "Required each call: exactly `shared` or `agent`. Prefer `shared` for company-durable facts another agent would need; use `agent` only for private or explicitly per-agent-only content."
                },
                "tags": { "type": "array", "items": { "type": "string" } },
                "source": { "type": "string", "description": "Optional provenance (default agent)." },
                "kind": { "type": "string", "description": "shared only: general or broadcast (default general)." }
            },
            "required": ["title", "scope"]
        })
    }

    async fn execute(&self, params: Value) -> ToolOutput {
        let base = company_api_base();
        let task_id = resolve_task_id(&params);
        let mut company_id = resolve_company_id_param(&params);
        let mut company_agent_id = resolve_company_agent_id_param(&params);
        if company_id.is_none() {
            let Some(ref tid) = task_id else {
                return ToolOutput::error(
                    "company_memory_append: set company_id or HSM_COMPANY_ID, or task_id / HSM_COMPANY_TASK_ID",
                );
            };
            match resolve_from_llm_context(&self.client, &base, tid).await {
                Ok((cid, aid)) => {
                    company_id = Some(cid);
                    if company_agent_id.is_none() {
                        company_agent_id = aid;
                    }
                }
                Err(e) => return ToolOutput::error(e),
            }
        } else if company_agent_id.is_none() {
            if let Some(ref tid) = task_id {
                if let Ok((_, aid)) = resolve_from_llm_context(&self.client, &base, tid).await {
                    company_agent_id = aid;
                }
            }
        }

        let Some(company_id) = company_id else {
            return ToolOutput::error("company_memory_append: missing company_id");
        };

        let title = match params
            .get("title")
            .and_then(|v| v.as_str())
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            Some(t) => t.to_string(),
            None => return ToolOutput::error("company_memory_append: title required"),
        };
        let scope = match params
            .get("scope")
            .and_then(|v| v.as_str())
            .map(|s| s.trim().to_ascii_lowercase())
        {
            Some(s) if s == "shared" || s == "agent" => s,
            _ => return ToolOutput::error("company_memory_append: scope must be shared or agent"),
        };

        if scope == "agent" && company_agent_id.is_none() {
            return ToolOutput::error(
                "company_memory_append: scope agent requires company_agent_id or task with resolved agent",
            );
        }

        let body_text = params
            .get("body")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .trim()
            .to_string();

        let tags: Vec<String> = params
            .get("tags")
            .and_then(|v| v.as_array())
            .map(|a| {
                a.iter()
                    .filter_map(|x| x.as_str().map(|s| s.trim().to_string()))
                    .filter(|s| !s.is_empty())
                    .collect()
            })
            .unwrap_or_default();

        let source = params
            .get("source")
            .and_then(|v| v.as_str())
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string)
            .unwrap_or_else(|| "agent".to_string());

        let kind = params
            .get("kind")
            .and_then(|v| v.as_str())
            .map(|s| s.trim().to_ascii_lowercase())
            .filter(|s| s == "general" || s == "broadcast")
            .unwrap_or_else(|| "general".to_string());
        if scope == "agent" && kind == "broadcast" {
            return ToolOutput::error(
                "company_memory_append: broadcast kind is only valid for scope=shared",
            );
        }

        let post_body = if scope == "agent" {
            let Some(aid) = company_agent_id.as_deref() else {
                return ToolOutput::error(
                    "company_memory_append: scope agent requires company_agent_id or task with resolved agent",
                );
            };
            json!({
                "title": title,
                "body": body_text,
                "scope": scope,
                "company_agent_id": aid,
                "tags": tags,
                "source": source,
            })
        } else {
            json!({
                "title": title,
                "body": body_text,
                "scope": scope,
                "tags": tags,
                "source": source,
                "kind": kind,
            })
        };

        let url = format!("{base}/api/company/companies/{company_id}/memory");
        let req = apply_company_bearer(
            self.client
                .post(&url)
                .header("Content-Type", "application/json")
                .json(&post_body),
        );

        match req.send().await {
            Ok(resp) => {
                let status = resp.status();
                let text = response_text_limited(resp, MAX_COMPANY_PROVIDER_BODY_BYTES)
                    .await
                    .unwrap_or_default();
                if status.is_success() {
                    ToolOutput::success(format!("memory entry created ({})", status.as_u16()))
                        .with_metadata(json!({ "url": url, "response": text }))
                } else {
                    ToolOutput::error(format!(
                        "company_memory_append HTTP {}: {}",
                        status.as_u16(),
                        text.chars().take(600).collect::<String>()
                    ))
                }
            }
            Err(e) => ToolOutput::error(format!("company_memory_append request failed: {e}")),
        }
    }
}

/// Append human feedback on an agent run (`POST …/agent-runs/{run_id}/feedback`).
pub struct CompanyAgentRunFeedbackTool {
    client: Client,
}

impl CompanyAgentRunFeedbackTool {
    pub fn new() -> Self {
        Self {
            client: company_memory_http_client(),
        }
    }
}

impl Default for CompanyAgentRunFeedbackTool {
    fn default() -> Self {
        Self::new()
    }
}

#[async_trait::async_trait]
impl Tool for CompanyAgentRunFeedbackTool {
    fn name(&self) -> &str {
        TOOL_RUN_FEEDBACK
    }

    fn description(&self) -> &str {
        "Append feedback to an agent execution run (Nexus-style timeline). \
         POST /api/company/companies/{company_id}/agent-runs/{run_id}/feedback. \
         Provide `company_id` or `HSM_COMPANY_ID`, or `task_id` / `HSM_COMPANY_TASK_ID` to resolve company from GET …/llm-context. \
         `run_id` is required."
    }

    fn parameters_schema(&self) -> Value {
        json!({
            "type": "object",
            "properties": {
                "company_id": { "type": "string" },
                "task_id": { "type": "string", "description": "Resolves company_id via llm-context when company_id omitted." },
                "run_id": { "type": "string", "description": "Agent run UUID." },
                "body": { "type": "string", "description": "Feedback text." },
                "actor": { "type": "string", "description": "Operator or agent id (else OUROBOROS_ACTOR_ID / HSM_COMPANY_TASK_ACTOR / agent)." },
                "kind": { "type": "string", "description": "comment | correction | blocker | praise (default comment)." },
                "step_index": { "type": "integer" },
                "step_external_id": { "type": "string" }
            },
            "required": ["run_id", "body"]
        })
    }

    async fn execute(&self, params: Value) -> ToolOutput {
        let base = company_api_base();
        let mut company_id = resolve_company_id_param(&params);
        let task_id = resolve_task_id(&params);
        if company_id.is_none() {
            let Some(ref tid) = task_id else {
                return ToolOutput::error(
                    "company_run_feedback_append: set company_id or HSM_COMPANY_ID, or task_id / HSM_COMPANY_TASK_ID",
                );
            };
            match resolve_from_llm_context(&self.client, &base, tid).await {
                Ok((cid, _)) => company_id = Some(cid),
                Err(e) => return ToolOutput::error(e),
            }
        }

        let Some(company_id) = company_id else {
            return ToolOutput::error("company_run_feedback_append: missing company_id");
        };

        let run_id = match params
            .get("run_id")
            .and_then(|v| v.as_str())
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            Some(s) => s.to_string(),
            None => return ToolOutput::error("company_run_feedback_append: run_id required"),
        };

        let body_text = match params
            .get("body")
            .and_then(|v| v.as_str())
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            Some(s) => s.to_string(),
            None => return ToolOutput::error("company_run_feedback_append: body required"),
        };

        let actor = resolve_actor(&params);
        let kind = params
            .get("kind")
            .and_then(|v| v.as_str())
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty());
        let step_index = params
            .get("step_index")
            .and_then(|v| v.as_i64())
            .map(|n| n as i32);
        let step_external_id = params
            .get("step_external_id")
            .and_then(|v| v.as_str())
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string);

        let mut post_body = json!({
            "actor": actor,
            "body": body_text,
        });
        if let Some(k) = kind {
            post_body["kind"] = json!(k);
        }
        if let Some(si) = step_index {
            post_body["step_index"] = json!(si);
        }
        if let Some(se) = step_external_id {
            post_body["step_external_id"] = json!(se);
        }

        let url = format!("{base}/api/company/companies/{company_id}/agent-runs/{run_id}/feedback");
        let req = apply_company_bearer(
            self.client
                .post(&url)
                .header("Content-Type", "application/json")
                .json(&post_body),
        );

        match req.send().await {
            Ok(resp) => {
                let status = resp.status();
                let text = response_text_limited(resp, MAX_COMPANY_PROVIDER_BODY_BYTES)
                    .await
                    .unwrap_or_default();
                if status.is_success() {
                    ToolOutput::success(format!("feedback recorded ({})", status.as_u16()))
                        .with_metadata(json!({ "url": url, "response": text }))
                } else {
                    ToolOutput::error(format!(
                        "company_run_feedback_append HTTP {}: {}",
                        status.as_u16(),
                        text.chars().take(600).collect::<String>()
                    ))
                }
            }
            Err(e) => ToolOutput::error(format!("company_run_feedback_append request failed: {e}")),
        }
    }
}

/// Create a task from a run feedback event (`POST …/promote-task`).
pub struct CompanyPromoteFeedbackToTaskTool {
    client: Client,
}

impl CompanyPromoteFeedbackToTaskTool {
    pub fn new() -> Self {
        Self {
            client: company_memory_http_client(),
        }
    }
}

impl Default for CompanyPromoteFeedbackToTaskTool {
    fn default() -> Self {
        Self::new()
    }
}

#[async_trait::async_trait]
impl Tool for CompanyPromoteFeedbackToTaskTool {
    fn name(&self) -> &str {
        TOOL_PROMOTE_FEEDBACK
    }

    fn description(&self) -> &str {
        "Promote run feedback into a new Company OS task (sets spawned_task_id on the event). \
         POST /api/company/companies/{company_id}/agent-runs/{run_id}/feedback/{event_id}/promote-task. \
         Resolve `company_id` like company_run_feedback_append."
    }

    fn parameters_schema(&self) -> Value {
        json!({
            "type": "object",
            "properties": {
                "company_id": { "type": "string" },
                "task_id": { "type": "string" },
                "run_id": { "type": "string" },
                "event_id": { "type": "string", "description": "Feedback event UUID." },
                "title": { "type": "string" },
                "specification": { "type": "string" },
                "owner_persona": { "type": "string" },
                "priority": { "type": "integer" },
                "workspace_attachment_paths": { "type": "array", "items": { "type": "string" } },
                "capability_refs": { "type": "array" }
            },
            "required": ["run_id", "event_id", "title"]
        })
    }

    async fn execute(&self, params: Value) -> ToolOutput {
        let base = company_api_base();
        let mut company_id = resolve_company_id_param(&params);
        let task_id = resolve_task_id(&params);
        if company_id.is_none() {
            let Some(ref tid) = task_id else {
                return ToolOutput::error(
                    "company_promote_feedback_to_task: set company_id or HSM_COMPANY_ID, or task_id / HSM_COMPANY_TASK_ID",
                );
            };
            match resolve_from_llm_context(&self.client, &base, tid).await {
                Ok((cid, _)) => company_id = Some(cid),
                Err(e) => return ToolOutput::error(e),
            }
        }

        let Some(company_id) = company_id else {
            return ToolOutput::error("company_promote_feedback_to_task: missing company_id");
        };

        let run_id = match params
            .get("run_id")
            .and_then(|v| v.as_str())
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            Some(s) => s.to_string(),
            None => return ToolOutput::error("company_promote_feedback_to_task: run_id required"),
        };

        let event_id = match params
            .get("event_id")
            .and_then(|v| v.as_str())
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            Some(s) => s.to_string(),
            None => {
                return ToolOutput::error("company_promote_feedback_to_task: event_id required")
            }
        };

        let title = match params
            .get("title")
            .and_then(|v| v.as_str())
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            Some(s) => s.to_string(),
            None => return ToolOutput::error("company_promote_feedback_to_task: title required"),
        };

        let mut post_body = json!({ "title": title });
        if let Some(s) = params.get("specification").and_then(|v| v.as_str()) {
            if !s.trim().is_empty() {
                post_body["specification"] = json!(s);
            }
        }
        if let Some(s) = params.get("owner_persona").and_then(|v| v.as_str()) {
            if !s.trim().is_empty() {
                post_body["owner_persona"] = json!(s);
            }
        }
        if let Some(p) = params.get("priority").and_then(|v| v.as_i64()) {
            post_body["priority"] = json!(p as i32);
        }
        if let Some(a) = params
            .get("workspace_attachment_paths")
            .and_then(|v| v.as_array())
        {
            post_body["workspace_attachment_paths"] = json!(a);
        }
        if let Some(a) = params.get("capability_refs").and_then(|v| v.as_array()) {
            post_body["capability_refs"] = json!(a);
        }

        let url = format!(
            "{base}/api/company/companies/{company_id}/agent-runs/{run_id}/feedback/{event_id}/promote-task"
        );
        let req = apply_company_bearer(
            self.client
                .post(&url)
                .header("Content-Type", "application/json")
                .json(&post_body),
        );

        match req.send().await {
            Ok(resp) => {
                let status = resp.status();
                let text = response_text_limited(resp, MAX_COMPANY_PROVIDER_BODY_BYTES)
                    .await
                    .unwrap_or_default();
                if status.is_success() {
                    ToolOutput::success(format!("task created ({})", status.as_u16()))
                        .with_metadata(json!({ "url": url, "response": text }))
                } else {
                    ToolOutput::error(format!(
                        "company_promote_feedback_to_task HTTP {}: {}",
                        status.as_u16(),
                        text.chars().take(600).collect::<String>()
                    ))
                }
            }
            Err(e) => ToolOutput::error(format!(
                "company_promote_feedback_to_task request failed: {e}"
            )),
        }
    }
}

// ── company_create_task ───────────────────────────────────────────────────────

const TOOL_CREATE_TASK: &str = "company_create_task";

/// Create a new Company OS task, optionally pre-assigning it to another agent.
///
/// This is the primary inter-agent dispatch primitive: a CEO/orchestrator agent
/// can break work down and spawn subtasks for specialist agents by setting
/// `checked_out_by` to the target agent's persona slug.
pub struct CompanyCreateTaskTool {
    client: Client,
}

impl CompanyCreateTaskTool {
    pub fn new() -> Self {
        Self {
            client: company_client(),
        }
    }
}

impl Default for CompanyCreateTaskTool {
    fn default() -> Self {
        Self::new()
    }
}

#[async_trait::async_trait]
impl Tool for CompanyCreateTaskTool {
    fn name(&self) -> &str {
        TOOL_CREATE_TASK
    }

    fn description(&self) -> &str {
        "Create a new Company OS task. THIS is the correct tool whenever the request is to \
         \"create a task\", \"open a ticket\", \"triage\", \"file\", or \"queue\" work — do NOT \
         emulate it with company_update_task or a notes dump. \
         REQUIRED on every call: `title`, `due_at`, and `priority`. \
         `due_at` MUST be a concrete ISO-8601 timestamp — resolve relative deadlines \
         (\"before Friday\", \"by the deploy\", \"this week\") to an actual date-time, do not omit it. \
         `priority` MUST be an integer 0–100; an urgent / high-priority request ⇒ priority ≥ 70. \
         Use this to delegate work to another agent or queue work for the next automation cycle. \
         Set `checked_out_by` to a specific agent persona slug (e.g. 'cto-agent', \
         'marketing-agent') to pre-assign it — the server validates the slug against the team \
         roster. Leave empty for auto-dispatch. Set `parent_task_id` to link as a subtask. Set \
         `blocked_by_task_id` to declare a dependency on another task. \
         Calls POST /api/company/companies/{company_id}/tasks."
    }

    fn parameters_schema(&self) -> Value {
        json!({
            "type": "object",
            "properties": {
                "company_id": {
                    "type": "string",
                    "description": "Company UUID (or set HSM_COMPANY_ID env var)."
                },
                "title": {
                    "type": "string",
                    "description": "Short task title (required)."
                },
                "specification": {
                    "type": "string",
                    "description": "Full task specification — what the assigned agent should do."
                },
                "checked_out_by": {
                    "type": "string",
                    "description": "Agent persona slug to pre-assign this task to (e.g. 'cto-agent'). Validated against team roster. Leave empty for auto-dispatch."
                },
                "owner_persona": {
                    "type": "string",
                    "description": "DRI persona for the task (defaults to checked_out_by when omitted)."
                },
                "primary_goal_id": {
                    "type": "string",
                    "description": "Goal UUID to attach this task to. Link tasks to goals for coverage tracking."
                },
                "parent_task_id": {
                    "type": "string",
                    "description": "Parent task UUID when creating a subtask."
                },
                "blocked_by_task_id": {
                    "type": "string",
                    "description": "Task UUID that must complete before this task can start. Sets a hard dependency."
                },
                "due_at": {
                    "type": "string",
                    "description": "REQUIRED. Deadline as a concrete ISO-8601 timestamp (e.g. '2026-04-25T18:00:00Z'). Resolve relative deadlines (\"before Friday\", \"by the deploy\") to an actual date-time. Never omit."
                },
                "priority": {
                    "type": "integer",
                    "description": "REQUIRED. Task priority 0–100. Urgent / high-priority requests ⇒ priority ≥ 70. Never omit."
                },
                "capability_refs": {
                    "type": "array",
                    "description": "Array of {kind, ref} objects linking skills/SOPs/tools to this task. Used for skill-based agent routing.",
                    "items": { "type": "object" }
                },
                "source": {
                    "type": "string",
                    "description": "Flat intake source: email, dm, ticket, browser, file, api, or manual."
                },
                "source_ref": {
                    "type": "string",
                    "description": "Stable external reference for equivalence/dedupe, such as message id, ticket id, URL, file id, or API event id."
                },
                "intent": {
                    "type": "string",
                    "description": "Normalized business intent used by the TaskEnvelope and bead router."
                },
                "project_hint": {
                    "type": "string",
                    "description": "Project routing hint. Hierarchy remains a tag/view, not a nested intake swarm."
                },
                "customer_hint": {
                    "type": "string",
                    "description": "Customer routing hint, stored as customer:<value> tag for flat bead views."
                },
                "evidence_refs": {
                    "type": "array",
                    "description": "Evidence files, screenshots, documents, traces, or URLs attached to the envelope.",
                    "items": { "type": "string" }
                },
                "dedupe_keys": {
                    "type": "array",
                    "description": "Caller-provided dedupe keys. The server adds source and customer-ref keys.",
                    "items": { "type": "string" }
                },
                "tags": {
                    "type": "array",
                    "description": "Extra flat-bead tags. Use tags and typed edges instead of nested intake swarms.",
                    "items": { "type": "string" }
                },
                "actor": {
                    "type": "string",
                    "description": "Creating agent name for audit (else HSM_COMPANY_TASK_ACTOR / 'agent')."
                }
            },
            "required": ["title", "due_at", "priority"]
        })
    }

    async fn execute(&self, params: Value) -> ToolOutput {
        let mut params = params;
        inject_company_tool_defaults(&mut params);
        let company_id = match resolve_company_id_for_tool(&self.client, &params).await {
            Ok(cid) => cid,
            Err(e) => {
                return ToolOutput::error(format!(
                    "company_create_task: company_id required (param, HSM_COMPANY_ID, or task_id / HSM_COMPANY_TASK_ID): {e}"
                ));
            }
        };

        let title = match params
            .get("title")
            .and_then(|v| v.as_str())
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            Some(t) => t.to_string(),
            None => return ToolOutput::error("company_create_task: title is required"),
        };

        let actor = resolve_actor(&params);

        let mut body = json!({
            "title": title,
            "actor": actor,
        });

        if let Some(s) = params
            .get("specification")
            .and_then(|v| v.as_str())
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            body["specification"] = json!(s);
        }
        if let Some(s) = params
            .get("checked_out_by")
            .and_then(|v| v.as_str())
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            body["checked_out_by"] = json!(s);
            // Default owner_persona to checked_out_by if not explicitly set
            if params
                .get("owner_persona")
                .and_then(|v| v.as_str())
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .is_none()
            {
                body["owner_persona"] = json!(s);
            }
        }
        if let Some(s) = params
            .get("owner_persona")
            .and_then(|v| v.as_str())
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            body["owner_persona"] = json!(s);
        }
        if let Some(s) = params
            .get("primary_goal_id")
            .and_then(|v| v.as_str())
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            body["primary_goal_id"] = json!(s);
        }
        if let Some(s) = params
            .get("parent_task_id")
            .and_then(|v| v.as_str())
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            body["parent_task_id"] = json!(s);
        }
        if let Some(s) = params
            .get("blocked_by_task_id")
            .and_then(|v| v.as_str())
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            body["blocked_by_task_id"] = json!(s);
        }
        if let Some(s) = params
            .get("due_at")
            .and_then(|v| v.as_str())
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            body["due_at"] = json!(s);
        }
        if let Some(p) = params.get("priority").and_then(|v| v.as_i64()) {
            body["priority"] = json!(p.clamp(0, 100));
        }
        if let Some(refs) = params.get("capability_refs").and_then(|v| v.as_array()) {
            body["capability_refs"] = json!(refs);
        }
        for key in [
            "source",
            "source_ref",
            "intent",
            "project_hint",
            "customer_hint",
        ] {
            if let Some(s) = params
                .get(key)
                .and_then(|v| v.as_str())
                .map(str::trim)
                .filter(|s| !s.is_empty())
            {
                body[key] = json!(s);
            }
        }
        for key in ["evidence_refs", "dedupe_keys", "tags"] {
            if let Some(values) = params.get(key).and_then(|v| v.as_array()) {
                body[key] = json!(values);
            }
        }

        let base = company_api_base();
        let url = format!("{base}/api/company/companies/{company_id}/tasks");
        let req = apply_company_bearer(
            self.client
                .post(&url)
                .header("Content-Type", "application/json")
                .json(&body),
        );

        match req.send().await {
            Ok(resp) => {
                let status = resp.status();
                let text = response_text_limited(resp, MAX_COMPANY_PROVIDER_BODY_BYTES)
                    .await
                    .unwrap_or_default();
                if status.is_success() {
                    // Extract new task id for confirmation message
                    let task_id = serde_json::from_str::<Value>(&text)
                        .ok()
                        .and_then(|v| v.get("id").and_then(|i| i.as_str()).map(str::to_string))
                        .unwrap_or_else(|| "unknown".to_string());
                    ToolOutput::success(format!("task created: {task_id}"))
                        .with_metadata(json!({ "task_id": task_id, "url": url, "response": text }))
                } else {
                    ToolOutput::error(format!(
                        "company_create_task HTTP {}: {}",
                        status.as_u16(),
                        text.chars().take(600).collect::<String>()
                    ))
                }
            }
            Err(e) => ToolOutput::error(format!("company_create_task request failed: {e}")),
        }
    }
}

// ── company_update_task ───────────────────────────────────────────────────────

const TOOL_UPDATE_TASK: &str = "company_update_task";

/// Update a task's state and/or append a stigmergic context note from within a run.
///
/// Agents use this to mark subtasks done, blocked, or cancelled, and to leave
/// structured handoff notes for the next agent in the chain.
pub struct CompanyUpdateTaskTool {
    client: Client,
}

impl CompanyUpdateTaskTool {
    pub fn new() -> Self {
        Self {
            client: company_client(),
        }
    }
}

impl Default for CompanyUpdateTaskTool {
    fn default() -> Self {
        Self::new()
    }
}

#[async_trait::async_trait]
impl Tool for CompanyUpdateTaskTool {
    fn name(&self) -> &str {
        TOOL_UPDATE_TASK
    }

    fn description(&self) -> &str {
        "Update a Company OS task: change state, reassign to another agent, set a deadline, \
         declare a dependency, or append a stigmergic note. \
         Use `state=done` to mark work complete. Use `note` to leave handoff context for \
         the next agent. Use `assign_to` to hand the task off (validated against team roster). \
         Use `due_at` (ISO 8601) to set or update a deadline. Use `blocked_by_task_id` to \
         declare a blocker dependency. \
         Calls PATCH /api/company/tasks/{task_id}/state, PATCH …/sla, POST …/checkout, \
         PATCH …/blocker, and/or POST …/stigmergic-note."
    }

    fn parameters_schema(&self) -> Value {
        json!({
            "type": "object",
            "properties": {
                "task_id": {
                    "type": "string",
                    "description": "Task UUID (or set HSM_COMPANY_TASK_ID)."
                },
                "state": {
                    "type": "string",
                    "description": "New task state: open | in_progress | done | cancelled | blocked."
                },
                "assign_to": {
                    "type": "string",
                    "description": "Agent persona slug to reassign this task to (e.g. 'cto-agent'). Validated against team roster."
                },
                "due_at": {
                    "type": "string",
                    "description": "Deadline as ISO 8601 timestamp (e.g. '2026-04-25T18:00:00Z')."
                },
                "blocked_by_task_id": {
                    "type": "string",
                    "description": "Task UUID that blocks this task. Sets a dependency."
                },
                "note": {
                    "type": "string",
                    "description": "Stigmergic context note to append (shown to future agents in llm-context)."
                },
                "actor": {
                    "type": "string",
                    "description": "Agent name for audit (else HSM_COMPANY_TASK_ACTOR / 'agent')."
                }
            },
            "required": []
        })
    }

    async fn execute(&self, params: Value) -> ToolOutput {
        let Some(task_id) = resolve_task_id(&params) else {
            return ToolOutput::error(
                "company_update_task: task_id required (param or HSM_COMPANY_TASK_ID)",
            );
        };

        let actor = resolve_actor(&params);
        let base = company_api_base();
        let mut results: Vec<String> = Vec::new();
        let mut had_error = false;

        // 1. Update state — PATCH /api/company/tasks/{id}/state (not bare /tasks/{id}).
        if let Some(state) = params
            .get("state")
            .and_then(|v| v.as_str())
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            let valid_states = [
                "open",
                "in_progress",
                "done",
                "cancelled",
                "blocked",
                "closed",
                "waiting_admin",
            ];
            if !valid_states.contains(&state) {
                return ToolOutput::error(format!(
                    "company_update_task: invalid state '{}'; must be one of: {}",
                    state,
                    valid_states.join(", ")
                ));
            }

            let url = format!("{base}/api/company/tasks/{task_id}/state");
            let body = json!({ "state": state, "actor": actor });
            let req = apply_company_bearer(
                self.client
                    .patch(&url)
                    .header("Content-Type", "application/json")
                    .json(&body),
            );
            match req.send().await {
                Ok(resp) => {
                    let status = resp.status();
                    let text = response_text_limited(resp, MAX_COMPANY_PROVIDER_BODY_BYTES)
                        .await
                        .unwrap_or_default();
                    if status.is_success() {
                        results.push(format!("state → {state}"));
                    } else {
                        had_error = true;
                        results.push(format!(
                            "state update failed {}",
                            company_tool_http_error(status, &text)
                        ));
                    }
                }
                Err(e) => {
                    had_error = true;
                    results.push(format!("state update request failed: {e}"));
                }
            }
        }

        // 1b. assign_to → POST /checkout
        if let Some(agent_ref) = params
            .get("assign_to")
            .and_then(|v| v.as_str())
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            let url = format!("{base}/api/company/tasks/{task_id}/checkout");
            let body = json!({ "agent_ref": agent_ref, "ttl_sec": 3600 });
            let req = apply_company_bearer(
                self.client
                    .post(&url)
                    .header("Content-Type", "application/json")
                    .json(&body),
            );
            match req.send().await {
                Ok(resp) => {
                    let status = resp.status();
                    let text = response_text_limited(resp, MAX_COMPANY_PROVIDER_BODY_BYTES)
                        .await
                        .unwrap_or_default();
                    if status.is_success() {
                        results.push(format!("assigned → {agent_ref}"));
                    } else {
                        had_error = true;
                        results.push(format!(
                            "assign failed {}",
                            company_tool_http_error(status, &text)
                        ));
                    }
                }
                Err(e) => {
                    had_error = true;
                    results.push(format!("assign request failed: {e}"));
                }
            }
        }

        // 1c. due_at → PATCH /sla
        if let Some(due_at) = params
            .get("due_at")
            .and_then(|v| v.as_str())
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            let url = format!("{base}/api/company/tasks/{task_id}/sla");
            let body = json!({ "due_at": due_at });
            let req = apply_company_bearer(
                self.client
                    .patch(&url)
                    .header("Content-Type", "application/json")
                    .json(&body),
            );
            match req.send().await {
                Ok(resp) => {
                    let status = resp.status();
                    let text = response_text_limited(resp, MAX_COMPANY_PROVIDER_BODY_BYTES)
                        .await
                        .unwrap_or_default();
                    if status.is_success() {
                        results.push(format!("due_at → {due_at}"));
                    } else {
                        had_error = true;
                        results.push(format!(
                            "due_at update failed {}",
                            company_tool_http_error(status, &text)
                        ));
                    }
                }
                Err(e) => {
                    had_error = true;
                    results.push(format!("due_at update request failed: {e}"));
                }
            }
        }

        // 1d. blocked_by_task_id → PATCH /blocker
        if let Some(blocker_id) = params
            .get("blocked_by_task_id")
            .and_then(|v| v.as_str())
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            let url = format!("{base}/api/company/tasks/{task_id}/blocker");
            let body = json!({ "blocked_by_task_id": blocker_id, "actor": actor });
            let req = apply_company_bearer(
                self.client
                    .patch(&url)
                    .header("Content-Type", "application/json")
                    .json(&body),
            );
            match req.send().await {
                Ok(resp) => {
                    let status = resp.status();
                    let text = response_text_limited(resp, MAX_COMPANY_PROVIDER_BODY_BYTES)
                        .await
                        .unwrap_or_default();
                    if status.is_success() {
                        results.push(format!("blocked_by → {blocker_id}"));
                    } else {
                        had_error = true;
                        results.push(format!(
                            "blocker update failed {}",
                            company_tool_http_error(status, &text)
                        ));
                    }
                }
                Err(e) => {
                    had_error = true;
                    results.push(format!("blocker update request failed: {e}"));
                }
            }
        }

        // 2. Append stigmergic note if provided
        if let Some(note_text) = params
            .get("note")
            .and_then(|v| v.as_str())
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            let url = format!("{base}/api/company/tasks/{task_id}/stigmergic-note");
            let body = json!({ "text": note_text, "actor": actor });
            let req = apply_company_bearer(
                self.client
                    .post(&url)
                    .header("Content-Type", "application/json")
                    .json(&body),
            );
            match req.send().await {
                Ok(resp) => {
                    let status = resp.status();
                    let text = response_text_limited(resp, MAX_COMPANY_PROVIDER_BODY_BYTES)
                        .await
                        .unwrap_or_default();
                    if status.is_success() {
                        let n = note_text.chars().count();
                        results.push(format!("note appended ({n} chars)"));
                    } else {
                        had_error = true;
                        results.push(format!(
                            "note append failed {}",
                            company_tool_http_error(status, &text)
                        ));
                    }
                }
                Err(e) => {
                    had_error = true;
                    results.push(format!("note append request failed: {e}"));
                }
            }
        }

        if results.is_empty() {
            return ToolOutput::error(
                "company_update_task: provide at least one of: state, note, assign_to, due_at, blocked_by_task_id",
            );
        }

        let summary = results.join("; ");
        let meta = json!({ "task_id": task_id, "operations": results });
        if had_error {
            // Populate both fields so UIs that only show `error` still get the full per-op summary
            // (e.g. "note appended" when state PATCH wrongly 404'd on the old bare /tasks/{id} path).
            ToolOutput {
                success: false,
                result: summary.clone(),
                error: Some(format!("company_update_task partial: {summary}")),
                metadata: Some(meta),
            }
        } else {
            ToolOutput::success(format!("company_update_task ok: {summary}")).with_metadata(meta)
        }
    }
}

/// Format HTTP error bodies for tool output without aggressive truncation.
fn company_tool_http_error(status: reqwest::StatusCode, body: &str) -> String {
    let body = body.trim();
    if body.is_empty() {
        format!(
            "HTTP {} (empty body — check route and task_id)",
            status.as_u16()
        )
    } else if body.chars().count() > 1200 {
        format!(
            "HTTP {}: {}…",
            status.as_u16(),
            body.chars().take(1200).collect::<String>()
        )
    } else {
        format!("HTTP {}: {}", status.as_u16(), body)
    }
}

// ── Document sources (NotebookLM-style ingest + retrieval) ───────────────────

/// Ingest a workspace file into chunked, searchable company memory.
pub struct CompanyMemoryIngestFileTool {
    client: Client,
}

impl CompanyMemoryIngestFileTool {
    pub fn new() -> Self {
        Self {
            client: company_memory_http_client(),
        }
    }
}

impl Default for CompanyMemoryIngestFileTool {
    fn default() -> Self {
        Self::new()
    }
}

#[async_trait::async_trait]
impl Tool for CompanyMemoryIngestFileTool {
    fn name(&self) -> &str {
        TOOL_MEMORY_INGEST_FILE
    }

    fn description(&self) -> &str {
        "Ingest a file from the company workspace into searchable memory (chunked + embedded). \
         Like NotebookLM sources: put files under the company hsmii_home, then call this with a relative path. \
         Text: .md, .txt, .html, .json. Office: .docx/.xlsx/.pptx/.csv via OfficeMD (required on console host). \
         PDF/images: LiteParse (`lit`) when on PATH; PDF falls back to Poppler/OCR (pdf_text). \
         Optional extracted_text override for PDF. After ingest, use company_memory_search. \
         POST …/memory/ingest/file."
    }

    fn parameters_schema(&self) -> Value {
        json!({
            "type": "object",
            "properties": {
                "company_id": { "type": "string" },
                "task_id": { "type": "string" },
                "path": { "type": "string", "description": "Relative path under company workspace (e.g. docs/plan.md)." },
                "title": { "type": "string" },
                "extracted_text": { "type": "string", "description": "Optional PDF override when OCR/pdftotext is insufficient." },
                "tags": { "type": "array", "items": { "type": "string" } },
                "scope": { "type": "string", "description": "shared (default) or agent." },
                "kind": { "type": "string", "description": "general | playbook | policy_snippet | briefing (default general)." }
            },
            "required": ["path"]
        })
    }

    async fn execute(&self, params: Value) -> ToolOutput {
        let mut p = params;
        inject_company_tool_defaults(&mut p);
        let company_id = match resolve_company_id_param(&p) {
            Some(c) => c,
            None => {
                let base = company_api_base();
                let Some(tid) = resolve_task_id(&p) else {
                    return ToolOutput::error(
                        "company_memory_ingest_file: company_id or task_id required",
                    );
                };
                match resolve_from_llm_context(&self.client, &base, &tid).await {
                    Ok((cid, _)) => cid,
                    Err(e) => return ToolOutput::error(e),
                }
            }
        };
        let path = match p.get("path").and_then(|v| v.as_str()).map(str::trim) {
            Some(s) if !s.is_empty() => s.to_string(),
            _ => return ToolOutput::error("company_memory_ingest_file: path required"),
        };
        let body = json!({
            "path": path,
            "title": p.get("title"),
            "extracted_text": p.get("extracted_text"),
            "tags": p.get("tags"),
            "scope": p.get("scope").and_then(|v| v.as_str()).unwrap_or("shared"),
            "kind": p.get("kind"),
        });
        let url = format!(
            "{}/api/company/companies/{company_id}/memory/ingest/file",
            company_api_base()
        );
        let req = apply_company_bearer(self.client.post(&url).json(&body));
        match req.send().await {
            Ok(r) if r.status().is_success() => ToolOutput::success(
                response_text_limited(r, MAX_COMPANY_PROVIDER_BODY_BYTES)
                    .await
                    .unwrap_or_default(),
            ),
            Ok(r) => ToolOutput::error(format!(
                "company_memory_ingest_file HTTP {}: {}",
                r.status(),
                response_text_limited(r, MAX_COMPANY_PROVIDER_BODY_BYTES)
                    .await
                    .unwrap_or_default()
            )),
            Err(e) => ToolOutput::error(format!("company_memory_ingest_file: {e}")),
        }
    }
}

/// Ingest a web URL into searchable company memory.
pub struct CompanyMemoryIngestWebTool {
    client: Client,
}

impl CompanyMemoryIngestWebTool {
    pub fn new() -> Self {
        Self {
            client: company_memory_http_client(),
        }
    }
}

impl Default for CompanyMemoryIngestWebTool {
    fn default() -> Self {
        Self::new()
    }
}

#[async_trait::async_trait]
impl Tool for CompanyMemoryIngestWebTool {
    fn name(&self) -> &str {
        TOOL_MEMORY_INGEST_WEB
    }

    fn description(&self) -> &str {
        "Fetch a URL and ingest its text into chunked, searchable company memory (NotebookLM-style web source). \
         POST …/memory/ingest/web. Then company_memory_search in chat."
    }

    fn parameters_schema(&self) -> Value {
        json!({
            "type": "object",
            "properties": {
                "company_id": { "type": "string" },
                "task_id": { "type": "string" },
                "url": { "type": "string" },
                "title": { "type": "string" },
                "tags": { "type": "array", "items": { "type": "string" } },
                "scope": { "type": "string" }
            },
            "required": ["url"]
        })
    }

    async fn execute(&self, params: Value) -> ToolOutput {
        let mut p = params;
        inject_company_tool_defaults(&mut p);
        let company_id = match resolve_company_id_param(&p) {
            Some(c) => c,
            None => {
                let base = company_api_base();
                let Some(tid) = resolve_task_id(&p) else {
                    return ToolOutput::error(
                        "company_memory_ingest_web: company_id or task_id required",
                    );
                };
                match resolve_from_llm_context(&self.client, &base, &tid).await {
                    Ok((cid, _)) => cid,
                    Err(e) => return ToolOutput::error(e),
                }
            }
        };
        let url = match p.get("url").and_then(|v| v.as_str()).map(str::trim) {
            Some(s) if !s.is_empty() => s.to_string(),
            _ => return ToolOutput::error("company_memory_ingest_web: url required"),
        };
        let body = json!({
            "url": url,
            "title": p.get("title"),
            "tags": p.get("tags"),
            "scope": p.get("scope").and_then(|v| v.as_str()).unwrap_or("shared"),
        });
        let endpoint = format!(
            "{}/api/company/companies/{company_id}/memory/ingest/web",
            company_api_base()
        );
        let req = apply_company_bearer(self.client.post(&endpoint).json(&body));
        match req.send().await {
            Ok(r) if r.status().is_success() => ToolOutput::success(
                response_text_limited(r, MAX_COMPANY_PROVIDER_BODY_BYTES)
                    .await
                    .unwrap_or_default(),
            ),
            Ok(r) => ToolOutput::error(format!(
                "company_memory_ingest_web HTTP {}: {}",
                r.status(),
                response_text_limited(r, MAX_COMPANY_PROVIDER_BODY_BYTES)
                    .await
                    .unwrap_or_default()
            )),
            Err(e) => ToolOutput::error(format!("company_memory_ingest_web: {e}")),
        }
    }
}

/// List ingested document artifacts (status, chunks, memory link).
pub struct CompanyMemoryListArtifactsTool {
    client: Client,
}

impl CompanyMemoryListArtifactsTool {
    pub fn new() -> Self {
        Self {
            client: company_memory_http_client(),
        }
    }
}

impl Default for CompanyMemoryListArtifactsTool {
    fn default() -> Self {
        Self::new()
    }
}

#[async_trait::async_trait]
impl Tool for CompanyMemoryListArtifactsTool {
    fn name(&self) -> &str {
        TOOL_MEMORY_LIST_ARTIFACTS
    }

    fn description(&self) -> &str {
        "List document sources ingested into company memory (queued/completed/failed). \
         GET …/memory/artifacts."
    }

    fn parameters_schema(&self) -> Value {
        json!({
            "type": "object",
            "properties": {
                "company_id": { "type": "string" },
                "task_id": { "type": "string" },
                "status": { "type": "string", "description": "Optional filter: queued | processing | completed | failed." }
            }
        })
    }

    async fn execute(&self, params: Value) -> ToolOutput {
        let mut p = params;
        inject_company_tool_defaults(&mut p);
        let company_id = match resolve_company_id_param(&p) {
            Some(c) => c,
            None => {
                let base = company_api_base();
                let Some(tid) = resolve_task_id(&p) else {
                    return ToolOutput::error(
                        "company_memory_list_artifacts: company_id or task_id required",
                    );
                };
                match resolve_from_llm_context(&self.client, &base, &tid).await {
                    Ok((cid, _)) => cid,
                    Err(e) => return ToolOutput::error(e),
                }
            }
        };
        let mut url = format!(
            "{}/api/company/companies/{company_id}/memory/artifacts",
            company_api_base()
        );
        if let Some(st) = p
            .get("status")
            .and_then(|v| v.as_str())
            .filter(|s| !s.is_empty())
        {
            url.push_str(&format!("?status={}", urlencoding::encode(st)));
        }
        let req = apply_company_bearer(self.client.get(&url));
        match req.send().await {
            Ok(r) if r.status().is_success() => ToolOutput::success(
                response_text_limited(r, MAX_COMPANY_PROVIDER_BODY_BYTES)
                    .await
                    .unwrap_or_default(),
            ),
            Ok(r) => {
                ToolOutput::error(format!("company_memory_list_artifacts HTTP {}", r.status()))
            }
            Err(e) => ToolOutput::error(format!("company_memory_list_artifacts: {e}")),
        }
    }
}

// ── ColGREP workspace code search ─────────────────────────────────────────────

/// Semantic / hybrid code search over the company repo via ColGREP CLI (optional).
pub struct WorkspaceColgrepTool {
    client: Client,
}

impl WorkspaceColgrepTool {
    pub fn new() -> Self {
        Self {
            client: company_memory_http_client(),
        }
    }
}

impl Default for WorkspaceColgrepTool {
    fn default() -> Self {
        Self::new()
    }
}

#[async_trait::async_trait]
impl Tool for WorkspaceColgrepTool {
    fn name(&self) -> &str {
        TOOL_WORKSPACE_COLGREP
    }

    fn description(&self) -> &str {
        "Semantic and hybrid code search over the company's hsmii_home workspace using ColGREP \
         (tree-sitter units + ColBERT + FTS5 RRF). Prefer this over plain grep when you need \
         'where is X implemented' or cross-file behavior by meaning. Requires HSM_COLGREP_ENABLED=1 \
         and `colgrep` on PATH. Actions: search (default), init (build index), status. \
         Use company_memory_search for ingested docs/PDFs; use grep for exact literal matches only."
    }

    fn parameters_schema(&self) -> Value {
        json!({
            "type": "object",
            "properties": {
                "company_id": { "type": "string" },
                "task_id": { "type": "string" },
                "query": { "type": "string", "description": "Natural-language search (required for search)." },
                "pattern": { "type": "string", "description": "Optional regex pre-filter (colgrep -e)." },
                "action": {
                    "type": "string",
                    "enum": ["search", "init", "status"],
                    "description": "search (default), init (index hsmii_home), status."
                },
                "k": { "type": "integer", "description": "Max results (default 15)." },
                "include": { "type": "string", "description": "Glob filter e.g. *.rs or src/**/*.ts." },
                "semantic_only": { "type": "boolean" },
                "code_only": { "type": "boolean" },
                "path": { "type": "string", "description": "Relative subdir under workspace to scope search." }
            },
            "required": []
        })
    }

    async fn execute(&self, params: Value) -> ToolOutput {
        let mut p = params;
        inject_company_tool_defaults(&mut p);
        let company_id = match resolve_company_id_param(&p) {
            Some(c) => c,
            None => {
                let base = company_api_base();
                let Some(tid) = resolve_task_id(&p) else {
                    return ToolOutput::error("workspace_colgrep: company_id or task_id required");
                };
                match resolve_from_llm_context(&self.client, &base, &tid).await {
                    Ok((cid, _)) => cid,
                    Err(e) => return ToolOutput::error(e),
                }
            }
        };
        let body = json!({
            "query": p.get("query"),
            "pattern": p.get("pattern"),
            "action": p.get("action").and_then(|v| v.as_str()).unwrap_or("search"),
            "k": p.get("k").and_then(|v| v.as_u64()).unwrap_or(15),
            "include": p.get("include"),
            "semantic_only": p.get("semantic_only").and_then(|v| v.as_bool()).unwrap_or(false),
            "code_only": p.get("code_only").and_then(|v| v.as_bool()).unwrap_or(false),
            "path": p.get("path").and_then(|v| v.as_str()).unwrap_or(""),
        });
        let url = format!(
            "{}/api/company/companies/{company_id}/workspace/colgrep",
            company_api_base()
        );
        let req = apply_company_bearer(self.client.post(&url).json(&body));
        match req.send().await {
            Ok(r) if r.status().is_success() => ToolOutput::success(
                response_text_limited(r, MAX_COMPANY_PROVIDER_BODY_BYTES)
                    .await
                    .unwrap_or_default(),
            ),
            Ok(r) => ToolOutput::error(format!(
                "workspace_colgrep HTTP {}: {}",
                r.status(),
                response_text_limited(r, MAX_COMPANY_PROVIDER_BODY_BYTES)
                    .await
                    .unwrap_or_default()
            )),
            Err(e) => ToolOutput::error(format!("workspace_colgrep: {e}")),
        }
    }
}

// ── company_retrieval_program_run ────────────────────────────────────────────

/// Bounded retrieval program: compose cheap Company OS retrieval primitives and persist evidence.
pub struct CompanyRetrievalProgramRunTool {
    memory_search: CompanyMemorySearchTool,
    workspace_colgrep: WorkspaceColgrepTool,
    memory_append: CompanyMemoryAppendTool,
}

impl CompanyRetrievalProgramRunTool {
    pub fn new() -> Self {
        Self {
            memory_search: CompanyMemorySearchTool::new(),
            workspace_colgrep: WorkspaceColgrepTool::new(),
            memory_append: CompanyMemoryAppendTool::new(),
        }
    }
}

impl Default for CompanyRetrievalProgramRunTool {
    fn default() -> Self {
        Self::new()
    }
}

fn truncate_json_string(value: &Value, max_chars: usize) -> String {
    let text = serde_json::to_string_pretty(value).unwrap_or_else(|_| value.to_string());
    text.chars().take(max_chars).collect()
}

fn tool_output_value(out: &ToolOutput) -> Value {
    if let Some(meta) = out.metadata.clone() {
        if let Some(body) = meta.get("body").and_then(|v| v.as_str()) {
            return serde_json::from_str(body).unwrap_or_else(|_| json!({ "body": body }));
        }
        return meta;
    }
    serde_json::from_str(&out.result).unwrap_or_else(|_| json!({ "text": out.result }))
}

#[async_trait::async_trait]
impl Tool for CompanyRetrievalProgramRunTool {
    fn name(&self) -> &str {
        TOOL_RETRIEVAL_PROGRAM_RUN
    }

    fn description(&self) -> &str {
        "Run a bounded retrieval program for Company OS knowledge work. It composes cheap memory search and optional workspace search, then persists a shared evidence artifact. Use before finalizing research_brief, repo_diagnosis, decision_memo, or document_extract work modes when evidence is needed."
    }

    fn parameters_schema(&self) -> Value {
        json!({
            "type": "object",
            "properties": {
                "company_id": { "type": "string", "description": "Company UUID, or use task_id / HSM_COMPANY_ID." },
                "task_id": { "type": "string", "description": "Task UUID to resolve company scope." },
                "goal": { "type": "string", "description": "Retrieval goal in one sentence." },
                "work_mode": {
                    "type": "string",
                    "enum": ["research_brief", "repo_diagnosis", "decision_memo", "document_extract", "task_plan", "direct_answer"],
                    "description": "Current Company OS work mode."
                },
                "query": { "type": "string", "description": "Primary query; defaults to goal." },
                "context_key": { "type": "string", "description": "Optional company memory context partition." },
                "artifact_type": { "type": "string", "description": "Optional company memory artifact type filter." },
                "include_workspace": { "type": "boolean", "description": "Also run workspace_colgrep when true." },
                "workspace_include": { "type": "string", "description": "Optional workspace glob filter." },
                "max_evidence_items": { "type": "integer", "description": "Bound evidence items, default 6, max 12." },
                "persist": { "type": "boolean", "description": "Persist evidence artifact to shared memory, default true." }
            },
            "required": ["goal"]
        })
    }

    async fn execute(&self, params: Value) -> ToolOutput {
        let mut p = params;
        inject_company_tool_defaults(&mut p);
        let goal = p
            .get("goal")
            .and_then(|v| v.as_str())
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or("");
        if goal.is_empty() {
            return ToolOutput::error("company_retrieval_program_run: goal is required");
        }
        let query = p
            .get("query")
            .and_then(|v| v.as_str())
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or(goal);
        let work_mode = p
            .get("work_mode")
            .and_then(|v| v.as_str())
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or("research_brief");
        let max_evidence_items = p
            .get("max_evidence_items")
            .and_then(|v| v.as_u64())
            .unwrap_or(6)
            .clamp(1, 12) as usize;
        let include_workspace = p
            .get("include_workspace")
            .and_then(|v| v.as_bool())
            .unwrap_or(matches!(work_mode, "repo_diagnosis"));
        let persist = p.get("persist").and_then(|v| v.as_bool()).unwrap_or(true);

        let mut memory_params = json!({
            "company_id": p.get("company_id").cloned().unwrap_or(Value::Null),
            "task_id": p.get("task_id").cloned().unwrap_or(Value::Null),
            "mode": "shared",
            "q": query,
            "surface": "l0_l1",
            "path": "auto"
        });
        if let Some(v) = p
            .get("context_key")
            .and_then(|v| v.as_str())
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            memory_params["context_key"] = json!(v);
        }
        if let Some(v) = p
            .get("artifact_type")
            .and_then(|v| v.as_str())
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            memory_params["artifact_type"] = json!(v);
        }
        let memory_out = self.memory_search.execute(memory_params).await;
        let memory_value = tool_output_value(&memory_out);

        let workspace_value = if include_workspace {
            let mut workspace_params = json!({
                "company_id": p.get("company_id").cloned().unwrap_or(Value::Null),
                "task_id": p.get("task_id").cloned().unwrap_or(Value::Null),
                "query": query,
                "k": max_evidence_items
            });
            if let Some(v) = p
                .get("workspace_include")
                .and_then(|v| v.as_str())
                .map(str::trim)
                .filter(|s| !s.is_empty())
            {
                workspace_params["include"] = json!(v);
            }
            let out = self.workspace_colgrep.execute(workspace_params).await;
            Some(json!({
                "ok": out.success,
                "data": tool_output_value(&out),
                "error": out.error,
            }))
        } else {
            None
        };

        let artifact = json!({
            "schema_version": "1",
            "artifact_kind": "retrieval_evidence",
            "work_mode": work_mode,
            "goal": goal,
            "query": query,
            "budget": {
                "max_evidence_items": max_evidence_items,
                "include_workspace": include_workspace
            },
            "memory": {
                "ok": memory_out.success,
                "data": memory_value,
                "error": memory_out.error
            },
            "workspace": workspace_value,
            "terminal_outcome": if memory_out.success { "success" } else { "tool_error" }
        });

        let mut persisted = Value::Null;
        if persist {
            let append_params = json!({
                "company_id": p.get("company_id").cloned().unwrap_or(Value::Null),
                "task_id": p.get("task_id").cloned().unwrap_or(Value::Null),
                "scope": "shared",
                "title": format!("Retrieval evidence: {goal}"),
                "body": truncate_json_string(&artifact, 12000),
                "tags": ["artifact:briefing", "ctx:retrieval", format!("work_mode:{work_mode}")],
                "source": "company_retrieval_program_run",
                "kind": "general"
            });
            let append_out = self.memory_append.execute(append_params).await;
            persisted = json!({
                "ok": append_out.success,
                "error": append_out.error,
                "metadata": append_out.metadata,
            });
        }

        ToolOutput::success("retrieval evidence artifact ready").with_metadata(json!({
            "artifact": artifact,
            "persisted": persisted,
            "cheap_grade_hint": {
                "evidence_artifact": true,
                "work_mode": work_mode,
                "terminal_outcome": if memory_out.success { "success" } else { "tool_error" }
            }
        }))
    }
}

// ── company_snapshot_session_run ─────────────────────────────────────────────

/// Native snapshot harness primitive: capture/list/get reproducible workflow snapshots.
///
/// This intentionally stores snapshots as scoped Company OS memory artifacts first,
/// avoiding OpenHands/FastAPI dependencies while preserving replay/eval provenance.
pub struct CompanySnapshotSessionRunTool {
    memory_append: CompanyMemoryAppendTool,
    memory_search: CompanyMemorySearchTool,
}

impl CompanySnapshotSessionRunTool {
    pub fn new() -> Self {
        Self {
            memory_append: CompanyMemoryAppendTool::new(),
            memory_search: CompanyMemorySearchTool::new(),
        }
    }
}

impl Default for CompanySnapshotSessionRunTool {
    fn default() -> Self {
        Self::new()
    }
}

fn snapshot_session_id(params: &Value) -> String {
    params
        .get("session_id")
        .or_else(|| params.get("snapshot_id"))
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .unwrap_or_else(|| uuid::Uuid::new_v4().to_string())
}

fn snapshot_tags(
    params: &Value,
    session_id: &str,
    workflow: &str,
    source_system: &str,
) -> Vec<String> {
    let mut tags = vec![
        "artifact:snapshot".to_string(),
        "ctx:snapshot".to_string(),
        format!("snapshot_id:{session_id}"),
    ];
    if !workflow.is_empty() {
        tags.push(format!("workflow:{workflow}"));
    }
    if !source_system.is_empty() {
        tags.push(format!("source_system:{source_system}"));
    }
    if let Some(labels) = params.get("labels").and_then(|v| v.as_array()) {
        for label in labels {
            if let Some(s) = label.as_str().map(str::trim).filter(|s| !s.is_empty()) {
                tags.push(format!("label:{s}"));
            }
        }
    }
    tags
}

#[async_trait::async_trait]
impl Tool for CompanySnapshotSessionRunTool {
    fn name(&self) -> &str {
        TOOL_SNAPSHOT_SESSION_RUN
    }

    fn description(&self) -> &str {
        "Native Company OS snapshot harness tool. Capture, list, or get frozen workflow snapshots \
         for reproducible agent evals and GEPA/DSPy skill optimization. Stores snapshots as shared \
         Company OS memory artifacts and, when possible, the native /snapshots replay service; \
         does not depend on OpenHands or a FastAPI snapshot server."
    }

    fn parameters_schema(&self) -> Value {
        json!({
            "type": "object",
            "properties": {
                "action": {
                    "type": "string",
                    "enum": ["capture", "list", "get"],
                    "description": "capture stores a snapshot; list/get search prior snapshots."
                },
                "company_id": { "type": "string" },
                "task_id": { "type": "string" },
                "session_id": { "type": "string", "description": "Stable snapshot/session id. Generated on capture if omitted." },
                "workflow": { "type": "string", "description": "Workflow name, e.g. expense_approval or vendor_onboarding." },
                "source_system": { "type": "string", "description": "Frozen system/source name, e.g. erp_dashboard, policy_wiki, crm." },
                "uri": { "type": "string", "description": "Optional source or replay URI for this snapshot." },
                "state": { "type": "object", "description": "Structured frozen state: records, DOM summary, email/wiki data, policy rows, etc." },
                "dom_summary": { "type": "string", "description": "Optional downsampled DOM/text summary." },
                "screenshot_ref": { "type": "string", "description": "Optional screenshot/blob/file reference." },
                "golden_labels": { "type": "object", "description": "Optional human labels or expected outputs for eval/GEPA." },
                "persist_snapshot_service": { "type": "boolean", "description": "Also persist to the native /snapshots API. Default true when company_id is available." },
                "labels": { "type": "array", "items": { "type": "string" } },
                "query": { "type": "string", "description": "Search query for list/get. Defaults to workflow/session tags." },
                "limit": { "type": "integer", "description": "List limit, default 10." }
            },
            "required": ["action"]
        })
    }

    async fn execute(&self, params: Value) -> ToolOutput {
        let mut p = params;
        inject_company_tool_defaults(&mut p);
        let action = p
            .get("action")
            .and_then(|v| v.as_str())
            .map(str::trim)
            .unwrap_or("");
        let workflow = p
            .get("workflow")
            .and_then(|v| v.as_str())
            .map(str::trim)
            .unwrap_or("");
        let source_system = p
            .get("source_system")
            .and_then(|v| v.as_str())
            .map(str::trim)
            .unwrap_or("");

        match action {
            "capture" => {
                let session_id = snapshot_session_id(&p);
                let artifact = json!({
                    "schema_version": "1",
                    "artifact_kind": "workflow_snapshot",
                    "snapshot_id": session_id,
                    "workflow": workflow,
                    "source_system": source_system,
                    "uri": p.get("uri").cloned().unwrap_or(Value::Null),
                    "state": p.get("state").cloned().unwrap_or_else(|| json!({})),
                    "dom_summary": p.get("dom_summary").cloned().unwrap_or(Value::Null),
                    "screenshot_ref": p.get("screenshot_ref").cloned().unwrap_or(Value::Null),
                    "golden_labels": p.get("golden_labels").cloned().unwrap_or_else(|| json!({})),
                    "captured_at": chrono::Utc::now().to_rfc3339(),
                    "terminal_outcome": "success"
                });
                let title = if workflow.is_empty() {
                    format!("Workflow snapshot: {session_id}")
                } else {
                    format!("Workflow snapshot: {workflow} / {session_id}")
                };
                let append_params = json!({
                    "company_id": p.get("company_id").cloned().unwrap_or(Value::Null),
                    "task_id": p.get("task_id").cloned().unwrap_or(Value::Null),
                    "scope": "shared",
                    "title": title,
                    "body": truncate_json_string(&artifact, 20000),
                    "tags": snapshot_tags(&p, &session_id, workflow, source_system),
                    "source": "company_snapshot_session_run",
                    "kind": "general"
                });
                let append_out = self.memory_append.execute(append_params).await;
                let persisted = json!({
                    "ok": append_out.success,
                    "error": append_out.error,
                    "metadata": append_out.metadata,
                });
                let persist_snapshot_service = p
                    .get("persist_snapshot_service")
                    .and_then(|v| v.as_bool())
                    .unwrap_or(true);
                let mut replay_service = Value::Null;
                if persist_snapshot_service {
                    if let Some(company_id) = resolve_company_id_param(&p) {
                        let base = company_api_base();
                        let url = format!("{base}/api/company/companies/{company_id}/snapshots");
                        let body = json!({
                            "task_id": p.get("task_id").and_then(|v| v.as_str()),
                            "workflow": workflow,
                            "source_system": source_system,
                            "state": artifact.get("state").cloned().unwrap_or_else(|| json!({})),
                            "dom_summary": artifact.get("dom_summary").cloned().unwrap_or(Value::Null),
                            "screenshot_ref": artifact.get("screenshot_ref").cloned().unwrap_or(Value::Null),
                            "golden_labels": artifact.get("golden_labels").cloned().unwrap_or_else(|| json!({})),
                            "metadata": {
                                "source": "company_snapshot_session_run",
                                "snapshot_id": session_id,
                                "uri": p.get("uri").cloned().unwrap_or(Value::Null),
                            }
                        });
                        let client = company_client();
                        let rb = apply_company_bearer(client.post(&url).json(&body));
                        replay_service = match rb.send().await {
                            Ok(resp) => {
                                let status = resp.status();
                                let txt =
                                    response_text_limited(resp, MAX_COMPANY_PROVIDER_BODY_BYTES)
                                        .await
                                        .unwrap_or_default();
                                let parsed = serde_json::from_str::<Value>(&txt)
                                    .unwrap_or_else(|_| json!({"text": txt}));
                                json!({"ok": status.is_success(), "status": status.as_u16(), "response": parsed})
                            }
                            Err(e) => json!({"ok": false, "error": e.to_string()}),
                        };
                    }
                }
                ToolOutput::success("workflow snapshot captured").with_metadata(json!({
                    "artifact": artifact,
                    "persisted": persisted,
                    "replay_service": replay_service,
                    "cheap_grade_hint": {
                        "snapshot_artifact": true,
                        "terminal_outcome": if append_out.success { "success" } else { "tool_error" }
                    }
                }))
            }
            "list" | "get" => {
                let session_id = p
                    .get("session_id")
                    .or_else(|| p.get("snapshot_id"))
                    .and_then(|v| v.as_str())
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .unwrap_or("");
                let default_query = if !session_id.is_empty() {
                    format!("snapshot_id:{session_id}")
                } else if !workflow.is_empty() {
                    format!("artifact:snapshot workflow:{workflow}")
                } else {
                    "artifact:snapshot".to_string()
                };
                let query = p
                    .get("query")
                    .and_then(|v| v.as_str())
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .unwrap_or(&default_query);
                let limit = if action == "get" {
                    1
                } else {
                    p.get("limit")
                        .and_then(|v| v.as_u64())
                        .unwrap_or(10)
                        .clamp(1, 50)
                };
                let search_params = json!({
                    "company_id": p.get("company_id").cloned().unwrap_or(Value::Null),
                    "task_id": p.get("task_id").cloned().unwrap_or(Value::Null),
                    "mode": "shared",
                    "q": query,
                    "surface": "l0_l1",
                    "path": "auto",
                    "limit": limit
                });
                let out = self.memory_search.execute(search_params).await;
                ToolOutput {
                    success: out.success,
                    result: out.result,
                    error: out.error,
                    metadata: Some(json!({
                        "action": action,
                        "query": query,
                        "snapshot_id": if session_id.is_empty() { Value::Null } else { json!(session_id) },
                        "search": out.metadata,
                    })),
                }
            }
            _ => ToolOutput::error(
                "company_snapshot_session_run: action must be capture, list, or get",
            ),
        }
    }
}

// ── company_workspace_session_run ────────────────────────────────────────────

/// Create and inspect ephemeral workspace/session roots for native Company OS runs.
pub struct CompanyWorkspaceSessionRunTool;

impl CompanyWorkspaceSessionRunTool {
    pub fn new() -> Self {
        Self
    }
}

impl Default for CompanyWorkspaceSessionRunTool {
    fn default() -> Self {
        Self::new()
    }
}

fn workspace_session_root() -> std::path::PathBuf {
    env_first(&["HSM_COMPANY_EPHEMERAL_SESSION_ROOT"])
        .map(std::path::PathBuf::from)
        .unwrap_or_else(|| std::env::temp_dir().join("hsm-company-os-sessions"))
}

fn workspace_session_id(params: &Value) -> String {
    params
        .get("session_id")
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .unwrap_or_else(|| uuid::Uuid::new_v4().to_string())
}

fn workspace_session_path(session_id: &str) -> std::path::PathBuf {
    workspace_session_root().join(crate::harness::sanitize_thread_id(session_id))
}

#[async_trait::async_trait]
impl Tool for CompanyWorkspaceSessionRunTool {
    fn name(&self) -> &str {
        TOOL_WORKSPACE_SESSION_RUN
    }

    fn description(&self) -> &str {
        "Native Company OS ephemeral workspace/session runtime. Create or inspect an isolated \
         filesystem session for ReAct/tool runs, with uploads/artifacts directories and a typed \
         metadata file. Use this instead of external harness workspace services."
    }

    fn parameters_schema(&self) -> Value {
        json!({
            "type": "object",
            "properties": {
                "action": {
                    "type": "string",
                    "enum": ["create", "get", "close"],
                    "description": "create initializes a session; get reads metadata; close marks metadata closed without deleting files."
                },
                "company_id": { "type": "string" },
                "task_id": { "type": "string" },
                "session_id": { "type": "string", "description": "Stable session id. Generated on create if omitted." },
                "purpose": { "type": "string", "description": "Short reason this workspace exists." },
                "ttl_secs": { "type": "integer", "description": "Ephemeral session TTL hint. Default 3600." },
                "owner": { "type": "string", "description": "Operator or agent that owns the session." },
                "metadata": { "type": "object", "description": "Additional non-secret session metadata." }
            },
            "required": ["action"]
        })
    }

    async fn execute(&self, params: Value) -> ToolOutput {
        let mut p = params;
        inject_company_tool_defaults(&mut p);
        let action = p
            .get("action")
            .and_then(|v| v.as_str())
            .map(str::trim)
            .unwrap_or("");
        let session_id = workspace_session_id(&p);
        let root = workspace_session_path(&session_id);
        let uploads = root.join("uploads");
        let artifacts = root.join("artifacts");
        let metadata_path = root.join("session.json");

        match action {
            "create" => {
                if let Err(e) = std::fs::create_dir_all(&uploads)
                    .and_then(|_| std::fs::create_dir_all(&artifacts))
                {
                    return ToolOutput::error(format!(
                        "company_workspace_session_run create failed: {e}"
                    ));
                }
                let ttl_secs = p.get("ttl_secs").and_then(|v| v.as_u64()).unwrap_or(3600);
                let now = chrono::Utc::now();
                let meta = json!({
                    "schema": "hsm.company_os.workspace_session.v1",
                    "session_id": session_id,
                    "company_id": p.get("company_id").cloned().unwrap_or(Value::Null),
                    "task_id": p.get("task_id").cloned().unwrap_or(Value::Null),
                    "purpose": p.get("purpose").cloned().unwrap_or(Value::Null),
                    "owner": p.get("owner").cloned().unwrap_or_else(|| json!(resolve_actor(&p))),
                    "status": "open",
                    "ephemeral": true,
                    "created_at": now.to_rfc3339(),
                    "expires_at": (now + chrono::Duration::seconds(ttl_secs.min(i64::MAX as u64) as i64)).to_rfc3339(),
                    "root": root,
                    "uploads_dir": uploads,
                    "artifacts_dir": artifacts,
                    "metadata": p.get("metadata").cloned().unwrap_or_else(|| json!({})),
                });
                let bytes = match serde_json::to_vec_pretty(&meta) {
                    Ok(b) => b,
                    Err(e) => return ToolOutput::error(format!("metadata encode failed: {e}")),
                };
                if let Err(e) = std::fs::write(&metadata_path, bytes) {
                    return ToolOutput::error(format!(
                        "company_workspace_session_run metadata write failed: {e}"
                    ));
                }
                ToolOutput::success("ephemeral workspace session created")
                    .with_metadata(json!({ "session": meta, "metadata_path": metadata_path }))
            }
            "get" => match std::fs::read_to_string(&metadata_path) {
                Ok(raw) => match serde_json::from_str::<Value>(&raw) {
                    Ok(meta) => ToolOutput::success("ephemeral workspace session loaded")
                        .with_metadata(json!({ "session": meta, "metadata_path": metadata_path })),
                    Err(e) => ToolOutput::error(format!("session metadata parse failed: {e}")),
                },
                Err(e) => {
                    ToolOutput::error(format!("company_workspace_session_run get failed: {e}"))
                }
            },
            "close" => {
                let raw = match std::fs::read_to_string(&metadata_path) {
                    Ok(raw) => raw,
                    Err(e) => {
                        return ToolOutput::error(format!(
                            "company_workspace_session_run close failed: {e}"
                        ))
                    }
                };
                let mut meta: Value = match serde_json::from_str(&raw) {
                    Ok(v) => v,
                    Err(e) => {
                        return ToolOutput::error(format!("session metadata parse failed: {e}"))
                    }
                };
                if let Some(obj) = meta.as_object_mut() {
                    obj.insert("status".to_string(), json!("closed"));
                    obj.insert(
                        "closed_at".to_string(),
                        json!(chrono::Utc::now().to_rfc3339()),
                    );
                }
                let bytes = match serde_json::to_vec_pretty(&meta) {
                    Ok(b) => b,
                    Err(e) => return ToolOutput::error(format!("metadata encode failed: {e}")),
                };
                if let Err(e) = std::fs::write(&metadata_path, bytes) {
                    return ToolOutput::error(format!(
                        "company_workspace_session_run close write failed: {e}"
                    ));
                }
                ToolOutput::success("ephemeral workspace session closed")
                    .with_metadata(json!({ "session": meta, "metadata_path": metadata_path }))
            }
            _ => ToolOutput::error(
                "company_workspace_session_run: action must be create, get, or close",
            ),
        }
    }
}

// ── company_dynamic_workflow_run ─────────────────────────────────────────────

/// Native dynamic workflow planner for bounded, task-specific harnesses.
pub struct CompanyDynamicWorkflowRunTool {
    memory_append: CompanyMemoryAppendTool,
}

impl CompanyDynamicWorkflowRunTool {
    pub fn new() -> Self {
        Self {
            memory_append: CompanyMemoryAppendTool::new(),
        }
    }
}

impl Default for CompanyDynamicWorkflowRunTool {
    fn default() -> Self {
        Self::new()
    }
}

// ── company_scenario_run ────────────────────────────────────────────────────
/// Product-grade Scenario Lab tool-call surface for AgentChat and workers.
pub struct CompanyScenarioRunTool {
    client: Client,
}

impl CompanyScenarioRunTool {
    pub fn new() -> Self {
        Self {
            client: company_client(),
        }
    }
}

impl Default for CompanyScenarioRunTool {
    fn default() -> Self {
        Self::new()
    }
}

#[async_trait::async_trait]
impl Tool for CompanyScenarioRunTool {
    fn name(&self) -> &str {
        TOOL_SCENARIO_RUN
    }

    fn description(&self) -> &str {
        "Run Company OS Scenario Lab as a structured tool call. Use when the operator asks to simulate, forecast, rehearse a what-if, assess risk/capacity/demand, or compare decisions. The tool creates/updates a Beads task, writes a proof report with assumptions/data/timeline/recommendations, and returns receipt metadata."
    }

    fn parameters_schema(&self) -> Value {
        json!({
            "type": "object",
            "properties": {
                "company_id": {
                    "type": "string",
                    "description": "Company UUID. Falls back to HSM_COMPANY_ID / current Company OS scope."
                },
                "prompt": {
                    "type": "string",
                    "description": "Scenario, forecast, what-if, risk, capacity, demand, or decision question to rehearse."
                },
                "scenario_type": {
                    "type": "string",
                    "enum": ["what_if", "forecast", "risk", "capacity", "demand", "decision"],
                    "description": "Optional explicit Scenario Lab mode."
                },
                "source_task_id": {
                    "type": "string",
                    "description": "Optional task/bead UUID to attach the scenario proof to. Defaults to task_id/current task scope when available."
                },
                "task_id": {
                    "type": "string",
                    "description": "Current task UUID; used as source_task_id when source_task_id is omitted."
                },
                "create_tasks": {
                    "type": "boolean",
                    "description": "Create follow-up task beads from recommendations. Defaults to true."
                },
                "actor": {
                    "type": "string",
                    "description": "Actor/persona requesting the run."
                }
            },
            "required": ["prompt"]
        })
    }

    async fn execute(&self, params: Value) -> ToolOutput {
        let mut p = params;
        inject_company_tool_defaults(&mut p);
        let Some(company_id) = resolve_company_id_param(&p) else {
            return ToolOutput::error(
                "company_scenario_run: company_id required (param or HSM_COMPANY_ID)",
            );
        };
        let Some(prompt) = p
            .get("prompt")
            .and_then(|v| v.as_str())
            .map(str::trim)
            .filter(|s| !s.is_empty())
        else {
            return ToolOutput::error("company_scenario_run: prompt is required");
        };
        if prompt.chars().count() > 8_000 {
            return ToolOutput::error("company_scenario_run: prompt exceeds 8000 characters");
        }
        let scenario_type = p
            .get("scenario_type")
            .and_then(|v| v.as_str())
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or("decision");
        if !matches!(
            scenario_type,
            "what_if" | "forecast" | "risk" | "capacity" | "demand" | "decision"
        ) {
            return ToolOutput::error(
                "company_scenario_run: scenario_type must be what_if|forecast|risk|capacity|demand|decision",
            );
        }
        let source_task_id = p
            .get("source_task_id")
            .and_then(|v| v.as_str())
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string)
            .or_else(|| resolve_task_id(&p));
        let body = json!({
            "prompt": prompt,
            "scenario_type": scenario_type,
            "source_task_id": source_task_id,
            "created_by": resolve_actor(&p),
            "create_tasks": p.get("create_tasks").and_then(|v| v.as_bool()).unwrap_or(true)
        });
        let base = company_api_base();
        let url = format!("{base}/api/company/companies/{company_id}/scenarios/run");
        let rb = apply_company_bearer(self.client.post(&url).json(&body));
        match rb.send().await {
            Ok(resp) => {
                let status = resp.status();
                let text = match response_text_limited(resp, MAX_COMPANY_PROVIDER_BODY_BYTES).await
                {
                    Ok(text) => text,
                    Err(e) => return ToolOutput::error(format!("company_scenario_run: {e}")),
                };
                if !status.is_success() {
                    return ToolOutput::error(format!(
                        "company_scenario_run failed HTTP {}: {}",
                        status.as_u16(),
                        text
                    ));
                }
                let payload: Value = serde_json::from_str(&text).unwrap_or_else(|_| {
                    json!({
                        "raw": text
                    })
                });
                ToolOutput::success("company_scenario_run completed").with_metadata(json!({
                    "schema": "company_os.tool_call.company_scenario_run.v1",
                    "tool_name": TOOL_SCENARIO_RUN,
                    "route": "schema_tool_call",
                    "policy_reputation_gate": {
                        "effect": "database_mutation",
                        "writes": ["company_scenario_runs", "company_scenario_reports", "tasks", "governance_events"],
                        "human_approval": "delegated_to_company_os_policy_and_tool_registry",
                        "reputation": "evaluated by ToolRegistry / task llm-context when available"
                    },
                    "request": body,
                    "body": payload
                }))
            }
            Err(e) => ToolOutput::error(format!("company_scenario_run request failed: {e}")),
        }
    }
}

#[async_trait::async_trait]
impl Tool for CompanyDynamicWorkflowRunTool {
    fn name(&self) -> &str {
        TOOL_DYNAMIC_WORKFLOW_RUN
    }

    fn description(&self) -> &str {
        "Plan or record a bounded native Company OS dynamic workflow. Use this for research, \
         verification, triage, evals, migrations, or tournament-style selection when one ReAct \
         turn is likely to drift. Produces a typed workflow_plan artifact with budgets, DRI, \
         quarantine, evidence, stop conditions, and promotion gate. It does not auto-spawn swarms."
    }

    fn parameters_schema(&self) -> Value {
        json!({
            "type": "object",
            "properties": {
                "action": { "type": "string", "enum": ["plan", "record"], "description": "plan returns the artifact; record also persists it to shared Company OS memory when company_id is available." },
                "company_id": { "type": "string" },
                "task_id": { "type": "string" },
                "goal": { "type": "string", "description": "Measurable workflow goal." },
                "pattern": { "type": "string", "enum": ["classify_and_act", "fan_out_and_synthesize", "adversarial_verification", "generate_and_filter", "tournament", "loop_until_done", "triage_quarantine", "lightweight_eval"] },
                "items": { "type": "array", "items": {}, "description": "Optional work items to partition, rank, verify, or triage." },
                "rubric": { "type": "string" },
                "dri": { "type": "string", "description": "Owner/DRI for the workflow outcome." },
                "token_budget": { "type": "integer", "description": "Total token budget hint, default 10000." },
                "max_agents": { "type": "integer", "description": "Hard cap on concurrent workers/judges, default 3, max 8." },
                "max_iterations": { "type": "integer", "description": "Loop cap, default 3, max 10." },
                "requires_quarantine": { "type": "boolean", "description": "Force untrusted-input quarantine." },
                "adversarial_verification": { "type": "boolean", "description": "Require verifier/challenger step." },
                "use_ephemeral_sessions": { "type": "boolean", "description": "Recommend company_workspace_session_run for isolated scratch state." },
                "persist": { "type": "boolean", "description": "Persist as shared memory artifact. Defaults true for action=record." },
                "metadata": { "type": "object" }
            },
            "required": ["action", "goal"]
        })
    }

    async fn execute(&self, params: Value) -> ToolOutput {
        let mut p = params;
        inject_company_tool_defaults(&mut p);
        let action = p
            .get("action")
            .and_then(|v| v.as_str())
            .map(str::trim)
            .unwrap_or("");
        if action != "plan" && action != "record" {
            return ToolOutput::error(
                "company_dynamic_workflow_run: action must be plan or record",
            );
        }
        let goal = match p
            .get("goal")
            .and_then(|v| v.as_str())
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            Some(goal) => goal,
            None => return ToolOutput::error("company_dynamic_workflow_run: goal required"),
        };
        let items = p
            .get("items")
            .and_then(|v| v.as_array())
            .cloned()
            .unwrap_or_default();
        let explicit_pattern = p.get("pattern").and_then(|v| v.as_str());
        let pattern = dynamic_workflow_pattern(goal, explicit_pattern, items.len());
        let max_agents = p
            .get("max_agents")
            .and_then(|v| v.as_u64())
            .unwrap_or(3)
            .clamp(1, 8);
        let token_budget = p
            .get("token_budget")
            .and_then(|v| v.as_u64())
            .unwrap_or(10_000)
            .clamp(1_000, 100_000);
        let max_iterations = p
            .get("max_iterations")
            .and_then(|v| v.as_u64())
            .unwrap_or(3)
            .clamp(1, 10);
        let quarantine = p
            .get("requires_quarantine")
            .and_then(|v| v.as_bool())
            .unwrap_or(pattern == "triage_quarantine");
        let adversarial = p
            .get("adversarial_verification")
            .and_then(|v| v.as_bool())
            .unwrap_or(matches!(
                pattern.as_str(),
                "adversarial_verification" | "lightweight_eval" | "tournament"
            ));
        let workflow_id = uuid::Uuid::new_v4().to_string();
        let artifact = json!({
            "schema": "hsm.company_os.dynamic_workflow.v1",
            "artifact_kind": "workflow_plan",
            "workflow_id": workflow_id,
            "goal": goal,
            "pattern": pattern,
            "dri": p.get("dri").cloned().unwrap_or_else(|| json!(resolve_actor(&p))),
            "budgets": {
                "token_budget": token_budget,
                "max_agents": max_agents,
                "max_iterations": max_iterations,
                "item_count": items.len()
            },
            "runtime": {
                "default_lane": "native_react",
                "structured_concurrency": "rust_tokio_current",
                "asupersync_status": "optional_future_lane_not_dependency",
                "use_ephemeral_sessions": p.get("use_ephemeral_sessions").and_then(|v| v.as_bool()).unwrap_or(items.len() > 1),
                "snapshot_tool": "company_snapshot_session_run",
                "session_tool": "company_workspace_session_run"
            },
            "safety": {
                "quarantine_untrusted_inputs": quarantine,
                "adversarial_verification": adversarial,
                "no_auto_swarm": true,
                "human_gate_required_for_destructive_actions": true
            },
            "steps": dynamic_workflow_steps(&pattern, items.len(), adversarial),
            "stop_conditions": [
                "terminal_outcome is success, needs_human, blocked, tool_error, or timeout",
                "budget exhausted",
                "no new verified findings",
                "human gate required"
            ],
            "artifact_requirements": {
                "evidence_required": true,
                "final_schema_required": true,
                "promotion_gate": "repeated successful cheap-graded traces only"
            },
            "rubric": p.get("rubric").cloned().unwrap_or(Value::Null),
            "items": items,
            "metadata": p.get("metadata").cloned().unwrap_or_else(|| json!({})),
            "created_at": chrono::Utc::now().to_rfc3339(),
            "terminal_outcome": "success"
        });

        let persist = p
            .get("persist")
            .and_then(|v| v.as_bool())
            .unwrap_or(action == "record");
        let mut persisted = Value::Null;
        if persist {
            let append_params = json!({
                "company_id": p.get("company_id").cloned().unwrap_or(Value::Null),
                "task_id": p.get("task_id").cloned().unwrap_or(Value::Null),
                "scope": "shared",
                "title": format!("Dynamic workflow plan: {goal}"),
                "body": truncate_json_string(&artifact, 20000),
                "tags": ["artifact:workflow_plan", "ctx:dynamic_workflow", format!("workflow_pattern:{pattern}")],
                "source": "company_dynamic_workflow_run",
                "kind": "general"
            });
            let append_out = self.memory_append.execute(append_params).await;
            persisted = json!({
                "ok": append_out.success,
                "error": append_out.error,
                "metadata": append_out.metadata,
            });
        }

        ToolOutput::success("dynamic workflow artifact ready").with_metadata(json!({
            "artifact": artifact,
            "persisted": persisted,
            "cheap_grade_hint": {
                "workflow_artifact": true,
                "pattern": pattern,
                "terminal_outcome": "success"
            }
        }))
    }
}

// ── company_browser_snapshot_capture ─────────────────────────────────────────

/// Browser snapshot shim client. The actual browser can be a Rust sidecar
/// using `headless_chrome`, `fantoccini`, or a provider-compatible wrapper.
pub struct CompanyBrowserSnapshotCaptureTool {
    client: Client,
}

impl CompanyBrowserSnapshotCaptureTool {
    pub fn new() -> Self {
        Self {
            client: company_client(),
        }
    }
}

impl Default for CompanyBrowserSnapshotCaptureTool {
    fn default() -> Self {
        Self::new()
    }
}

fn browser_shim_url() -> Option<String> {
    env_first(&["HSM_BROWSER_SHIM_URL", "HSM_HEADLESS_BROWSER_SHIM_URL"])
        .map(|s| s.trim_end_matches('/').to_string())
}

#[async_trait::async_trait]
impl Tool for CompanyBrowserSnapshotCaptureTool {
    fn name(&self) -> &str {
        TOOL_BROWSER_SNAPSHOT_CAPTURE
    }

    fn description(&self) -> &str {
        "Capture a browser/workflow snapshot through a configured Rust browser shim \
         (headless_chrome/fantoccini-compatible sidecar) and optionally persist it \
         to the native Company OS snapshot service with hash/version metadata."
    }

    fn parameters_schema(&self) -> Value {
        json!({
            "type": "object",
            "properties": {
                "company_id": { "type": "string" },
                "task_id": { "type": "string" },
                "run_id": { "type": "string" },
                "url": { "type": "string", "description": "Page or replay URL to capture." },
                "workflow": { "type": "string" },
                "source_system": { "type": "string", "description": "Defaults to browser_shim." },
                "browser": { "type": "string", "description": "chromium/firefox/webkit hint for the shim." },
                "wait_ms": { "type": "integer" },
                "metadata": { "type": "object" },
                "persist": { "type": "boolean", "description": "Persist to /snapshots. Default true." }
            },
            "required": ["url"]
        })
    }

    async fn execute(&self, params: Value) -> ToolOutput {
        let mut p = params;
        inject_company_tool_defaults(&mut p);
        let Some(shim) = browser_shim_url() else {
            return ToolOutput::error(
                "company_browser_snapshot_capture: set HSM_BROWSER_SHIM_URL to a headless_chrome/fantoccini-compatible Rust shim",
            );
        };
        let Some(url) = p
            .get("url")
            .and_then(|v| v.as_str())
            .map(str::trim)
            .filter(|s| !s.is_empty())
        else {
            return ToolOutput::error("company_browser_snapshot_capture: url required");
        };
        let workflow = p
            .get("workflow")
            .and_then(|v| v.as_str())
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or("browser_capture");
        let source_system = p
            .get("source_system")
            .and_then(|v| v.as_str())
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or("browser_shim");
        let capture_payload = json!({
            "url": url,
            "workflow": workflow,
            "browser": p.get("browser").cloned().unwrap_or_else(|| json!("chromium")),
            "wait_ms": p.get("wait_ms").cloned().unwrap_or_else(|| json!(1000)),
            "metadata": p.get("metadata").cloned().unwrap_or_else(|| json!({})),
        });
        let capture_url = format!("{shim}/capture");
        let resp = match self
            .client
            .post(&capture_url)
            .json(&capture_payload)
            .send()
            .await
        {
            Ok(resp) => resp,
            Err(e) => return ToolOutput::error(format!("browser shim request failed: {e}")),
        };
        let status = resp.status();
        let text = response_text_limited(resp, MAX_COMPANY_PROVIDER_BODY_BYTES)
            .await
            .unwrap_or_default();
        let captured =
            serde_json::from_str::<Value>(&text).unwrap_or_else(|_| json!({ "text": text }));
        if !status.is_success() {
            return ToolOutput::error(format!(
                "browser shim HTTP {}: {}",
                status.as_u16(),
                truncate_json_string(&captured, 1200)
            ));
        }
        let artifact = json!({
            "schema": "hsm.company_os.browser_snapshot.v1",
            "artifact_kind": "browser_snapshot",
            "workflow": workflow,
            "source_system": source_system,
            "uri": url,
            "state": captured.get("state").cloned().unwrap_or_else(|| captured.clone()),
            "dom_summary": captured.get("dom_summary").cloned().unwrap_or(Value::Null),
            "screenshot_ref": captured.get("screenshot_ref").cloned().unwrap_or(Value::Null),
            "captured_at": chrono::Utc::now().to_rfc3339(),
            "terminal_outcome": "success"
        });
        let persist = p.get("persist").and_then(|v| v.as_bool()).unwrap_or(true);
        let mut persisted = Value::Null;
        if persist {
            if let Some(company_id) = resolve_company_id_param(&p) {
                let base = company_api_base();
                let snapshot_url = format!("{base}/api/company/companies/{company_id}/snapshots");
                let body = json!({
                    "task_id": p.get("task_id").and_then(|v| v.as_str()),
                    "run_id": p.get("run_id").and_then(|v| v.as_str()),
                    "workflow": workflow,
                    "source_system": source_system,
                    "state": artifact.get("state").cloned().unwrap_or_else(|| json!({})),
                    "dom_summary": artifact.get("dom_summary").cloned().unwrap_or(Value::Null),
                    "screenshot_ref": artifact.get("screenshot_ref").cloned().unwrap_or(Value::Null),
                    "metadata": {
                        "source": "company_browser_snapshot_capture",
                        "uri": url,
                    }
                });
                let rb = apply_company_bearer(self.client.post(&snapshot_url).json(&body));
                persisted = match rb.send().await {
                    Ok(resp) => {
                        let status = resp.status();
                        let txt = response_text_limited(resp, MAX_COMPANY_PROVIDER_BODY_BYTES)
                            .await
                            .unwrap_or_default();
                        let parsed = serde_json::from_str::<Value>(&txt)
                            .unwrap_or_else(|_| json!({"text": txt}));
                        json!({"ok": status.is_success(), "status": status.as_u16(), "response": parsed})
                    }
                    Err(e) => json!({"ok": false, "error": e.to_string()}),
                };
            }
        }
        ToolOutput::success("browser snapshot captured").with_metadata(json!({
            "artifact": artifact,
            "persisted": persisted,
        }))
    }
}

// ── company_tools_batch ───────────────────────────────────────────────────────

const TOOL_BATCH: &str = "company_tools_batch";

/// Fan out multiple independent Company OS tool calls in a single LLM round-trip.
///
/// Holds its own internal instances of every company tool so it can dispatch
/// to them without going through the outer ToolRegistry (which would create a
/// circular dependency).  All calls are executed concurrently by default;
/// pass `mode = "sequential"` to run them in order and stop on the first error.
pub struct CompanyToolsBatchTool {
    tools: HashMap<String, Arc<dyn super::Tool>>,
}

impl CompanyToolsBatchTool {
    pub fn new() -> Self {
        let mut tools: HashMap<String, Arc<dyn super::Tool>> = HashMap::new();
        let mut ins = |t: Arc<dyn super::Tool>| {
            tools.insert(t.name().to_string(), t);
        };
        ins(Arc::new(CompanyToolDiscoverTool::new()));
        ins(Arc::new(CompanyIntegrationDiscoverTool::new()));
        ins(Arc::new(CompanyToolDescribeTool::new()));
        ins(Arc::new(CompanyToolCallTool::new()));
        ins(Arc::new(CompanyWebSearchTool::new()));
        ins(Arc::new(CompanyWebExtractTool::new()));
        ins(Arc::new(CompanyMemorySearchTool::new()));
        ins(Arc::new(CompanyMemoryAppendTool::new()));
        ins(Arc::new(CompanyMemoryIngestFileTool::new()));
        ins(Arc::new(CompanyMemoryIngestWebTool::new()));
        ins(Arc::new(CompanyMemoryListArtifactsTool::new()));
        ins(Arc::new(WorkspaceColgrepTool::new()));
        ins(Arc::new(CompanyRetrievalProgramRunTool::new()));
        ins(Arc::new(CompanySnapshotSessionRunTool::new()));
        ins(Arc::new(CompanyWorkspaceSessionRunTool::new()));
        ins(Arc::new(CompanyDynamicWorkflowRunTool::new()));
        ins(Arc::new(CompanyScenarioRunTool::new()));
        ins(Arc::new(CompanyBrowserSnapshotCaptureTool::new()));
        ins(Arc::new(CompanyListTasksTool::new()));
        ins(Arc::new(CompanyCreateTaskTool::new()));
        ins(Arc::new(CompanyUpdateTaskTool::new()));
        ins(Arc::new(CompanyTaskRequiresHumanTool::new()));
        ins(Arc::new(CompanyAgentRunFeedbackTool::new()));
        ins(Arc::new(CompanyPromoteFeedbackToTaskTool::new()));
        Self { tools }
    }
}

impl Default for CompanyToolsBatchTool {
    fn default() -> Self {
        Self::new()
    }
}

#[async_trait::async_trait]
impl super::Tool for CompanyToolsBatchTool {
    fn name(&self) -> &str {
        TOOL_BATCH
    }

    fn description(&self) -> &str {
        "Execute multiple independent Company OS tool calls in a single round-trip instead \
         of sequential individual calls. Use when you already know all inputs and the results \
         are not interdependent. All calls run concurrently by default (mode=parallel). \
         Set mode=sequential to run in order and stop on the first error. \
         Supported tools: company_tool_discover, company_integration_discover, company_tool_describe, company_tool_call, \
         company_web_search, company_web_extract, company_memory_search, company_memory_append, company_memory_ingest_file, company_memory_ingest_web, \
         company_memory_list_artifacts, workspace_colgrep, company_retrieval_program_run, company_snapshot_session_run, company_workspace_session_run, company_dynamic_workflow_run, company_browser_snapshot_capture, company_list_tasks, company_create_task, \
         company_update_task, company_task_requires_human, company_run_feedback_append, \
         company_promote_feedback_to_task. Returns a JSON array of {id, tool, ok, result} objects."
    }

    fn parameters_schema(&self) -> Value {
        json!({
            "type": "object",
            "properties": {
                "calls": {
                    "type": "array",
                    "description": "Tool calls to execute (minimum 2, maximum 20).",
                    "minItems": 2,
                    "maxItems": 20,
                    "items": {
                        "type": "object",
                        "properties": {
                            "id": {
                                "type": "string",
                                "description": "Optional label for this result in output (defaults to tool[index])."
                            },
                            "tool": {
                                "type": "string",
                                "description": "Company OS tool name to invoke."
                            },
                            "params": {
                                "type": "object",
                                "description": "Parameters to pass to the tool."
                            }
                        },
                        "required": ["tool", "params"]
                    }
                },
                "mode": {
                    "type": "string",
                    "enum": ["parallel", "sequential"],
                    "description": "parallel (default): all calls run concurrently. sequential: run in order, stop on first error."
                }
            },
            "required": ["calls"]
        })
    }

    async fn execute(&self, params: Value) -> super::ToolOutput {
        let calls = match params.get("calls").and_then(|v| v.as_array()) {
            Some(c) if !c.is_empty() => c.clone(),
            Some(_) => {
                return super::ToolOutput::error("company_tools_batch: calls array is empty")
            }
            None => return super::ToolOutput::error("company_tools_batch: calls is required"),
        };

        if calls.len() > 20 {
            return super::ToolOutput::error("company_tools_batch: max 20 calls per batch");
        }

        let sequential = params
            .get("mode")
            .and_then(|v| v.as_str())
            .map(|s| s == "sequential")
            .unwrap_or(false);

        struct ResolvedCall {
            id: String,
            tool_name: String,
            tool: Arc<dyn super::Tool>,
            call_params: Value,
        }

        let mut resolved: Vec<ResolvedCall> = Vec::with_capacity(calls.len());
        for (i, call) in calls.iter().enumerate() {
            let tool_name = match call
                .get("tool")
                .and_then(|v| v.as_str())
                .map(str::trim)
                .filter(|s| !s.is_empty())
            {
                Some(n) => n.to_string(),
                None => {
                    return super::ToolOutput::error(format!(
                        "company_tools_batch: calls[{i}] missing tool name"
                    ))
                }
            };
            let tool = match self.tools.get(&tool_name) {
                Some(t) => t.clone(),
                None => {
                    let mut names: Vec<&str> = self.tools.keys().map(|s| s.as_str()).collect();
                    names.sort();
                    return super::ToolOutput::error(format!(
                        "company_tools_batch: calls[{i}] unknown tool '{tool_name}'. \
                         Supported: {}",
                        names.join(", ")
                    ));
                }
            };
            let call_params = call.get("params").cloned().unwrap_or_else(|| json!({}));
            let id = call
                .get("id")
                .and_then(|v| v.as_str())
                .filter(|s| !s.is_empty())
                .map(str::to_string)
                .unwrap_or_else(|| format!("{tool_name}[{i}]"));
            resolved.push(ResolvedCall {
                id,
                tool_name,
                tool,
                call_params,
            });
        }

        let results: Vec<Value> = if sequential {
            let mut out = Vec::with_capacity(resolved.len());
            for c in &resolved {
                let params = prepare_company_tool_params(&c.tool_name, c.call_params.clone());
                let result = c.tool.execute(params).await;
                let ok = result.success;
                out.push(json!({
                    "id": c.id,
                    "tool": c.tool_name,
                    "ok": ok,
                    "result": if ok {
                        result.result
                    } else {
                        result.error.unwrap_or_default()
                    }
                }));
                if !ok {
                    break;
                }
            }
            out
        } else {
            let futs: Vec<_> = resolved
                .iter()
                .map(|c| {
                    let tool = c.tool.clone();
                    let p = prepare_company_tool_params(&c.tool_name, c.call_params.clone());
                    async move { tool.execute(p).await }
                })
                .collect();
            let outputs = futures::future::join_all(futs).await;
            resolved
                .iter()
                .zip(outputs)
                .map(|(c, result)| {
                    let ok = result.success;
                    json!({
                        "id": c.id,
                        "tool": c.tool_name,
                        "ok": ok,
                        "result": if ok {
                            result.result
                        } else {
                            result.error.unwrap_or_default()
                        }
                    })
                })
                .collect()
        };

        let body = serde_json::to_string_pretty(&results).unwrap_or_else(|_| "[]".into());
        // Always return success so the LLM sees the full result array even on partial failure.
        // Individual call errors are surfaced via ok=false in each entry.
        super::ToolOutput::success(body)
            .with_metadata(json!({ "call_count": calls.len(), "mode": if sequential { "sequential" } else { "parallel" } }))
    }
}

// ── company_list_tasks ────────────────────────────────────────────────────────

const TOOL_LIST_TASKS: &str = "company_list_tasks";

/// List tasks for situational awareness — what's open, what's in-progress, what's done.
pub struct CompanyListTasksTool {
    client: Client,
}

impl CompanyListTasksTool {
    pub fn new() -> Self {
        Self {
            client: company_client(),
        }
    }
}

impl Default for CompanyListTasksTool {
    fn default() -> Self {
        Self::new()
    }
}

#[async_trait::async_trait]
impl Tool for CompanyListTasksTool {
    fn name(&self) -> &str {
        TOOL_LIST_TASKS
    }

    fn description(&self) -> &str {
        "List Company OS tasks for situational awareness. Filter by state and/or agent. \
         Use to check what work is pending, who owns what, and whether subtasks you \
         created have been picked up. \
         Calls GET /api/company/companies/{company_id}/tasks."
    }

    fn parameters_schema(&self) -> Value {
        json!({
            "type": "object",
            "properties": {
                "company_id": {
                    "type": "string",
                    "description": "Company UUID (or set HSM_COMPANY_ID)."
                },
                "state": {
                    "type": "string",
                    "description": "Filter by state: open | in_progress | done | cancelled | blocked. Omit for all."
                },
                "checked_out_by": {
                    "type": "string",
                    "description": "Filter to tasks assigned to a specific agent persona slug."
                },
                "limit": {
                    "type": "integer",
                    "description": "Max results (default 20, max 100)."
                }
            },
            "required": []
        })
    }

    async fn execute(&self, params: Value) -> ToolOutput {
        let Some(company_id) = resolve_company_id_param(&params) else {
            return ToolOutput::error(
                "company_list_tasks: company_id required (param or HSM_COMPANY_ID)",
            );
        };

        let base = company_api_base();
        let url = format!("{base}/api/company/companies/{company_id}/tasks");

        let mut query: Vec<(&str, String)> = Vec::new();
        if let Some(s) = params
            .get("state")
            .and_then(|v| v.as_str())
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            query.push(("state", s.to_string()));
        }
        if let Some(s) = params
            .get("checked_out_by")
            .and_then(|v| v.as_str())
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            query.push(("checked_out_by", s.to_string()));
        }
        let limit = params
            .get("limit")
            .and_then(|v| v.as_i64())
            .unwrap_or(20)
            .clamp(1, 100);
        query.push(("limit", limit.to_string()));

        let mut rb = apply_company_bearer(self.client.get(&url));
        for (k, v) in &query {
            rb = rb.query(&[(k, v.as_str())]);
        }

        match rb.send().await {
            Ok(resp) => {
                let status = resp.status();
                let text = response_text_limited(resp, MAX_COMPANY_PROVIDER_BODY_BYTES)
                    .await
                    .unwrap_or_default();
                if status.is_success() {
                    // Summarise compactly so we don't blow the context window
                    let summary = match serde_json::from_str::<Value>(&text) {
                        Ok(Value::Array(arr)) => {
                            let lines: Vec<String> = arr
                                .iter()
                                .filter_map(|t| {
                                    let id = t.get("id")?.as_str()?;
                                    let title = t.get("title")?.as_str().unwrap_or("(no title)");
                                    let state = t.get("state")?.as_str().unwrap_or("?");
                                    let agent = t
                                        .get("checked_out_by")
                                        .and_then(|v| v.as_str())
                                        .filter(|s| !s.is_empty())
                                        .unwrap_or("unassigned");
                                    Some(format!("[{state}] {title} | agent={agent} | id={id}"))
                                })
                                .collect();
                            if lines.is_empty() {
                                "(no tasks match filter)".to_string()
                            } else {
                                lines.join("\n")
                            }
                        }
                        _ => text.chars().take(12_000).collect::<String>(),
                    };
                    ToolOutput::success(summary).with_metadata(json!({ "company_id": company_id }))
                } else {
                    ToolOutput::error(format!(
                        "company_list_tasks HTTP {}: {}",
                        status.as_u16(),
                        text.chars().take(600).collect::<String>()
                    ))
                }
            }
            Err(e) => ToolOutput::error(format!("company_list_tasks request failed: {e}")),
        }
    }
}

#[cfg(test)]
mod company_tool_scope_tests {
    use super::*;
    use serde_json::json;
    use std::sync::{Mutex, OnceLock};

    fn env_lock() -> &'static Mutex<()> {
        static LOCK: OnceLock<Mutex<()>> = OnceLock::new();
        LOCK.get_or_init(|| Mutex::new(()))
    }

    #[test]
    fn inject_company_tool_defaults_from_scope() {
        let _guard = CompanyToolScopeGuard::enter(
            "11111111-1111-1111-1111-111111111111",
            "22222222-2222-2222-2222-222222222222",
        );
        let mut params = json!({
            "title": "Investigate build failure",
            "priority": 80,
            "due_at": "2026-05-22T17:00:00Z"
        });
        inject_company_tool_defaults(&mut params);
        assert_eq!(
            params.get("company_id").and_then(|v| v.as_str()),
            Some("11111111-1111-1111-1111-111111111111")
        );
        assert_eq!(
            params.get("task_id").and_then(|v| v.as_str()),
            Some("22222222-2222-2222-2222-222222222222")
        );
    }

    #[tokio::test]
    async fn workspace_session_create_get_close_round_trip() {
        let _guard = env_lock().lock().expect("env lock");
        let dir = tempfile::tempdir().expect("tempdir");
        std::env::set_var("HSM_COMPANY_EPHEMERAL_SESSION_ROOT", dir.path());
        let tool = CompanyWorkspaceSessionRunTool::new();
        let created = tool
            .execute(json!({
                "action": "create",
                "session_id": "unit-session",
                "purpose": "test",
                "ttl_secs": 60
            }))
            .await;
        assert!(created.success, "{created:?}");
        let meta = created.metadata.as_ref().expect("metadata");
        let session = meta.get("session").expect("session");
        assert_eq!(session.get("status").and_then(|v| v.as_str()), Some("open"));
        assert_eq!(
            session.get("schema").and_then(|v| v.as_str()),
            Some("hsm.company_os.workspace_session.v1")
        );

        let loaded = tool
            .execute(json!({"action": "get", "session_id": "unit-session"}))
            .await;
        assert!(loaded.success, "{loaded:?}");

        let closed = tool
            .execute(json!({"action": "close", "session_id": "unit-session"}))
            .await;
        assert!(closed.success, "{closed:?}");
        let closed_meta = closed.metadata.as_ref().expect("closed metadata");
        assert_eq!(
            closed_meta
                .get("session")
                .and_then(|s| s.get("status"))
                .and_then(|v| v.as_str()),
            Some("closed")
        );
        std::env::remove_var("HSM_COMPANY_EPHEMERAL_SESSION_ROOT");
    }

    #[tokio::test]
    async fn dynamic_workflow_plan_returns_typed_artifact() {
        let tool = CompanyDynamicWorkflowRunTool::new();
        let out = tool
            .execute(json!({
                "action": "plan",
                "goal": "Verify every factual claim in the launch report against source evidence",
                "items": ["claim one", "claim two"],
                "persist": false
            }))
            .await;
        assert!(out.success, "{out:?}");
        let artifact = out
            .metadata
            .as_ref()
            .and_then(|m| m.get("artifact"))
            .expect("artifact");
        assert_eq!(
            artifact.get("schema").and_then(|v| v.as_str()),
            Some("hsm.company_os.dynamic_workflow.v1")
        );
        assert_eq!(
            artifact.get("pattern").and_then(|v| v.as_str()),
            Some("adversarial_verification")
        );
        assert_eq!(
            artifact
                .get("safety")
                .and_then(|v| v.get("no_auto_swarm"))
                .and_then(|v| v.as_bool()),
            Some(true)
        );
    }
}
