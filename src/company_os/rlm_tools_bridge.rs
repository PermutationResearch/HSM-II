//! HTTP bridge so the TypeScript executor sandbox can call Company OS tools via
//! `tools.call()` without inlining tool results into a ReAct chat loop.
//!
//! MCP-shaped endpoints (see `services/executor/src/sources.ts` `fetchMcpTools`):
//! - `GET  …/rlm-tools/tools/list`
//! - `POST …/rlm-tools/tools/call`  `{ "name", "arguments" }`

use axum::{
    extract::{Path, State},
    http::{HeaderMap, StatusCode},
    routing::{get, post},
    Json, Router,
};
use hsm_agent_tools::{CleanupStatus, ExecutorExecutionEvidence, ToolOutcome};
use serde::Deserialize;
use serde_json::{json, Value};
use sqlx::PgPool;
use std::collections::HashMap;
use std::path::{Path as FsPath, PathBuf};
use std::sync::{Arc, Mutex, OnceLock};
use uuid::Uuid;

use crate::console::ConsoleState;
use crate::tools::{register_all_tools, Tool, ToolCall, ToolOutput, ToolRegistry};

mod plan_tool;

const RLM_BRIDGE_CAPABILITY_HEADER: &str = "x-hsm-rlm-bridge-token";

#[cfg(test)]
fn configure_test_mutation_evidence(registry: &mut ToolRegistry, workspace_root: &FsPath) {
    let evidence_dir = workspace_root.join(".hsm-test-evidence");
    std::fs::create_dir_all(&evidence_dir).expect("create RLM bridge mutation evidence directory");
    let evidence_dir = evidence_dir.to_string_lossy().into_owned();
    registry.set_test_config("HSM_HARNESS_CHECKPOINT_DIR", evidence_dir.clone());
    registry.set_test_config("HSM_HARNESS_TOOL_CHECKPOINT_DIR", evidence_dir);
}

#[derive(Clone)]
pub(crate) struct RlmBridgeCapability {
    token: String,
    workspace_root: PathBuf,
    principal: Option<crate::tools::agent_channel_tool::AttestedAgentPrincipal>,
    run_id: Option<Uuid>,
    attempt: Option<i32>,
    revocation: tokio::sync::watch::Sender<bool>,
    worker_lane: super::worker_lane::WorkerLane,
    gateway: Option<super::model_gateway::ActiveLlmGateway>,
}

pub(crate) struct RlmBridgeCapabilityGuard {
    company_id: Uuid,
    task_id: Uuid,
    token: String,
    revocation: tokio::sync::watch::Sender<bool>,
}

impl RlmBridgeCapabilityGuard {
    pub(crate) fn token(&self) -> &str {
        &self.token
    }
}

impl Drop for RlmBridgeCapabilityGuard {
    fn drop(&mut self) {
        self.revocation.send_replace(true);
        remove_rlm_bridge_capability_if_matches(self.company_id, self.task_id, &self.token);
    }
}

fn bridge_capabilities() -> &'static Mutex<HashMap<(Uuid, Uuid), RlmBridgeCapability>> {
    static CAPABILITIES: OnceLock<Mutex<HashMap<(Uuid, Uuid), RlmBridgeCapability>>> =
        OnceLock::new();
    CAPABILITIES.get_or_init(|| Mutex::new(HashMap::new()))
}

pub(crate) fn register_rlm_bridge_capability(
    company_id: Uuid,
    task_id: Uuid,
    workspace_root: &FsPath,
    worker_lane: super::worker_lane::WorkerLane,
    principal: Option<&crate::tools::agent_channel_tool::AttestedAgentPrincipal>,
    run_id: Option<Uuid>,
    attempt: Option<i32>,
    gateway: Option<&super::model_gateway::ActiveLlmGateway>,
) -> Result<RlmBridgeCapabilityGuard, String> {
    if let Some(gateway) = gateway {
        if gateway.company_id != company_id
            || gateway.task_id != Some(task_id)
            || Some(gateway.run_id) != run_id
        {
            return Err("RLM gateway does not match the registered execution scope".into());
        }
    }
    let workspace_root = workspace_root
        .canonicalize()
        .map_err(|error| format!("canonicalize RLM workspace: {error}"))?;
    if !workspace_root.is_dir() {
        return Err("RLM workspace root is not a directory".to_string());
    }
    let principal = principal.cloned();
    let token = Uuid::new_v4().to_string();
    let (revocation, _initial_receiver) = tokio::sync::watch::channel(false);
    let previous = bridge_capabilities()
        .lock()
        .expect("RLM bridge capability mutex poisoned")
        .insert(
            (company_id, task_id),
            RlmBridgeCapability {
                token: token.clone(),
                workspace_root,
                principal,
                run_id,
                attempt,
                revocation: revocation.clone(),
                worker_lane,
                gateway: gateway.cloned(),
            },
        );
    if let Some(previous) = previous {
        previous.revocation.send_replace(true);
    }
    Ok(RlmBridgeCapabilityGuard {
        company_id,
        task_id,
        token,
        revocation,
    })
}

fn remove_rlm_bridge_capability_if_matches(company_id: Uuid, task_id: Uuid, token: &str) {
    let mut capabilities = bridge_capabilities()
        .lock()
        .expect("RLM bridge capability mutex poisoned");
    let matches = capabilities
        .get(&(company_id, task_id))
        .map(|capability| capability.token == token)
        .unwrap_or(false);
    if matches {
        capabilities.remove(&(company_id, task_id));
    }
}

#[cfg(test)]
fn rlm_bridge_authorized(headers: &HeaderMap, company_id: Uuid, task_id: Uuid) -> bool {
    authorized_bridge_capability(headers, company_id, task_id).is_some()
}

fn authorized_bridge_capability(
    headers: &HeaderMap,
    company_id: Uuid,
    task_id: Uuid,
) -> Option<RlmBridgeCapability> {
    let supplied = headers
        .get(RLM_BRIDGE_CAPABILITY_HEADER)
        .and_then(|value| value.to_str().ok())?;
    capability_for_token(company_id, task_id, supplied)
}

/// By-token capability lookup shared by the HTTP surface and the in-process
/// coding-worker re-entry (bead `hsm-typed-worker-external-lane-5dq`).
pub(crate) fn capability_for_token(
    company_id: Uuid,
    task_id: Uuid,
    token: &str,
) -> Option<RlmBridgeCapability> {
    let capabilities = bridge_capabilities()
        .lock()
        .expect("RLM bridge capability mutex poisoned");
    let capability = capabilities.get(&(company_id, task_id))?;
    (token == capability.token).then(|| capability.clone())
}

/// Lowers an RLM `edit`/`write` request into the typed workspace-effect IR and
/// returns its receipt through the ordinary registry result. The audit
/// principal and workspace identity are server-owned by this bridge; the
/// sandbox cannot choose either one.
async fn governed_edit_output(
    pool: &sqlx::PgPool,
    workspace_root: &FsPath,
    company_id: Uuid,
    task_id: Uuid,
    run_id: Option<Uuid>,
    name: &str,
    params: &Value,
) -> ToolOutput {
    use super::workspace_effect::{
        execute_workspace_effect, WorkspaceEffect, WorkspaceEffectAuthority,
    };
    const AGENT_ID: &str = "rlm_repl";

    let authority = match WorkspaceEffectAuthority::for_workspace(
        company_id,
        task_id,
        run_id,
        AGENT_ID,
        workspace_root,
    ) {
        Ok(authority) => authority,
        Err(error) => return ToolOutput::error(error),
    };
    let effect = match WorkspaceEffect::from_rlm_tool(authority, name, params) {
        Ok(effect) => effect,
        Err(error) => return ToolOutput::error(error),
    };
    let receipt = execute_workspace_effect(pool, workspace_root, &effect).await;
    let confirmed = receipt.is_confirmed_publish();
    let output = if confirmed {
        ToolOutput::success(receipt.model_message())
    } else {
        ToolOutput::error(receipt.model_message())
    };
    output.with_metadata(receipt.metadata())
}

/// Same admission as every registry tool, with the host-owned publisher as
/// the implementation. The sandbox cannot substitute workspace or run scope.
struct GovernedWorkspaceTool {
    name: &'static str,
    pool: PgPool,
    workspace_root: PathBuf,
    company_id: Uuid,
    task_id: Uuid,
    run_id: Option<Uuid>,
}

#[async_trait::async_trait]
impl Tool for GovernedWorkspaceTool {
    fn name(&self) -> &str {
        self.name
    }

    fn description(&self) -> &str {
        "Publish a workspace edit with a fresh file revision and a durable receipt."
    }

    fn parameters_schema(&self) -> Value {
        match self.name {
            "write" => crate::tools::WriteTool::new().parameters_schema(),
            _ => crate::tools::EditTool::new().parameters_schema(),
        }
    }

    async fn execute(&self, params: Value) -> ToolOutput {
        governed_edit_output(
            &self.pool,
            &self.workspace_root,
            self.company_id,
            self.task_id,
            self.run_id,
            self.name,
            &params,
        )
        .await
    }
}

fn rlm_mcp_error(message: &str) -> Json<Value> {
    let payload = json!({ "ok": false, "error": message });
    Json(json!({
        "jsonrpc": "2.0",
        "id": "rlm-call",
        "result": {
            "content": [{ "type": "text", "text": payload.to_string() }],
            "isError": true,
        }
    }))
}

/// Tools exposed to the RLM REPL (workspace + Company OS; no browser automation by default).
fn rlm_tool_allowed(name: &str, worker_lane: super::worker_lane::WorkerLane) -> bool {
    let generally_allowed = matches!(
        name,
        "read"
            | "execute_plan"
            | "company_workbench"
            | "file_info"
            | "write"
            | "edit"
            | "grep"
            | "find"
            | "list_directory"
            | "skill_md_read"
            | "skills_list"
            | "json_parse"
            | "json_validate"
            | "company_operating_context"
            | "company_list_tasks"
            | "company_create_task"
            | "company_update_task"
            | "company_task_requires_human"
            | "company_papercut"
            | "agent_channel"
    );
    // The channel tool is admitted on every lane: scout-lane subagents
    // coordinate with siblings and their parent through it, and its
    // authority is bounded by construction (attested principal, immutable
    // scope, broadcast off by default), not by the lane's effect ceiling.
    generally_allowed
        && (worker_lane == super::worker_lane::WorkerLane::Full
            || name == "agent_channel"
            || super::worker_lane::lite_lane_tool_allowed(name))
}

fn build_rlm_registry(
    pool: Option<&PgPool>,
    principal: Option<&crate::tools::agent_channel_tool::AttestedAgentPrincipal>,
    scope: Option<crate::tools::agent_channel_tool::AgentChannelScope>,
) -> ToolRegistry {
    let mut registry = build_scoped_rlm_registry(pool, principal, scope);
    register_all_tools(&mut registry);
    registry
}

fn build_scoped_rlm_registry(
    pool: Option<&PgPool>,
    principal: Option<&crate::tools::agent_channel_tool::AttestedAgentPrincipal>,
    scope: Option<crate::tools::agent_channel_tool::AgentChannelScope>,
) -> ToolRegistry {
    let mut registry = ToolRegistry::new();
    if let Some(principal) = principal {
        registry.set_principal_scope_enforcement(principal.enforces_scopes());
    }
    if let (Some(pool), Some(principal), Some(scope)) = (pool, principal, scope) {
        registry.register(Arc::new(
            crate::tools::agent_channel_tool::AgentChannelTool::new_scoped(
                pool.clone(),
                principal.clone(),
                scope,
            ),
        ));
    }
    registry
}

fn capability_channel_scope(
    company_id: Uuid,
    task_id: Uuid,
    capability: &RlmBridgeCapability,
) -> crate::tools::agent_channel_tool::AgentChannelScope {
    crate::tools::agent_channel_tool::AgentChannelScope {
        company_id,
        task_id,
        run_id: capability.run_id,
        attempt: capability.attempt,
    }
}

pub fn router() -> Router<ConsoleState> {
    Router::new()
        .route(
            "/api/company/companies/:company_id/tasks/:task_id/rlm-tools/tools/list",
            get(list_rlm_tools),
        )
        .route(
            "/api/company/companies/:company_id/tasks/:task_id/rlm-tools/tools/call",
            post(call_rlm_tool),
        )
}

async fn scoped_task_exists(
    pool: Option<&PgPool>,
    company_id: Uuid,
    task_id: Uuid,
) -> Result<bool, String> {
    let Some(pool) = pool else {
        return Err("company database not configured".to_string());
    };
    sqlx::query_scalar::<_, bool>(
        "SELECT EXISTS(SELECT 1 FROM tasks WHERE id=$1 AND company_id=$2)",
    )
    .bind(task_id)
    .bind(company_id)
    .fetch_one(pool)
    .await
    .map_err(|error| error.to_string())
}

fn bind_rlm_tool_scope(params: &mut Value, company_id: Uuid, task_id: Uuid) -> Result<(), String> {
    let Some(obj) = params.as_object_mut() else {
        return Err("tool arguments must be a JSON object".to_string());
    };
    for (key, expected) in [
        ("company_id", company_id.to_string()),
        ("task_id", task_id.to_string()),
    ] {
        if let Some(actual) = obj.get(key) {
            if actual.as_str() != Some(expected.as_str()) {
                return Err(format!("{key} does not match the execution scope"));
            }
        }
        obj.insert(key.to_string(), Value::String(expected));
    }
    // The sandbox cannot choose its audit principal. The bridge owns this
    // identity; run/generation correlation remains in the executor receipts.
    obj.insert("actor".to_string(), Value::String("rlm_repl".to_string()));
    Ok(())
}

async fn list_rlm_tools(
    State(st): State<ConsoleState>,
    Path((company_id, task_id)): Path<(Uuid, Uuid)>,
    headers: HeaderMap,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let capability =
        authorized_bridge_capability(&headers, company_id, task_id).ok_or_else(|| {
            (
                StatusCode::UNAUTHORIZED,
                Json(json!({ "error": "RLM bridge capability required" })),
            )
        })?;
    match scoped_task_exists(st.company_db.as_ref(), company_id, task_id).await {
        Ok(true) => {}
        Ok(false) => {
            return Err((
                StatusCode::NOT_FOUND,
                Json(json!({ "error": "task not found in company" })),
            ));
        }
        Err(error) => {
            return Err((
                StatusCode::INTERNAL_SERVER_ERROR,
                Json(json!({ "error": error })),
            ));
        }
    }
    let mut registry = build_rlm_registry(
        st.company_db.as_ref(),
        capability.principal.as_ref(),
        Some(capability_channel_scope(company_id, task_id, &capability)),
    );
    if let Some(gateway) = &capability.gateway {
        registry.register(Arc::new(plan_tool::RegisteredPlanTool {
            pool: gateway.evidence_pool.clone(),
            company_id,
            task_id,
            capability: capability.clone(),
        }));
        registry.register(Arc::new(plan_tool::CompanyWorkbenchTool {
            pool: gateway.evidence_pool.clone(),
            company_id,
            task_id,
            capability: capability.clone(),
        }));
    }
    let mut visible_tools: Vec<_> = registry
        .list_tools()
        .into_iter()
        .filter(|(name, _)| rlm_tool_allowed(name, capability.worker_lane))
        .collect();
    visible_tools.sort_by_key(|(name, _)| match *name {
        "execute_plan" => 0,
        "company_workbench" => 1,
        _ => 2,
    });
    let tools: Vec<Value> = visible_tools
        .into_iter()
        .take(crate::tools::MAX_MODEL_VISIBLE_TOOLS)
        .map(|(name, desc)| {
            let schema = registry
                .get(name)
                .map(|t| t.parameters_schema())
                .unwrap_or_else(|| json!({ "type": "object" }));
            json!({
                "name": name,
                "description": desc,
                "inputSchema": schema,
            })
        })
        .collect();
    Ok(Json(json!({
        "company_id": company_id,
        "task_id": task_id,
        "tools": tools,
    })))
}

#[derive(Debug, Deserialize)]
struct RlmToolCallBody {
    name: String,
    #[serde(default)]
    arguments: Option<Value>,
}

/// Pre-dispatch refusals that the HTTP surface maps to status codes and the
/// in-process re-entry maps to error envelopes.
pub(crate) enum BridgeDispatchRefusal {
    NameRequired,
    NotAllowed(String),
    UnknownTool(String),
}

async fn call_rlm_tool(
    State(st): State<ConsoleState>,
    Path((company_id, task_id)): Path<(Uuid, Uuid)>,
    headers: HeaderMap,
    Json(body): Json<RlmToolCallBody>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let capability =
        authorized_bridge_capability(&headers, company_id, task_id).ok_or_else(|| {
            (
                StatusCode::UNAUTHORIZED,
                Json(json!({ "error": "RLM bridge capability required" })),
            )
        })?;
    dispatch_bridge_tool(
        st.company_db.as_ref(),
        capability,
        company_id,
        task_id,
        body.name.trim(),
        body.arguments,
    )
    .await
    .map(Json)
    .map_err(|refusal| match refusal {
        BridgeDispatchRefusal::NameRequired => (
            StatusCode::BAD_REQUEST,
            Json(json!({ "error": "name is required" })),
        ),
        BridgeDispatchRefusal::NotAllowed(message) => {
            (StatusCode::FORBIDDEN, Json(json!({ "error": message })))
        }
        BridgeDispatchRefusal::UnknownTool(message) => {
            (StatusCode::NOT_FOUND, Json(json!({ "error": message })))
        }
    })
}

/// In-process re-entry for the external coding-worker lane (bead
/// `hsm-typed-worker-external-lane-5dq`): every worker `ToolRequest` re-enters
/// the SAME governed dispatch core as the HTTP bridge surface — one choke
/// point for lane gating, scope binding, the hashline edit/write route, and
/// revocation. Returns the MCP envelope; capability/tool refusals become error
/// envelopes rather than status codes.
pub(crate) async fn reenter_bridge_tool(
    pool: Option<&PgPool>,
    company_id: Uuid,
    task_id: Uuid,
    token: &str,
    name: &str,
    arguments: Value,
) -> Value {
    let Some(capability) = capability_for_token(company_id, task_id, token) else {
        return rlm_mcp_error("RLM bridge capability required").0;
    };
    match dispatch_bridge_tool(
        pool,
        capability,
        company_id,
        task_id,
        name.trim(),
        Some(arguments),
    )
    .await
    {
        Ok(envelope) => envelope,
        Err(BridgeDispatchRefusal::NameRequired) => rlm_mcp_error("name is required").0,
        Err(BridgeDispatchRefusal::NotAllowed(message))
        | Err(BridgeDispatchRefusal::UnknownTool(message)) => rlm_mcp_error(&message).0,
    }
}

/// Shared dispatch core behind both the HTTP handler and the in-process
/// coding-worker re-entry. The caller has already authenticated the
/// capability; this owns lane gating, task-scope binding, the governed
/// edit/write route, revocation racing, and registry execution.
async fn dispatch_bridge_tool(
    pool: Option<&PgPool>,
    capability: RlmBridgeCapability,
    company_id: Uuid,
    task_id: Uuid,
    name: &str,
    arguments: Option<Value>,
) -> Result<Value, BridgeDispatchRefusal> {
    if name.is_empty() {
        return Err(BridgeDispatchRefusal::NameRequired);
    }
    if !rlm_tool_allowed(name, capability.worker_lane) {
        return Err(BridgeDispatchRefusal::NotAllowed(format!(
            "tool not allowed in rlm repl: {name}"
        )));
    }
    match scoped_task_exists(pool, company_id, task_id).await {
        Ok(true) => {}
        Ok(false) => return Ok(rlm_mcp_error("task not found in company").0),
        Err(error) => return Ok(rlm_mcp_error(&error).0),
    }

    let mut params = arguments.unwrap_or_else(|| json!({}));
    if let Err(error) = bind_rlm_tool_scope(&mut params, company_id, task_id) {
        return Ok(rlm_mcp_error(&error).0);
    }

    let Some(gateway) = capability.gateway.clone() else {
        let error = "RLM bridge requires an admitted run gateway";
        record_bridge_refusal(pool, company_id, task_id, capability.run_id, name, error).await;
        return Ok(rlm_mcp_error(error).0);
    };
    let governed_write = Arc::new(GovernedWorkspaceTool {
        name: "write",
        pool: gateway.evidence_pool.clone(),
        workspace_root: capability.workspace_root.clone(),
        company_id,
        task_id,
        run_id: capability.run_id,
    });
    let governed_edit = Arc::new(GovernedWorkspaceTool {
        name: "edit",
        pool: gateway.evidence_pool.clone(),
        workspace_root: capability.workspace_root.clone(),
        company_id,
        task_id,
        run_id: capability.run_id,
    });
    let mut registry = ToolRegistry::new();
    #[cfg(test)]
    configure_test_mutation_evidence(&mut registry, &capability.workspace_root);
    crate::tools::register_all_tools_with_file_tools(
        &mut registry,
        Arc::new(crate::tools::ReadTool),
        governed_write,
        governed_edit,
    );
    if let Some(principal) = capability.principal.as_ref() {
        registry.set_principal_scope_enforcement(principal.enforces_scopes());
        registry.register(Arc::new(
            crate::tools::agent_channel_tool::AgentChannelTool::new_scoped(
                gateway.evidence_pool.clone(),
                principal.clone(),
                capability_channel_scope(company_id, task_id, &capability),
            ),
        ));
    }
    let mut envelope = crate::harness::HarnessRunEnvelope::lead_thread(task_id.to_string());
    envelope.run.turn_id = Some(gateway.run_id.to_string());
    envelope.run.correlation_id = Some(format!("{company_id}:{}", gateway.run_id));
    envelope.principal = capability
        .principal
        .as_ref()
        .map(crate::tools::agent_channel_tool::AttestedAgentPrincipal::principal_ref);
    registry.set_harness_context(Some(envelope));
    registry.register(Arc::new(plan_tool::RegisteredPlanTool {
        pool: gateway.evidence_pool.clone(),
        company_id,
        task_id,
        capability: capability.clone(),
    }));
    registry.register(Arc::new(plan_tool::CompanyWorkbenchTool {
        pool: gateway.evidence_pool.clone(),
        company_id,
        task_id,
        capability: capability.clone(),
    }));
    if registry.get(name).is_none() {
        return Err(BridgeDispatchRefusal::UnknownTool(format!(
            "unknown tool: {name}"
        )));
    }

    let call_id = format!("rlm-{}-{}", name, Uuid::new_v4());
    let mut revocation = capability.revocation.subscribe();
    if *revocation.borrow() {
        return Ok(rlm_mcp_error("RLM bridge capability was revoked").0);
    }
    let principal = capability
        .principal
        .as_ref()
        .map(crate::tools::agent_channel_tool::AttestedAgentPrincipal::principal_ref);
    let run_id = capability.run_id;
    let execution = super::model_gateway::with_company_llm_scope(gateway, async move {
        let dispatch = crate::harness::with_tool_workspace_root(
            capability.workspace_root,
            registry.execute(ToolCall {
                name: name.to_string(),
                parameters: params,
                call_id,
                harness_run: None,
                idempotency_key: None,
            }),
        );
        if let Some(principal) = principal {
            crate::tools::company_os_tools::with_company_tool_principal(Some(principal), dispatch)
                .await
        } else {
            dispatch.await
        }
    });
    tokio::pin!(execution);
    let result = tokio::select! {
        biased;
        changed = revocation.changed() => {
            let _ = changed;
            return Ok(rlm_mcp_error("RLM bridge capability was revoked").0);
        }
        result = &mut execution => result,
    };

    // Publication refusals already carry their effect receipt. Admission
    // refusals occur before the publisher and must be visible in the same task.
    if !result.output.success
        && matches!(
            name,
            "edit" | "write" | "execute_plan" | "company_workbench"
        )
        && result
            .output
            .metadata
            .as_ref()
            .and_then(|value| value.get("workspace_effect"))
            .is_none()
    {
        record_bridge_refusal(
            pool,
            company_id,
            task_id,
            run_id,
            name,
            result
                .output
                .error
                .as_deref()
                .unwrap_or("tool admission refused"),
        )
        .await;
    }

    let payload = json!({
        "ok": result.output.success,
        "result": result.output.result,
        "error": result.output.error,
        "metadata": result.output.metadata,
        "duration_ms": result.duration_ms,
    });

    let mut response = json!({
        "jsonrpc": "2.0",
        "id": "rlm-call",
        "result": {
            "content": [{ "type": "text", "text": payload.to_string() }],
            "isError": !result.output.success,
        }
    });
    // A completed directory listing drops its iterator before returning. Declare
    // that fact at the producer, without inferring cleanup for other tools.
    if name == "list_directory" && result.output.success {
        response["result"]["executionEvidence"] = json!(ExecutorExecutionEvidence::finished(
            ToolOutcome::Succeeded,
            CleanupStatus::NotRequired,
        ));
    }
    Ok(response)
}

async fn record_bridge_refusal(
    pool: Option<&PgPool>,
    company_id: Uuid,
    task_id: Uuid,
    run_id: Option<Uuid>,
    tool: &str,
    detail: &str,
) {
    let Some(pool) = pool else { return };
    if let Err(error) = super::execution_log::append(
        pool,
        task_id,
        company_id,
        "dispatch_refused",
        "rlm_repl",
        json!({"reason": "tool_dispatch_refused", "tool": tool, "run_id": run_id,
            "detail": crate::harness::redact_secrets(detail), "file_publication_started": false}),
    )
    .await
    {
        tracing::warn!(%error, tool, "RLM admission refusal receipt could not be persisted");
    }
}

#[cfg(test)]
mod tests {
    use super::{
        bind_rlm_tool_scope, register_rlm_bridge_capability, rlm_bridge_authorized,
        RLM_BRIDGE_CAPABILITY_HEADER,
    };
    use crate::company_os::worker_lane::WorkerLane;
    use axum::http::{HeaderMap, HeaderValue};
    use serde_json::{json, Value};
    use uuid::Uuid;

    fn attested(name: &str) -> crate::tools::agent_channel_tool::AttestedAgentPrincipal {
        crate::tools::agent_channel_tool::AttestedAgentPrincipal::from_active_assignment(
            name.to_owned(),
        )
        .expect("test principal")
    }

    #[test]
    fn rlm_tool_scope_rejects_cross_tenant_and_cross_task_arguments() {
        let company_id = Uuid::new_v4();
        let task_id = Uuid::new_v4();
        let mut wrong_company = json!({ "company_id": Uuid::new_v4().to_string() });
        let mut wrong_task = json!({ "task_id": Uuid::new_v4().to_string() });
        assert!(bind_rlm_tool_scope(&mut wrong_company, company_id, task_id).is_err());
        assert!(bind_rlm_tool_scope(&mut wrong_task, company_id, task_id).is_err());
    }

    #[test]
    fn rlm_tool_scope_overwrites_caller_actor_with_bridge_identity() {
        let company_id = Uuid::new_v4();
        let task_id = Uuid::new_v4();
        let mut params = json!({ "actor": "operator" });
        bind_rlm_tool_scope(&mut params, company_id, task_id).expect("scope binds");
        assert_eq!(params["company_id"], company_id.to_string());
        assert_eq!(params["task_id"], task_id.to_string());
        assert_eq!(params["actor"], "rlm_repl");
    }

    #[test]
    fn rlm_bridge_excludes_unfenced_network_shell_and_batch_bypasses() {
        for name in [
            "http_request",
            "bash",
            "execute_tools_batch",
            "company_tools_batch",
            "company_tool_call",
            "company_wideband_search",
            "company_ocr_extract",
            "company_web_search",
            "stigmergic_note_create",
            "finalize_response",
        ] {
            assert!(
                !super::rlm_tool_allowed(name, WorkerLane::Full),
                "{name} must stay outside RLM"
            );
        }
        assert!(super::rlm_tool_allowed("read", WorkerLane::Full));
        assert!(super::rlm_tool_allowed(
            "company_operating_context",
            WorkerLane::Full
        ));
        assert!(super::rlm_tool_allowed(
            "company_list_tasks",
            WorkerLane::Full
        ));
        assert!(super::rlm_tool_allowed("agent_channel", WorkerLane::Full));
        for name in [
            "write",
            "edit",
            "company_create_task",
            "company_update_task",
            "company_task_requires_human",
        ] {
            assert!(!super::rlm_tool_allowed(name, WorkerLane::Lite));
        }
        assert!(super::rlm_tool_allowed("read", WorkerLane::Lite));
        assert!(super::rlm_tool_allowed(
            "company_operating_context",
            WorkerLane::Lite
        ));
        assert!(super::rlm_tool_allowed(
            "company_list_tasks",
            WorkerLane::Lite
        ));
        // Scout-lane subagents message siblings and their parent; the tool's
        // own construction (no broadcast, attested sender) bounds the effect.
        assert!(super::rlm_tool_allowed("agent_channel", WorkerLane::Lite));
        assert!(!super::rlm_tool_allowed("background_job", WorkerLane::Lite));
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn agent_channel_registry_requires_database_and_attested_principal(pool: sqlx::PgPool) {
        let scope = crate::tools::agent_channel_tool::AgentChannelScope {
            company_id: Uuid::new_v4(),
            task_id: Uuid::new_v4(),
            run_id: Some(Uuid::new_v4()),
            attempt: None,
        };
        let principal = attested("worker-1");
        let scoped = super::build_rlm_registry(Some(&pool), Some(&principal), Some(scope.clone()));
        assert!(scoped.has("agent_channel"));

        let missing_principal = super::build_rlm_registry(Some(&pool), None, Some(scope.clone()));
        assert!(!missing_principal.has("agent_channel"));
        let missing_database =
            super::build_rlm_registry(None, Some(&principal), Some(scope.clone()));
        assert!(!missing_database.has("agent_channel"));
        let missing_scope = super::build_rlm_registry(Some(&pool), Some(&principal), None);
        assert!(!missing_scope.has("agent_channel"));
    }

    #[test]
    fn rlm_bridge_requires_the_exact_host_registered_capability() {
        let company_id = Uuid::new_v4();
        let task_id = Uuid::new_v4();
        let root = std::env::current_dir().expect("current dir");
        let principal = attested("worker-1");
        let capability = register_rlm_bridge_capability(
            company_id,
            task_id,
            &root,
            WorkerLane::Full,
            Some(&principal),
            Some(Uuid::new_v4()),
            None,
            None,
        )
        .expect("register capability");
        let token = capability.token().to_string();
        let mut headers = HeaderMap::new();
        assert!(!rlm_bridge_authorized(&headers, company_id, task_id));
        headers.insert(
            RLM_BRIDGE_CAPABILITY_HEADER,
            HeaderValue::from_static("wrong"),
        );
        assert!(!rlm_bridge_authorized(&headers, company_id, task_id));
        headers.insert(
            RLM_BRIDGE_CAPABILITY_HEADER,
            HeaderValue::from_str(&token).expect("token header"),
        );
        assert!(rlm_bridge_authorized(&headers, company_id, task_id));
        drop(capability);
        assert!(!rlm_bridge_authorized(&headers, company_id, task_id));
    }

    #[tokio::test]
    async fn cancelling_the_owner_invalidates_the_bridge_capability() {
        let company_id = Uuid::new_v4();
        let task_id = Uuid::new_v4();
        let root = std::env::current_dir().expect("current dir");
        let (token_tx, token_rx) = tokio::sync::oneshot::channel();
        let owner = tokio::spawn(async move {
            let principal = attested("worker-1");
            let capability = register_rlm_bridge_capability(
                company_id,
                task_id,
                &root,
                WorkerLane::Full,
                Some(&principal),
                Some(Uuid::new_v4()),
                None,
                None,
            )
            .expect("register capability");
            token_tx
                .send(capability.token().to_string())
                .expect("send token");
            std::future::pending::<()>().await;
            drop(capability);
        });
        let token = token_rx.await.expect("receive token");
        let mut headers = HeaderMap::new();
        headers.insert(
            RLM_BRIDGE_CAPABILITY_HEADER,
            HeaderValue::from_str(&token).expect("token header"),
        );
        assert!(rlm_bridge_authorized(&headers, company_id, task_id));

        owner.abort();
        let _ = owner.await;
        assert!(!rlm_bridge_authorized(&headers, company_id, task_id));
    }

    #[tokio::test]
    async fn dropping_the_owner_revokes_an_already_admitted_call() {
        let company_id = Uuid::new_v4();
        let task_id = Uuid::new_v4();
        let root = std::env::current_dir().expect("current dir");
        let principal = attested("worker-1");
        let capability = register_rlm_bridge_capability(
            company_id,
            task_id,
            &root,
            WorkerLane::Full,
            Some(&principal),
            Some(Uuid::new_v4()),
            None,
            None,
        )
        .expect("register capability");
        let mut headers = HeaderMap::new();
        headers.insert(
            RLM_BRIDGE_CAPABILITY_HEADER,
            HeaderValue::from_str(capability.token()).expect("token header"),
        );
        let admitted = super::authorized_bridge_capability(&headers, company_id, task_id)
            .expect("admit exact capability");
        let mut revocation = admitted.revocation.subscribe();

        drop(capability);
        revocation.changed().await.expect("revocation signal");
        assert!(*revocation.borrow());
    }

    #[tokio::test]
    async fn successor_revokes_predecessor_without_being_removed_by_stale_drop() {
        let company_id = Uuid::new_v4();
        let task_id = Uuid::new_v4();
        let root = std::env::current_dir().expect("current dir");
        let stale_principal = attested("worker-1");
        let stale = register_rlm_bridge_capability(
            company_id,
            task_id,
            &root,
            WorkerLane::Full,
            Some(&stale_principal),
            Some(Uuid::new_v4()),
            None,
            None,
        )
        .expect("register stale capability");
        let mut stale_headers = HeaderMap::new();
        stale_headers.insert(
            RLM_BRIDGE_CAPABILITY_HEADER,
            HeaderValue::from_str(stale.token()).expect("stale token header"),
        );
        let admitted_stale =
            super::authorized_bridge_capability(&stale_headers, company_id, task_id)
                .expect("admit stale capability before replacement");
        let mut stale_revocation = admitted_stale.revocation.subscribe();
        let successor_principal = attested("worker-2");
        let successor = register_rlm_bridge_capability(
            company_id,
            task_id,
            &root,
            WorkerLane::Full,
            Some(&successor_principal),
            Some(Uuid::new_v4()),
            None,
            None,
        )
        .expect("register successor capability");
        stale_revocation
            .changed()
            .await
            .expect("predecessor revocation signal");
        assert!(*stale_revocation.borrow());
        let mut headers = HeaderMap::new();
        headers.insert(
            RLM_BRIDGE_CAPABILITY_HEADER,
            HeaderValue::from_str(successor.token()).expect("successor token header"),
        );

        drop(stale);
        assert!(rlm_bridge_authorized(&headers, company_id, task_id));
        drop(successor);
        assert!(!rlm_bridge_authorized(&headers, company_id, task_id));
    }

    #[test]
    fn rlm_bridge_never_enters_process_global_company_tool_scope() {
        let source = include_str!("rlm_tools_bridge.rs");
        let production = source
            .split("#[cfg(test)]\nmod tests")
            .next()
            .expect("bridge production source");
        assert!(!production.contains("CompanyToolScopeGuard"));
        assert!(!production.contains("HSM_COMPANY_ID"));
        assert!(!production.contains("HSM_COMPANY_TASK_ID"));
    }

    async fn admitted_bridge(
        pool: &sqlx::PgPool,
        write_policy: &str,
    ) -> (
        super::RlmBridgeCapabilityGuard,
        super::super::model_gateway::ActiveLlmGateway,
        tempfile::TempDir,
    ) {
        let company_id: Uuid = sqlx::query_scalar(
            "INSERT INTO companies (slug,display_name,hsmii_home) VALUES ($1,'Bridge policy','/tmp/bridge-policy') RETURNING id",
        ).bind(format!("bridge-policy-{}", Uuid::new_v4())).fetch_one(pool).await.unwrap();
        // An overseen company: agent auto-suspension denies every tool call
        // inside the gateway while the company has no active human owner.
        sqlx::query(
            "INSERT INTO company_agents (company_id,name,role,status) VALUES ($1,'owner','owner','active')",
        )
        .bind(company_id)
        .execute(pool)
        .await
        .unwrap();
        let task_id: Uuid = sqlx::query_scalar(
            "INSERT INTO tasks (company_id,title,display_number) VALUES ($1,'Governed edit',1) RETURNING id",
        )
        .bind(company_id)
        .fetch_one(pool)
        .await
        .unwrap();
        let run_id: Uuid = sqlx::query_scalar(
            "INSERT INTO agent_runs (company_id,task_id) VALUES ($1,$2) RETURNING id",
        )
        .bind(company_id)
        .bind(task_id)
        .fetch_one(pool)
        .await
        .unwrap();
        let policy = json!({"guardrails": {"tool_policy": {"write": write_policy, "edit": "allow", "bash": "allow", "execute_plan": "allow"}}});
        let contract = super::super::effective_guardrails::resolve_admission_contract(
            super::super::effective_guardrails::AdmissionGuardrailEvidence {
                runtime_composition_digest: "sha256:bridge-policy-test",
                configured_providers: vec!["openrouter".into()],
                active_runtime_policy: Some(("bridge-test", &policy)),
                task_id: Some(task_id),
                task_policy: None,
                requested_provider: None,
            },
        )
        .unwrap();
        let mut tx = pool.begin().await.unwrap();
        company_os_core::guardrail_contract::seal_effective_guardrails_tx(
            &mut tx, company_id, run_id, &contract,
        )
        .await
        .unwrap();
        tx.commit().await.unwrap();
        let gateway = super::super::model_gateway::ActiveLlmGateway::for_tool_test(
            pool, company_id, task_id, run_id, contract,
        );
        let root = tempfile::tempdir().unwrap();
        let capability = register_rlm_bridge_capability(
            company_id,
            task_id,
            root.path(),
            WorkerLane::Full,
            None,
            Some(run_id),
            None,
            Some(&gateway),
        )
        .unwrap();
        (capability, gateway, root)
    }

    fn bridge_payload(envelope: &serde_json::Value) -> serde_json::Value {
        serde_json::from_str(envelope["result"]["content"][0]["text"].as_str().unwrap()).unwrap()
    }

    async fn assert_admission_refusal(pool: &sqlx::PgPool, task_id: Uuid) {
        let count: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM task_events WHERE task_id=$1 AND event_type='dispatch_refused'",
        )
        .bind(task_id)
        .fetch_one(pool)
        .await
        .unwrap();
        assert!(
            count > 0,
            "denied publication must leave a task refusal receipt"
        );
    }

    async fn approve_pending_plan_call(
        pool: &sqlx::PgPool,
        gateway: &super::super::model_gateway::ActiveLlmGateway,
        pending: &Value,
    ) -> Uuid {
        let payload = bridge_payload(pending);
        assert_eq!(
            payload["ok"], false,
            "the first exact Plan call must pause: {payload}"
        );
        assert!(
            payload["error"]
                .as_str()
                .is_some_and(|error| error.contains("approval pending")),
            "{payload}"
        );
        assert!(
            payload["metadata"]["tool_policy"]["evidence"]
                .as_array()
                .is_some_and(|evidence| evidence
                    .iter()
                    .any(|item| { item["reasonCode"] == "high_stakes_effect_requires_approval" })),
            "the server-derived code-execution effect must be the approval source: {payload}"
        );
        let approval_request_id: Uuid = payload["metadata"]["approval_request_id"]
            .as_str()
            .expect("pending Plan approval request id")
            .parse()
            .expect("approval request id is a UUID");
        let (approval_key, requested_by, request_payload): (
            String,
            Option<String>,
            sqlx::types::Json<Value>,
        ) = sqlx::query_as(
            r#"SELECT subject_id,requested_by,request_payload
               FROM company_approval_requests
               WHERE company_id=$1 AND id=$2 AND action_type='tool_call'"#,
        )
        .bind(gateway.company_id)
        .bind(approval_request_id)
        .fetch_one(pool)
        .await
        .expect("load exact pending Plan approval");
        assert_eq!(
            request_payload.0["approval_key"].as_str(),
            Some(approval_key.as_str())
        );
        assert_eq!(request_payload.0["tool_name"], "execute_plan");
        assert_eq!(request_payload.0["effect_class"], "code_execution");
        assert_eq!(request_payload.0["run_id"], json!(gateway.run_id));
        assert_eq!(request_payload.0["task_id"], json!(gateway.task_id));
        let run_requester = super::super::tool_call_approvals::run_requester(gateway.run_id);
        assert_eq!(requested_by.as_deref(), Some(run_requester.as_str()));

        let human = super::super::tool_call_approvals::seed_test_human_decision_authority(
            pool,
            gateway.company_id,
            "human:rlm-plan-owner",
            "owner",
        )
        .await;
        assert_ne!(Some(human.actor.as_str()), requested_by.as_deref());
        let mut tx = pool.begin().await.expect("begin Plan approval decision");
        super::super::tool_call_approvals::decide_tool_call_approval_tx(
            &mut tx,
            gateway.company_id,
            &approval_key,
            &human.actor,
            "approve",
            Some("approve the exact registered Plan call in this regression fixture"),
            &human.governance,
        )
        .await
        .expect("a separate human approves the exact Plan call");
        tx.commit().await.expect("commit Plan approval decision");
        let decision_receipts: i64 = sqlx::query_scalar(
            r#"SELECT count(*) FROM governance_events
               WHERE company_id=$1 AND action='tool_call_approval_granted'
                 AND subject_id=$2"#,
        )
        .bind(gateway.company_id)
        .bind(approval_request_id.to_string())
        .fetch_one(pool)
        .await
        .expect("count Plan approval decision receipt");
        assert_eq!(decision_receipts, 1);
        approval_request_id
    }

    async fn assert_plan_approval_consumed(
        pool: &sqlx::PgPool,
        company_id: Uuid,
        approval_request_id: Uuid,
    ) {
        let (status, receipt_id): (String, Option<Uuid>) = sqlx::query_as(
            r#"SELECT status,consumed_receipt_id FROM company_approval_requests
               WHERE company_id=$1 AND id=$2"#,
        )
        .bind(company_id)
        .bind(approval_request_id)
        .fetch_one(pool)
        .await
        .expect("load consumed Plan approval");
        assert_eq!(status, "consumed");
        assert!(
            receipt_id.is_some(),
            "approved Plan retry must be receipted"
        );
        let consumed_receipts: i64 = sqlx::query_scalar(
            r#"SELECT count(*) FROM governance_events
               WHERE company_id=$1 AND action='tool_call_approval_consumed'
                 AND subject_id=$2"#,
        )
        .bind(company_id)
        .bind(approval_request_id.to_string())
        .fetch_one(pool)
        .await
        .expect("count Plan approval consumption receipt");
        assert_eq!(consumed_receipts, 1);
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn bridge_declares_cleanup_evidence_only_for_a_completed_listing(pool: sqlx::PgPool) {
        let (capability, gateway, root) = admitted_bridge(&pool, "allow").await;
        std::fs::write(root.path().join("listed.txt"), "content").unwrap();
        let call = |tool: &'static str, arguments: Value| {
            super::reenter_bridge_tool(
                Some(&pool),
                gateway.company_id,
                gateway.task_id.unwrap(),
                capability.token(),
                tool,
                arguments,
            )
        };
        let listed = call("list_directory", json!({"path": "."})).await;
        assert_eq!(bridge_payload(&listed)["ok"], true, "{listed}");
        assert_eq!(
            listed["result"]["executionEvidence"],
            json!(super::ExecutorExecutionEvidence::finished(
                super::ToolOutcome::Succeeded,
                super::CleanupStatus::NotRequired,
            )),
            "{listed}"
        );

        let missing = call("list_directory", json!({"path": "absent"})).await;
        assert_eq!(bridge_payload(&missing)["ok"], false, "{missing}");
        assert!(missing["result"].get("executionEvidence").is_none());

        let read = call("read", json!({"path": "listed.txt"})).await;
        assert!(
            read["result"].get("executionEvidence").is_none(),
            "cleanup must not be inferred for other tools: {read}"
        );
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn bridge_write_restores_sealed_policy_before_publication(pool: sqlx::PgPool) {
        let (capability, gateway, root) = admitted_bridge(&pool, "deny").await;
        assert!(
            super::super::model_gateway::peek_active().is_none(),
            "HTTP calls have no inherited task local"
        );
        let response = super::reenter_bridge_tool(
            Some(&pool),
            gateway.company_id,
            gateway.task_id.unwrap(),
            capability.token(),
            "write",
            json!({"path": "blocked.txt", "content": "must not publish"}),
        )
        .await;
        let payload = bridge_payload(&response);
        assert_eq!(payload["ok"], false);
        assert!(
            payload["error"]
                .as_str()
                .unwrap()
                .contains("sealed run tool policy"),
            "{payload}"
        );
        assert!(!root.path().join("blocked.txt").exists());
        assert_admission_refusal(&pool, gateway.task_id.unwrap()).await;
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn admitted_registered_plan_cannot_launder_a_denied_write(pool: sqlx::PgPool) {
        let (capability, gateway, root) = admitted_bridge(&pool, "deny").await;
        let plan = hsm_api_contract::ExecutablePlanV1::new(
            Uuid::new_v4(),
            gateway.company_id,
            gateway.task_id,
            json!({}),
            hsm_api_contract::ExecutablePlanNode::WorkspaceEffect {
                node_id: "denied-write".into(),
                effect_id: Uuid::new_v4(),
                operation: hsm_api_contract::WorkspaceEffectOperation::Write {
                    path: "blocked-by-leaf.txt".into(),
                    content: "must not publish".into(),
                    expected_file_digest: None,
                },
                result_binding: None,
            },
            hsm_api_contract::WorkspacePublishSemantics::ExplicitlyPartial,
        )
        .unwrap();
        super::super::executable_plan_store::register_executable_plan(
            &pool,
            &plan,
            "test:registered-plan",
        )
        .await
        .unwrap();
        let arguments = json!({"plan_digest": plan.plan_digest});
        let pending = super::reenter_bridge_tool(
            Some(&pool),
            gateway.company_id,
            gateway.task_id.unwrap(),
            capability.token(),
            "execute_plan",
            arguments.clone(),
        )
        .await;
        assert!(
            !root.path().join("blocked-by-leaf.txt").exists(),
            "the outer Plan approval must pause before executing its leaf"
        );
        let approval_request_id = approve_pending_plan_call(&pool, &gateway, &pending).await;
        let response = super::reenter_bridge_tool(
            Some(&pool),
            gateway.company_id,
            gateway.task_id.unwrap(),
            capability.token(),
            "execute_plan",
            arguments,
        )
        .await;
        let payload = bridge_payload(&response);
        assert_eq!(payload["ok"], false, "{payload}");
        assert!(!root.path().join("blocked-by-leaf.txt").exists());
        assert_eq!(
            payload["metadata"]["executable_plan"]["status"], "reconciliation_required",
            "the outer Plan was admitted and its independently denied leaf did not execute: {payload}"
        );
        let refused: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM task_events WHERE task_id=$1
            AND event_type='dispatch_refused' AND payload->>'tool'='write'",
        )
        .bind(gateway.task_id.unwrap())
        .fetch_one(&pool)
        .await
        .unwrap();
        assert!(refused > 0, "leaf denial must have a refusal receipt");
        assert_plan_approval_consumed(&pool, gateway.company_id, approval_request_id).await;
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn admitted_bridge_executes_a_registered_pure_plan(pool: sqlx::PgPool) {
        let (capability, gateway, _root) = admitted_bridge(&pool, "deny").await;
        let plan = hsm_api_contract::ExecutablePlanV1::new(
            Uuid::new_v4(),
            gateway.company_id,
            gateway.task_id,
            json!({}),
            hsm_api_contract::ExecutablePlanNode::Let {
                node_id: "compute".into(),
                binding: "answer".into(),
                value: hsm_api_contract::PlanExpression::Literal { value: json!(42) },
            },
            hsm_api_contract::WorkspacePublishSemantics::ExplicitlyPartial,
        )
        .unwrap();
        super::super::executable_plan_store::register_executable_plan(
            &pool,
            &plan,
            "test:registered-plan",
        )
        .await
        .unwrap();
        let arguments = json!({"plan_digest": plan.plan_digest});
        let pending = super::reenter_bridge_tool(
            Some(&pool),
            gateway.company_id,
            gateway.task_id.unwrap(),
            capability.token(),
            "execute_plan",
            arguments.clone(),
        )
        .await;
        let approval_request_id = approve_pending_plan_call(&pool, &gateway, &pending).await;
        let response = super::reenter_bridge_tool(
            Some(&pool),
            gateway.company_id,
            gateway.task_id.unwrap(),
            capability.token(),
            "execute_plan",
            arguments,
        )
        .await;
        let payload = bridge_payload(&response);
        assert_eq!(payload["ok"], true, "{payload}");
        assert_eq!(
            payload["metadata"]["executable_plan"]["bindings"]["answer"],
            42
        );
        assert_plan_approval_consumed(&pool, gateway.company_id, approval_request_id).await;
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn bridge_write_honors_exhausted_run_budget(pool: sqlx::PgPool) {
        let (capability, gateway, root) = admitted_bridge(&pool, "allow").await;
        use company_os_core::guardrail_contract::{
            charge_run_budget_tx, BudgetDimension, RunBudgetCharge,
        };
        let mut tx = pool.begin().await.unwrap();
        charge_run_budget_tx(
            &mut tx,
            RunBudgetCharge::new(
                gateway.company_id,
                gateway.run_id,
                "exhaust-fixture",
                BudgetDimension::ToolCalls,
                gateway.guardrail_contract.limits.tool_calls,
                "test",
            ),
        )
        .await
        .unwrap();
        tx.commit().await.unwrap();
        let response = super::reenter_bridge_tool(
            Some(&pool),
            gateway.company_id,
            gateway.task_id.unwrap(),
            capability.token(),
            "write",
            json!({"path": "blocked.txt", "content": "must not publish"}),
        )
        .await;
        let payload = bridge_payload(&response);
        assert_eq!(payload["ok"], false);
        assert!(
            payload["error"]
                .as_str()
                .unwrap()
                .contains("sealed run tool budget"),
            "{payload}"
        );
        assert!(!root.path().join("blocked.txt").exists());
        assert_admission_refusal(&pool, gateway.task_id.unwrap()).await;
    }

    #[cfg(unix)]
    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn governed_shell_keeps_build_writes_in_disposable_workspace(pool: sqlx::PgPool) {
        use std::os::unix::fs::PermissionsExt;
        let (_capability, gateway, root) = admitted_bridge(&pool, "allow").await;
        std::fs::create_dir(root.path().join("generated")).unwrap();
        let target = root.path().join("generated/client.txt");
        std::fs::write(&target, "original").unwrap();
        // Docker is external. This driver accepts only a read-only source
        // mount plus the copy bootstrap, and simulates a completed build.
        let driver = root.path().join("docker-fixture");
        let calls = root.path().join("docker-calls");
        let script = format!(
            r#"#!/bin/sh
printf '%s\n' "$*" >> '{}'
case "$1" in
create)
  case "$*" in
    *:/source:ro*'cp -R /source/. /tmp/ws/'*) exit 0 ;;
    *) echo 'source workspace was not isolated' >&2; exit 70 ;;
  esac ;;
start) echo 'build completed'; exit 0 ;;
rm) exit 0 ;;
esac
exit 9
"#,
            calls.display()
        );
        std::fs::write(&driver, script).unwrap();
        std::fs::set_permissions(&driver, std::fs::Permissions::from_mode(0o755)).unwrap();
        let output = crate::harness::with_docker_test_driver(
            driver.to_string_lossy().into_owned(),
            super::super::model_gateway::with_company_llm_scope(
                gateway,
                crate::harness::with_tool_workspace_root(
                    root.path().to_path_buf(),
                    crate::tools::Tool::execute(
                        &crate::tools::BashTool::new(),
                        json!({
                            "command": "printf overwritten > generated/client.txt",
                            "working_dir": root.path().to_string_lossy(),
                        }),
                    ),
                ),
            ),
        )
        .await;
        assert!(
            output.success,
            "disposable build failed: {:?}",
            output.error
        );
        assert!(output.result.contains("build completed"));
        assert_eq!(std::fs::read_to_string(target).unwrap(), "original");
        let metadata = output.metadata.unwrap();
        assert_eq!(metadata["workspace_publication"]["published"], false);
        assert_eq!(
            metadata["workspace_publication"]["write_provenance"],
            "unobserved"
        );
        assert!(
            std::fs::read_to_string(calls)
                .unwrap()
                .contains("rm -f hsm-bash-"),
            "owned container must be removed"
        );
    }

    // Publisher contract beneath the registry adapter: a successful write
    // returns exactly the durable hashline and workspace-effect evidence.
    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn governed_edit_response_routes_write_through_hashline(pool: sqlx::PgPool) {
        let company_id: Uuid = sqlx::query_scalar(
            r#"INSERT INTO companies (slug, display_name, hsmii_home, metadata)
               VALUES ($1, 'Bridge Co', '/tmp/rlm-bridge', '{}')
               RETURNING id"#,
        )
        .bind(format!("rlm-bridge-{}", Uuid::new_v4()))
        .fetch_one(&pool)
        .await
        .expect("company");
        let task_id = Uuid::new_v4();
        let run_id = Uuid::new_v4();
        let root = tempfile::tempdir().unwrap();

        let params = json!({
            "path": "hello.rs",
            "content": "fn hello() {}\n",
            // scope fields the bridge would have injected; the handler ignores
            // them but real calls carry them.
            "company_id": company_id.to_string(),
            "task_id": task_id.to_string(),
            "actor": "rlm_repl",
        });

        let response = super::governed_edit_output(
            &pool,
            root.path(),
            company_id,
            task_id,
            Some(run_id),
            "write",
            &params,
        )
        .await;

        // The registry preserves the publisher metadata in its MCP envelope.
        assert!(
            response.success,
            "governed publication failed: {:?}",
            response.error
        );
        let payload = json!({"metadata": response.metadata});
        assert_eq!(payload["metadata"]["governed"], json!("hashline"));
        assert_eq!(payload["metadata"]["created"], json!(true));
        let receipt = &payload["metadata"]["workspace_effect"];
        assert_eq!(receipt["status"], json!("published"));
        assert_eq!(receipt["operation"], json!("write"));
        assert_eq!(receipt["declared_write_set"], json!(["hello.rs"]));
        assert_eq!(receipt["receipt_persisted"], json!(true));
        assert!(receipt["lease"]["generation"]
            .as_i64()
            .is_some_and(|generation| generation > 0));
        assert!(receipt["lease"]["fence_digest"]
            .as_str()
            .is_some_and(|digest| digest.starts_with("sha256:")));
        assert_eq!(
            std::fs::read_to_string(root.path().join("hello.rs")).unwrap(),
            "fn hello() {}\n"
        );
        let (stored_task_id, stored_run_id, released): (Option<Uuid>, Option<Uuid>, bool) =
            sqlx::query_as(
                r#"SELECT task_id,run_id,released_at IS NOT NULL
                     FROM company_os_agent_file_leases
                    WHERE company_id=$1 AND path='hello.rs'"#,
            )
            .bind(company_id)
            .fetch_one(&pool)
            .await
            .unwrap();
        assert_eq!(stored_task_id, Some(task_id));
        assert_eq!(stored_run_id, Some(run_id));
        assert!(released, "historical edit authority survives lease release");
        let event: (String, serde_json::Value, String) = sqlx::query_as(
            r#"SELECT action, payload, origin
                 FROM governance_events
                WHERE company_id=$1 AND action='workspace_effect_published'
                ORDER BY created_at DESC
                LIMIT 1"#,
        )
        .bind(company_id)
        .fetch_one(&pool)
        .await
        .expect("workspace effect governance receipt");
        assert_eq!(event.0, "workspace_effect_published");
        assert_eq!(event.1["effect_id"], receipt["effect_id"]);
        assert_eq!(event.1["receipt_digest"], receipt["receipt_digest"]);
        assert_eq!(event.2, "system");
    }

    // A missing-path write is refused with an error envelope, not a panic.
    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn governed_edit_response_rejects_empty_path(pool: sqlx::PgPool) {
        let company_id = Uuid::new_v4();
        let task_id = Uuid::new_v4();
        let root = tempfile::tempdir().unwrap();
        let params = json!({ "content": "x" });
        let response = super::governed_edit_output(
            &pool,
            root.path(),
            company_id,
            task_id,
            None,
            "write",
            &params,
        )
        .await;
        assert!(!response.success);
    }
}
