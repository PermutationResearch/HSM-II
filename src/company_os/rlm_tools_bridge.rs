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
use serde::Deserialize;
use serde_json::{json, Value};
use sqlx::PgPool;
use std::collections::HashMap;
use std::path::{Path as FsPath, PathBuf};
use std::sync::{Arc, Mutex, OnceLock};
use uuid::Uuid;

use crate::console::ConsoleState;
use crate::tools::{register_all_tools, ToolCall, ToolRegistry};

const RLM_BRIDGE_CAPABILITY_HEADER: &str = "x-hsm-rlm-bridge-token";

#[derive(Clone)]
pub(crate) struct RlmBridgeCapability {
    token: String,
    workspace_root: PathBuf,
    principal: Option<crate::tools::agent_channel_tool::AttestedAgentPrincipal>,
    run_id: Option<Uuid>,
    attempt: Option<i32>,
    revocation: tokio::sync::watch::Sender<bool>,
    worker_lane: super::worker_lane::WorkerLane,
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
) -> Result<RlmBridgeCapabilityGuard, String> {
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

/// Routes a governed `edit`/`write` tool call through the hashline protocol
/// (bead `hsm-io9`) and shapes the result into the same MCP envelope
/// `call_rlm_tool` produces for registry-dispatched tools. The audit principal
/// is owned by the bridge, matching `bind_rlm_tool_scope`; the sandbox cannot
/// choose it.
async fn governed_edit_response(
    pool: &sqlx::PgPool,
    workspace_root: &FsPath,
    company_id: Uuid,
    task_id: Uuid,
    run_id: Option<Uuid>,
    name: &str,
    params: &Value,
) -> Json<Value> {
    use super::workspace_hashline;
    const AGENT_ID: &str = "rlm_repl";

    let path = params
        .get("path")
        .and_then(Value::as_str)
        .unwrap_or("")
        .trim();
    if path.is_empty() {
        return rlm_mcp_error("path parameter is required");
    }

    let result: Result<Value, String> = match name {
        "write" => {
            let content = params.get("content").and_then(Value::as_str).unwrap_or("");
            workspace_hashline::governed_write_for_run(
                pool,
                workspace_root,
                company_id,
                Some(task_id),
                run_id,
                AGENT_ID,
                path,
                content,
                params.get("expected_file_digest").and_then(Value::as_str),
            )
            .await
            .map(|outcome| {
                json!({
                    "message": format!(
                        "{} file: {} (governed hashline)",
                        if outcome.created { "Created" } else { "Updated" },
                        path,
                    ),
                    "metadata": {
                        "path": path,
                        "governed": "hashline",
                        "created": outcome.created,
                        "ops_applied": outcome.proof.ops_applied,
                        "old_line_count": outcome.proof.old_line_count,
                        "new_line_count": outcome.proof.new_line_count,
                        "new_file_digest": outcome.proof.new_file_digest,
                    },
                })
            })
            .map_err(|error| format!("{error:#}"))
        }
        "edit" => {
            let old_string = params
                .get("old_string")
                .and_then(Value::as_str)
                .unwrap_or("");
            let new_string = params
                .get("new_string")
                .and_then(Value::as_str)
                .unwrap_or("");
            if old_string.is_empty() {
                return rlm_mcp_error("old_string parameter is required");
            }
            workspace_hashline::governed_edit_for_run(
                pool,
                workspace_root,
                company_id,
                Some(task_id),
                run_id,
                AGENT_ID,
                path,
                old_string,
                new_string,
                params.get("expected_file_digest").and_then(Value::as_str),
            )
            .await
            .map(|proof| {
                json!({
                    "message": format!("Edited file: {} (governed hashline)", path),
                    "metadata": {
                        "path": path,
                        "governed": "hashline",
                        "ops_applied": proof.ops_applied,
                        "old_line_count": proof.old_line_count,
                        "new_line_count": proof.new_line_count,
                        "new_file_digest": proof.new_file_digest,
                    },
                })
            })
            .map_err(|error| format!("{error:#}"))
        }
        other => Err(format!("unsupported governed edit tool: {other}")),
    };

    match result {
        Ok(body) => {
            let payload = json!({
                "ok": true,
                "result": body.get("message").cloned().unwrap_or(Value::Null),
                "error": Value::Null,
                "metadata": body.get("metadata").cloned().unwrap_or(Value::Null),
                "duration_ms": 0,
            });
            Json(json!({
                "jsonrpc": "2.0",
                "id": "rlm-call",
                "result": {
                    "content": [{ "type": "text", "text": payload.to_string() }],
                    "isError": false,
                }
            }))
        }
        Err(message) => rlm_mcp_error(&message),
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
    let mut registry = ToolRegistry::new();
    register_all_tools(&mut registry);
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
    let registry = build_rlm_registry(
        st.company_db.as_ref(),
        capability.principal.as_ref(),
        Some(capability_channel_scope(company_id, task_id, &capability)),
    );
    let tools: Vec<Value> = registry
        .list_tools()
        .into_iter()
        .filter(|(name, _)| rlm_tool_allowed(name, capability.worker_lane))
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

    // Governed edit surface (bead hsm-io9): `edit`/`write` on the governed lane
    // are routed through the hashline protocol under an exclusive lease — never
    // the tool layer's direct `str_replace` / `fs::write`. This is the shared
    // choke point the external executor lane reaches via `tools.call`, so both
    // the ToolRegistry surface and the coding-worker lane use one implementation.
    if matches!(name, "edit" | "write") {
        let Some(pool) = pool else {
            return Ok(rlm_mcp_error("company database not configured").0);
        };
        if *capability.revocation.subscribe().borrow() {
            return Ok(rlm_mcp_error("RLM bridge capability was revoked").0);
        }
        return Ok(governed_edit_response(
            pool,
            &capability.workspace_root,
            company_id,
            task_id,
            capability.run_id,
            name,
            &params,
        )
        .await
        .0);
    }

    let mut registry = build_rlm_registry(
        pool,
        capability.principal.as_ref(),
        Some(capability_channel_scope(company_id, task_id, &capability)),
    );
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
    let execution = async move {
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
    };
    tokio::pin!(execution);
    let result = tokio::select! {
        biased;
        changed = revocation.changed() => {
            let _ = changed;
            return Ok(rlm_mcp_error("RLM bridge capability was revoked").0);
        }
        result = &mut execution => result,
    };

    let payload = json!({
        "ok": result.output.success,
        "result": result.output.result,
        "error": result.output.error,
        "metadata": result.output.metadata,
        "duration_ms": result.duration_ms,
    });

    Ok(json!({
        "jsonrpc": "2.0",
        "id": "rlm-call",
        "result": {
            "content": [{ "type": "text", "text": payload.to_string() }],
            "isError": !result.output.success,
        }
    }))
}

#[cfg(test)]
mod tests {
    use super::{
        bind_rlm_tool_scope, register_rlm_bridge_capability, rlm_bridge_authorized,
        RLM_BRIDGE_CAPABILITY_HEADER,
    };
    use crate::company_os::worker_lane::WorkerLane;
    use axum::http::{HeaderMap, HeaderValue};
    use serde_json::json;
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

    #[sqlx::test(migrations = "./migrations")]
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

    // The production edit/write dispatch must NOT reach the direct-write tool
    // handlers: the governed branch returns before `build_rlm_registry`, so a
    // str_replace / fs::write path is unreachable for edit/write on this lane.
    #[test]
    fn edit_and_write_are_intercepted_before_the_direct_registry_path() {
        let source = include_str!("rlm_tools_bridge.rs");
        let production = source
            .split("#[cfg(test)]\nmod tests")
            .next()
            .expect("bridge production source");
        let intercept = production
            .find("matches!(name, \"edit\" | \"write\")")
            .expect("edit/write interception present");
        let registry = production
            .find("let mut registry = build_rlm_registry(")
            .expect("registry dispatch present");
        assert!(
            intercept < registry,
            "governed edit/write interception must precede registry dispatch"
        );
    }

    // Drives the shared bridge choke point end-to-end: a `write` tool call
    // (the shape the external executor lane sends via tools.call) is routed
    // through the hashline protocol and shaped into the MCP envelope.
    #[sqlx::test(migrations = "./migrations")]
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

        let response = super::governed_edit_response(
            &pool,
            root.path(),
            company_id,
            task_id,
            Some(run_id),
            "write",
            &params,
        )
        .await;

        // Unwrap the MCP envelope: result.content[0].text is a JSON payload.
        let envelope = response.0;
        assert_eq!(envelope["result"]["isError"], json!(false));
        let text = envelope["result"]["content"][0]["text"]
            .as_str()
            .expect("payload text");
        let payload: serde_json::Value = serde_json::from_str(text).expect("payload json");
        assert_eq!(payload["ok"], json!(true));
        assert_eq!(payload["metadata"]["governed"], json!("hashline"));
        assert_eq!(payload["metadata"]["created"], json!(true));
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
    }

    // A missing-path write is refused with an error envelope, not a panic.
    #[sqlx::test(migrations = "./migrations")]
    async fn governed_edit_response_rejects_empty_path(pool: sqlx::PgPool) {
        let company_id = Uuid::new_v4();
        let task_id = Uuid::new_v4();
        let root = tempfile::tempdir().unwrap();
        let params = json!({ "content": "x" });
        let response = super::governed_edit_response(
            &pool,
            root.path(),
            company_id,
            task_id,
            None,
            "write",
            &params,
        )
        .await;
        assert_eq!(response.0["result"]["isError"], json!(true));
    }
}
