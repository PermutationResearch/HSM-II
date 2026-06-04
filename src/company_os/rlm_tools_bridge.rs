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

const MAX_STIGMERGIC_NOTES: usize = 100;

/// Synthetic worker tools (ReAct loop) not registered in `register_all_tools`.
fn rlm_synthetic_tool_defs() -> Vec<(&'static str, &'static str, Value)> {
    vec![
        (
            "finalize_response",
            "Required terminal tool: emit the final user-facing answer and complete the turn.",
            json!({
                "type": "object",
                "properties": {
                    "answer": { "type": "string", "description": "Final answer for the operator" },
                    "message": { "type": "string", "description": "Alias for answer" },
                    "summary": { "type": "string", "description": "Optional short summary" }
                }
            }),
        ),
        (
            "stigmergic_note_create",
            "Append a short handoff note to the task context_notes for the next assignee.",
            json!({
                "type": "object",
                "properties": {
                    "text": { "type": "string", "description": "Note body" },
                    "actor": { "type": "string", "description": "Optional actor label" }
                },
                "required": ["text"]
            }),
        ),
    ]
}

fn rlm_mcp_success(payload: Value) -> Json<Value> {
    Json(json!({
        "jsonrpc": "2.0",
        "id": "rlm-call",
        "result": {
            "content": [{ "type": "text", "text": payload.to_string() }],
            "isError": false,
        }
    }))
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

fn execute_finalize_response(params: &Value) -> Result<Value, String> {
    let answer = params
        .get("answer")
        .or_else(|| params.get("message"))
        .and_then(|v| v.as_str())
        .map(str::trim)
        .unwrap_or("");
    if answer.is_empty() {
        return Err("answer or message required".to_string());
    }
    Ok(json!({
        "ok": true,
        "result": answer,
        "finalized": true,
        "summary": params.get("summary").and_then(|v| v.as_str()).unwrap_or(""),
    }))
}

async fn execute_stigmergic_note_create(
    st: &ConsoleState,
    task_id: Uuid,
    params: &Value,
) -> Result<Value, String> {
    let Some(ref pool) = st.company_db else {
        return Err("company database not configured".to_string());
    };
    let text = params
        .get("text")
        .and_then(|v| v.as_str())
        .map(str::trim)
        .unwrap_or("");
    if text.is_empty() {
        return Err("text required".to_string());
    }
    let actor = params
        .get("actor")
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("code_agent");

    let row = sqlx::query_as::<_, (sqlx::types::Json<Value>,)>(
        "SELECT context_notes FROM tasks WHERE id = $1",
    )
    .bind(task_id)
    .fetch_optional(pool)
    .await
    .map_err(|e| e.to_string())?;
    let Some((sqlx::types::Json(notes_val_raw),)) = row else {
        return Err("task not found".to_string());
    };

    let mut arr = match notes_val_raw {
        Value::Array(a) => a,
        _ => Vec::new(),
    };
    arr.push(json!({
        "at": chrono::Utc::now().to_rfc3339(),
        "actor": actor,
        "text": text,
    }));
    if arr.len() > MAX_STIGMERGIC_NOTES {
        let drop = arr.len() - MAX_STIGMERGIC_NOTES;
        arr = arr.split_off(drop);
    }
    let new_notes = Value::Array(arr);

    sqlx::query("UPDATE tasks SET context_notes = $2, updated_at = NOW() WHERE id = $1")
        .bind(task_id)
        .bind(sqlx::types::Json(new_notes.clone()))
        .execute(pool)
        .await
        .map_err(|e| e.to_string())?;

    Ok(json!({ "ok": true, "context_notes": new_notes }))
}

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
    let mut tools: Vec<Value> = registry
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
    let listed: std::collections::HashSet<String> = tools
        .iter()
        .filter_map(|t| t.get("name").and_then(|n| n.as_str()).map(String::from))
        .collect();
    for (name, desc, schema) in rlm_synthetic_tool_defs() {
        if rlm_tool_allowed(name) && !listed.contains(name) {
            tools.push(json!({
                "name": name,
                "description": desc,
                "inputSchema": schema,
            }));
        }
    }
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
    State(st): State<ConsoleState>,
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

    if name == "finalize_response" {
        return match execute_finalize_response(&params) {
            Ok(payload) => Ok(rlm_mcp_success(payload)),
            Err(msg) => Ok(rlm_mcp_error(&msg)),
        };
    }
    if name == "stigmergic_note_create" {
        return match execute_stigmergic_note_create(&st, task_id, &params).await {
            Ok(payload) => Ok(rlm_mcp_success(payload)),
            Err(msg) => Ok(rlm_mcp_error(&msg)),
        };
    }

    let mut registry = build_rlm_registry();
    let _tool = registry.get(name).ok_or_else(|| {
        (
            StatusCode::NOT_FOUND,
            Json(json!({ "error": format!("unknown tool: {name}") })),
        )
    })?;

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
