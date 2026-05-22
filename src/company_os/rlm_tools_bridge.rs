//! HTTP bridge so the TypeScript executor sandbox can call Company OS tools via
//! `tools.call()` without inlining tool results into a ReAct chat loop.
//!
//! MCP-shaped endpoints (see `services/executor/src/sources.ts` `fetchMcpTools`):
//! - `GET  …/rlm-tools/tools/list`
//! - `POST …/rlm-tools/tools/call`  `{ "name", "arguments" }`

use axum::{
    extract::{Path, State},
    http::StatusCode,
    routing::{get, post},
    Json, Router,
};
use serde::Deserialize;
use serde_json::{json, Value};
use uuid::Uuid;

use crate::console::ConsoleState;
use crate::tools::company_os_tools::CompanyToolScopeGuard;
use crate::tools::{register_all_tools, ToolCall, ToolRegistry};

/// Tools exposed to the RLM REPL (workspace + Company OS; no browser automation by default).
fn rlm_tool_allowed(name: &str) -> bool {
    if name.starts_with("company_") {
        return true;
    }
    matches!(
        name,
        "bash"
            | "read"
            | "write"
            | "edit"
            | "grep"
            | "find"
            | "list_directory"
            | "execute_tools_batch"
            | "skill_md_read"
            | "skills_list"
            | "finalize_response"
            | "stigmergic_note_create"
            | "http_request"
            | "json_parse"
            | "json_validate"
            | "company_task_requires_human"
    )
}

fn build_rlm_registry() -> ToolRegistry {
    let mut registry = ToolRegistry::new();
    register_all_tools(&mut registry);
    registry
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

async fn list_rlm_tools(
    State(_st): State<ConsoleState>,
    Path((company_id, task_id)): Path<(Uuid, Uuid)>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let registry = build_rlm_registry();
    let tools: Vec<Value> = registry
        .list_tools()
        .into_iter()
        .filter(|(name, _)| rlm_tool_allowed(name))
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

async fn call_rlm_tool(
    State(_st): State<ConsoleState>,
    Path((company_id, task_id)): Path<(Uuid, Uuid)>,
    Json(body): Json<RlmToolCallBody>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let name = body.name.trim();
    if name.is_empty() {
        return Err((
            StatusCode::BAD_REQUEST,
            Json(json!({ "error": "name is required" })),
        ));
    }
    if !rlm_tool_allowed(name) {
        return Err((
            StatusCode::FORBIDDEN,
            Json(json!({ "error": format!("tool not allowed in rlm repl: {name}") })),
        ));
    }

    let _scope = CompanyToolScopeGuard::enter(company_id.to_string(), task_id.to_string());

    let mut registry = build_rlm_registry();
    let _tool = registry.get(name).ok_or_else(|| {
        (
            StatusCode::NOT_FOUND,
            Json(json!({ "error": format!("unknown tool: {name}") })),
        )
    })?;

    let mut params = body.arguments.unwrap_or_else(|| json!({}));
    if params.get("company_id").is_none() {
        if let Some(obj) = params.as_object_mut() {
            obj.insert(
                "company_id".to_string(),
                Value::String(company_id.to_string()),
            );
        }
    }
    if params.get("task_id").is_none() {
        if let Some(obj) = params.as_object_mut() {
            obj.insert("task_id".to_string(), Value::String(task_id.to_string()));
        }
    }

    let call_id = format!("rlm-{}-{}", name, Uuid::new_v4());
    let result = registry
        .execute(ToolCall {
            name: name.to_string(),
            parameters: params,
            call_id,
            harness_run: None,
            idempotency_key: None,
        })
        .await;

    let payload = json!({
        "ok": result.output.success,
        "result": result.output.result,
        "error": result.output.error,
        "metadata": result.output.metadata,
        "duration_ms": result.duration_ms,
    });

    Ok(Json(json!({
        "jsonrpc": "2.0",
        "id": "rlm-call",
        "result": {
            "content": [{ "type": "text", "text": payload.to_string() }],
            "isError": !result.output.success,
        }
    })))
}
