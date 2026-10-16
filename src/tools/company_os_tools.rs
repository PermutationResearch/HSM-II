//! Company OS HTTP helpers for agent runtimes (human inbox / escalation, memory pool).

use reqwest::Client;
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, HashMap};
use std::path::PathBuf;
use std::process::Stdio;
use std::sync::Arc;
use std::time::Duration;
use tokio::process::Command;

use super::{Tool, ToolOutput};
use crate::company_os::adaptive_retrieval::{
    build_adaptive_retrieval_plan, AdaptiveRetrievalRequest, RetrievalIntent,
};
use crate::company_os::dynamic_workflow::{
    build_dynamic_workflow_plan_v1, DynamicWorkflowPlanRequest,
};
use crate::company_os::research_workflow::{
    claim_is_extractively_supported, CancellationToken as ResearchCancellationToken, Citation,
    CitationVerdict, EvidenceArtifact, EvidenceRef, ResearchBudget, ResearchPlan, ResearchStep,
    ResearchStepKind, ResearchWorkflowExecutor, StepBudget, TerminalOutcome, WorkerFailure,
};
use crate::company_os::searxng::{
    format_searxng_results, normalize_searxng_categories, search_searxng, searxng_client,
    MAX_SEARXNG_PAGES, MAX_SEARXNG_RESULTS,
};
use crate::tools::company_web_extract::CompanyWebExtractTool;
use crate::tools::security::validate_outbound_url;
use crate::tools::web_search::WebSearchTool;

use super::company_papercut::CompanyPapercutTool;
pub use super::company_tool_http::with_company_tool_scope;
use super::company_tool_http::{
    apply_company_api_auth_values, company_client, company_memory_http_client, nonempty_env_value,
    resolve_company_principal, resolve_from_llm_context, resolve_task_id, response_text_limited,
    scope_company_id, scope_task_id,
};
pub(crate) use super::company_tool_http::{
    apply_company_bearer, company_api_base, resolve_company_id_param,
};

mod control_v2;
pub use control_v2::CompanyOperatingContextTool;

pub(crate) fn validate_company_tool_params_before_checkpoint(
    tool_name: &str,
    params: &Value,
) -> Result<(), String> {
    match tool_name {
        "company_operating_context" => control_v2::validate_scope_parameters(params),
        _ => Ok(()),
    }
}

const MAX_COMPANY_PROVIDER_BODY_BYTES: usize = 4 * 1024 * 1024;

async fn bind_worker_lease_assertion(
    request: reqwest::RequestBuilder,
) -> Result<reqwest::RequestBuilder, String> {
    let Some(context) = crate::company_os::worker_environment_lease::current_context() else {
        return Ok(request);
    };
    context.validate_active().await?;
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_err(|_| "system clock is before Unix epoch".to_owned())?
        .as_secs() as i64;
    let assertion =
        crate::company_os::run_capability_grant::issue_worker_lease_assertion(&context.owner, now)?;
    Ok(request.header("x-hsm-worker-lease", assertion))
}

tokio::task_local! {
    /// Boundary-verified principal for the current async tool turn.  Unlike
    /// the legacy environment fallback this cannot bleed between concurrent
    /// workers in one process.
    static COMPANY_TOOL_PRINCIPAL: Option<crate::harness::PrincipalRef>;
    static COMPANY_RESEARCH_CANCELLATION: ResearchCancellationToken;
}

/// Bind a verified principal to one async tool turn.  The principal reference
/// contains no bearer credential; it is safe to carry through registry/tool
/// dispatch and is used to derive immutable governance attribution.
pub async fn with_company_tool_principal<F>(
    principal: Option<crate::harness::PrincipalRef>,
    future: F,
) -> F::Output
where
    F: std::future::Future,
{
    COMPANY_TOOL_PRINCIPAL.scope(principal, future).await
}

/// Bind caller-owned cancellation to research tool calls made by one async turn.
pub(crate) async fn with_company_research_cancellation<F>(
    cancellation: ResearchCancellationToken,
    future: F,
) -> F::Output
where
    F: std::future::Future,
{
    COMPANY_RESEARCH_CANCELLATION
        .scope(cancellation, future)
        .await
}

/// `None` means no caller bound a cancellation scope. Research fails closed
/// on that instead of fabricating an orphan token nobody can cancel.
fn research_cancellation_for_call() -> Option<ResearchCancellationToken> {
    COMPANY_RESEARCH_CANCELLATION.try_with(Clone::clone).ok()
}

#[cfg(test)]
pub(crate) fn research_cancellation_for_test() -> Option<ResearchCancellationToken> {
    research_cancellation_for_call()
}

pub(crate) fn scope_principal() -> Option<crate::harness::PrincipalRef> {
    COMPANY_TOOL_PRINCIPAL.try_with(Clone::clone).ok().flatten()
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

const TOOL_REQUIRES_HUMAN: &str = "company_task_requires_human";
const TOOL_WEB_SEARCH: &str = "company_web_search";
const TOOL_WEB_RUN: &str = "company_web_run";
const TOOL_MEMORY_SEARCH: &str = "company_memory_search";
const TOOL_MEMORY_APPEND: &str = "company_memory_append";
const TOOL_MEMORY_CONSOLIDATE: &str = "company_memory_consolidate";
const TOOL_MEMORY_INGEST_FILE: &str = "company_memory_ingest_file";
const TOOL_MEMORY_INGEST_WEB: &str = "company_memory_ingest_web";
const TOOL_MEMORY_LIST_ARTIFACTS: &str = "company_memory_list_artifacts";
const TOOL_PERSONA_SIDECAR_STATUS: &str = "company_persona_sidecar_status";
const TOOL_BEADS_INSIGHT: &str = "company_beads_insight";
const TOOL_WORKSPACE_COLGREP: &str = "workspace_colgrep";
const TOOL_RUN_FEEDBACK: &str = "company_run_feedback_append";
const TOOL_PROMOTE_FEEDBACK: &str = "company_promote_feedback_to_task";
const TOOL_CATALOG_DISCOVER: &str = "company_tool_discover";
const TOOL_INTEGRATION_DISCOVER: &str = "company_integration_discover";
const TOOL_INTEGRATION_IMPORT: &str = "company_integration_import";
const TOOL_CATALOG_DESCRIBE: &str = "company_tool_describe";
const TOOL_CATALOG_CALL: &str = "company_tool_call";
const TOOL_CONTEXT_RESOLVE: &str = "company_context_resolve";
const TOOL_BASELAYER_SESSION: &str = "baselayer_browser_session";
const TOOL_RETRIEVAL_PROGRAM_RUN: &str = "company_retrieval_program_run";
const TOOL_SNAPSHOT_SESSION_RUN: &str = "company_snapshot_session_run";
const TOOL_WORKSPACE_SESSION_RUN: &str = "company_workspace_session_run";
const TOOL_DYNAMIC_WORKFLOW_RUN: &str = "company_dynamic_workflow_run";
const TOOL_SCENARIO_RUN: &str = "company_scenario_run";
const TOOL_WIDEBAND_SEARCH: &str = "company_wideband_search";
const TOOL_OCR_EXTRACT: &str = "company_ocr_extract";
const TOOL_BROWSER_SNAPSHOT_CAPTURE: &str = "company_browser_snapshot_capture";

const MAX_EXTERNAL_ADAPTER_OUTPUT_BYTES: usize = 4 * 1024 * 1024;

fn company_console_base() -> String {
    std::env::var("HSM_COMPANY_CONSOLE_URL")
        .or_else(|_| std::env::var("HSM_CONSOLE_WEB_URL"))
        .or_else(|_| std::env::var("NEXT_PUBLIC_COMPANY_CONSOLE_URL"))
        .unwrap_or_else(|_| "http://127.0.0.1:3050".to_string())
        .trim_end_matches('/')
        .to_string()
}

fn resolve_company_console_auth(
    env: impl Fn(&str) -> Option<String>,
) -> (Option<String>, Option<String>) {
    let operator = ["OPERATOR_SECRET", "HSM_OPERATOR_SECRET"]
        .into_iter()
        .find_map(|key| nonempty_env_value(env(key)));
    let principal = resolve_company_principal(&env);
    (operator, principal)
}

fn apply_company_console_auth_values(
    mut req: reqwest::RequestBuilder,
    operator: Option<&str>,
    principal: Option<&str>,
) -> reqwest::RequestBuilder {
    if let Some(token) = operator {
        req = req.bearer_auth(token);
    }
    if let Some(token) = principal {
        req = req.header("x-hsm-principal-token", token);
    }
    req
}

fn apply_company_console_auth(req: reqwest::RequestBuilder) -> reqwest::RequestBuilder {
    let (operator, principal) = resolve_company_console_auth(|key| std::env::var(key).ok());
    apply_company_console_auth_values(req, operator.as_deref(), principal.as_deref())
}

fn resolve_actor(params: &Value) -> String {
    // A verified turn principal is authoritative.  Model-supplied `actor`
    // text and process environment values are only compatibility fallbacks
    // for unbound legacy calls.
    if let Some(principal) = scope_principal() {
        return principal.principal;
    }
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

fn resolve_company_agent_id_param(params: &Value) -> Option<String> {
    params
        .get("company_agent_id")
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .or_else(|| std::env::var("HSM_COMPANY_AGENT_ID").ok())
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
            let reason = format!(
                "sidecar dependency probe script not found: {}",
                script.display()
            );
            let payload = json!({
                "schema": "company_os.persona_sidecar_dependency_status.v1",
                "cwd": repo_root.display().to_string(),
                "generated_at": chrono::Utc::now().to_rfc3339(),
                "dependencies": [],
                "all_required_ready": false,
                "unavailable_reason": reason,
            });
            return ToolOutput::error(reason)
                .with_data(payload)
                .with_metadata(json!({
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
                let reason = format!("failed to spawn node sidecar probe: {e}");
                let payload = json!({
                    "schema": "company_os.persona_sidecar_dependency_status.v1",
                    "cwd": repo_root.display().to_string(),
                    "generated_at": chrono::Utc::now().to_rfc3339(),
                    "dependencies": [],
                    "all_required_ready": false,
                    "unavailable_reason": reason,
                });
                return ToolOutput::error(reason)
                    .with_data(payload)
                    .with_metadata(json!({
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
                    let reason = format!("sidecar probe failed: {e}");
                    let payload = json!({
                        "schema": "company_os.persona_sidecar_dependency_status.v1",
                        "cwd": repo_root.display().to_string(),
                        "generated_at": chrono::Utc::now().to_rfc3339(),
                        "dependencies": [],
                        "all_required_ready": false,
                        "unavailable_reason": reason,
                    });
                    return ToolOutput::error(reason)
                        .with_data(payload)
                        .with_metadata(json!({
                            "schema": "company_os.persona_sidecar_status_tool.v1",
                            "probe_ok": false,
                            "sidecars_checked": ["br", "bd", "bv", "cm", "cass", "asupersync"],
                        }));
                }
                Err(_) => {
                    let reason = "sidecar probe timed out after 20s";
                    let payload = json!({
                        "schema": "company_os.persona_sidecar_dependency_status.v1",
                        "cwd": repo_root.display().to_string(),
                        "generated_at": chrono::Utc::now().to_rfc3339(),
                        "dependencies": [],
                        "all_required_ready": false,
                        "unavailable_reason": reason,
                    });
                    return ToolOutput::error(reason)
                        .with_data(payload)
                        .with_metadata(json!({
                            "schema": "company_os.persona_sidecar_status_tool.v1",
                            "probe_ok": false,
                            "sidecars_checked": ["br", "bd", "bv", "cm", "cass", "asupersync"],
                        }));
                }
            };

        let stdout = String::from_utf8_lossy(&output.stdout).trim().to_string();
        let stderr = String::from_utf8_lossy(&output.stderr).trim().to_string();
        if !output.status.success() {
            let reason = format!("sidecar probe exited with status {}", output.status);
            let payload = json!({
                "schema": "company_os.persona_sidecar_dependency_status.v1",
                "cwd": repo_root.display().to_string(),
                "generated_at": chrono::Utc::now().to_rfc3339(),
                "dependencies": [],
                "all_required_ready": false,
                "unavailable_reason": reason,
                "stderr": stderr,
            });
            return ToolOutput::error(reason)
                .with_data(payload)
                .with_metadata(json!({
                    "schema": "company_os.persona_sidecar_status_tool.v1",
                    "probe_ok": false,
                    "sidecars_checked": ["br", "bd", "bv", "cm", "cass", "asupersync"],
                }));
        }

        let parsed = match serde_json::from_str::<Value>(&stdout) {
            Ok(v) => v,
            Err(_) => {
                let reason = "sidecar probe returned non-JSON output";
                let payload = json!({
                    "schema": "company_os.persona_sidecar_dependency_status.v1",
                    "cwd": repo_root.display().to_string(),
                    "generated_at": chrono::Utc::now().to_rfc3339(),
                    "dependencies": [],
                    "all_required_ready": false,
                    "unavailable_reason": reason,
                    "stdout_preview": stdout.chars().take(1000).collect::<String>(),
                });
                return ToolOutput::error(reason)
                    .with_data(payload)
                    .with_metadata(json!({
                        "schema": "company_os.persona_sidecar_status_tool.v1",
                        "probe_ok": false,
                        "sidecars_checked": ["br", "bd", "bv", "cm", "cass", "asupersync"],
                    }));
            }
        };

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

/// Run a `br` CLI subcommand and parse its stdout as JSON.
async fn run_br_json(bin: &str, args: &[&str], cwd: &PathBuf) -> Result<Value, String> {
    let mut cmd = Command::new(bin);
    cmd.args(args)
        .current_dir(cwd)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    let child = cmd
        .spawn()
        .map_err(|e| format!("failed to spawn {bin}: {e}"))?;
    let output = tokio::time::timeout(Duration::from_secs(20), child.wait_with_output())
        .await
        .map_err(|_| format!("{bin} {} timed out after 20s", args.join(" ")))?
        .map_err(|e| format!("{bin} {} failed: {e}", args.join(" ")))?;
    if !output.status.success() {
        let stderr: String = String::from_utf8_lossy(&output.stderr)
            .chars()
            .take(400)
            .collect();
        return Err(format!(
            "{bin} {} exited with {}: {stderr}",
            args.join(" "),
            output.status
        ));
    }
    serde_json::from_slice(&output.stdout)
        .map_err(|e| format!("{bin} {} returned non-JSON output: {e}", args.join(" ")))
}

/// Extract dependency target ids from `br dep list <id> --json` output.
/// Lenient: accepts arrays of id strings, arrays of issue objects, or an
/// object wrapping either under `dependencies`.
fn parse_br_dep_targets(value: &Value) -> Vec<String> {
    let arr = value
        .as_array()
        .or_else(|| value.get("dependencies").and_then(|v| v.as_array()));
    let Some(arr) = arr else {
        return vec![];
    };
    arr.iter()
        .filter_map(|item| {
            item.as_str().map(str::to_string).or_else(|| {
                // Observed br shape: {"issue_id": ..., "depends_on_id": ...}; keep
                // generic fallbacks after it for older/newer CLI variants.
                ["depends_on_id", "depends_on", "target", "to", "id"]
                    .iter()
                    .find_map(|key| item.get(key).and_then(|v| v.as_str()).map(str::to_string))
            })
        })
        .filter(|s| !s.trim().is_empty())
        .collect()
}

fn dependency_lookup_issue_ids(issues: &[Value], limit: usize) -> Vec<String> {
    issues
        .iter()
        .filter(|issue| {
            issue
                .get("dependency_count")
                .and_then(Value::as_i64)
                .unwrap_or(0)
                > 0
        })
        .filter_map(|issue| issue.get("id").and_then(Value::as_str))
        .map(str::trim)
        .filter(|id| !id.is_empty())
        .take(limit)
        .map(str::to_string)
        .collect()
}

#[cfg(test)]
mod beads_dependency_lookup_tests {
    use super::*;

    #[test]
    fn dependency_lookup_budget_counts_attempts_not_successful_results() {
        let issues = (0..40)
            .map(|i| json!({ "id": format!("hsm-{i}"), "dependency_count": 1 }))
            .collect::<Vec<_>>();

        let selected = dependency_lookup_issue_ids(&issues, 25);

        assert_eq!(selected.len(), 25);
        assert_eq!(selected.first().map(String::as_str), Some("hsm-0"));
        assert_eq!(selected.last().map(String::as_str), Some("hsm-24"));
    }
}

pub struct CompanyBeadsInsightTool;

impl CompanyBeadsInsightTool {
    pub fn new() -> Self {
        Self
    }
}

impl Default for CompanyBeadsInsightTool {
    fn default() -> Self {
        Self::new()
    }
}

#[async_trait::async_trait]
impl Tool for CompanyBeadsInsightTool {
    fn name(&self) -> &str {
        TOOL_BEADS_INSIGHT
    }

    fn description(&self) -> &str {
        "Read-only dependency-aware triage over the real beads ledger (.beads via the br CLI): \
         stats, ready vs blocked work, critical path, bottlenecks, graph insight, and an \
         optional per-bead agent brief. Use it before choosing the next bead of work. \
         Requires the br binary on PATH (or HSM_BR_BIN); it never mutates the ledger."
    }

    fn parameters_schema(&self) -> Value {
        json!({
            "type": "object",
            "properties": {
                "bead_id": {
                    "type": "string",
                    "description": "Optional bead id to include a focused agent brief for."
                },
                "max_triage": {
                    "type": "integer",
                    "description": "Max triage recommendations to return (default 10, max 50)."
                }
            }
        })
    }

    async fn execute(&self, params: Value) -> ToolOutput {
        let repo_root = resolve_repo_root();
        let beads_dir = repo_root.join(".beads");
        let br_bin = env_first(&["HSM_BR_BIN"]).unwrap_or_else(|| "br".to_string());
        // "Not configured" is an expected state for repos without a beads
        // workspace and stays a success with `available:false`. A `br`
        // invocation that actually fails to spawn/run/parse is a real tool
        // malfunction and must surface as an error, not look identical to
        // "not configured".
        let unavailable = |reason: String| {
            let payload = json!({
                "schema": "company_os.beads_insight.v1",
                "generated_at": chrono::Utc::now().to_rfc3339(),
                "available": false,
                "unavailable_reason": reason,
                "install_hint": "install beads_rust `br` (or set HSM_BR_BIN) and run `br init`; see bead hsm-2pe",
                "source": { "bin": br_bin.clone(), "beads_dir": beads_dir.display().to_string() },
            });
            ToolOutput::success(payload.to_string()).with_metadata(json!({
                "schema": "company_os.beads_insight_tool.v1",
                "available": false,
                "read_only": true,
            }))
        };
        let probe_failed = |reason: String| {
            let payload = json!({
                "schema": "company_os.beads_insight.v1",
                "generated_at": chrono::Utc::now().to_rfc3339(),
                "available": false,
                "unavailable_reason": reason,
                "install_hint": "install beads_rust `br` (or set HSM_BR_BIN) and run `br init`; see bead hsm-2pe",
                "source": { "bin": br_bin.clone(), "beads_dir": beads_dir.display().to_string() },
            });
            ToolOutput::error(reason)
                .with_data(payload)
                .with_metadata(json!({
                    "schema": "company_os.beads_insight_tool.v1",
                    "available": false,
                    "read_only": true,
                }))
        };

        if !beads_dir.exists() {
            return unavailable(format!(
                "beads workspace not found at {}",
                beads_dir.display()
            ));
        }

        let issues_json = match run_br_json(&br_bin, &["list", "--json"], &repo_root).await {
            Ok(value) => value,
            Err(reason) => return probe_failed(reason),
        };

        // Only issues that declare dependencies get a per-issue dep lookup,
        // bounded so a large ledger cannot fan out into unbounded subprocesses.
        let mut deps_by_id: BTreeMap<String, Vec<String>> = BTreeMap::new();
        let mut dep_lookup_errors: Vec<String> = Vec::new();
        if let Some(issues) = issues_json.get("issues").and_then(|v| v.as_array()) {
            let lookup_ids = dependency_lookup_issue_ids(issues, 25);
            let total_candidates = dependency_lookup_issue_ids(issues, usize::MAX).len();
            if total_candidates > lookup_ids.len() {
                dep_lookup_errors.push(format!(
                    "dependency lookups capped at 25 attempts ({} candidates omitted)",
                    total_candidates - lookup_ids.len()
                ));
            }
            for id in lookup_ids {
                match run_br_json(&br_bin, &["dep", "list", id.as_str(), "--json"], &repo_root)
                    .await
                {
                    Ok(dep_json) => {
                        let targets = parse_br_dep_targets(&dep_json);
                        if !targets.is_empty() {
                            deps_by_id.insert(id, targets);
                        }
                    }
                    Err(reason) => dep_lookup_errors.push(reason),
                }
            }
        }

        let ledger = Arc::new(crate::harness::BeadsLedger::new());
        let loaded = ledger.hydrate_from_br_issues(&issues_json, &deps_by_id);
        let viewer = crate::harness::BeadsViewer::new(ledger.clone());

        let max_triage = params
            .get("max_triage")
            .and_then(|v| v.as_i64())
            .unwrap_or(10)
            .clamp(1, 50) as usize;
        let triage: Vec<_> = viewer.triage().into_iter().take(max_triage).collect();
        let next_action = viewer.next_action();
        let mut analysis = viewer.analyze_dependencies();
        analysis.critical_path.truncate(50);
        analysis.bottlenecks.truncate(10);
        analysis.parallelizable.truncate(5);
        let agent_brief = params
            .get("bead_id")
            .and_then(|v| v.as_str())
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .and_then(|bead_id| viewer.agent_brief(bead_id));

        let stats = ledger.stats();
        let ready_count = ledger.ready_work().len();
        let payload = json!({
            "schema": "company_os.beads_insight.v1",
            "generated_at": chrono::Utc::now().to_rfc3339(),
            "available": true,
            "source": {
                "bin": br_bin,
                "beads_dir": beads_dir.display().to_string(),
                "commands": ["br list --json", "br dep list <id> --json"],
            },
            "hydrated_beads": loaded,
            "stats": serde_json::to_value(&stats).unwrap_or(Value::Null),
            "ready_count": ready_count,
            "triage": serde_json::to_value(&triage).unwrap_or(Value::Null),
            "next_action": serde_json::to_value(&next_action).unwrap_or(Value::Null),
            "graph_insight": serde_json::to_value(viewer.graph_insight()).unwrap_or(Value::Null),
            "dependency_analysis": serde_json::to_value(&analysis).unwrap_or(Value::Null),
            "agent_brief": serde_json::to_value(&agent_brief).unwrap_or(Value::Null),
            "dep_lookup_errors": dep_lookup_errors,
        });
        ToolOutput::success(payload.to_string()).with_metadata(json!({
            "schema": "company_os.beads_insight_tool.v1",
            "available": true,
            "read_only": true,
            "hydrated_beads": loaded,
            "ready_count": ready_count,
        }))
    }
}

fn string_param<'a>(params: &'a Value, key: &str) -> Option<&'a str> {
    params
        .get(key)
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
}

fn bool_param(params: &Value, key: &str, default: bool) -> bool {
    params.get(key).and_then(|v| v.as_bool()).unwrap_or(default)
}

fn bounded_u64_param(params: &Value, key: &str, default: u64, min: u64, max: u64) -> u64 {
    params
        .get(key)
        .and_then(|v| v.as_u64())
        .unwrap_or(default)
        .clamp(min, max)
}

fn truncate_text(input: &str, max_chars: usize) -> String {
    if input.chars().count() <= max_chars {
        return input.to_string();
    }
    let mut out = input.chars().take(max_chars).collect::<String>();
    out.push_str("...");
    out
}

async fn run_external_adapter_command(
    tool_name: &str,
    bin: &str,
    args: &[String],
    timeout_secs: u64,
    max_output_bytes: usize,
) -> Result<(i32, String, String), String> {
    let mut cmd = Command::new(bin);
    cmd.args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let child = cmd
        .spawn()
        .map_err(|e| format!("{tool_name}: failed to spawn `{bin}`: {e}"))?;
    let output = tokio::time::timeout(Duration::from_secs(timeout_secs), child.wait_with_output())
        .await
        .map_err(|_| format!("{tool_name}: `{bin}` timed out after {timeout_secs}s"))?
        .map_err(|e| format!("{tool_name}: `{bin}` failed: {e}"))?;
    if output.stdout.len() > max_output_bytes {
        return Err(format!(
            "{tool_name}: stdout exceeded {} bytes; lower max/results or request a narrower extraction",
            max_output_bytes
        ));
    }
    if output.stderr.len() > max_output_bytes {
        return Err(format!(
            "{tool_name}: stderr exceeded {} bytes; check adapter logs directly",
            max_output_bytes
        ));
    }
    let stdout = String::from_utf8_lossy(&output.stdout).to_string();
    let stderr = String::from_utf8_lossy(&output.stderr).to_string();
    Ok((output.status.code().unwrap_or(-1), stdout, stderr))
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
                        ));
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
        "Find company tools for a task or intent phrase (for example, find a work email). Returns ranked capability matches with input schemas and declared cost metadata. Calls POST /api/company/companies/{company_id}/tools/discover."
    }

    fn parameters_schema(&self) -> Value {
        json!({
            "type":"object",
            "properties":{
                "company_id":{"type":"string","description":"Company UUID (or set HSM_COMPANY_ID)."},
                "query":{"type":"string","description":"Natural-language task or intent to match tool names, descriptions, capabilities, and input fields."},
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
        let req = match bind_worker_lease_assertion(req).await {
            Ok(request) => request,
            Err(error) => {
                return ToolOutput::error(format!("company_tool_discover lease denied: {error}"));
            }
        };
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

pub struct CompanyIntegrationImportTool {
    client: Client,
}

impl CompanyIntegrationImportTool {
    pub fn new() -> Self {
        Self {
            client: company_client(),
        }
    }
}

impl Default for CompanyIntegrationImportTool {
    fn default() -> Self {
        Self::new()
    }
}

#[async_trait::async_trait]
impl Tool for CompanyIntegrationImportTool {
    fn name(&self) -> &str {
        TOOL_INTEGRATION_IMPORT
    }

    fn description(&self) -> &str {
        "Import a reviewed integration-discovery document: creates a secret-free connector-account \
         draft (needs_credentials), tool-catalog candidates, and a real health-check bead via \
         /api/integrations-discovery/import. Mutating: requires reviewed=true and never accepts \
         secrets. Run company_integration_discover first and review its output. Production calls \
         use OPERATOR_SECRET (or HSM_OPERATOR_SECRET) for the Console boundary and \
         HSM_COMPANY_PRINCIPAL_TOKEN (or HSM_PRINCIPAL_TOKEN) for governed company writes."
    }

    fn parameters_schema(&self) -> Value {
        json!({
            "type":"object",
            "properties":{
                "providerKey":{"type":"string","description":"providerKey from a reviewed company_integration_discover result."},
                "reviewed":{"type":"boolean","description":"Must be true: confirms an operator/agent reviewed the discovery document."},
                "company_id":{"type":"string","description":"Company UUID for the connector-account draft (or set HSM_COMPANY_ID). Omit to skip connector-account creation."},
                "actor":{"type":"string","description":"Actor recorded on the health-check bead (default company-os)."},
                "dryRun":{"type":"boolean","description":"Build the import plan and receipts without creating anything."}
            },
            "required":["providerKey","reviewed"]
        })
    }

    async fn execute(&self, params: Value) -> ToolOutput {
        let Some(provider_key) =
            string_param(&params, "providerKey").or_else(|| string_param(&params, "provider_key"))
        else {
            return ToolOutput::error("company_integration_import: providerKey is required");
        };
        if params.get("reviewed").and_then(|v| v.as_bool()) != Some(true) {
            return ToolOutput::error(
                "company_integration_import: reviewed=true is required — review the \
                 company_integration_discover document first",
            );
        }
        let company_id = string_param(&params, "company_id")
            .map(str::to_string)
            .or_else(|| resolve_company_id_param(&params));
        let body = json!({
            "providerKey": provider_key,
            "reviewed": true,
            "companyId": company_id,
            "actor": string_param(&params, "actor").unwrap_or("company-os"),
            "dryRun": params.get("dryRun").and_then(|v| v.as_bool()).unwrap_or(false),
        });
        let base = company_console_base();
        let req = apply_company_console_auth(
            self.client
                .post(format!("{base}/api/integrations-discovery/import"))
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
                        "company_integration_import failed HTTP {}: {}",
                        status.as_u16(),
                        text.chars().take(600).collect::<String>()
                    ))
                    .with_metadata(json!({ "body": text }));
                }
                ToolOutput::success("integration import complete")
                    .with_metadata(json!({ "body": text }))
            }
            Err(e) => ToolOutput::error(format!("company_integration_import request failed: {e}")),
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
        let req = match bind_worker_lease_assertion(req).await {
            Ok(request) => request,
            Err(error) => {
                return ToolOutput::error(format!("company_tool_describe lease denied: {error}"));
            }
        };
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
        "Run one governed Company OS tool effect through the catalog's authorization, approval, and receipt path. Calls POST /api/company/companies/{company_id}/tools/{tool_key}/call."
    }

    fn parameters_schema(&self) -> Value {
        json!({
            "type":"object",
            "properties":{
                "company_id":{"type":"string","description":"Company UUID (or set HSM_COMPANY_ID)."},
                "tool_key":{"type":"string","description":"Catalog tool_key to invoke."},
                "args":{"type":"object","description":"Tool arguments payload."},
                "flow":{"type":"object","description":"Optional flow metadata; defaults to {}."},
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
        let req = match bind_worker_lease_assertion(req).await {
            Ok(request) => request,
            Err(error) => {
                return ToolOutput::error(format!("company_tool_call lease denied: {error}"));
            }
        };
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

pub struct CompanyContextResolveTool {
    client: Client,
}

impl CompanyContextResolveTool {
    pub fn new() -> Self {
        Self {
            client: company_client(),
        }
    }
}

impl Default for CompanyContextResolveTool {
    fn default() -> Self {
        Self::new()
    }
}

#[async_trait::async_trait]
impl Tool for CompanyContextResolveTool {
    fn name(&self) -> &str {
        TOOL_CONTEXT_RESOLVE
    }

    fn description(&self) -> &str {
        "Resolve authorized, budget-enforced company context for a task or query in one call. Calls GET /api/company/companies/{company_id}/context/resolve."
    }

    fn parameters_schema(&self) -> Value {
        json!({
            "type":"object",
            "properties":{
                "company_id":{"type":"string","description":"Company UUID (or set HSM_COMPANY_ID)."},
                "task_id":{"type":"string","description":"Optional task UUID for task-scoped context."},
                "query":{"type":"string","description":"Optional question for query-scoped retrieval (used when task_id is absent)."},
                "phase":{"type":"string","description":"Optional workflow phase for policy budget (defaults to *)."}
            },
            "required":[]
        })
    }

    async fn execute(&self, params: Value) -> ToolOutput {
        let Some(company_id) = resolve_company_id_param(&params) else {
            return ToolOutput::error(
                "company_context_resolve: missing company_id (param or HSM_COMPANY_ID)",
            );
        };
        let task_id = params
            .get("task_id")
            .and_then(|v| v.as_str())
            .map(str::trim)
            .filter(|s| !s.is_empty());
        let query = params
            .get("query")
            .and_then(|v| v.as_str())
            .map(str::trim)
            .filter(|s| !s.is_empty());
        let phase = params
            .get("phase")
            .and_then(|v| v.as_str())
            .map(str::trim)
            .filter(|s| !s.is_empty());

        let base = company_api_base();
        let mut url = format!("{base}/api/company/companies/{company_id}/context/resolve");
        let mut query_parts = Vec::new();
        if let Some(task_id) = task_id {
            query_parts.push(format!("task_id={}", urlencoding::encode(task_id)));
        }
        if let Some(query) = query {
            query_parts.push(format!("query={}", urlencoding::encode(query)));
        }
        if let Some(phase) = phase {
            query_parts.push(format!("phase={}", urlencoding::encode(phase)));
        }
        if !query_parts.is_empty() {
            url.push('?');
            url.push_str(&query_parts.join("&"));
        }

        let req = apply_company_bearer(self.client.get(&url));
        let req = match bind_worker_lease_assertion(req).await {
            Ok(request) => request,
            Err(error) => {
                return ToolOutput::error(format!("company_context_resolve lease denied: {error}"));
            }
        };
        match req.send().await {
            Ok(resp) => {
                let status = resp.status();
                let text = response_text_limited(resp, MAX_COMPANY_PROVIDER_BODY_BYTES)
                    .await
                    .unwrap_or_default();
                if !status.is_success() {
                    return ToolOutput::error(format!(
                        "company_context_resolve failed HTTP {}: {}",
                        status.as_u16(),
                        text.chars().take(600).collect::<String>()
                    ));
                }
                ToolOutput::success("context resolved").with_metadata(json!({ "body": text }))
            }
            Err(e) => ToolOutput::error(format!("company_context_resolve request failed: {e}")),
        }
    }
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
                        fallback
                            .error
                            .unwrap_or_else(|| "unknown error".to_string())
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

/// Batched multi-vertical governed web search over the Company OS `/web-run`
/// surface (bead hsm-nanocodex-web-search-verticals-aua). The model-facing
/// schema below IS the validated wire schema; the Company OS surface applies
/// the egress consent gate, server-side domain policy, fan-out, and citation
/// verification. This tool never carries conversation content: there is no
/// `input` field.
pub struct CompanyWebRunTool {
    client: Client,
}

impl CompanyWebRunTool {
    pub fn new() -> Self {
        Self {
            client: company_client(),
        }
    }
}

impl Default for CompanyWebRunTool {
    fn default() -> Self {
        Self::new()
    }
}

#[async_trait::async_trait]
impl Tool for CompanyWebRunTool {
    fn name(&self) -> &str {
        TOOL_WEB_RUN
    }

    fn description(&self) -> &str {
        "Batched multi-vertical web search: ONE call carries any mix of search \
         queries (each with optional recency-in-days and a domains allowlist), \
         plus finance/weather/sports/time vertical lookups. Runs through the \
         Company OS governed surface, which enforces the company's authorized \
         destinations server-side (an unauthorized domain filter is refused, \
         never silently dropped) and verifies every requested vertical produced \
         a citation. Prefer this over company_web_search when you need multiple \
         queries or a typed vertical. Search-only; use extraction tools for page \
         content."
    }

    fn parameters_schema(&self) -> Value {
        json!({
            "type": "object",
            "properties": {
                "company_id": { "type": "string", "description": "Company UUID. Defaults to HSM_COMPANY_ID or the resolved task company." },
                "task_id": { "type": "string", "description": "Task UUID used to resolve company when company_id is omitted." },
                "search_query": {
                    "type": "array",
                    "description": "Up to 4 search queries. More than 3 requires response_length medium or long.",
                    "items": {
                        "type": "object",
                        "properties": {
                            "q": { "type": "string", "description": "The search query." },
                            "recency": { "type": "integer", "description": "Restrict to results from the last N days." },
                            "domains": {
                                "type": "array",
                                "items": { "type": "string" },
                                "description": "Restrict to these domains. Re-enforced server-side against the company's authorized destinations; unauthorized domains refuse the call."
                            }
                        },
                        "required": ["q"]
                    }
                },
                "finance": {
                    "type": "array",
                    "description": "Finance vertical lookups.",
                    "items": {
                        "type": "object",
                        "properties": {
                            "ticker": { "type": "string" },
                            "type": { "type": "string", "enum": ["equity", "fund", "crypto", "index"] },
                            "market": { "type": "string", "description": "ISO-3166 alpha-3, 'OTC', or '' for crypto." }
                        },
                        "required": ["ticker", "type"]
                    }
                },
                "weather": {
                    "type": "array",
                    "description": "Weather vertical lookups.",
                    "items": {
                        "type": "object",
                        "properties": {
                            "location": { "type": "string", "description": "'Country, Area, City'." },
                            "start": { "type": "string", "description": "YYYY-MM-DD." },
                            "duration": { "type": "integer", "description": "Number of days." }
                        },
                        "required": ["location"]
                    }
                },
                "time": {
                    "type": "array",
                    "description": "Time-zone lookups.",
                    "items": {
                        "type": "object",
                        "properties": { "utc_offset": { "type": "string", "description": "e.g. '-05:00'." } },
                        "required": ["utc_offset"]
                    }
                },
                "response_length": { "type": "string", "enum": ["short", "medium", "long"], "description": "Backend response budget. Required medium|long when more than 3 search queries." },
                "max_output_tokens": { "type": "integer", "description": "Total output-token budget, split across fanned-out requests. Default 2048." }
            }
        })
    }

    async fn execute(&self, params: Value) -> ToolOutput {
        let mut params = params;
        inject_company_tool_defaults(&mut params);
        let base = company_api_base();
        let company_id = match resolve_company_id_for_tool(&self.client, &params).await {
            Ok(cid) => cid,
            Err(reason) => {
                return ToolOutput::error(format!("company_web_run: {reason}"));
            }
        };

        // Build the governed run body: the command envelope plus optional
        // run-level knobs. Only known command keys are forwarded; the surface
        // re-validates with deny-unknown-fields.
        let mut commands = serde_json::Map::new();
        for key in [
            "search_query",
            "image_query",
            "open",
            "click",
            "find",
            "finance",
            "weather",
            "sports",
            "time",
            "response_length",
        ] {
            if let Some(value) = params.get(key) {
                commands.insert(key.to_string(), value.clone());
            }
        }
        if commands.is_empty() {
            return ToolOutput::error(
                "company_web_run: provide at least one operation (e.g. search_query)",
            );
        }
        let mut body = json!({ "commands": Value::Object(commands) });
        if let Some(max_tokens) = params.get("max_output_tokens").and_then(Value::as_u64) {
            body["max_output_tokens"] = json!(max_tokens);
        }
        if let Some(request_id) = params
            .get("request_id")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            body["request_id"] = json!(request_id);
        }

        let url = format!("{base}/api/company/companies/{company_id}/web-run");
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
                    let parsed: Value =
                        serde_json::from_str(&text).unwrap_or(json!({ "raw": text }));
                    ToolOutput::success(format!("web.run completed ({})", status.as_u16()))
                        .with_metadata(parsed)
                } else {
                    ToolOutput::error(format!(
                        "company_web_run HTTP {}: {}",
                        status.as_u16(),
                        text
                    ))
                }
            }
            Err(e) => ToolOutput::error(format!("company_web_run request failed: {e}")),
        }
    }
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
         For mine/both, `company_agent_id` or `HSM_COMPANY_AGENT_ID` or a task-bound llm-context with resolved agent is required. \
         Hybrid results include an `evidence` array with supporting chunks, lineage, provenance labels, and stable `[memory:<uuid>]` citation tokens. \
         Cite the exact returned token for claims grounded in company memory; never invent a memory ID."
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
                "path": { "type": "string", "description": "Compatibility override: auto (default), fast (exact lexical), or deep (semantic hybrid)." },
                "intent": { "type": "string", "enum": ["auto", "exact_factual", "semantic", "temporal", "relational", "global_synthesis", "research"], "description": "Adaptive retrieval intent. Omit/auto for deterministic routing." }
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
        // Model recall asks for current versions only; superseded history is
        // an operator question, not something a worker should reason from.
        let mut extra_query: Vec<(&str, String)> = vec![("latest_only", "true".to_string())];
        for (key, field) in [
            ("context_key", "context_key"),
            ("artifact_type", "artifact_type"),
            ("surface", "surface"),
            ("path", "path"),
            ("intent", "intent"),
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
                    let (message, evidence_state) =
                        memory_append_success_summary(status.as_u16(), &text);
                    ToolOutput::success(message).with_metadata(json!({
                        "url": url,
                        "response": text,
                        "evidence_state": evidence_state,
                    }))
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

/// Submit a consolidation draft for a memory consolidation candidate. The draft
/// is held in quarantine for human review; it never becomes live directly.
pub struct CompanyMemoryConsolidateTool {
    client: Client,
}

impl CompanyMemoryConsolidateTool {
    pub fn new() -> Self {
        Self {
            client: company_memory_http_client(),
        }
    }
}

impl Default for CompanyMemoryConsolidateTool {
    fn default() -> Self {
        Self::new()
    }
}

#[async_trait::async_trait]
impl Tool for CompanyMemoryConsolidateTool {
    fn name(&self) -> &str {
        TOOL_MEMORY_CONSOLIDATE
    }

    fn description(&self) -> &str {
        "Submit ONE consolidated memory for a consolidation candidate \
         (POST /api/company/companies/{company_id}/memory-consolidation/{candidate_id}/draft). \
         Use only when a task asks you to consolidate memories and gives a `candidate_id`. \
         Keep every distinct fact from the listed memories, add nothing new, and state \
         disagreements instead of resolving them. The draft is quarantined for human review; \
         it is not live until a person approves it."
    }

    fn parameters_schema(&self) -> Value {
        json!({
            "type": "object",
            "properties": {
                "company_id": { "type": "string" },
                "task_id": { "type": "string" },
                "candidate_id": { "type": "string", "description": "The candidate id from the task." },
                "title": { "type": "string", "description": "Short title, at most 200 characters." },
                "body": { "type": "string", "description": "The consolidated memory as plain sentences." }
            },
            "required": ["candidate_id", "title", "body"]
        })
    }

    async fn execute(&self, params: Value) -> ToolOutput {
        let base = company_api_base();
        let mut company_id = resolve_company_id_param(&params);
        if company_id.is_none() {
            let Some(task_id) = resolve_task_id(&params) else {
                return ToolOutput::error(
                    "company_memory_consolidate: set company_id or HSM_COMPANY_ID, or task_id / HSM_COMPANY_TASK_ID",
                );
            };
            match resolve_from_llm_context(&self.client, &base, &task_id).await {
                Ok((cid, _)) => company_id = Some(cid),
                Err(e) => return ToolOutput::error(e),
            }
        }
        let Some(company_id) = company_id else {
            return ToolOutput::error("company_memory_consolidate: missing company_id");
        };
        let field = |name: &str| {
            params
                .get(name)
                .and_then(|v| v.as_str())
                .map(str::trim)
                .filter(|v| !v.is_empty())
                .map(str::to_string)
        };
        let Some(candidate_id) = field("candidate_id") else {
            return ToolOutput::error("company_memory_consolidate: candidate_id required");
        };
        if uuid::Uuid::parse_str(&candidate_id).is_err() {
            return ToolOutput::error("company_memory_consolidate: candidate_id must be a UUID");
        }
        let (Some(title), Some(body)) = (field("title"), field("body")) else {
            return ToolOutput::error("company_memory_consolidate: title and body required");
        };
        let url = format!(
            "{base}/api/company/companies/{company_id}/memory-consolidation/{candidate_id}/draft"
        );
        let req = apply_company_bearer(
            self.client
                .post(&url)
                .header("Content-Type", "application/json")
                .json(&json!({ "title": title, "body": body })),
        );
        match req.send().await {
            Ok(resp) => {
                let status = resp.status();
                let text = response_text_limited(resp, MAX_COMPANY_PROVIDER_BODY_BYTES)
                    .await
                    .unwrap_or_default();
                if status.is_success() {
                    ToolOutput::success(
                        "Consolidation draft submitted. It is quarantined for human review and is not live until approved.",
                    )
                    .with_metadata(json!({ "url": url, "response": text }))
                } else {
                    ToolOutput::error(format!(
                        "company_memory_consolidate HTTP {}: {}",
                        status.as_u16(),
                        text.chars().take(600).collect::<String>()
                    ))
                }
            }
            Err(e) => ToolOutput::error(format!("company_memory_consolidate request failed: {e}")),
        }
    }
}

/// Describe a 2xx reply from `POST …/memory` to the model, returning the text and
/// the evidence state. The route answers 201 with the stored entry, or 202 when
/// the memory arbitrator quarantined the write as a candidate for human review.
/// A candidate is not retrievable by any agent, so it must not read as "created".
fn memory_append_success_summary(status: u16, body: &str) -> (String, &'static str) {
    let reply: Value = serde_json::from_str(body).unwrap_or(Value::Null);
    if status == 202 {
        let candidate = reply
            .get("candidate_id")
            .and_then(Value::as_str)
            .unwrap_or("unknown");
        return (
            format!(
                "memory NOT stored: quarantined as candidate {candidate} pending human review \
                 (HTTP 202). No agent can retrieve it until a reviewer admits it; do not rely \
                 on it as company memory."
            ),
            "candidate",
        );
    }
    match reply
        .get("entry")
        .and_then(|entry| entry.get("id"))
        .and_then(Value::as_str)
    {
        Some(id) => (
            format!("memory entry stored as {id} ({status})"),
            "asserted",
        ),
        None => (format!("memory entry stored ({status})"), "asserted"),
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
                return ToolOutput::error("company_promote_feedback_to_task: event_id required");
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

const TOOL_DELEGATE_SUBAGENT: &str = "company_delegate_subagent";

/// Appends the structured brief fields (`scope`, `done_when`, `do_not`) to the
/// directive as the labelled lines the spawn boundary requires. The labelled
/// text is what the server hashes into the spawn key, so a retry with the same
/// fields stays idempotent.
fn compose_delegation_directive(directive: &str, params: &Value) -> String {
    let mut composed = directive.to_string();
    for (field, label) in [
        ("scope", "Scope"),
        ("done_when", "Done when"),
        ("do_not", "Do not"),
    ] {
        if let Some(value) = params
            .get(field)
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|value| !value.is_empty())
        {
            composed.push_str(&format!("\n{label}: {value}"));
        }
    }
    composed
}

#[cfg(test)]
mod delegation_directive_tests {
    use super::*;

    #[test]
    fn structured_fields_compose_into_an_admissible_directive() {
        let params = json!({
            "scope": "src/company_os/subagent_delegation.rs",
            "done_when": "a list of every settlement path with file:line",
            "do_not": "edit files or run cargo",
        });
        let directive = compose_delegation_directive(
            "Map how a subagent spawn reaches its terminal state.",
            &params,
        );
        assert!(
            directive.ends_with("\nDo not: edit files or run cargo"),
            "{directive}"
        );
        assert_eq!(
            crate::company_os::subagent_delegation::validate_delegation_directive(&directive),
            Ok(()),
            "{directive}"
        );
    }

    #[test]
    fn blank_fields_add_nothing() {
        let params = json!({"scope": "  ", "done_when": null});
        assert_eq!(
            compose_delegation_directive("already structured", &params),
            "already structured"
        );
    }
}

/// Delegate one focused unit of work to a governed subagent child run
/// (bead `hsm-subagent-delegate-tool-l4lk`).  Prepares the spawn on the
/// server's spawn ledger, then (by default) dispatches the child through the
/// canonical execute-worker path.
pub struct CompanyDelegateSubagentTool {
    client: Client,
}

impl CompanyDelegateSubagentTool {
    pub fn new() -> Self {
        Self {
            client: company_client(),
        }
    }
}

impl Default for CompanyDelegateSubagentTool {
    fn default() -> Self {
        Self::new()
    }
}

#[async_trait::async_trait]
impl Tool for CompanyDelegateSubagentTool {
    fn name(&self) -> &str {
        TOOL_DELEGATE_SUBAGENT
    }

    fn description(&self) -> &str {
        "Delegate one focused unit of work to a governed subagent: a child agent run spawned \
         under a fixed role. Roles: `scout` (codebase/system reconnaissance), `researcher` \
         (evidence gathering with citations), `reviewer` (assess work, report ranked findings), \
         `oracle` (challenge assumptions) — all read-only scout lane — and `worker` (implement \
         changes, full lane). Do trivial work yourself: a lookup one search or read answers is \
         refused (fewer than 12 words). Every directive must stand alone with three sections — \
         `Scope:` (the files or area to look at), `Done when:` (the exact deliverable), and \
         `Do not:` (what is out of bounds); pass them as `scope`, `done_when`, and `do_not` or \
         write the labelled lines yourself, or the spawn is refused. \
         The child is an ordinary governed task/run with parent lineage; \
         spawn depth, per-run-tree spawn budgets, and a cap on children in flight at once are \
         enforced server-side. A refused spawn over the depth or tree budget means that budget \
         is exhausted — do not retry with a new wording; over the in-flight cap, wait for a \
         child's completion nudge first. Each child ends with a close block (what it completed, \
         omitted, and learned); its completion nudge tells you what it did, and your final \
         response must list the subagents that contributed (role and child run id). \
         `parent_run_id` defaults to the current task's running run. Set `dispatch: false` to \
         prepare the child without executing it. Retrying the same role+directive is idempotent. \
         Set `wait_for_completion: true` to wait for the child run to finish and return its summary \
         plus a `log_reference` with the exact captured event high-water mark; use \
         `company_os_list_run_events` with that `run_id`, `after_seq`, and `through_seq` to inspect \
         the supporting child events. The bounded wait defaults to 300 seconds and may be set with \
         `wait_timeout_s`. \
         Dispatched children receive a deterministic, digest-verified copy-on-write workspace \
         and a signed grant narrowed to that one isolated root; missing managed parent workspace \
         evidence fails closed before provider or tool execution. \
         When RuntimePolicy requires approval, `confirm=true` is not evidence by itself: pass an \
         immutable `approval_event_id` for an exact confirmed `agent_spawn` HITL override. \
         Calls POST /api/company/companies/{company_id}/runs/{parent_run_id}/subagents."
    }

    fn parameters_schema(&self) -> Value {
        json!({
            "type": "object",
            "properties": {
                "company_id": {
                    "type": "string",
                    "description": "Company UUID (or set HSM_COMPANY_ID env var)."
                },
                "role": {
                    "type": "string",
                    "enum": ["scout", "researcher", "reviewer", "oracle", "worker"],
                    "description": "REQUIRED. Subagent role; decides the child's worker lane (only `worker` may mutate)."
                },
                "workflow_role": {
                    "type": "string",
                    "description": "Optional caller label copied into the receipt to distinguish parallel workstreams; it does not affect authorization."
                },
                "directive": {
                    "type": "string",
                    "description": "REQUIRED. The focused instruction the child executes. Self-contained: the child does not see this conversation. Must contain `Scope:`, `Done when:`, and `Do not:` lines unless those are passed as the fields below."
                },
                "scope": {
                    "type": "string",
                    "description": "The specific files, directories, or system area the child should look at. Appended to the directive as a `Scope:` line."
                },
                "done_when": {
                    "type": "string",
                    "description": "What \"done\" looks like: the exact deliverable and its format. Appended as a `Done when:` line."
                },
                "do_not": {
                    "type": "string",
                    "description": "What the child must NOT do (paths to leave alone, actions it may not take). Appended as a `Do not:` line."
                },
                "parent_run_id": {
                    "type": "string",
                    "description": "Delegating run UUID. Defaults to the running run of the current task."
                },
                "spawn_key": {
                    "type": "string",
                    "description": "Optional sha256:<64 lowercase hex> idempotency key for response-loss-safe retries."
                },
                "approval_event_id": {
                    "type": "string",
                    "description": "Immutable HITL override event UUID authorizing this exact parent run, role, directive digest, and spawn key. Required when RuntimePolicy approval=required."
                },
                "dispatch": {
                    "type": "boolean",
                    "description": "Execute the child immediately (default true). false prepares the spawn only."
                },
                "wait_for_completion": {
                    "type": "boolean",
                    "description": "When true, poll the child run until terminal and return its summary/evidence."
                },
                "wait_timeout_s": {
                    "type": "integer",
                    "minimum": 1,
                    "maximum": 900,
                    "description": "Maximum seconds to wait when wait_for_completion=true (default 300)."
                },
                "confirm": {
                    "type": "boolean",
                    "description": "Set true only after explicit operator approval when the active RuntimePolicy requires it."
                }
            },
            "required": ["role", "directive"]
        })
    }

    async fn execute(&self, params: Value) -> ToolOutput {
        let mut params = params;
        inject_company_tool_defaults(&mut params);
        let company_id = match resolve_company_id_for_tool(&self.client, &params).await {
            Ok(cid) => cid,
            Err(e) => {
                return ToolOutput::error(format!(
                    "company_delegate_subagent: company_id required (param, HSM_COMPANY_ID, or task scope): {e}"
                ));
            }
        };
        let role = match params
            .get("role")
            .and_then(|v| v.as_str())
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            Some(r) => r.to_ascii_lowercase(),
            None => return ToolOutput::error("company_delegate_subagent: role is required"),
        };
        let directive = match params
            .get("directive")
            .and_then(|v| v.as_str())
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            Some(d) => compose_delegation_directive(d, &params),
            None => return ToolOutput::error("company_delegate_subagent: directive is required"),
        };
        let base = company_api_base();

        let parent_run_id = match params
            .get("parent_run_id")
            .and_then(|v| v.as_str())
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            Some(id) => id.to_string(),
            None => {
                // Resolve the delegating run from the scoped task: the
                // canonical runtime keeps at most one running run per task.
                let Some(task_id) = params
                    .get("task_id")
                    .and_then(|v| v.as_str())
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                else {
                    return ToolOutput::error(
                        "company_delegate_subagent: parent_run_id is required when no task scope is bound",
                    );
                };
                let url = format!(
                    "{base}/api/company/companies/{company_id}/agent-runs?task_id={task_id}&status=running&limit=2"
                );
                let resp = match apply_company_bearer(self.client.get(&url)).send().await {
                    Ok(resp) => resp,
                    Err(e) => {
                        return ToolOutput::error(format!(
                            "company_delegate_subagent: parent run lookup failed: {e}"
                        ));
                    }
                };
                let status = resp.status();
                let text = response_text_limited(resp, MAX_COMPANY_PROVIDER_BODY_BYTES)
                    .await
                    .unwrap_or_default();
                if !status.is_success() {
                    return ToolOutput::error(format!(
                        "company_delegate_subagent: parent run lookup HTTP {}: {}",
                        status.as_u16(),
                        text.chars().take(400).collect::<String>()
                    ));
                }
                let runs = serde_json::from_str::<Value>(&text)
                    .ok()
                    .and_then(|v| v.get("runs").cloned())
                    .and_then(|v| v.as_array().cloned())
                    .unwrap_or_default();
                let ids: Vec<String> = runs
                    .iter()
                    .filter_map(|r| r.get("id").and_then(|v| v.as_str()).map(str::to_string))
                    .collect();
                match ids.as_slice() {
                    [only] => only.clone(),
                    [] => {
                        return ToolOutput::error(
                            "company_delegate_subagent: no running run found for the current task; pass parent_run_id explicitly",
                        );
                    }
                    _ => {
                        return ToolOutput::error(
                            "company_delegate_subagent: multiple running runs found for the current task; pass parent_run_id explicitly",
                        );
                    }
                }
            }
        };

        let mut spawn_body = json!({
            "role": role,
            "directive": directive,
            "confirm": params.get("confirm").and_then(|value| value.as_bool()).unwrap_or(false),
        });
        if let Some(key) = params
            .get("spawn_key")
            .and_then(|v| v.as_str())
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            spawn_body["spawn_key"] = json!(key);
        }
        if let Some(event_id) = params
            .get("approval_event_id")
            .and_then(|v| v.as_str())
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            spawn_body["approval_event_id"] = json!(event_id);
        }
        let spawn_url =
            format!("{base}/api/company/companies/{company_id}/runs/{parent_run_id}/subagents");
        let resp = match apply_company_bearer(
            self.client
                .post(&spawn_url)
                .header("Content-Type", "application/json")
                .json(&spawn_body),
        )
        .send()
        .await
        {
            Ok(resp) => resp,
            Err(e) => {
                return ToolOutput::error(format!(
                    "company_delegate_subagent: spawn request failed: {e}"
                ));
            }
        };
        let status = resp.status();
        let text = response_text_limited(resp, MAX_COMPANY_PROVIDER_BODY_BYTES)
            .await
            .unwrap_or_default();
        if !status.is_success() {
            return ToolOutput::error(format!(
                "company_delegate_subagent: spawn HTTP {}: {}",
                status.as_u16(),
                text.chars().take(600).collect::<String>()
            ));
        }
        let spawn: Value = serde_json::from_str(&text).unwrap_or(Value::Null);
        let Some(spawn_id) = spawn.get("spawn_id").and_then(|v| v.as_str()) else {
            return ToolOutput::error(format!(
                "company_delegate_subagent: spawn response carried no spawn_id: {}",
                text.chars().take(400).collect::<String>()
            ));
        };
        let spawn_id = spawn_id.to_string();

        let dispatch = params
            .get("dispatch")
            .and_then(|v| v.as_bool())
            .unwrap_or(true);
        if !dispatch {
            return ToolOutput::success(format!(
                "subagent spawn prepared (not dispatched): {role} spawn {spawn_id}"
            ))
            .with_metadata(json!({ "spawn": spawn }));
        }

        let execute_url =
            format!("{base}/api/company/companies/{company_id}/subagent-spawns/{spawn_id}/execute");
        let resp = match apply_company_bearer(
            self.client
                .post(&execute_url)
                .header("Content-Type", "application/json")
                .json(&json!({ "resume_if_stale": false })),
        )
        .send()
        .await
        {
            Ok(resp) => resp,
            Err(e) => {
                return ToolOutput::error(format!(
                    "company_delegate_subagent: spawn {spawn_id} prepared but dispatch request failed: {e}"
                ));
            }
        };
        let status = resp.status();
        let text = response_text_limited(resp, MAX_COMPANY_PROVIDER_BODY_BYTES)
            .await
            .unwrap_or_default();
        if !status.is_success() {
            return ToolOutput::error(format!(
                "company_delegate_subagent: spawn {spawn_id} prepared but dispatch HTTP {}: {}",
                status.as_u16(),
                text.chars().take(600).collect::<String>()
            ));
        }
        let dispatched: Value = serde_json::from_str(&text).unwrap_or(Value::Null);
        if params
            .get("wait_for_completion")
            .and_then(Value::as_bool)
            .unwrap_or(false)
        {
            let Some(run_id) = dispatched
                .get("run_id")
                .and_then(Value::as_str)
                .or_else(|| dispatched.pointer("/run/id").and_then(Value::as_str))
                .filter(|value| !value.trim().is_empty())
            else {
                return ToolOutput::error(format!(
                    "company_delegate_subagent: spawn {spawn_id} dispatch response had no child run_id"
                ));
            };
            let run_id = run_id.to_owned();
            let timeout_s = params
                .get("wait_timeout_s")
                .and_then(Value::as_u64)
                .unwrap_or(300)
                .clamp(1, 900);
            let deadline = tokio::time::Instant::now() + Duration::from_secs(timeout_s);
            let run_url = format!("{base}/api/company/companies/{company_id}/agent-runs/{run_id}");
            loop {
                let response = match apply_company_bearer(self.client.get(&run_url)).send().await {
                    Ok(response) => response,
                    Err(error) => {
                        return ToolOutput::error(format!(
                            "company_delegate_subagent: child run {run_id} status lookup failed: {error}"
                        ));
                    }
                };
                let status = response.status();
                let body = match response_text_limited(response, MAX_COMPANY_PROVIDER_BODY_BYTES)
                    .await
                {
                    Ok(body) if status.is_success() => body,
                    Ok(body) => {
                        return ToolOutput::error(format!(
                            "company_delegate_subagent: child run {run_id} status HTTP {}: {}",
                            status.as_u16(),
                            body.chars().take(600).collect::<String>()
                        ));
                    }
                    Err(error) => {
                        let message = format!(
                            "company_delegate_subagent: child run {run_id} status body failed: {error}"
                        );
                        return ToolOutput::error(message);
                    }
                };
                let snapshot: Value = match serde_json::from_str(&body) {
                    Ok(value) => value,
                    Err(error) => {
                        return ToolOutput::error(format!(
                            "company_delegate_subagent: child run {run_id} returned invalid status JSON: {error}"
                        ));
                    }
                };
                let run = snapshot.get("run").unwrap_or(&snapshot);
                let run_status = run
                    .get("status")
                    .and_then(Value::as_str)
                    .unwrap_or("unknown");
                if run_status == "success" {
                    let summary = run.get("summary").and_then(Value::as_str).unwrap_or("");
                    if summary.trim().is_empty() {
                        return ToolOutput::error(format!(
                            "company_delegate_subagent: child run {run_id} succeeded without a result summary"
                        ));
                    }
                    let Some(child_task_id) = spawn
                        .get("child_task_id")
                        .and_then(Value::as_str)
                        .filter(|value| !value.trim().is_empty())
                    else {
                        return ToolOutput::error(format!(
                            "company_delegate_subagent: spawn {spawn_id} has no child_task_id"
                        ));
                    };
                    let workflow_role = params
                        .get("workflow_role")
                        .and_then(Value::as_str)
                        .map(str::trim)
                        .filter(|value| !value.is_empty())
                        .unwrap_or(&role);
                    // Capture the child's append-only ledger boundary after
                    // completion. limit=0 returns only run/high-water metadata,
                    // so provider output is neither copied into this parent
                    // call nor exposed to the orchestration context.
                    let history_url = format!(
                        "{base}/api/company/companies/{company_id}/agent-runs/{run_id}/execution-events?limit=0"
                    );
                    let history_response = match apply_company_bearer(self.client.get(&history_url))
                        .send()
                        .await
                    {
                        Ok(response) => response,
                        Err(error) => {
                            return ToolOutput::error(format!(
                                "company_delegate_subagent: child run {run_id} completed, but its log boundary lookup failed: {error}"
                            ))
                            .with_metadata(json!({
                                "child_run_id": run_id,
                                "summary": summary,
                                "completed": true,
                                "log_reference_available": false,
                            }));
                        }
                    };
                    let history_status = history_response.status();
                    let history_body = match response_text_limited(
                        history_response,
                        MAX_COMPANY_PROVIDER_BODY_BYTES,
                    )
                    .await
                    {
                        Ok(body) if history_status.is_success() => body,
                        Ok(body) => {
                            return ToolOutput::error(format!(
                                "company_delegate_subagent: child run {run_id} completed, but its log boundary returned HTTP {}: {}",
                                history_status.as_u16(),
                                body.chars().take(600).collect::<String>()
                            ))
                            .with_metadata(json!({
                                "child_run_id": run_id,
                                "summary": summary,
                                "completed": true,
                                "log_reference_available": false,
                            }));
                        }
                        Err(error) => {
                            return ToolOutput::error(format!(
                                "company_delegate_subagent: child run {run_id} log boundary body failed: {error}"
                            ));
                        }
                    };
                    let history_snapshot: Value = match serde_json::from_str(&history_body) {
                        Ok(value) => value,
                        Err(error) => {
                            return ToolOutput::error(format!(
                                "company_delegate_subagent: child run {run_id} returned invalid log boundary JSON: {error}"
                            ));
                        }
                    };
                    let Some(high_water_seq) = history_snapshot
                        .get("high_water_seq")
                        .and_then(Value::as_i64)
                        .filter(|value| *value >= 0)
                    else {
                        return ToolOutput::error(format!(
                            "company_delegate_subagent: child run {run_id} completed, but its log boundary is unavailable"
                        ))
                        .with_metadata(json!({
                            "child_run_id": run_id,
                            "summary": summary,
                            "completed": true,
                            "log_reference_available": false,
                        }));
                    };
                    // Keep the receipt machine-readable. company_tools_batch
                    // projects a nested tool's result string, so prose here
                    // would force the orchestrator to reconstruct IDs and the
                    // exact child summary from a formatted sentence.
                    let receipt = json!({
                        "schema": "hsm.company_os.delegated_child_receipt.v1",
                        "status": "success",
                        "role": role.clone(),
                        "workflow_role": workflow_role.to_string(),
                        "spawn_id": spawn_id,
                        "task_id": child_task_id,
                        "run_id": run_id,
                        "summary": summary,
                        "log_reference": {
                            "schema": "hsm.company_os.run_log_reference.v1",
                            "company_id": company_id,
                            "run_id": run_id,
                            "source": "run_execution_events",
                            "after_seq": 0,
                            "through_seq": high_water_seq,
                        },
                    });
                    return ToolOutput::success(
                        serde_json::to_string(&receipt).unwrap_or_else(|_| "{}".to_string()),
                    )
                    .with_metadata(json!({
                        "receipt": receipt,
                        "completed": true,
                    }));
                }
                if matches!(run_status, "waiting" | "error" | "cancelled") {
                    return ToolOutput::error(format!(
                        "company_delegate_subagent: child run {run_id} ended with status {run_status}; operator follow-up or repair is required"
                    ))
                    .with_metadata(json!({
                        "spawn": spawn,
                        "dispatch": dispatched,
                        "child_run": run,
                        "feedback": snapshot.get("feedback"),
                        "completed": false,
                    }));
                }
                if tokio::time::Instant::now() >= deadline {
                    return ToolOutput::error(format!(
                        "company_delegate_subagent: child run {run_id} did not reach a terminal status within {timeout_s}s (last status: {run_status})"
                    ))
                    .with_metadata(json!({
                        "spawn": spawn,
                        "dispatch": dispatched,
                        "child_run": run,
                        "completed": false,
                    }));
                }
                tokio::time::sleep(Duration::from_secs(2)).await;
            }
        }
        ToolOutput::success(format!(
            "delegated {role} subagent: spawn {spawn_id} dispatched; child task {}",
            spawn
                .get("child_task_id")
                .and_then(|v| v.as_str())
                .unwrap_or("<unknown>")
        ))
        .with_metadata(json!({ "spawn": spawn, "dispatch": dispatched }))
    }
}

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
                },
                "task_type_key": {
                    "type": "string",
                    "description": "Stable label for recurring work: the template id when the task comes from the task-template library (e.g. 'pm.resident-inbox-triage-daily'), otherwise a stable lowercase slug. Reuse the same key for every repeat of the same kind of task. Omit when unknown. Cannot be changed once set.",
                    "pattern": "^[a-z0-9][a-z0-9._-]{0,127}$"
                }
            },
            "required": ["title", "due_at", "priority"]
        })
    }

    async fn execute(&self, params: Value) -> ToolOutput {
        let execution_task_id = scope_task_id()
            .or_else(|| std::env::var("HSM_COMPANY_TASK_ID").ok())
            .filter(|value| !value.trim().is_empty());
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
        if let Some(execution_task_id) = execution_task_id {
            body["execution_task_id"] = json!(execution_task_id);
        }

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
            "task_type_key",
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
         Use `expected_version` when changing state from a known task-state event-log snapshot. \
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
                    "description": "New task state: open | in_progress | done | cancelled | blocked | closed | waiting_admin."
                },
                "expected_version": {
                    "type": "integer",
                    "minimum": 1,
                    "description": "Optional aggregate_version observed from the task-state event log; stale values are rejected."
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
        let mut aggregate_versions: Vec<i64> = Vec::new();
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

            let expected_version = match params.get("expected_version") {
                None => None,
                Some(value) => match value.as_i64() {
                    Some(version) if version > 0 => Some(version),
                    _ => {
                        return ToolOutput::error(
                            "company_update_task: expected_version must be a positive integer",
                        );
                    }
                },
            };

            let url = format!("{base}/api/company/tasks/{task_id}/state");
            let mut body = json!({ "state": state, "actor": actor });
            if let Some(version) = expected_version {
                body["expected_version"] = json!(version);
            }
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
                        let version =
                            serde_json::from_str::<Value>(&text)
                                .ok()
                                .and_then(|payload| {
                                    payload.get("aggregate_version").and_then(Value::as_i64)
                                });
                        if let Some(version) = version {
                            aggregate_versions.push(version);
                            results.push(format!("state → {state} (aggregate_version {version})"));
                        } else {
                            results.push(format!("state → {state}"));
                        }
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
        let meta = json!({
            "task_id": task_id,
            "operations": results,
            "aggregate_versions": aggregate_versions,
        });
        if had_error {
            // Populate both fields so UIs that only show `error` still get the full per-op summary
            // (e.g. "note appended" when state PATCH wrongly 404'd on the old bare /tasks/{id} path).
            ToolOutput {
                success: false,
                result: summary.clone(),
                error: Some(format!("company_update_task partial: {summary}")),
                metadata: Some(meta),
                data: None,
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

/// Semantic / hybrid workspace search over the company repo via the selected local backend.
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
        "Company-scoped workspace evidence over the company's hsmii_home. Use action=research \
         for unfamiliar, multi-file behavior questions: it returns a bounded JSON packet with \
         agent instructions, ranked source excerpts, line citations, and search provenance. \
         Follow the agent-research skill to use those leads and verify the owning source. \
         Use action=search for a focused semantic/hybrid lookup; use grep for exact literals. \
         Research uses indexed zg when enabled and available, otherwise lexical rg. \
         The search action uses the local \
         backend selected by HSM_WORKSPACE_SEARCH_BACKEND (auto prefers zvec-grep/zg and can \
         fall back to ColGREP). Actions: search (default), research, init, status. \
         zvec-grep supports semantic_only, include, path, and k; pattern and code_only require \
         the ColGREP backend. Use company_memory_search for ingested docs/PDFs; use grep for exact \
         literal matches only."
    }

    fn parameters_schema(&self) -> Value {
        json!({
            "type": "object",
            "properties": {
                "company_id": { "type": "string" },
                "task_id": { "type": "string" },
                "query": { "type": "string", "description": "Natural-language question or search query (required for research and search)." },
                "pattern": { "type": "string", "description": "Optional regex pre-filter (ColGREP only; zvec-grep rejects it explicitly)." },
                "action": {
                    "type": "string",
                    "enum": ["search", "research", "init", "status"],
                    "description": "search (default), research (cited agent packet), init (index hsmii_home), status."
                },
                "k": { "type": "integer", "description": "Max results (default 15)." },
                "include": { "type": "string", "description": "Glob filter e.g. *.rs or src/**/*.ts." },
                "semantic_only": { "type": "boolean" },
                "code_only": { "type": "boolean", "description": "ColGREP-only code filter; zvec-grep rejects it explicitly." },
                "path": { "type": "string", "description": "Relative subdir under workspace to scope search." },
                "research_scope": { "type": "string", "enum": ["code", "all"], "description": "Research only: source/config files (default) or all indexed text." },
                "research_backend": { "type": "string", "enum": ["auto", "rg", "zg"], "description": "Research only: system choice (default), lexical rg, or indexed zg." }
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
            "research_scope": p.get("research_scope").and_then(|v| v.as_str()),
            "research_backend": p.get("research_backend").and_then(|v| v.as_str()),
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

#[derive(Clone, Debug)]
struct PersistedResearchEvidence {
    memory_id: String,
    artifact_ref: String,
    body_hash: String,
    source: String,
    run_tag: String,
    claim_excerpt: String,
}

fn research_body_hash(body: &str) -> String {
    let mut hasher = Sha256::new();
    hasher.update(b"hsm.research-evidence-body.v1\0");
    hasher.update(body.as_bytes());
    format!("sha256:{:x}", hasher.finalize())
}

fn research_plan_ledger_value(plan: &ResearchPlan) -> Value {
    json!({
        "schema": "hsm.company-os.research-plan/v1",
        "budget": {
            "max_workers": plan.budget.max_workers,
            "max_steps": plan.budget.max_steps,
            "max_tool_calls": plan.budget.max_tool_calls,
            "max_tokens": plan.budget.max_tokens,
            "deadline_ms": plan.budget.deadline.as_millis()
        },
        "steps": plan.steps.iter().map(|step| json!({
            "step_id": step.id,
            "kind": format!("{:?}", step.kind),
            "dependencies": step.dependencies,
            "worker_identity": step.worker_identity,
            "budget": {
                "tool_calls": step.budget.tool_calls,
                "tokens": step.budget.tokens
            }
        })).collect::<Vec<_>>()
    })
}

#[derive(Clone, Debug)]
struct DurableResearchWorkflowLedger {
    client: Client,
    base: String,
    company_id: String,
    workflow_id: String,
    run_id: String,
    actor: String,
    plan: Value,
    route_plan: Value,
}

impl DurableResearchWorkflowLedger {
    async fn admit(
        client: Client,
        base: String,
        company_id: String,
        run_id: String,
        actor: String,
        goal: &str,
        route_plan: Value,
        plan: &ResearchPlan,
    ) -> Result<Self, String> {
        let plan = research_plan_ledger_value(plan);
        let url = format!("{base}/api/company/companies/{company_id}/workflows");
        let response = apply_company_bearer(client.post(&url))
            .json(&json!({
                "title": format!("Research DAG: {goal}"),
                "workflow_key": format!("research-dag:{run_id}"),
                "step_kind": "research_dag",
                "step_data": {
                    "schema": "hsm.company-os.research-workflow/v1",
                    "run_id": run_id,
                    "stage": "admitted",
                    "plan": plan,
                    "route_plan": route_plan
                },
                "held_by": actor,
                "meta": {
                    "schema": "hsm.company-os.research-workflow-meta/v1",
                    "run_id": run_id,
                    "execution_authority": "company_workflow_states",
                    // Identity-level separation only: the verifier is a
                    // distinct worker identity in the same process with the
                    // same credentials. What IS independent of the producer
                    // is the digest-bound reread of durable evidence.
                    "verifier_isolation": "in_process_shared_credentials"
                }
            }))
            .send()
            .await
            .map_err(|error| format!("research workflow admission request failed: {error}"))?;
        let status = response.status();
        let body = response_text_limited(response, MAX_COMPANY_PROVIDER_BODY_BYTES).await?;
        if !status.is_success() {
            return Err(format!(
                "research workflow admission failed with HTTP {}: {}",
                status.as_u16(),
                body
            ));
        }
        let response: Value = serde_json::from_str(&body)
            .map_err(|error| format!("research workflow admission response invalid: {error}"))?;
        let workflow_id = response["workflow"]["id"]
            .as_str()
            .filter(|value| uuid::Uuid::parse_str(value).is_ok())
            .ok_or_else(|| "research workflow admission returned no workflow id".to_string())?
            .to_string();
        let ledger = Self {
            client,
            base,
            company_id,
            workflow_id,
            run_id,
            actor,
            plan,
            route_plan,
        };
        ledger.transition("planning", "planning", None).await?;
        ledger.transition("executing", "executing", None).await?;
        Ok(ledger)
    }

    async fn transition(
        &self,
        to_phase: &str,
        stage: &str,
        report: Option<&Value>,
    ) -> Result<Value, String> {
        let url = format!(
            "{}/api/company/companies/{}/workflows/{}/transition",
            self.base, self.company_id, self.workflow_id
        );
        let mut step_data = json!({
            "schema": "hsm.company-os.research-workflow/v1",
            "run_id": self.run_id,
            "stage": stage,
            "plan": self.plan,
            "route_plan": self.route_plan
        });
        if let Some(report) = report {
            step_data["report"] = report.clone();
        }
        let response = apply_company_bearer(self.client.post(url))
            .json(&json!({
                "to_phase": to_phase,
                "triggered_by": self.actor,
                "trigger_kind": "automatic",
                "notes": if to_phase == "failed" {
                    format!("research DAG {} settled with a non-complete outcome", self.run_id)
                } else {
                    format!("research DAG {} advanced to {to_phase}", self.run_id)
                },
                "step_kind": "research_dag",
                "step_data": step_data,
                "held_by": self.actor
            }))
            .send()
            .await
            .map_err(|error| format!("research workflow transition request failed: {error}"))?;
        let status = response.status();
        let body = response_text_limited(response, MAX_COMPANY_PROVIDER_BODY_BYTES).await?;
        if !status.is_success() {
            return Err(format!(
                "research workflow transition to {to_phase} failed with HTTP {}: {}",
                status.as_u16(),
                body
            ));
        }
        serde_json::from_str(&body)
            .map_err(|error| format!("research workflow transition response invalid: {error}"))
    }

    async fn settle(&self, report: &Value, completed: bool) -> Result<Value, String> {
        self.transition(
            if completed { "complete" } else { "failed" },
            "terminal",
            Some(report),
        )
        .await
    }
}

fn persisted_research_evidence_from_append(
    output: &ToolOutput,
    expected_source: &str,
    run_id: &str,
) -> Result<PersistedResearchEvidence, String> {
    let response = output
        .metadata
        .as_ref()
        .and_then(|metadata| metadata.get("response"))
        .and_then(Value::as_str)
        .ok_or_else(|| "memory append response metadata is missing".to_string())?;
    let response: Value = serde_json::from_str(response)
        .map_err(|error| format!("memory append response is not JSON: {error}"))?;
    let entry = response
        .get("entry")
        .and_then(Value::as_object)
        .ok_or_else(|| "memory append response has no entry".to_string())?;
    let memory_id = entry
        .get("id")
        .and_then(Value::as_str)
        .filter(|value| uuid::Uuid::parse_str(value).is_ok())
        .ok_or_else(|| "memory append response has no valid entry id".to_string())?
        .to_string();
    let body = entry
        .get("body")
        .and_then(Value::as_str)
        .ok_or_else(|| "memory append response has no persisted body".to_string())?;
    let source = entry
        .get("source")
        .and_then(Value::as_str)
        .ok_or_else(|| "memory append response has no persisted source".to_string())?;
    if source != expected_source {
        return Err(format!(
            "memory append source mismatch: expected {expected_source}, got {source}"
        ));
    }
    let run_tag = format!("research-run:{run_id}");
    let has_run_tag = entry
        .get("tags")
        .and_then(Value::as_array)
        .is_some_and(|tags| tags.iter().any(|tag| tag.as_str() == Some(&run_tag)));
    if !has_run_tag {
        return Err("memory append response is missing the research run tag".to_string());
    }
    let claim_excerpt = bounded_research_claim_excerpt(body);
    if claim_excerpt.is_empty() {
        return Err("memory append response has no extractive claim surface".to_string());
    }
    Ok(PersistedResearchEvidence {
        artifact_ref: format!("company-memory://{memory_id}"),
        memory_id,
        body_hash: research_body_hash(body),
        source: source.to_string(),
        run_tag,
        claim_excerpt,
    })
}

fn bounded_research_claim_excerpt(body: &str) -> String {
    fn first_string(value: &Value) -> Option<&str> {
        match value {
            Value::String(value) if !value.trim().is_empty() => Some(value),
            Value::Array(values) => values.iter().find_map(first_string),
            Value::Object(values) => values.values().find_map(first_string),
            _ => None,
        }
    }

    let parsed = serde_json::from_str::<Value>(body).ok();
    let candidate = parsed.as_ref().and_then(first_string).unwrap_or(body);
    let normalized = candidate.split_whitespace().collect::<Vec<_>>().join(" ");
    if normalized.len() <= 512 {
        return normalized;
    }
    let mut end = 512;
    while !normalized.is_char_boundary(end) {
        end -= 1;
    }
    normalized[..end].trim_end().to_string()
}

#[derive(Clone)]
struct DurableResearchCitationVerifier {
    client: Client,
    base: String,
    company_id: String,
    expected: Arc<tokio::sync::Mutex<HashMap<String, PersistedResearchEvidence>>>,
}

impl DurableResearchCitationVerifier {
    async fn verify(&self, synthesis: &EvidenceArtifact) -> Vec<CitationVerdict> {
        let expected = self.expected.lock().await.clone();
        let mut verdicts = Vec::with_capacity(synthesis.citations.len());
        for citation in &synthesis.citations {
            let mut verified = Vec::with_capacity(citation.evidence.len());
            let mut reason_code = "durable_evidence_content_verified".to_string();
            for reference in &citation.evidence {
                let Some(record) = expected.get(&reference.artifact_ref) else {
                    reason_code = "unknown_durable_evidence_ref".to_string();
                    verified.clear();
                    break;
                };
                let url = format!(
                    "{}/api/company/companies/{}/memory/{}",
                    self.base, self.company_id, record.memory_id
                );
                let response = match apply_company_bearer(self.client.get(&url)).send().await {
                    Ok(response) => response,
                    Err(_) => {
                        reason_code = "durable_evidence_reread_failed".to_string();
                        verified.clear();
                        break;
                    }
                };
                let status = response.status();
                let body =
                    match response_text_limited(response, MAX_COMPANY_PROVIDER_BODY_BYTES).await {
                        Ok(body) if status.is_success() => body,
                        _ => {
                            reason_code = "durable_evidence_reread_failed".to_string();
                            verified.clear();
                            break;
                        }
                    };
                let entry: Value = match serde_json::from_str::<Value>(&body)
                    .ok()
                    .and_then(|value| value.get("entry").cloned())
                {
                    Some(entry) => entry,
                    None => {
                        reason_code = "durable_evidence_schema_invalid".to_string();
                        verified.clear();
                        break;
                    }
                };
                let content_matches = entry.get("id").and_then(Value::as_str)
                    == Some(record.memory_id.as_str())
                    && entry.get("source").and_then(Value::as_str) == Some(record.source.as_str())
                    && entry
                        .get("body")
                        .and_then(Value::as_str)
                        .is_some_and(|body| research_body_hash(body) == record.body_hash)
                    && entry
                        .get("tags")
                        .and_then(Value::as_array)
                        .is_some_and(|tags| {
                            tags.iter()
                                .any(|tag| tag.as_str() == Some(record.run_tag.as_str()))
                        });
                if !content_matches {
                    reason_code = "durable_evidence_content_mismatch".to_string();
                    verified.clear();
                    break;
                }
                let body = entry
                    .get("body")
                    .and_then(Value::as_str)
                    .unwrap_or_default();
                if !claim_is_extractively_supported(&citation.claim, body) {
                    reason_code =
                        "durable_evidence_does_not_extractively_support_claim".to_string();
                    verified.clear();
                    break;
                }
                verified.push(reference.clone());
            }
            let supported =
                !citation.evidence.is_empty() && verified.len() == citation.evidence.len();
            verdicts.push(CitationVerdict {
                citation_id: citation.id.clone(),
                supported,
                evidence: verified,
                reason_code: if supported {
                    "durable_evidence_extractive_claim_verified".to_string()
                } else {
                    reason_code
                },
            });
        }
        verdicts
    }
}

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

    async fn execute_research_dag(
        &self,
        params: &Value,
        goal: &str,
        query: &str,
        work_mode: &str,
        include_workspace: bool,
        max_evidence_items: usize,
        persist: bool,
        route_plan: Value,
    ) -> ToolOutput {
        let run_id = uuid::Uuid::new_v4().to_string();
        let base = company_api_base();
        let company_id = if let Some(company_id) = resolve_company_id_param(params) {
            company_id
        } else if let Some(task_id) = resolve_task_id(params) {
            match resolve_from_llm_context(&self.memory_append.client, &base, &task_id).await {
                Ok((company_id, _)) => company_id,
                Err(error) => return ToolOutput::error(error),
            }
        } else {
            return ToolOutput::error(
                "company_retrieval_program_run research route requires company_id or task_id",
            );
        };
        // The research path interpolates company_id into ledger and evidence
        // reread URLs; only a UUID may reach those (memory_id/workflow_id are
        // already validated on the same paths).
        if uuid::Uuid::parse_str(company_id.trim()).is_err() {
            return ToolOutput::error(
                "company_retrieval_program_run: company_id must be a UUID for the research route",
            );
        }
        let mut retrieval_steps = vec![ResearchStep {
            id: "retrieve_memory".to_string(),
            kind: ResearchStepKind::Retrieval,
            dependencies: vec!["planner".to_string()],
            worker_identity: "memory-retriever".to_string(),
            budget: StepBudget {
                tool_calls: 2,
                tokens: 800,
            },
        }];
        if include_workspace {
            retrieval_steps.push(ResearchStep {
                id: "retrieve_workspace".to_string(),
                kind: ResearchStepKind::Retrieval,
                dependencies: vec!["planner".to_string()],
                worker_identity: "workspace-retriever".to_string(),
                budget: StepBudget {
                    tool_calls: 2,
                    tokens: 800,
                },
            });
        }
        let retrieval_ids: Vec<String> =
            retrieval_steps.iter().map(|step| step.id.clone()).collect();
        let mut steps = vec![ResearchStep {
            id: "planner".to_string(),
            kind: ResearchStepKind::Planner,
            dependencies: vec![],
            worker_identity: "research-planner".to_string(),
            budget: StepBudget {
                tool_calls: 0,
                tokens: 200,
            },
        }];
        steps.extend(retrieval_steps);
        steps.push(ResearchStep {
            id: "synthesis".to_string(),
            kind: ResearchStepKind::Synthesis,
            dependencies: retrieval_ids,
            worker_identity: "research-synthesizer".to_string(),
            budget: StepBudget {
                tool_calls: 0,
                tokens: 1_500,
            },
        });
        steps.push(ResearchStep {
            id: "citation_verifier".to_string(),
            kind: ResearchStepKind::CitationVerifier,
            dependencies: vec!["synthesis".to_string()],
            worker_identity: "independent-citation-verifier".to_string(),
            budget: StepBudget {
                tool_calls: 0,
                tokens: 800,
            },
        });
        let plan = ResearchPlan {
            steps,
            budget: ResearchBudget {
                max_workers: if include_workspace { 2 } else { 1 },
                max_steps: 5,
                max_tool_calls: if include_workspace { 4 } else { 2 },
                max_tokens: if include_workspace { 4_100 } else { 3_300 },
                deadline: Duration::from_secs(90),
            },
        };
        if let Err(error) = ResearchWorkflowExecutor::validate(&plan) {
            return ToolOutput::error(format!("research DAG validation failed: {error}"))
                .with_metadata(json!({ "route_plan": route_plan, "run_id": run_id }));
        }
        // Fail closed on cancellation authority: without a bound scope the
        // token would be an orphan nobody can cancel. The native runtime
        // adapter and Company OS auto-dispatch bind it; any other executor
        // must opt in via with_company_research_cancellation.
        let Some(cancellation) = research_cancellation_for_call() else {
            return ToolOutput::error(
                "company_retrieval_program_run: research requires a bound cancellation scope (with_company_research_cancellation)",
            )
            .with_metadata(json!({ "route_plan": route_plan, "run_id": run_id }));
        };
        if cancellation.is_cancelled() {
            return ToolOutput::error(
                "company_retrieval_program_run: research cancelled before admission",
            )
            .with_metadata(json!({ "route_plan": route_plan, "run_id": run_id }));
        }
        // The plan deadline bounds the WHOLE run including ledger admission —
        // admit alone could otherwise spend several 45s HTTP timeouts before
        // the executor's own deadline clock starts.
        let overall_deadline = tokio::time::Instant::now() + plan.budget.deadline;
        let ledger = match tokio::time::timeout_at(
            overall_deadline,
            DurableResearchWorkflowLedger::admit(
                self.memory_append.client.clone(),
                base.clone(),
                company_id.clone(),
                run_id.clone(),
                resolve_actor(params),
                goal,
                route_plan.clone(),
                &plan,
            ),
        )
        .await
        .unwrap_or_else(|_| Err("research ledger admission exceeded the plan deadline".to_string()))
        {
            Ok(ledger) => ledger,
            Err(error) => {
                return ToolOutput::error(format!(
                    "research DAG durable workflow admission failed: {error}"
                ))
                .with_metadata(json!({ "route_plan": route_plan, "run_id": run_id }));
            }
        };
        let expected_evidence = Arc::new(tokio::sync::Mutex::new(HashMap::<
            String,
            PersistedResearchEvidence,
        >::new()));
        let durable_verifier = DurableResearchCitationVerifier {
            client: self.memory_append.client.clone(),
            base,
            company_id: company_id.clone(),
            expected: expected_evidence.clone(),
        };
        let mut base_params = params.clone();
        base_params["company_id"] = json!(company_id);
        let query = query.to_string();
        let goal = goal.to_string();
        let workspace_action = if params
            .get("workspace_research")
            .and_then(Value::as_bool)
            .unwrap_or(false)
        {
            "research"
        } else {
            "search"
        };
        let goal_for_worker = goal.clone();
        let run_for_worker = run_id.clone();
        let memory_search = &self.memory_search;
        let workspace_colgrep = &self.workspace_colgrep;
        let memory_append = &self.memory_append;
        let report = ResearchWorkflowExecutor::execute(
            plan,
            cancellation.clone(),
            move |request| {
                let expected_evidence = expected_evidence.clone();
                let durable_verifier = durable_verifier.clone();
                let params = base_params.clone();
                let query = query.clone();
                let goal = goal_for_worker.clone();
                let run_id = run_for_worker.clone();
                async move {
                    match request.step.kind {
                        ResearchStepKind::Planner => {
                            request.context.charge_tokens(100).map_err(|error| {
                                WorkerFailure::new("planner_budget", format!("{error:?}"))
                            })?;
                            Ok(EvidenceArtifact {
                                artifact_ref: format!("company-research://{run_id}/planner"),
                                produced_by: request.step.worker_identity,
                                evidence: vec![],
                                citations: vec![],
                                citation_verdicts: vec![],
                            })
                        }
                        ResearchStepKind::Retrieval => {
                            request.context.charge_tool_calls(1).map_err(|error| {
                                WorkerFailure::new("retrieval_budget", format!("{error:?}"))
                            })?;
                            let out = if request.step.id == "retrieve_memory" {
                                let mut memory_request = json!({
                                    "company_id": params.get("company_id").cloned().unwrap_or(Value::Null),
                                    "task_id": params.get("task_id").cloned().unwrap_or(Value::Null),
                                    "mode": "shared",
                                    "q": query,
                                    "intent": "research",
                                    "surface": "full"
                                });
                                // The research route reads full bodies by
                                // design (extractive citations), but it must
                                // not silently escape the caller's partition
                                // filters on the way.
                                for key in ["context_key", "artifact_type"] {
                                    if let Some(value) = params
                                        .get(key)
                                        .and_then(Value::as_str)
                                        .map(str::trim)
                                        .filter(|value| !value.is_empty())
                                    {
                                        memory_request[key] = json!(value);
                                    }
                                }
                                memory_search.execute(memory_request).await
                            } else {
                                let mut workspace_request = json!({
                                    "company_id": params.get("company_id").cloned().unwrap_or(Value::Null),
                                    "task_id": params.get("task_id").cloned().unwrap_or(Value::Null),
                                    "query": query,
                                    "k": max_evidence_items,
                                    "action": workspace_action
                                });
                                if let Some(include) = params
                                    .get("workspace_include")
                                    .and_then(Value::as_str)
                                    .map(str::trim)
                                    .filter(|value| !value.is_empty())
                                {
                                    workspace_request["include"] = json!(include);
                                }
                                workspace_colgrep.execute(workspace_request).await
                            };
                            if !out.success {
                                return Err(WorkerFailure::new(
                                    "retrieval_failed",
                                    out.error.unwrap_or_else(|| "retrieval tool failed".to_string()),
                                ));
                            }
                            let payload = tool_output_value(&out);
                            request.context.charge_tool_calls(1).map_err(|error| {
                                WorkerFailure::new("evidence_persist_budget", format!("{error:?}"))
                            })?;
                            let source = format!("research_dag:{}", request.step.id);
                            let append = memory_append
                                .execute(json!({
                                    "company_id": params.get("company_id").cloned().unwrap_or(Value::Null),
                                    "task_id": params.get("task_id").cloned().unwrap_or(Value::Null),
                                    "scope": "shared",
                                    "title": format!("Research evidence: {} / {}", goal, request.step.id),
                                    "body": truncate_json_string(&payload, 12000),
                                    "tags": ["artifact:briefing", "ctx:research", format!("research-run:{run_id}"), format!("research-step:{}", request.step.id)],
                                    "source": source,
                                    "kind": "general"
                                }))
                                .await;
                            if !append.success {
                                return Err(WorkerFailure::new(
                                    "evidence_persist_failed",
                                    append.error.unwrap_or_else(|| "memory append failed".to_string()),
                                ));
                            }
                            let persisted = persisted_research_evidence_from_append(
                                &append,
                                &format!("research_dag:{}", request.step.id),
                                &run_id,
                            )
                            .map_err(|error| {
                                WorkerFailure::new("evidence_reference_invalid", error)
                            })?;
                            let evidence_ref = persisted.artifact_ref.clone();
                            expected_evidence
                                .lock()
                                .await
                                .insert(evidence_ref.clone(), persisted);
                            Ok(EvidenceArtifact {
                                artifact_ref: evidence_ref.clone(),
                                produced_by: request.step.worker_identity,
                                evidence: vec![EvidenceRef {
                                    artifact_ref: evidence_ref,
                                }],
                                citations: vec![],
                                citation_verdicts: vec![],
                            })
                        }
                        ResearchStepKind::Synthesis => {
                            request.context.charge_tokens(1_000).map_err(|error| {
                                WorkerFailure::new("synthesis_budget", format!("{error:?}"))
                            })?;
                            let evidence: Vec<EvidenceRef> = request
                                .dependency_artifacts
                                .iter()
                                .flat_map(|artifact| artifact.evidence.iter().cloned())
                                .collect();
                            let expected = expected_evidence.lock().await;
                            let citations = evidence
                                .iter()
                                .enumerate()
                                .map(|(index, evidence)| {
                                    let claim = expected
                                        .get(&evidence.artifact_ref)
                                        .map(|record| record.claim_excerpt.clone())
                                        .ok_or_else(|| {
                                            WorkerFailure::new(
                                                "missing_durable_claim_surface",
                                                format!(
                                                    "no durable claim surface for {}",
                                                    evidence.artifact_ref
                                                ),
                                            )
                                        })?;
                                    Ok(Citation {
                                        id: format!("citation-{}", index + 1),
                                        claim,
                                        evidence: vec![evidence.clone()],
                                    })
                                })
                                .collect::<Result<Vec<_>, WorkerFailure>>()?;
                            Ok(EvidenceArtifact {
                                artifact_ref: format!("company-research://{run_id}/synthesis"),
                                produced_by: request.step.worker_identity,
                                evidence,
                                citations,
                                citation_verdicts: vec![],
                            })
                        }
                        ResearchStepKind::CitationVerifier => {
                            request.context.charge_tokens(500).map_err(|error| {
                                WorkerFailure::new("verifier_budget", format!("{error:?}"))
                            })?;
                            let synthesis = request.dependency_artifacts.first().ok_or_else(|| {
                                WorkerFailure::new("missing_synthesis", "verifier has no synthesis")
                            })?;
                            let verdicts = durable_verifier.verify(synthesis).await;
                            Ok(EvidenceArtifact {
                                artifact_ref: format!("company-research://{run_id}/verification"),
                                produced_by: request.step.worker_identity,
                                evidence: synthesis.evidence.clone(),
                                citations: vec![],
                                citation_verdicts: verdicts,
                            })
                        }
                    }
                }
            },
        )
        .await;
        let report = match report {
            Ok(report) => report,
            Err(error) => {
                let failure = json!({
                    "schema": "hsm.company-os.research-report/v1",
                    "run_id": run_id,
                    "outcome": "ValidationFailed",
                    "error": error.to_string()
                });
                let settlement =
                    tokio::time::timeout(Duration::from_secs(10), ledger.settle(&failure, false))
                        .await
                        .unwrap_or_else(|_| Err("research ledger settle timed out".to_string()));
                return ToolOutput::error(format!("research DAG validation failed: {error}"))
                    .with_metadata(json!({
                        "route_plan": route_plan,
                        "run_id": run_id,
                        "workflow_id": ledger.workflow_id,
                        "settlement": settlement
                    }));
            }
        };
        let completed = matches!(report.outcome, TerminalOutcome::Completed);
        let report_value = json!({
            "schema": "hsm.company-os.research-report/v1",
            "run_id": run_id,
            "workflow_id": ledger.workflow_id,
            "outcome": format!("{:?}", report.outcome),
            "usage": { "tool_calls": report.usage.tool_calls, "tokens": report.usage.tokens },
            "steps": report.steps.iter().map(|step| json!({
                "step_id": step.step_id,
                "status": format!("{:?}", step.status),
                "usage": { "tool_calls": step.usage.tool_calls, "tokens": step.usage.tokens }
            })).collect::<Vec<_>>(),
            "artifact_refs": report.artifacts.iter().map(|(step, artifact)| json!({
                "step": step,
                "artifact_ref": artifact.artifact_ref,
                "produced_by": artifact.produced_by,
                "citations": artifact.citations.iter().map(|citation| json!({
                    "citation_id": citation.id,
                    "claim": citation.claim,
                    "evidence": citation.evidence.iter().map(|reference| &reference.artifact_ref).collect::<Vec<_>>()
                })).collect::<Vec<_>>(),
                "citation_verdicts": artifact.citation_verdicts.iter().map(|verdict| json!({
                    "citation_id": verdict.citation_id,
                    "supported": verdict.supported,
                    "evidence": verdict.evidence.iter().map(|reference| &reference.artifact_ref).collect::<Vec<_>>(),
                    "reason_code": verdict.reason_code
                })).collect::<Vec<_>>()
            })).collect::<Vec<_>>(),
            "route_plan": route_plan
        });
        let workflow_settlement = match tokio::time::timeout(
            Duration::from_secs(10),
            ledger.settle(&report_value, completed),
        )
        .await
        .unwrap_or_else(|_| Err("research ledger settle timed out".to_string()))
        {
            Ok(settlement) => settlement,
            Err(error) => {
                return ToolOutput::error(format!(
                    "research DAG terminal workflow settlement failed: {error}"
                ))
                .with_metadata(json!({
                    "research": report_value,
                    "workflow_id": ledger.workflow_id,
                    "workflow_settled": false
                }));
            }
        };
        let persisted = if persist {
            let append = self
                .memory_append
                .execute(json!({
                    "company_id": params.get("company_id").cloned().unwrap_or(Value::Null),
                    "task_id": params.get("task_id").cloned().unwrap_or(Value::Null),
                    "scope": "shared",
                    "title": format!("Research DAG report: {goal}"),
                    "body": truncate_json_string(&report_value, 12000),
                    "tags": ["artifact:briefing", "ctx:research", format!("research-run:{run_id}"), format!("work_mode:{work_mode}")],
                    "source": "company_retrieval_program_research_dag",
                    "kind": "general"
                }))
                .await;
            json!({ "ok": append.success, "error": append.error, "metadata": append.metadata })
        } else {
            Value::Null
        };
        let metadata = json!({
            "research": report_value,
            "persisted": persisted,
            "workflow_id": ledger.workflow_id,
            "workflow_settled": true,
            "workflow_settlement": workflow_settlement
        });
        if completed {
            ToolOutput::success("bounded research DAG completed with verified citations")
                .with_metadata(metadata)
        } else {
            ToolOutput::error(format!(
                "research DAG did not finalize: {:?}",
                report.outcome
            ))
            .with_metadata(metadata)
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
        "Run a bounded retrieval program for Company OS knowledge work. It composes cheap memory search and optional workspace evidence, then persists a shared evidence artifact. Set workspace_research=true for unfamiliar, multi-file repo diagnosis to get a cited agent packet. Focused workspace search remains the default. Use before finalizing research_brief, repo_diagnosis, decision_memo, or document_extract when evidence is needed."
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
                "intent": { "type": "string", "enum": ["auto", "exact_factual", "semantic", "temporal", "relational", "global_synthesis", "research"], "description": "Adaptive retrieval intent. Research is the only route that executes a worker DAG." },
                "include_workspace": { "type": "boolean", "description": "Also run workspace_colgrep when true." },
                "workspace_research": { "type": "boolean", "description": "Use bounded cited agent research for the workspace step (default false). Best for unfamiliar, multi-file repo diagnosis." },
                "workspace_include": { "type": "string", "description": "Optional workspace glob filter." },
                "max_evidence_items": { "type": "integer", "description": "Bound evidence items, default 6, max 12." },
                "persist": { "type": "boolean", "description": "Persist evidence artifact to shared memory, default true. Research intent requires true because verification rereads durable evidence." }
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
        let workspace_research = p
            .get("workspace_research")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        let include_workspace = p
            .get("include_workspace")
            .and_then(|v| v.as_bool())
            .unwrap_or(matches!(work_mode, "repo_diagnosis") || workspace_research);
        let persist = p.get("persist").and_then(|v| v.as_bool()).unwrap_or(true);
        let intent_override =
            match RetrievalIntent::parse_override(p.get("intent").and_then(Value::as_str)) {
                Ok(intent) => intent,
                Err(error) => return ToolOutput::error(error),
            };
        let adaptive_plan = build_adaptive_retrieval_plan(AdaptiveRetrievalRequest {
            query,
            intent_override,
            has_temporal_filters: false,
            output_limit: max_evidence_items,
        });
        let route_plan_value = serde_json::to_value(&adaptive_plan).unwrap_or_else(|_| json!({}));
        if adaptive_plan.primary_intent == RetrievalIntent::Research {
            if !persist {
                return ToolOutput::error(
                    "company_retrieval_program_run: research intent requires persist=true so the independent verifier can reread durable evidence",
                )
                .with_metadata(json!({ "route_plan": route_plan_value }));
            }
            return self
                .execute_research_dag(
                    &p,
                    goal,
                    query,
                    work_mode,
                    include_workspace,
                    max_evidence_items,
                    persist,
                    route_plan_value,
                )
                .await;
        }

        let mut memory_params = json!({
            "company_id": p.get("company_id").cloned().unwrap_or(Value::Null),
            "task_id": p.get("task_id").cloned().unwrap_or(Value::Null),
            "mode": "shared",
            "q": query,
            "surface": "l0_l1",
            "path": "auto",
            "intent": adaptive_plan.primary_intent.as_str()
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
                "k": max_evidence_items,
                "action": if workspace_research { "research" } else { "search" }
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
            "route_plan": route_plan_value,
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
                    data: out.data,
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

/// The bound worker-turn scope (`scope_company_id`/`scope_task_id`, set by
/// the harness around the whole turn via `with_company_tool_scope`) is the
/// authoritative caller identity: unlike a tool-call param it cannot be
/// chosen by the agent itself. Only when no worker scope is bound at all
/// (e.g. an unscoped/test caller — the same situation `create` would have
/// seen) do we fall back to the caller-supplied param, matching how the
/// session's own `company_id`/`task_id` was resolved at creation time.
fn caller_scope_field(field: &str, params: &Value) -> Option<String> {
    let scoped = match field {
        "company_id" => scope_company_id(),
        "task_id" => scope_task_id(),
        _ => None,
    };
    scoped.or_else(|| {
        params
            .get(field)
            .and_then(|v| v.as_str())
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string)
    })
}

/// A session is only readable/closeable by a caller whose own scope
/// (`caller_scope_field`) matches the scope the session was created under.
/// A field the session was never scoped to (stored as null/absent) is not
/// enforced, so pre-existing unscoped local sessions keep working; any
/// field that *was* scoped must match the caller's own value. Fail closed
/// on any other mismatch.
fn workspace_session_access_allowed(meta: &Value, caller_params: &Value) -> bool {
    let field_match = |field: &str| -> bool {
        let stored = meta
            .get(field)
            .and_then(|v| v.as_str())
            .map(str::trim)
            .filter(|s| !s.is_empty());
        let caller = caller_scope_field(field, caller_params);
        match stored {
            None => caller.is_none(),
            Some(stored_val) => caller.as_deref() == Some(stored_val),
        }
    };
    field_match("company_id") && field_match("task_id")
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
                let requested_scope = json!({
                    "company_id": p.get("company_id").cloned().unwrap_or(Value::Null),
                    "task_id": p.get("task_id").cloned().unwrap_or(Value::Null),
                });
                if !workspace_session_access_allowed(&requested_scope, &p) {
                    return ToolOutput::error(
                        "company_workspace_session_run create refused: requested session scope does not match the caller's company/task scope",
                    );
                }
                // A caller-selected stable id must never reopen an existing
                // workspace and replace its scope metadata. `create_dir` is
                // exclusive, so concurrent creates with the same id cannot
                // race through an exists-then-write check.
                if let Err(e) = std::fs::create_dir_all(workspace_session_root()) {
                    return ToolOutput::error(format!(
                        "company_workspace_session_run create failed: {e}"
                    ));
                }
                if let Err(e) = std::fs::create_dir(&root) {
                    return ToolOutput::error(format!(
                        "company_workspace_session_run create failed: {e}"
                    ));
                }
                if let Err(e) =
                    std::fs::create_dir(&uploads).and_then(|_| std::fs::create_dir(&artifacts))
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
                    Ok(meta) => {
                        if !workspace_session_access_allowed(&meta, &p) {
                            return ToolOutput::error(
                                "company_workspace_session_run get refused: session belongs to a different company/task scope",
                            );
                        }
                        ToolOutput::success("ephemeral workspace session loaded").with_metadata(
                            json!({ "session": meta, "metadata_path": metadata_path }),
                        )
                    }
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
                        ));
                    }
                };
                let mut meta: Value = match serde_json::from_str(&raw) {
                    Ok(v) => v,
                    Err(e) => {
                        return ToolOutput::error(format!("session metadata parse failed: {e}"));
                    }
                };
                if !workspace_session_access_allowed(&meta, &p) {
                    return ToolOutput::error(
                        "company_workspace_session_run close refused: session belongs to a different company/task scope",
                    );
                }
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
        "Run Company OS Scenario Lab as a structured tool call. Generic scenarios create a cited report directly. Workflow-economics conversations first resolve an immutable evidence snapshot plus operator assumptions, expose missing inputs, and return a server-issued confirmation nonce; the deterministic calculator only runs when a later call echoes that nonce (confirmation_nonce), never in the same call that produced the draft."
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
                    "enum": ["what_if", "forecast", "risk", "capacity", "demand", "decision", "workflow_economics"],
                    "description": "Optional explicit Scenario Lab mode."
                },
                "workflow_economics": {
                    "type": "object",
                    "description": "Conversational draft request. Caller values are always operator assumptions; observed evidence and formula outputs are resolved only by Company OS.",
                    "properties": {
                        "workflow_key": {"type":"string"},
                        "workflow_version": {"type":"string"},
                        "evidence_snapshot_id": {"type":"string"},
                        "pricing_basis": {
                            "type":"string",
                            "enum":["customer_value_per_workflow"]
                        },
                        "assumptions": {
                            "type":"object",
                            "properties": {
                                "workflow_volume": {"type":"string"},
                                "customer_value_per_workflow": {"type":"string"},
                                "variable_cost_per_workflow": {"type":"string"},
                                "fixed_cost_per_window": {"type":"string"},
                                "active_human_review_seconds_per_workflow": {"type":"string"},
                                "loaded_human_labor_cost_per_hour": {"type":"string"}
                            },
                            "additionalProperties": false
                        },
                        "sensitivity": {"type":"object"},
                        "confirmation_nonce": {
                            "type":"string",
                            "description":"Server-issued nonce from a previously resolved draft (confirmation.nonce in that response). Required to run the calculator; it must be echoed from a distinct, later call after the operator reviewed the draft. Booleans or made-up values cannot confirm."
                        }
                    },
                    "required":["workflow_key"],
                    "additionalProperties": false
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
        if let Some(economics) = p.get("workflow_economics").and_then(Value::as_object) {
            let Some(source_task_id) = p
                .get("source_task_id")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|value| !value.is_empty())
                .map(str::to_owned)
                .or_else(|| resolve_task_id(&p))
            else {
                return ToolOutput::error(
                    "company_scenario_run: workflow_economics requires an explicit company task",
                );
            };
            if economics.contains_key("observed_evidence")
                || economics.contains_key("calculator_output")
                || economics.contains_key("formula_results")
            {
                return ToolOutput::error(
                    "company_scenario_run: model-authored observed evidence or formula output is prohibited",
                );
            }
            let Some(workflow_key) = economics
                .get("workflow_key")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|value| !value.is_empty())
            else {
                return ToolOutput::error(
                    "company_scenario_run: workflow_economics.workflow_key is required",
                );
            };
            let resolve_body = json!({
                "workflow_key": workflow_key,
                "workflow_version": economics.get("workflow_version"),
                "evidence_snapshot_id": economics.get("evidence_snapshot_id"),
                "source_task_id": source_task_id,
                "pricing_basis": economics.get("pricing_basis").and_then(Value::as_str).unwrap_or("customer_value_per_workflow"),
                "assumptions": economics.get("assumptions").cloned().unwrap_or_else(|| json!({})),
                "sensitivity": economics.get("sensitivity").cloned(),
                "created_by": resolve_actor(&p)
            });
            let base = company_api_base();
            let resolve_url =
                format!("{base}/api/company/companies/{company_id}/scenarios/economics/resolve");
            let resolve_response =
                match apply_company_bearer(self.client.post(&resolve_url).json(&resolve_body))
                    .send()
                    .await
                {
                    Ok(response) => response,
                    Err(error) => {
                        return ToolOutput::error(format!(
                            "company_scenario_run economics resolution failed: {error}"
                        ));
                    }
                };
            let resolve_status = resolve_response.status();
            let resolve_text = match response_text_limited(
                resolve_response,
                MAX_COMPANY_PROVIDER_BODY_BYTES,
            )
            .await
            {
                Ok(text) => text,
                Err(error) => {
                    return ToolOutput::error(format!(
                        "company_scenario_run economics resolution: {error}"
                    ));
                }
            };
            if !resolve_status.is_success() {
                return ToolOutput::error(format!(
                    "company_scenario_run economics resolution failed HTTP {}: {}",
                    resolve_status.as_u16(),
                    resolve_text
                ));
            }
            let resolved: Value = match serde_json::from_str(&resolve_text) {
                Ok(value) => value,
                Err(error) => {
                    return ToolOutput::error(format!(
                        "company_scenario_run economics resolution returned invalid JSON: {error}"
                    ));
                }
            };
            let ready = resolved.get("status").and_then(Value::as_str) == Some("ready");
            // The confirmation is a server-issued nonce bound to the resolved
            // draft, echoed by the caller from a distinct earlier turn. A
            // boolean or same-call value can never confirm the run.
            let supplied_nonce = economics
                .get("confirmation_nonce")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|value| !value.is_empty())
                .map(str::to_owned);
            if !ready || supplied_nonce.is_none() {
                return ToolOutput::success("workflow economics draft resolved").with_metadata(
                    json!({
                        "schema": "company_os.tool_call.company_scenario_run.v2",
                        "tool_name": TOOL_SCENARIO_RUN,
                        "route": "schema_tool_call",
                        "phase": "draft_resolution",
                        "requires_confirmation": ready && supplied_nonce.is_none(),
                        "confirmation_nonce_expectation": "echo confirmation.nonce from this draft in a later call to run the calculator",
                        "request": resolve_body,
                        "body": resolved,
                        "authority": {
                            "can_approve": false,
                            "can_dispatch": false,
                            "can_mutate_operational_inputs": false
                        }
                    }),
                );
            }
            let supplied_nonce = supplied_nonce.expect("checked above");
            // Whether `supplied_nonce` genuinely came from a distinct earlier
            // turn (rather than this same call's fresh, randomly-minted
            // resolve above) cannot be determined client-side — every
            // `/scenarios/economics/resolve` call issues a new nonce, so
            // comparing it against the caller-supplied one is not a
            // meaningful same-call check. That validation is enforced
            // server-side by `consume_confirmation_nonce_tx`, which rejects
            // an unknown, already-consumed, or specification-mismatched
            // nonce when `/scenarios/run` is called below.
            let Some(specification) = resolved.get("workflow_economics").cloned() else {
                return ToolOutput::error(
                    "company_scenario_run: ready economics draft omitted its typed specification",
                );
            };
            let run_body = json!({
                "prompt": prompt,
                "scenario_type": "workflow_economics",
                "source_task_id": source_task_id,
                "created_by": resolve_actor(&p),
                "create_tasks": p.get("create_tasks").and_then(Value::as_bool).unwrap_or(false),
                "workflow_economics": specification,
                "confirmation_nonce": supplied_nonce
            });
            let run_url = format!("{base}/api/company/companies/{company_id}/scenarios/run");
            let run_response =
                match apply_company_bearer(self.client.post(&run_url).json(&run_body))
                    .send()
                    .await
                {
                    Ok(response) => response,
                    Err(error) => {
                        return ToolOutput::error(format!(
                            "company_scenario_run economics request failed: {error}"
                        ));
                    }
                };
            let run_status = run_response.status();
            let run_text =
                match response_text_limited(run_response, MAX_COMPANY_PROVIDER_BODY_BYTES).await {
                    Ok(text) => text,
                    Err(error) => {
                        return ToolOutput::error(format!(
                            "company_scenario_run economics response: {error}"
                        ));
                    }
                };
            if !run_status.is_success() {
                return ToolOutput::error(format!(
                    "company_scenario_run economics failed HTTP {}: {}",
                    run_status.as_u16(),
                    run_text
                ));
            }
            let payload: Value =
                serde_json::from_str(&run_text).unwrap_or_else(|_| json!({"raw":run_text}));
            return ToolOutput::success("company_scenario_run workflow economics completed")
                .with_metadata(json!({
                    "schema": "company_os.tool_call.company_scenario_run.v2",
                    "tool_name": TOOL_SCENARIO_RUN,
                    "route": "schema_tool_call",
                    "phase": "deterministic_report",
                    "resolved_draft": resolved,
                    "request": run_body,
                    "body": payload,
                    "policy_reputation_gate": {
                        "effect": "database_mutation",
                        "writes": [
                            "company_scenario_runs",
                            "company_scenario_reports",
                            "company_scenario_workflow_economics_runs",
                            "tasks",
                            "governance_events"
                        ],
                        "human_approval": "explicit_conversational_confirmation_plus_company_os_policy"
                    }
                }));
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
                "company_scenario_run: workflow_economics requires the typed workflow_economics draft; generic scenario_type must be what_if|forecast|risk|capacity|demand|decision",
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

fn adapter_csv_param(params: &Value, key: &str) -> Option<String> {
    let raw = if let Some(items) = params.get(key).and_then(|v| v.as_array()) {
        items
            .iter()
            .filter_map(|v| v.as_str())
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .collect::<Vec<_>>()
            .join(",")
    } else {
        string_param(params, key).unwrap_or("").to_string()
    };
    let cleaned = raw
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || matches!(c, ',' | '_' | '-' | '.'))
        .collect::<String>();
    if cleaned.trim_matches(',').is_empty() {
        None
    } else {
        Some(cleaned)
    }
}

fn external_adapter_max_output_bytes(params: &Value) -> usize {
    bounded_u64_param(
        params,
        "max_output_bytes",
        MAX_EXTERNAL_ADAPTER_OUTPUT_BYTES as u64,
        8 * 1024,
        MAX_EXTERNAL_ADAPTER_OUTPUT_BYTES as u64,
    ) as usize
}

// ── company_wideband_search ─────────────────────────────────────────────────
/// Multi-provider research adapter over the Wideband robot CLI.
pub struct CompanyWidebandSearchTool {
    memory_append: CompanyMemoryAppendTool,
}

impl CompanyWidebandSearchTool {
    pub fn new() -> Self {
        Self {
            memory_append: CompanyMemoryAppendTool::new(),
        }
    }
}

impl Default for CompanyWidebandSearchTool {
    fn default() -> Self {
        Self::new()
    }
}

#[async_trait::async_trait]
impl Tool for CompanyWidebandSearchTool {
    fn name(&self) -> &str {
        TOOL_WIDEBAND_SEARCH
    }

    fn description(&self) -> &str {
        "Run Wideband as a Company OS external research adapter. Use when high-recall web research, competitor/news/funding scans, claim verification, source provenance, provider overlap, and cost-per-unique-source receipts matter. Keep company-private details out of q; use company_web_search/SearXNG for cheap local/default search."
    }

    fn parameters_schema(&self) -> Value {
        json!({
            "type": "object",
            "properties": {
                "company_id": { "type": "string", "description": "Company UUID for optional memory receipts." },
                "task_id": { "type": "string", "description": "Current task/bead UUID for optional memory receipts." },
                "q": { "type": "string", "description": "Sanitized external research query." },
                "mode": { "type": "string", "enum": ["scan", "research"], "description": "scan is fast source discovery; research asks providers for richer retrieval where supported." },
                "max": { "type": "integer", "description": "Per-provider hit count, default 8, max 25." },
                "budget": { "type": "number", "description": "Hard per-sweep USD cap passed to Wideband." },
                "providers": { "type": ["string", "array"], "description": "Optional provider allowlist, comma string or array." },
                "hours": { "type": "integer", "description": "Freshness window in hours." },
                "session": { "type": "string", "description": "Research session id; suppresses sources already seen by Wideband." },
                "fresh": { "type": "boolean", "description": "Bypass Wideband TTL cache." },
                "full": { "type": "boolean", "description": "Request full Wideband output instead of token-light fields." },
                "ingest_to_memory": { "type": "boolean", "description": "Persist the deduped source receipt to Company Memory when company/task scope is available." },
                "timeout_secs": { "type": "integer", "description": "Adapter timeout, default 25, max 180." },
                "max_output_bytes": { "type": "integer", "description": "Maximum stdout/stderr bytes accepted from Wideband." }
            },
            "required": ["q"]
        })
    }

    async fn execute(&self, params: Value) -> ToolOutput {
        let mut p = params;
        inject_company_tool_defaults(&mut p);
        let Some(query) = string_param(&p, "q").or_else(|| string_param(&p, "query")) else {
            return ToolOutput::error("company_wideband_search: q/query is required");
        };
        if query.chars().count() > 2_000 {
            return ToolOutput::error("company_wideband_search: query exceeds 2000 characters");
        }
        let mode = string_param(&p, "mode").unwrap_or("scan");
        if !matches!(mode, "scan" | "research") {
            return ToolOutput::error("company_wideband_search: mode must be scan or research");
        }
        let bin = env_first(&["HSM_WIDEBAND_BIN", "WIDEBAND_BIN"])
            .unwrap_or_else(|| "wideband".to_string());
        let max = bounded_u64_param(&p, "max", 8, 1, 25);
        let timeout_secs = bounded_u64_param(&p, "timeout_secs", 25, 3, 180);
        let max_output_bytes = external_adapter_max_output_bytes(&p);
        let mut args = vec![
            mode.to_string(),
            query.to_string(),
            "--max".to_string(),
            max.to_string(),
            "--json".to_string(),
        ];
        if bool_param(&p, "full", false) {
            args.push("--full".to_string());
        } else {
            args.push("--fields".to_string());
            args.push("id,url,title,snippet,providers,score".to_string());
        }
        if let Some(providers) = adapter_csv_param(&p, "providers") {
            args.push("--providers".to_string());
            args.push(providers);
        }
        if let Some(budget) = p.get("budget").and_then(|v| v.as_f64()) {
            if !budget.is_finite() || !(0.0..=25.0).contains(&budget) {
                return ToolOutput::error("company_wideband_search: budget must be 0..25 USD");
            }
            args.push("--budget".to_string());
            args.push(format!("{budget:.4}"));
        }
        if let Some(hours) = p.get("hours").and_then(|v| v.as_u64()) {
            args.push("--hours".to_string());
            args.push(hours.clamp(1, 24 * 90).to_string());
        }
        if let Some(session) = string_param(&p, "session") {
            if session.chars().count() > 120 {
                return ToolOutput::error(
                    "company_wideband_search: session exceeds 120 characters",
                );
            }
            args.push("--session".to_string());
            args.push(session.to_string());
        }
        if bool_param(&p, "fresh", false) {
            args.push("--fresh".to_string());
        }

        let (code, stdout, stderr) = match run_external_adapter_command(
            TOOL_WIDEBAND_SEARCH,
            &bin,
            &args,
            timeout_secs,
            max_output_bytes,
        )
        .await
        {
            Ok(out) => out,
            Err(e) => {
                return ToolOutput::error(format!(
                    "{e}. Install with `npm install -g wideband` or set HSM_WIDEBAND_BIN."
                ));
            }
        };
        if code != 0 {
            return ToolOutput::error(format!(
                "company_wideband_search: `{}` exited {}: {}{}",
                bin,
                code,
                truncate_text(&stderr, 1200),
                if stdout.trim().is_empty() {
                    "".to_string()
                } else {
                    format!(" stdout={}", truncate_text(&stdout, 1200))
                }
            ));
        }
        let parsed = serde_json::from_str::<Value>(&stdout).ok();
        let mut persisted = Value::Null;
        if bool_param(&p, "ingest_to_memory", false) {
            let append_params = json!({
                "company_id": p.get("company_id").cloned().unwrap_or(Value::Null),
                "task_id": p.get("task_id").cloned().unwrap_or(Value::Null),
                "scope": "shared",
                "title": format!("Wideband research: {}", truncate_text(query, 120)),
                "body": truncate_text(&stdout, 20_000),
                "tags": ["artifact:wideband_research", "ctx:external_research", format!("wideband_mode:{mode}")],
                "source": "company_wideband_search",
                "kind": "research"
            });
            let out = self.memory_append.execute(append_params).await;
            persisted = json!({
                "ok": out.success,
                "error": out.error,
                "metadata": out.metadata
            });
        }
        ToolOutput::success(stdout.trim().to_string()).with_metadata(json!({
            "schema": "company_os.external_research.wideband.v1",
            "adapter": "wideband",
            "binary": bin,
            "mode": mode,
            "max": max,
            "policy": {
                "effect": "network_request",
                "privacy": "caller_must_sanitize_company_private_context",
                "default_lane": "use_searxng/company_web_search unless high recall/provenance/cost telemetry is needed"
            },
            "parsed": parsed.unwrap_or(Value::Null),
            "stderr": truncate_text(&stderr, 2000),
            "persisted": persisted
        }))
    }
}

fn path_under_allowed_roots(path: &std::path::Path, roots: &[PathBuf]) -> bool {
    roots.iter().any(|root| path.starts_with(root))
}

fn allow_external_adapter_paths(params: &Value) -> bool {
    bool_param(params, "allow_external_path", false)
        || std::env::var("HSM_COMPANY_OS_ALLOW_EXTERNAL_FILE_PATHS")
            .map(|v| matches!(v.as_str(), "1" | "true" | "TRUE" | "yes" | "YES"))
            .unwrap_or(false)
}

fn adapter_allowed_roots() -> Vec<PathBuf> {
    let mut roots = Vec::new();
    if let Ok(root) = resolve_repo_root().canonicalize() {
        roots.push(root);
    }
    if let Ok(tmp) = std::env::temp_dir().canonicalize() {
        roots.push(tmp);
    }
    roots.push(PathBuf::from("/private/tmp"));
    roots
}

fn resolve_adapter_input_file(params: &Value) -> Result<PathBuf, String> {
    let raw = string_param(params, "file_path")
        .or_else(|| string_param(params, "path"))
        .ok_or_else(|| "company_ocr_extract: file_path is required".to_string())?;
    if raw.chars().count() > 2_000 {
        return Err("company_ocr_extract: file_path exceeds 2000 characters".to_string());
    }
    let path = PathBuf::from(raw);
    if !path.exists() {
        return Err(format!("company_ocr_extract: file does not exist: {raw}"));
    }
    if path.is_dir() {
        return Err(format!(
            "company_ocr_extract: file_path is a directory: {raw}"
        ));
    }
    let canonical = path
        .canonicalize()
        .map_err(|e| format!("company_ocr_extract: canonicalize input failed: {e}"))?;
    if !allow_external_adapter_paths(params)
        && !path_under_allowed_roots(&canonical, &adapter_allowed_roots())
    {
        return Err(format!(
            "company_ocr_extract: refused path outside repo/temp roots: {} (set allow_external_path=true only for trusted local files)",
            canonical.display()
        ));
    }
    Ok(canonical)
}

fn resolve_adapter_output_file(params: &Value) -> Result<Option<PathBuf>, String> {
    let Some(raw) = string_param(params, "output_path") else {
        return Ok(None);
    };
    if raw.chars().count() > 2_000 {
        return Err("company_ocr_extract: output_path exceeds 2000 characters".to_string());
    }
    let path = PathBuf::from(raw);
    let parent = path.parent().unwrap_or_else(|| std::path::Path::new("."));
    if !parent.exists() {
        return Err(format!(
            "company_ocr_extract: output parent does not exist: {}",
            parent.display()
        ));
    }
    let canonical_parent = parent
        .canonicalize()
        .map_err(|e| format!("company_ocr_extract: canonicalize output parent failed: {e}"))?;
    if !allow_external_adapter_paths(params)
        && !path_under_allowed_roots(&canonical_parent, &adapter_allowed_roots())
    {
        return Err(format!(
            "company_ocr_extract: refused output path outside repo/temp roots: {}",
            canonical_parent.display()
        ));
    }
    Ok(Some(path))
}

// ── company_ocr_extract ──────────────────────────────────────────────────────
/// Local Franken OCR adapter over the `focr` robot CLI.
pub struct CompanyOcrExtractTool {
    memory_append: CompanyMemoryAppendTool,
    create_task: CompanyCreateTaskTool,
}

impl CompanyOcrExtractTool {
    pub fn new() -> Self {
        Self {
            memory_append: CompanyMemoryAppendTool::new(),
            create_task: CompanyCreateTaskTool::new(),
        }
    }
}

impl Default for CompanyOcrExtractTool {
    fn default() -> Self {
        Self::new()
    }
}

#[async_trait::async_trait]
impl Tool for CompanyOcrExtractTool {
    fn name(&self) -> &str {
        TOOL_OCR_EXTRACT
    }

    fn description(&self) -> &str {
        "Run Franken OCR (`focr`) as a local Company OS document-intelligence adapter. Use for PDFs, scans, screenshots, invoices, receipts, contracts, charts, forms, sheet music, and image/VQA extraction when local/offline processing and page/box provenance matter. Runs a bounded external binary path and is sandbox-preferred for untrusted files."
    }

    fn parameters_schema(&self) -> Value {
        json!({
            "type": "object",
            "properties": {
                "company_id": { "type": "string", "description": "Company UUID for optional memory/task receipts." },
                "task_id": { "type": "string", "description": "Current task/bead UUID for optional memory/task receipts." },
                "file_path": { "type": "string", "description": "Local image/PDF/document path under repo or temp roots by default." },
                "task": { "type": "string", "enum": ["ocr", "tables", "formula", "chart-data", "describe", "music"], "description": "Franken OCR task. ocr is default document OCR." },
                "output": { "type": "string", "enum": ["markdown", "json", "ndjson"], "description": "stdout format. json uses --json; ndjson uses --robot." },
                "model": { "type": "string", "description": "Optional focr model artifact/name, e.g. got-ocr2.int8.focrq or smolvlm2.int8.focrq." },
                "question": { "type": "string", "description": "Optional VQA prompt for describe mode." },
                "pages": { "type": "string", "description": "PDF pages/ranges, e.g. 3,5-9." },
                "split_spreads": { "type": "boolean", "description": "Pass --split-spreads for two-page scans." },
                "extract_figures": { "type": "boolean", "description": "Pass --extract-figures. Requires output_path so focr can place adjacent figure files." },
                "output_path": { "type": "string", "description": "Optional output file under repo/temp roots; required when extract_figures=true." },
                "ingest_to_memory": { "type": "boolean", "description": "Persist extracted OCR content to Company Memory." },
                "create_tasks": { "type": "boolean", "description": "Create one explicit review task for the OCR extraction. Default false." },
                "review_agent": { "type": "string", "description": "Optional agent persona to assign the OCR review task." },
                "priority": { "type": "integer", "description": "Review task priority 0-100 when create_tasks=true." },
                "allow_external_path": { "type": "boolean", "description": "Allow trusted local paths outside repo/temp roots." },
                "timeout_secs": { "type": "integer", "description": "Adapter timeout, default 120, max 900." },
                "max_output_bytes": { "type": "integer", "description": "Maximum stdout/stderr/output file bytes accepted from focr." }
            },
            "required": ["file_path"]
        })
    }

    async fn execute(&self, params: Value) -> ToolOutput {
        let mut p = params;
        inject_company_tool_defaults(&mut p);
        let input = match resolve_adapter_input_file(&p) {
            Ok(path) => path,
            Err(e) => return ToolOutput::error(e),
        };
        let output_path = match resolve_adapter_output_file(&p) {
            Ok(path) => path,
            Err(e) => return ToolOutput::error(e),
        };
        if bool_param(&p, "extract_figures", false) && output_path.is_none() {
            return ToolOutput::error(
                "company_ocr_extract: extract_figures requires output_path so figure artifacts have a safe destination",
            );
        }
        let task = string_param(&p, "task").unwrap_or("ocr");
        if !matches!(
            task,
            "ocr" | "tables" | "formula" | "chart-data" | "describe" | "music"
        ) {
            return ToolOutput::error(
                "company_ocr_extract: task must be ocr|tables|formula|chart-data|describe|music",
            );
        }
        let output = string_param(&p, "output").unwrap_or("markdown");
        if !matches!(output, "markdown" | "json" | "ndjson") {
            return ToolOutput::error("company_ocr_extract: output must be markdown|json|ndjson");
        }
        let bin = env_first(&["HSM_FOCR_BIN", "FOCR_BIN"]).unwrap_or_else(|| "focr".to_string());
        let timeout_secs = bounded_u64_param(&p, "timeout_secs", 120, 5, 900);
        let max_output_bytes = external_adapter_max_output_bytes(&p);
        let mut args = vec!["ocr".to_string()];
        if let Some(model) = string_param(&p, "model") {
            if model.chars().count() > 512 {
                return ToolOutput::error("company_ocr_extract: model exceeds 512 characters");
            }
            args.push("--model".to_string());
            args.push(model.to_string());
        }
        if task != "ocr" {
            args.push("--task".to_string());
            args.push(task.to_string());
        }
        if output == "json" {
            args.push("--json".to_string());
        } else if output == "ndjson" {
            args.push("--robot".to_string());
        }
        if let Some(question) = string_param(&p, "question") {
            if question.chars().count() > 1_000 {
                return ToolOutput::error("company_ocr_extract: question exceeds 1000 characters");
            }
            args.push("--question".to_string());
            args.push(question.to_string());
        }
        if let Some(pages) = string_param(&p, "pages") {
            if pages
                .chars()
                .any(|c| !c.is_ascii_digit() && c != ',' && c != '-')
            {
                return ToolOutput::error(
                    "company_ocr_extract: pages must contain digits, commas, and ranges only",
                );
            }
            args.push("--pages".to_string());
            args.push(pages.to_string());
        }
        if bool_param(&p, "split_spreads", false) {
            args.push("--split-spreads".to_string());
        }
        if bool_param(&p, "extract_figures", false) {
            args.push("--extract-figures".to_string());
        }
        if let Some(path) = &output_path {
            args.push("-o".to_string());
            args.push(path.display().to_string());
        }
        args.push(input.display().to_string());

        let (code, stdout, stderr) = match run_external_adapter_command(
            TOOL_OCR_EXTRACT,
            &bin,
            &args,
            timeout_secs,
            max_output_bytes,
        )
        .await
        {
            Ok(out) => out,
            Err(e) => {
                return ToolOutput::error(format!(
                    "{e}. Install with the franken_ocr installer, run `focr pull`, or set HSM_FOCR_BIN."
                ));
            }
        };
        if code != 0 {
            return ToolOutput::error(format!(
                "company_ocr_extract: `{}` exited {}: {}{}",
                bin,
                code,
                truncate_text(&stderr, 1200),
                if stdout.trim().is_empty() {
                    "".to_string()
                } else {
                    format!(" stdout={}", truncate_text(&stdout, 1200))
                }
            ));
        }
        let mut result_text = stdout;
        if result_text.trim().is_empty() {
            if let Some(path) = &output_path {
                match std::fs::metadata(path) {
                    Ok(meta) if meta.len() <= max_output_bytes as u64 => {
                        result_text = std::fs::read_to_string(path).unwrap_or_default();
                    }
                    Ok(meta) => {
                        return ToolOutput::error(format!(
                            "company_ocr_extract: output file exceeds {} bytes: {}",
                            max_output_bytes,
                            meta.len()
                        ));
                    }
                    Err(_) => {}
                }
            }
        }
        let parsed = if output == "json" {
            serde_json::from_str::<Value>(&result_text).ok()
        } else {
            None
        };
        let mut persisted = Value::Null;
        if bool_param(&p, "ingest_to_memory", false) {
            let title = input
                .file_name()
                .and_then(|n| n.to_str())
                .map(|name| format!("OCR extract: {name}"))
                .unwrap_or_else(|| "OCR extract".to_string());
            let append_params = json!({
                "company_id": p.get("company_id").cloned().unwrap_or(Value::Null),
                "task_id": p.get("task_id").cloned().unwrap_or(Value::Null),
                "scope": "shared",
                "title": title,
                "body": truncate_text(&result_text, 30_000),
                "tags": ["artifact:ocr_extract", "ctx:document_intelligence", format!("ocr_task:{task}"), format!("ocr_output:{output}")],
                "source": "company_ocr_extract",
                "kind": "document"
            });
            let out = self.memory_append.execute(append_params).await;
            persisted = json!({
                "ok": out.success,
                "error": out.error,
                "metadata": out.metadata
            });
        }
        let mut created_task = Value::Null;
        if bool_param(&p, "create_tasks", false) {
            let due_at = (chrono::Utc::now() + chrono::Duration::days(1)).to_rfc3339();
            let review_agent = string_param(&p, "review_agent");
            let priority = p
                .get("priority")
                .and_then(|v| v.as_i64())
                .unwrap_or(45)
                .clamp(0, 100);
            let task_params = json!({
                "company_id": p.get("company_id").cloned().unwrap_or(Value::Null),
                "title": format!(
                    "Review OCR extraction from {}",
                    input.file_name().and_then(|n| n.to_str()).unwrap_or("document")
                ),
                "specification": format!(
                    "Review the Company OS OCR extraction, validate document facts, and create downstream work if invoices/orders/contracts/charts expose action items.\n\nSource: {}\nTask: {}\nOutput: {}\n\nExcerpt:\n{}",
                    input.display(),
                    task,
                    output,
                    truncate_text(&result_text, 4000)
                ),
                "checked_out_by": review_agent.unwrap_or(""),
                "owner_persona": review_agent.unwrap_or(""),
                "due_at": due_at,
                "priority": priority,
                "source": "company_ocr_extract",
                "source_ref": input.display().to_string(),
                "tags": ["ocr", "document_intelligence", "review_required"]
            });
            let out = self.create_task.execute(task_params).await;
            created_task = json!({
                "ok": out.success,
                "result": out.result,
                "error": out.error,
                "metadata": out.metadata
            });
        }
        ToolOutput::success(result_text.trim().to_string()).with_metadata(json!({
            "schema": "company_os.document_intelligence.franken_ocr.v1",
            "adapter": "franken_ocr",
            "binary": bin,
            "input_file": input,
            "output_path": output_path,
            "task": task,
            "output": output,
            "policy": {
                "effect": "code_execution",
                "sandbox_preferred": true,
                "privacy": "local/offline after focr pull; untrusted documents should run in the sandbox provider lane"
            },
            "parsed": parsed.unwrap_or(Value::Null),
            "stderr": truncate_text(&stderr, 2000),
            "persisted": persisted,
            "created_task": created_task
        }))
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
        let plan = build_dynamic_workflow_plan_v1(DynamicWorkflowPlanRequest {
            workflow_id: uuid::Uuid::new_v4().to_string(),
            created_at: chrono::Utc::now().to_rfc3339(),
            goal: goal.to_owned(),
            pattern: p.get("pattern").and_then(|v| v.as_str()).map(str::to_owned),
            items,
            adversarial: p.get("adversarial_verification").and_then(|v| v.as_bool()),
            quarantine: p.get("requires_quarantine").and_then(|v| v.as_bool()),
            token_budget: p
                .get("token_budget")
                .and_then(|v| v.as_u64())
                .map(|value| value.min(u32::MAX as u64) as u32),
            agent_budget: p
                .get("max_agents")
                .and_then(|v| v.as_u64())
                .map(|value| value.min(u32::MAX as u64) as u32),
            iteration_budget: p
                .get("max_iterations")
                .and_then(|v| v.as_u64())
                .map(|value| value.min(u32::MAX as u64) as u32),
            dri: p
                .get("dri")
                .and_then(|v| v.as_str())
                .map(str::to_owned)
                .or_else(|| Some(resolve_actor(&p))),
            rubric: p.get("rubric").cloned(),
            use_ephemeral_sessions: p.get("use_ephemeral_sessions").and_then(|v| v.as_bool()),
            metadata: p.get("metadata").cloned().unwrap_or_else(|| json!({})),
        });
        let pattern = plan.pattern.clone();
        let artifact = serde_json::to_value(plan).expect("DynamicWorkflowPlanV1 always serializes");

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
        ins(Arc::new(CompanyIntegrationImportTool::new()));
        ins(Arc::new(CompanyBeadsInsightTool::new()));
        ins(Arc::new(super::CompanyDaemonValidateTool::new()));
        ins(Arc::new(super::CompanyDaemonInstallTool::new()));
        ins(Arc::new(super::CompanyDaemonWakeTool::new()));
        ins(Arc::new(super::CompanyWorkflowCompileTool::new()));
        ins(Arc::new(super::CompanyWorkflowDoctorTool::new()));
        ins(Arc::new(super::CompanyWorkflowTriggerTool::new()));
        ins(Arc::new(super::CompanyHaloTraceReportTool::new()));
        ins(Arc::new(super::CompanyContextCanvasBranchTool::new()));
        ins(Arc::new(CompanyToolDescribeTool::new()));
        ins(Arc::new(CompanyToolCallTool::new()));
        ins(Arc::new(CompanyContextResolveTool::new()));
        ins(Arc::new(CompanyWebSearchTool::new()));
        ins(Arc::new(CompanyWebRunTool::new()));
        ins(Arc::new(CompanyWebExtractTool::new()));
        ins(Arc::new(CompanyMemorySearchTool::new()));
        ins(Arc::new(CompanyMemoryAppendTool::new()));
        ins(Arc::new(CompanyMemoryConsolidateTool::new()));
        ins(Arc::new(CompanyMemoryIngestFileTool::new()));
        ins(Arc::new(CompanyMemoryIngestWebTool::new()));
        ins(Arc::new(CompanyMemoryListArtifactsTool::new()));
        ins(Arc::new(WorkspaceColgrepTool::new()));
        ins(Arc::new(CompanyRetrievalProgramRunTool::new()));
        ins(Arc::new(CompanySnapshotSessionRunTool::new()));
        ins(Arc::new(CompanyWorkspaceSessionRunTool::new()));
        ins(Arc::new(CompanyDynamicWorkflowRunTool::new()));
        ins(Arc::new(CompanyScenarioRunTool::new()));
        ins(Arc::new(CompanyWidebandSearchTool::new()));
        ins(Arc::new(CompanyOcrExtractTool::new()));
        ins(Arc::new(CompanyBrowserSnapshotCaptureTool::new()));
        ins(Arc::new(CompanyOperatingContextTool::new()));
        ins(Arc::new(CompanyListTasksTool::new()));
        ins(Arc::new(CompanyAgentMailInboxTool::new()));
        ins(Arc::new(CompanyAgentMailReadTool::new()));
        ins(Arc::new(CompanyAgentMailSendTool::new()));
        ins(Arc::new(CompanyAgentMailAckTool::new()));
        ins(Arc::new(CompanyAgentMailOverdueTool::new()));
        ins(Arc::new(CompanyCreateTaskTool::new()));
        ins(Arc::new(CompanyUpdateTaskTool::new()));
        ins(Arc::new(CompanyTaskRequiresHumanTool::new()));
        ins(Arc::new(CompanyPapercutTool::new()));
        ins(Arc::new(CompanyAgentRunFeedbackTool::new()));
        ins(Arc::new(CompanyPromoteFeedbackToTaskTool::new()));
        ins(Arc::new(CompanyDelegateSubagentTool::new()));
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
         Supported tools: company_tool_discover, company_integration_discover, company_integration_import, company_beads_insight, company_tool_describe, company_tool_call, \
         company_web_search, company_wideband_search, company_web_extract, company_ocr_extract, company_memory_search, company_memory_append, company_memory_ingest_file, company_memory_ingest_web, \
         company_memory_list_artifacts, workspace_colgrep, company_retrieval_program_run, company_snapshot_session_run, company_workspace_session_run, company_dynamic_workflow_run, company_browser_snapshot_capture, company_list_tasks, company_agent_mail_inbox, company_agent_mail_read, company_agent_mail_send, company_agent_mail_ack, company_agent_mail_overdue, company_create_task, \
         company_update_task, company_task_requires_human, company_papercut, company_run_feedback_append, \
         company_promote_feedback_to_task, company_delegate_subagent. Returns a JSON array of {id, tool, ok, result} objects."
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
                return super::ToolOutput::error("company_tools_batch: calls array is empty");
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
                    ));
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

// ── durable agent coordination mail ──────────────────────────────────────────

async fn agent_mail_response(tool: &str, req: reqwest::RequestBuilder) -> ToolOutput {
    match req.send().await {
        Ok(resp) => {
            let status = resp.status();
            let text = response_text_limited(resp, MAX_COMPANY_PROVIDER_BODY_BYTES)
                .await
                .unwrap_or_default();
            if status.is_success() {
                ToolOutput::success(text)
            } else {
                ToolOutput::error(format!("{tool} HTTP {}: {}", status.as_u16(), text))
            }
        }
        Err(error) => ToolOutput::error(format!("{tool} request failed: {error}")),
    }
}

fn authenticated_agent_mail_request(
    req: reqwest::RequestBuilder,
) -> Result<reqwest::RequestBuilder, ToolOutput> {
    let principal = resolve_company_principal(|key| std::env::var(key).ok()).ok_or_else(|| {
        ToolOutput::error(
            "agent mail requires HSM_COMPANY_PRINCIPAL_TOKEN or HSM_PRINCIPAL_TOKEN; anonymous identity fallback is forbidden",
        )
    })?;
    let bearer = super::company_tool_http::scoped_company_bearer(|key| std::env::var(key).ok());
    Ok(apply_company_api_auth_values(
        req,
        bearer.as_deref(),
        Some(&principal),
    ))
}

macro_rules! agent_mail_tool {
    ($name:ident, $tool_name:literal, $description:literal) => {
        pub struct $name {
            client: Client,
        }

        impl $name {
            pub fn new() -> Self {
                Self {
                    client: company_client(),
                }
            }
        }

        impl Default for $name {
            fn default() -> Self {
                Self::new()
            }
        }

        impl $name {
            const DESCRIPTION: &'static str = $description;

            fn company_id(params: &Value) -> Result<String, ToolOutput> {
                resolve_company_id_param(params).ok_or_else(|| {
                    ToolOutput::error(concat!(
                        $tool_name,
                        ": company_id required (param or HSM_COMPANY_ID)"
                    ))
                })
            }
        }
    };
}

agent_mail_tool!(
    CompanyAgentMailInboxTool,
    "company_agent_mail_inbox",
    "List coordination channels visible to the authenticated Company OS principal. Direct and named channels are membership-filtered; task threads and broadcasts remain tenant advisory projections."
);
agent_mail_tool!(
    CompanyAgentMailReadTool,
    "company_agent_mail_read",
    "Read ordered messages from one coordination channel as the authenticated Company OS principal. Membership is enforced by the server."
);
agent_mail_tool!(
    CompanyAgentMailSendTool,
    "company_agent_mail_send",
    "Send an idempotent, receipt-backed coordination message as the authenticated Company OS principal. Sender identity is never accepted as a tool argument."
);
agent_mail_tool!(
    CompanyAgentMailAckTool,
    "company_agent_mail_ack",
    "Acknowledge one coordination message as the authenticated Company OS principal. The acknowledgement is idempotent and receipt-backed."
);
agent_mail_tool!(
    CompanyAgentMailOverdueTool,
    "company_agent_mail_overdue",
    "List messages awaiting acknowledgement by the authenticated Company OS principal. Principal identity is never accepted as a tool argument."
);

#[async_trait::async_trait]
impl Tool for CompanyAgentMailInboxTool {
    fn name(&self) -> &str {
        "company_agent_mail_inbox"
    }
    fn description(&self) -> &str {
        Self::DESCRIPTION
    }
    fn parameters_schema(&self) -> Value {
        json!({"type":"object","properties":{"company_id":{"type":"string"},"limit":{"type":"integer","minimum":1,"maximum":200}},"required":[]})
    }
    async fn execute(&self, params: Value) -> ToolOutput {
        let company_id = match Self::company_id(&params) {
            Ok(v) => v,
            Err(e) => return e,
        };
        let limit = params
            .get("limit")
            .and_then(Value::as_i64)
            .unwrap_or(100)
            .clamp(1, 200);
        let url = format!(
            "{}/api/company/companies/{company_id}/agent-channels",
            company_api_base()
        );
        let req =
            match authenticated_agent_mail_request(self.client.get(url).query(&[("limit", limit)]))
            {
                Ok(req) => req,
                Err(error) => return error,
            };
        agent_mail_response(self.name(), req).await
    }
}

#[async_trait::async_trait]
impl Tool for CompanyAgentMailReadTool {
    fn name(&self) -> &str {
        "company_agent_mail_read"
    }
    fn description(&self) -> &str {
        Self::DESCRIPTION
    }
    fn parameters_schema(&self) -> Value {
        json!({"type":"object","properties":{"company_id":{"type":"string"},"channel_id":{"type":"string"},"after_seq":{"type":"integer","minimum":0},"limit":{"type":"integer","minimum":1,"maximum":500}},"required":["channel_id"]})
    }
    async fn execute(&self, params: Value) -> ToolOutput {
        let company_id = match Self::company_id(&params) {
            Ok(v) => v,
            Err(e) => return e,
        };
        let Some(channel_id) = params
            .get("channel_id")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|v| !v.is_empty())
        else {
            return ToolOutput::error("company_agent_mail_read: channel_id required");
        };
        let after_seq = params
            .get("after_seq")
            .and_then(Value::as_i64)
            .unwrap_or(0)
            .max(0);
        let limit = params
            .get("limit")
            .and_then(Value::as_i64)
            .unwrap_or(100)
            .clamp(1, 500);
        let url = format!(
            "{}/api/company/companies/{company_id}/agent-channels/{channel_id}/messages",
            company_api_base()
        );
        let req = match authenticated_agent_mail_request(
            self.client
                .get(url)
                .query(&[("after_seq", after_seq), ("limit", limit)]),
        ) {
            Ok(req) => req,
            Err(error) => return error,
        };
        agent_mail_response(self.name(), req).await
    }
}

agent_mail_tool!(
    CompanyChatHistoryZoomTool,
    "company_chat_history_zoom",
    "Zoom into companion chat history as the authenticated Company OS principal (read-only). Omit thread_id to list the threads you can read; give thread_id alone for the coarse overview; add node_id or start_turn_seq+end_turn_seq to expand a summary into its two finer children or, at a leaf, the exact original turns; add query (one word is enough) to full-text search the exact transcript. An agent reads only the threads it is the companion in."
);

#[async_trait::async_trait]
impl Tool for CompanyChatHistoryZoomTool {
    fn name(&self) -> &str {
        "company_chat_history_zoom"
    }
    fn description(&self) -> &str {
        Self::DESCRIPTION
    }
    fn parameters_schema(&self) -> Value {
        json!({
            "type":"object",
            "properties":{
                "company_id":{"type":"string"},
                "thread_id":{"type":"string","description":"Companion thread id, as named in the 'Earlier companion history (thread …)' context header."},
                "node_id":{"type":"string","description":"Summary node id from a previous zoom."},
                "start_turn_seq":{"type":"integer","minimum":1},
                "end_turn_seq":{"type":"integer","minimum":1},
                "query":{"type":"string","description":"Full-text search over the exact transcript; one word is enough."},
                "limit":{"type":"integer","minimum":1,"maximum":20,"description":"Maximum search hits (default 3)."}
            },
            "required":[]
        })
    }
    async fn execute(&self, params: Value) -> ToolOutput {
        let company_id = match Self::company_id(&params) {
            Ok(v) => v,
            Err(e) => return e,
        };
        let text = |key: &str| {
            params
                .get(key)
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|v| !v.is_empty())
                .map(str::to_string)
        };
        let mut query: Vec<(&str, String)> = Vec::new();
        for key in ["thread_id", "node_id", "query"] {
            if let Some(value) = text(key) {
                query.push((key, value));
            }
        }
        let start = params.get("start_turn_seq").and_then(Value::as_i64);
        let end = params.get("end_turn_seq").and_then(Value::as_i64);
        let has_thread = query.iter().any(|(key, _)| *key == "thread_id");
        if !has_thread && (!query.is_empty() || start.is_some() || end.is_some()) {
            return ToolOutput::error(
                "company_chat_history_zoom: node_id, a turn range and query require thread_id",
            );
        }
        match (start, end) {
            (Some(start), Some(end)) => {
                if start < 1 || end < start {
                    return ToolOutput::error(
                        "company_chat_history_zoom: need 1 <= start_turn_seq <= end_turn_seq",
                    );
                }
                query.push(("start_turn_seq", start.to_string()));
                query.push(("end_turn_seq", end.to_string()));
            }
            (None, None) => {}
            _ => {
                return ToolOutput::error(
                    "company_chat_history_zoom: give both start_turn_seq and end_turn_seq",
                )
            }
        }
        if let Some(limit) = params.get("limit").and_then(Value::as_i64) {
            query.push((
                "limit",
                limit
                    .clamp(1, crate::company_os::chat_history::MAX_SEARCH_LIMIT as i64)
                    .to_string(),
            ));
        }
        let url = format!(
            "{}/api/company/companies/{company_id}/companion-history/zoom",
            company_api_base()
        );
        let req = match authenticated_agent_mail_request(self.client.get(url).query(&query)) {
            Ok(req) => req,
            Err(error) => return error,
        };
        agent_mail_response(self.name(), req).await
    }
}

#[async_trait::async_trait]
impl Tool for CompanyAgentMailSendTool {
    fn name(&self) -> &str {
        "company_agent_mail_send"
    }
    fn description(&self) -> &str {
        Self::DESCRIPTION
    }
    fn parameters_schema(&self) -> Value {
        json!({"type":"object","properties":{"company_id":{"type":"string"},"channel_id":{"type":"string"},"idempotency_key":{"type":"string"},"body":{"type":"string"},"attachment_refs":{"type":"array","items":{}},"scope":{"type":"object"}},"required":["channel_id","idempotency_key","body"]})
    }
    async fn execute(&self, params: Value) -> ToolOutput {
        let company_id = match Self::company_id(&params) {
            Ok(v) => v,
            Err(e) => return e,
        };
        let Some(channel_id) = params
            .get("channel_id")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|v| !v.is_empty())
        else {
            return ToolOutput::error("company_agent_mail_send: channel_id required");
        };
        let Some(key) = params
            .get("idempotency_key")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|v| !v.is_empty())
        else {
            return ToolOutput::error("company_agent_mail_send: idempotency_key required");
        };
        let Some(body) = params
            .get("body")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|v| !v.is_empty())
        else {
            return ToolOutput::error("company_agent_mail_send: body required");
        };
        let url = format!(
            "{}/api/company/companies/{company_id}/agent-channels/{channel_id}/messages",
            company_api_base()
        );
        let payload = json!({"idempotency_key":key,"body":body,"attachment_refs":params.get("attachment_refs").cloned().unwrap_or_else(|| json!([])),"scope":params.get("scope").cloned().unwrap_or_else(|| json!({}))});
        let req = match authenticated_agent_mail_request(self.client.post(url).json(&payload)) {
            Ok(req) => req,
            Err(error) => return error,
        };
        agent_mail_response(self.name(), req).await
    }
}

#[async_trait::async_trait]
impl Tool for CompanyAgentMailAckTool {
    fn name(&self) -> &str {
        "company_agent_mail_ack"
    }
    fn description(&self) -> &str {
        Self::DESCRIPTION
    }
    fn parameters_schema(&self) -> Value {
        json!({"type":"object","properties":{"company_id":{"type":"string"},"message_id":{"type":"string"}},"required":["message_id"]})
    }
    async fn execute(&self, params: Value) -> ToolOutput {
        let company_id = match Self::company_id(&params) {
            Ok(v) => v,
            Err(e) => return e,
        };
        let Some(message_id) = params
            .get("message_id")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|v| !v.is_empty())
        else {
            return ToolOutput::error("company_agent_mail_ack: message_id required");
        };
        let url = format!(
            "{}/api/company/companies/{company_id}/agent-channel-messages/{message_id}/ack",
            company_api_base()
        );
        let req = match authenticated_agent_mail_request(self.client.post(url).json(&json!({}))) {
            Ok(req) => req,
            Err(error) => return error,
        };
        agent_mail_response(self.name(), req).await
    }
}

#[async_trait::async_trait]
impl Tool for CompanyAgentMailOverdueTool {
    fn name(&self) -> &str {
        "company_agent_mail_overdue"
    }
    fn description(&self) -> &str {
        Self::DESCRIPTION
    }
    fn parameters_schema(&self) -> Value {
        json!({"type":"object","properties":{"company_id":{"type":"string"},"channel_id":{"type":"string"},"older_than_secs":{"type":"integer","minimum":0}},"required":["channel_id"]})
    }
    async fn execute(&self, params: Value) -> ToolOutput {
        let company_id = match Self::company_id(&params) {
            Ok(v) => v,
            Err(e) => return e,
        };
        let Some(channel_id) = params
            .get("channel_id")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|v| !v.is_empty())
        else {
            return ToolOutput::error("company_agent_mail_overdue: channel_id required");
        };
        let older = params
            .get("older_than_secs")
            .and_then(Value::as_i64)
            .unwrap_or(0)
            .max(0);
        let url = format!(
            "{}/api/company/companies/{company_id}/agent-channels/{channel_id}/overdue",
            company_api_base()
        );
        let req = match authenticated_agent_mail_request(
            self.client.get(url).query(&[("older_than_secs", older)]),
        ) {
            Ok(req) => req,
            Err(error) => return error,
        };
        agent_mail_response(self.name(), req).await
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
#[path = "company_os_tools/tests.rs"]
mod company_tool_scope_tests;

// ── company_sensor_park_run ───────────────────────────────────────────────────

const TOOL_SENSOR_PARK_RUN: &str = "company_sensor_park_run";

/// Park the calling agent's own run on a sensor predicate, releasing its worker
/// slot until the predicate holds.
///
/// The route this posts to resolves the acting agent from the verified
/// principal and refuses any run the caller does not own, so `run_id` being a
/// caller-supplied parameter here is safe: naming another agent's run yields a
/// 404, not a park.
pub struct CompanySensorParkRunTool {
    client: Client,
}

impl CompanySensorParkRunTool {
    pub fn new() -> Self {
        Self {
            client: company_client(),
        }
    }
}

impl Default for CompanySensorParkRunTool {
    fn default() -> Self {
        Self::new()
    }
}

#[async_trait::async_trait]
impl Tool for CompanySensorParkRunTool {
    fn name(&self) -> &str {
        TOOL_SENSOR_PARK_RUN
    }

    fn description(&self) -> &str {
        "Park THIS run until a named condition holds, releasing its worker slot meanwhile. \
         Use when the next step cannot proceed until something outside this run happens — \
         a task reaches a state, a human approves, an artifact appears, or an endpoint \
         responds. Prefer this over sleeping or polling in a loop: a parked run consumes no \
         worker slot, and a poller resumes it with its context intact. \
         `predicate` is one of task_reaches_state | human_approval | workspace_artifact | \
         http_probe, and `args` must match it: \
         task_reaches_state {task_id, states[]}; human_approval {task_id, decision_kind}; \
         workspace_artifact {path} (workspace-relative); http_probe {url, expect_status?, \
         timeout_ms?} (the host must be in the company egress allowlist). \
         `deadline_ms` is REQUIRED and bounded — a parked run always expires rather than \
         hanging. You may only park your OWN run. \
         Calls POST /api/company/companies/{company_id}/agent-runs/{run_id}/park."
    }

    fn parameters_schema(&self) -> Value {
        json!({
            "type": "object",
            "properties": {
                "company_id": { "type": "string", "description": "Company UUID (or HSM_COMPANY_ID)." },
                "run_id": { "type": "string", "description": "The run to park. Must be your own; another agent's run returns 404." },
                "predicate": {
                    "type": "string",
                    "enum": ["task_reaches_state", "human_approval", "workspace_artifact", "http_probe"],
                    "description": "Which condition to wait on."
                },
                "args": { "type": "object", "description": "Predicate arguments; shape depends on `predicate` (see description)." },
                "deadline_ms": { "type": "integer", "description": "Absolute epoch-ms deadline. Required; bounded to 7 days." }
            },
            "required": ["run_id", "predicate", "deadline_ms"]
        })
    }

    async fn execute(&self, params: Value) -> ToolOutput {
        let base = company_api_base();
        let Some(company_id) = resolve_company_id_param(&params) else {
            return ToolOutput::error("company_sensor_park_run: set company_id or HSM_COMPANY_ID");
        };
        let run_id = match params
            .get("run_id")
            .and_then(|v| v.as_str())
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            Some(s) => s.to_string(),
            None => return ToolOutput::error("company_sensor_park_run: run_id required"),
        };
        let predicate = match params
            .get("predicate")
            .and_then(|v| v.as_str())
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            Some(s) => s.to_string(),
            None => return ToolOutput::error("company_sensor_park_run: predicate required"),
        };
        let Some(deadline_ms) = params.get("deadline_ms").and_then(|v| v.as_i64()) else {
            return ToolOutput::error("company_sensor_park_run: deadline_ms required");
        };
        let post_body = json!({
            "predicate": predicate,
            "args": params.get("args").cloned().unwrap_or_else(|| json!({})),
            "deadline_ms": deadline_ms,
        });

        let url = format!("{base}/api/company/companies/{company_id}/agent-runs/{run_id}/park");
        let req = apply_company_bearer(
            self.client
                .post(&url)
                .header("Content-Type", "application/json")
                .json(&post_body),
        );
        match req.send().await {
            Ok(resp) => {
                let status = resp.status();
                let text = match response_text_limited(resp, MAX_COMPANY_PROVIDER_BODY_BYTES).await
                {
                    Ok(text) => text,
                    Err(error) => {
                        return ToolOutput::error(format!(
                            "company_sensor_park_run response unreadable: {error}"
                        ));
                    }
                };
                if status.is_success() {
                    ToolOutput::success(text)
                } else {
                    ToolOutput::error(format!("company_sensor_park_run failed ({status}): {text}"))
                }
            }
            Err(e) => ToolOutput::error(format!("company_sensor_park_run request failed: {e}")),
        }
    }
}
