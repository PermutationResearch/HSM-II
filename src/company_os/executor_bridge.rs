//! Executor Bridge — connect Company OS connectors to a local [Executor](https://github.com/UsefulSoftwareCo/executor)
//! MCP runtime.
//!
//! The integration endpoint is configured with
//! `HSM_COMPANY_OS_INTEGRATION_EXECUTOR_URL` (then `HSM_EXECUTOR_MCP_URL`, and
//! finally the legacy `HSM_EXECUTOR_URL`) and defaults to
//! `http://127.0.0.1:4788`. It speaks MCP JSON-RPC and may be the bundled HSM
//! Executor's control-authenticated `/mcp` compatibility adapter or an
//! external MCP Executor. OAuth flows for Google services (Gmail, Drive,
//! Calendar, Sheets, YouTube, etc.) remain outside Company OS; Company OS only
//! stores redacted account/catalog projections.
//!
//! # How the bridge works
//!
//! 1. **Status probe** — `GET /api/company/connectors/executor/status`
//!    Checks if a local Executor instance is reachable. The UI uses this to decide
//!    whether to show "Connect via Executor" or fall back to manual API-key entry.
//!
//! 2. **OAuth navigation URL** — `GET /api/company/connectors/executor/connect-url`
//!    Returns a server-derived URL for Executor's web UI. It never invokes a
//!    remote tool: connection changes remain in the authenticated, admitted
//!    sync and catalog-tool lanes.
//!
//! 3. **Sync** — `POST /api/company/companies/:company_id/connectors/executor/sync`
//!    Calls Executor's `tools/list` MCP endpoint, groups the discovered tools by namespace
//!    prefix (e.g. `google_gmail`, `google_drive`), and upserts one `connector_accounts` row
//!    and one `company_connectors` row per namespace into the Company OS Postgres store.
//!    Tools are optionally written to `company_tool_catalog`.
//!    Returns a summary of what changed.
//!
//! # Namespace-to-provider mapping
//!
//! Executor uses snake_case namespace prefixes that correspond to Google Discovery API names.
//! The bridge maps them to Company OS `provider_key` values so the existing connector catalog
//! UI, sessions, and trigger subscriptions all continue to work unchanged.
//!
//! | Executor namespace   | Company OS provider_key |
//! |----------------------|-------------------------|
//! | `google_gmail`       | `gmail`                 |
//! | `google_drive`       | `google_drive`          |
//! | `google_calendar`    | `google_calendar`       |
//! | `google_sheets`      | `google_sheets`         |
//! | `google_youtube_data` | `youtube`              |
//! | `google_docs`        | `google_docs`           |
//! | `google_slides`      | `google_slides`         |
//! | `google_analytics`   | `google_analytics`      |
//! | `google_ads`         | `google_ads`            |
//! | (any other)          | same as namespace        |

use axum::{
    extract::{Extension, Path, Query, State},
    http::{HeaderMap, StatusCode},
    routing::{get, post},
    Json, Router,
};
use futures_util::StreamExt;
use hsm_agent_tools::mcp_config::McpServer;
use hsm_agent_tools::mcp_protocol::McpToolCallResult;
use serde::{Deserialize, Serialize};
use serde_json::{json, Map, Value};
use sqlx::types::Json as SqlxJson;
use std::collections::HashMap;
use std::sync::{Arc, OnceLock};
use std::time::Duration;
use uuid::Uuid;

use crate::console::ConsoleState;

use super::mcp_discovery::McpToolCaller;
use super::mcp_transport::{connect_http, HttpMcpConnection};
use super::no_db;

// ── Configuration ─────────────────────────────────────────────────────────────

fn executor_base_url() -> String {
    // The integration transport must speak the governed MCP adapter contract.
    // The bundled code-mode service exposes that contract at /mcp; /execute
    // and the internal /tools/call route are not substitutes for this seam.
    std::env::var("HSM_COMPANY_OS_INTEGRATION_EXECUTOR_URL")
        .or_else(|_| std::env::var("HSM_EXECUTOR_MCP_URL"))
        .or_else(|_| std::env::var("HSM_EXECUTOR_URL"))
        .unwrap_or_else(|_| "http://127.0.0.1:4788".to_string())
        .trim_end_matches('/')
        .to_string()
}

fn executor_mcp_endpoint() -> String {
    format!("{}/mcp", executor_base_url())
}

const EXECUTOR_HTTP_TIMEOUT_SECS: u64 = 30;
const EXECUTOR_MCP_PROTOCOL_VERSION: &str = "2025-06-18";

struct CachedExecutorMcp {
    endpoint: String,
    protocol_version: String,
    connection: Arc<HttpMcpConnection>,
}

static EXECUTOR_MCP_CONNECTION: OnceLock<tokio::sync::Mutex<Option<CachedExecutorMcp>>> =
    OnceLock::new();

fn executor_mcp_protocol_version() -> String {
    std::env::var("HSM_EXECUTOR_MCP_PROTOCOL_VERSION")
        .ok()
        .map(|value| value.trim().to_owned())
        .filter(|value| !value.is_empty())
        .unwrap_or_else(|| EXECUTOR_MCP_PROTOCOL_VERSION.to_owned())
}

fn executor_mcp_cache() -> &'static tokio::sync::Mutex<Option<CachedExecutorMcp>> {
    EXECUTOR_MCP_CONNECTION.get_or_init(|| tokio::sync::Mutex::new(None))
}

async fn executor_mcp_connection() -> Result<Arc<HttpMcpConnection>, String> {
    let endpoint = executor_mcp_endpoint();
    validate_executor_endpoint(&endpoint)?;
    let protocol_version = executor_mcp_protocol_version();
    let mut cache = executor_mcp_cache().lock().await;
    if let Some(cached) = cache.as_ref() {
        if cached.endpoint == endpoint && cached.protocol_version == protocol_version {
            return Ok(Arc::clone(&cached.connection));
        }
    }

    let mut config = McpServer::http(endpoint.clone())
        .startup_timeout(Duration::from_secs(EXECUTOR_HTTP_TIMEOUT_SECS))
        .tool_timeout(Duration::from_secs(EXECUTOR_HTTP_TIMEOUT_SECS));
    if let Ok(token) = std::env::var("HSM_EXECUTOR_CONTROL_TOKEN") {
        let token = token.trim();
        if !token.is_empty() {
            config = config.bearer_token(token);
        }
    }
    let (_, connection) = connect_http("executor", &config, &protocol_version)
        .await
        .map_err(|error| format!("Executor MCP session initialization failed: {error}"))?;
    *cache = Some(CachedExecutorMcp {
        endpoint,
        protocol_version,
        connection: Arc::clone(&connection),
    });
    Ok(connection)
}

async fn invalidate_executor_mcp_connection(connection: &Arc<HttpMcpConnection>) {
    let mut cache = executor_mcp_cache().lock().await;
    if cache
        .as_ref()
        .is_some_and(|cached| Arc::ptr_eq(&cached.connection, connection))
    {
        *cache = None;
    }
}

async fn executor_call_tool(
    remote_name: &str,
    arguments: Map<String, Value>,
) -> Result<McpToolCallResult, String> {
    let connection = executor_mcp_connection().await?;
    match connection.call_tool(remote_name, arguments).await {
        Ok(result) => Ok(result),
        Err(error) => {
            invalidate_executor_mcp_connection(&connection).await;
            Err(error)
        }
    }
}

async fn executor_list_tools() -> Result<Vec<Value>, String> {
    let connection = executor_mcp_connection().await?;
    let result = async {
        let mut tools = Vec::new();
        let mut cursor = None;
        loop {
            let page = connection.list_tools(cursor.as_deref()).await?;
            tools.extend(page.tools.into_iter().map(|tool| {
                let mut value = Map::new();
                value.insert("name".to_owned(), Value::String(tool.name));
                if let Some(title) = tool.title {
                    value.insert("title".to_owned(), Value::String(title));
                }
                value.insert("description".to_owned(), Value::String(tool.description));
                value.insert("inputSchema".to_owned(), Value::Object(tool.input_schema));
                if let Some(output_schema) = tool.output_schema {
                    value.insert("outputSchema".to_owned(), Value::Object(output_schema));
                }
                Value::Object(value)
            }));
            match page.next_cursor {
                Some(next) => cursor = Some(next),
                None => break,
            }
        }
        Ok::<_, String>(tools)
    }
    .await;
    if result.is_err() {
        invalidate_executor_mcp_connection(&connection).await;
    }
    result
}

#[derive(Debug, Serialize, sqlx::FromRow)]
struct ExecutorExecutionRow {
    id: Uuid,
    company_id: Uuid,
    tool_key: String,
    status: String,
    args: SqlxJson<Value>,
    flow: SqlxJson<Value>,
    result: Option<SqlxJson<Value>>,
    error: Option<String>,
    resume_token: Option<String>,
    resumed_from: Option<Uuid>,
    created_at: String,
    updated_at: String,
}

/// Dispatches one already-prepared catalog effect to a configured remote MCP
/// Executor. The endpoint is process configuration, never catalog metadata:
/// importing a tool cannot redirect Company OS to an arbitrary host.
pub(super) async fn execute_prepared_mcp_tool(
    pool: &sqlx::PgPool,
    prepared: &super::governed_effect::PreparedGovernedEffect,
    args: Value,
    flow: Value,
    request: &super::integration_executor::ExecutorRequest,
) -> Result<(StatusCode, Json<Value>), (StatusCode, Json<Value>)> {
    let endpoint = executor_mcp_endpoint();
    let remote_tool_name = mcp_tool_name(&prepared.catalog_meta, &prepared.tool_key);
    let arguments = match provider_arguments(&args) {
        Ok(arguments) => arguments,
        Err(message) => {
            super::integration_executor::reject_prepared_effect(pool, prepared, &message).await?;
            return Err((StatusCode::BAD_REQUEST, Json(json!({ "error": message }))));
        }
    };
    if let Err(message) = validate_executor_endpoint(&endpoint) {
        super::integration_executor::reject_prepared_effect(pool, prepared, &message).await?;
        return Err((
            StatusCode::FAILED_DEPENDENCY,
            Json(json!({ "error": message, "code": "executor_endpoint_invalid" })),
        ));
    }

    let payload = mcp_tool_call_payload(request.execution_id, &remote_tool_name, &arguments);
    let headers = match executor_identity_headers(request) {
        Ok(headers) => headers,
        Err(message) => {
            super::integration_executor::reject_prepared_effect(pool, prepared, &message).await?;
            return Err((StatusCode::BAD_REQUEST, Json(json!({ "error": message }))));
        }
    };
    let client = match reqwest::Client::builder()
        .timeout(Duration::from_secs(EXECUTOR_HTTP_TIMEOUT_SECS))
        .build()
    {
        Ok(client) => client,
        Err(error) => {
            let message = "Executor HTTP client initialization failed";
            tracing::warn!(
                execution_id = %prepared.execution_id,
                error = %error,
                "Executor MCP client initialization failed"
            );
            super::integration_executor::reject_prepared_effect(pool, prepared, message).await?;
            return Err((
                StatusCode::FAILED_DEPENDENCY,
                Json(json!({ "error": message, "code": "executor_unavailable" })),
            ));
        }
    };

    let response = match client
        .post(&endpoint)
        .headers(headers)
        .json(&payload)
        .send()
        .await
    {
        Ok(response) => response,
        Err(error) => {
            let message = "Executor MCP call failed to reach the configured endpoint";
            tracing::warn!(
                execution_id = %prepared.execution_id,
                error = %super::work_package_governance::redact_secret_text(&error.to_string()),
                "Executor MCP dispatch failed"
            );
            let executor_response = super::integration_executor::response_value(
                request,
                "error",
                None,
                json!({
                    "adapter": "executor_mcp",
                    "endpoint": "configured_executor",
                    "dispatch_attempted": true,
                    "settlement_state": super::governed_effect::settlement_state(
                        &prepared.effect_class,
                        false,
                    ),
                }),
                Some(message.to_string()),
            );
            return finish_executor_failure(
                pool,
                prepared,
                request,
                flow,
                message,
                None,
                None,
                executor_response,
                StatusCode::BAD_GATEWAY,
            )
            .await;
        }
    };

    let http_status = response.status();
    let content_type = response
        .headers()
        .get(reqwest::header::CONTENT_TYPE)
        .and_then(|value| value.to_str().ok())
        .unwrap_or_default()
        .to_ascii_lowercase();
    if content_type.starts_with("text/event-stream") {
        let message =
            "Executor MCP streaming responses are not supported by the governed integration lane";
        let executor_response = super::integration_executor::response_value(
            request,
            "error",
            None,
            json!({
                "adapter": "executor_mcp",
                "content_type": content_type,
                "dispatch_attempted": true,
                "settlement_state": super::governed_effect::settlement_state(
                    &prepared.effect_class,
                    false,
                ),
            }),
            Some(message.to_string()),
        );
        return finish_executor_failure(
            pool,
            prepared,
            request,
            flow,
            message,
            Some(http_status.as_u16()),
            None,
            executor_response,
            StatusCode::BAD_GATEWAY,
        )
        .await;
    }

    let body_text = match read_executor_response_capped(response).await {
        Ok(body_text) => body_text,
        Err(error) => {
            let message = format!("Executor MCP response could not be read: {error}");
            let executor_response = super::integration_executor::response_value(
                request,
                "error",
                None,
                json!({
                    "adapter": "executor_mcp",
                    "http_status": http_status.as_u16(),
                    "dispatch_attempted": true,
                    "settlement_state": super::governed_effect::settlement_state(
                        &prepared.effect_class,
                        false,
                    ),
                }),
                Some(message.clone()),
            );
            return finish_executor_failure(
                pool,
                prepared,
                request,
                flow,
                &message,
                Some(http_status.as_u16()),
                None,
                executor_response,
                StatusCode::BAD_GATEWAY,
            )
            .await;
        }
    };

    let body: Value = match serde_json::from_str(&body_text) {
        Ok(body) => body,
        Err(error) => {
            let message = format!("Executor MCP response was not valid JSON: {error}");
            let executor_response = super::integration_executor::response_value(
                request,
                "error",
                None,
                json!({
                    "adapter": "executor_mcp",
                    "http_status": http_status.as_u16(),
                    "dispatch_attempted": true,
                    "settlement_state": super::governed_effect::settlement_state(
                        &prepared.effect_class,
                        false,
                    ),
                }),
                Some(message.clone()),
            );
            return finish_executor_failure(
                pool,
                prepared,
                request,
                flow,
                &message,
                Some(http_status.as_u16()),
                None,
                executor_response,
                StatusCode::BAD_GATEWAY,
            )
            .await;
        }
    };

    let protocol_result = validate_mcp_tool_call_response(&body, request.execution_id);
    if !http_status.is_success() || protocol_result.is_err() {
        let protocol_error = protocol_result.err();
        let provider_refused = protocol_error.is_some();
        let message = protocol_error
            .unwrap_or_else(|| format!("Executor MCP returned HTTP {}", http_status.as_u16()));
        let executor_result = body.get("result").cloned();
        let public_result = executor_result
            .as_ref()
            .map(super::work_package_governance::redact_value);
        let executor_response = super::integration_executor::response_value(
            request,
            "error",
            public_result.clone(),
            json!({
                "adapter": "executor_mcp",
                "http_status": http_status.as_u16(),
                "dispatch_attempted": true,
                "provider_refused": provider_refused,
                "settlement_state": super::governed_effect::settlement_state(
                    &prepared.effect_class,
                    false,
                ),
            }),
            Some(message.clone()),
        );
        return finish_executor_failure(
            pool,
            prepared,
            request,
            flow,
            &message,
            Some(http_status.as_u16()),
            public_result,
            executor_response,
            StatusCode::BAD_GATEWAY,
        )
        .await;
    }

    let Some(result) = body.get("result").cloned() else {
        let message = "Executor MCP response omitted result";
        let executor_response = super::integration_executor::response_value(
            request,
            "error",
            None,
            json!({
                "adapter": "executor_mcp",
                "http_status": http_status.as_u16(),
                "dispatch_attempted": true,
                "settlement_state": super::governed_effect::settlement_state(
                    &prepared.effect_class,
                    false,
                ),
            }),
            Some(message.to_string()),
        );
        return finish_executor_failure(
            pool,
            prepared,
            request,
            flow,
            message,
            Some(http_status.as_u16()),
            None,
            executor_response,
            StatusCode::BAD_GATEWAY,
        )
        .await;
    };
    let public_result = super::work_package_governance::redact_value(&result);
    if let Err(message) = super::integration_executor::ensure_bounded_result(&public_result) {
        let executor_response = super::integration_executor::response_value(
            request,
            "error",
            None,
            json!({
                "adapter": "executor_mcp",
                "http_status": http_status.as_u16(),
                "dispatch_attempted": true,
                "settlement_state": super::governed_effect::settlement_state(
                    &prepared.effect_class,
                    false,
                ),
            }),
            Some(message.clone()),
        );
        return finish_executor_failure(
            pool,
            prepared,
            request,
            flow,
            &message,
            Some(http_status.as_u16()),
            None,
            executor_response,
            StatusCode::BAD_GATEWAY,
        )
        .await;
    }

    let is_provider_error = result
        .get("isError")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    if is_provider_error {
        let message = mcp_result_error_message(&result);
        let executor_response = super::integration_executor::response_value(
            request,
            "error",
            Some(public_result.clone()),
            json!({
                "adapter": "executor_mcp",
                "http_status": http_status.as_u16(),
                "dispatch_attempted": true,
                "provider_refused": true,
                "settlement_state": super::governed_effect::settlement_state(
                    &prepared.effect_class,
                    false,
                ),
            }),
            Some(message.clone()),
        );
        return finish_executor_failure(
            pool,
            prepared,
            request,
            flow,
            &message,
            Some(http_status.as_u16()),
            Some(public_result),
            executor_response,
            StatusCode::BAD_GATEWAY,
        )
        .await;
    }

    finish_executor_success(
        pool,
        prepared,
        request,
        flow,
        public_result,
        http_status.as_u16(),
        remote_tool_name,
    )
    .await
}

fn mcp_tool_name(meta: &Value, fallback: &str) -> String {
    ["mcp_tool_name", "remote_tool_name", "executor_tool_name"]
        .iter()
        .filter_map(|key| meta.get(*key).and_then(Value::as_str))
        .map(str::trim)
        .find(|name| !name.is_empty())
        .unwrap_or(fallback)
        .to_string()
}

fn provider_arguments(args: &Value) -> Result<Value, String> {
    let Some(object) = args.as_object() else {
        return Err("Executor MCP tool arguments must be a JSON object".to_string());
    };
    Ok(Value::Object(
        object
            .iter()
            .filter(|(key, _)| key.as_str() != "idempotency_key")
            .map(|(key, value)| (key.clone(), value.clone()))
            .collect(),
    ))
}

fn mcp_tool_call_payload(execution_id: Uuid, tool_name: &str, arguments: &Value) -> Value {
    json!({
        "jsonrpc": "2.0",
        "id": execution_id.to_string(),
        "method": "tools/call",
        "params": {
            "name": tool_name,
            "arguments": arguments,
        },
    })
}

fn validate_executor_endpoint(endpoint: &str) -> Result<(), String> {
    let parsed =
        url::Url::parse(endpoint).map_err(|error| format!("invalid Executor endpoint: {error}"))?;
    if !matches!(parsed.scheme(), "http" | "https") {
        return Err("Executor endpoint must use http or https".to_string());
    }
    if parsed.host_str().is_none() || !parsed.username().is_empty() || parsed.password().is_some() {
        return Err("Executor endpoint must have a host and no URL credentials".to_string());
    }
    Ok(())
}

fn executor_identity_headers(
    request: &super::integration_executor::ExecutorRequest,
) -> Result<reqwest::header::HeaderMap, String> {
    let mut headers = reqwest::header::HeaderMap::new();
    headers.insert(
        reqwest::header::CONTENT_TYPE,
        reqwest::header::HeaderValue::from_static("application/json"),
    );
    headers.insert(
        reqwest::header::ACCEPT,
        reqwest::header::HeaderValue::from_static("application/json"),
    );
    insert_executor_header(
        &mut headers,
        "x-hsm-executor-request-schema",
        request.schema,
    )?;
    insert_executor_header(
        &mut headers,
        "x-hsm-execution-id",
        &request.execution_id.to_string(),
    )?;
    insert_executor_header(
        &mut headers,
        "x-hsm-company-id",
        &request.company_id.to_string(),
    )?;
    insert_executor_header(&mut headers, "x-hsm-principal", &request.principal)?;
    insert_executor_header(&mut headers, "x-hsm-provider-key", &request.provider_key)?;
    insert_executor_header(&mut headers, "x-hsm-tool-key", &request.tool_key)?;
    insert_executor_header(&mut headers, "x-hsm-effect-class", &request.effect_class)?;
    insert_executor_header(&mut headers, "x-hsm-input-digest", &request.input_digest)?;
    if let Some(task_id) = request.task_id.as_deref() {
        insert_executor_header(&mut headers, "x-hsm-task-id", task_id)?;
    }
    if let Some(run_id) = request.run_id.as_deref() {
        insert_executor_header(&mut headers, "x-hsm-run-id", run_id)?;
    }
    if let Some(source_ref) = request.source_ref.as_deref() {
        insert_executor_header(&mut headers, "x-hsm-source-ref", source_ref)?;
    }
    if let Some(credential_ref) = request.credential_ref.as_deref() {
        insert_executor_header(&mut headers, "x-hsm-credential-ref", credential_ref)?;
    }
    if let Some(idempotency_key) = request.idempotency_key.as_deref() {
        insert_executor_header(&mut headers, "idempotency-key", idempotency_key)?;
    }
    if let Ok(control_token) = std::env::var("HSM_EXECUTOR_CONTROL_TOKEN") {
        let control_token = control_token.trim();
        if !control_token.is_empty() {
            let mut value =
                reqwest::header::HeaderValue::from_str(&format!("Bearer {control_token}"))
                    .map_err(|_| {
                        "configured Executor control token is not a valid header value".to_string()
                    })?;
            value.set_sensitive(true);
            headers.insert(reqwest::header::AUTHORIZATION, value);
        }
    }
    Ok(headers)
}

fn insert_executor_header(
    headers: &mut reqwest::header::HeaderMap,
    name: &str,
    value: &str,
) -> Result<(), String> {
    let value = value.trim();
    if value.is_empty() || value.chars().any(char::is_control) || value.len() > 512 {
        return Err(format!("Executor identity header {name} is invalid"));
    }
    let value = reqwest::header::HeaderValue::from_str(value)
        .map_err(|_| format!("Executor identity header {name} is invalid"))?;
    headers.insert(
        reqwest::header::HeaderName::from_bytes(name.as_bytes())
            .map_err(|_| format!("Executor identity header {name} is invalid"))?,
        value,
    );
    Ok(())
}

async fn read_executor_response_capped(resp: reqwest::Response) -> Result<String, String> {
    let content_length = resp.content_length().unwrap_or(0) as usize;
    if content_length > super::integration_executor::MAX_EXECUTOR_RESULT_BYTES {
        return Err(format!(
            "response too large: {content_length} bytes (max {})",
            super::integration_executor::MAX_EXECUTOR_RESULT_BYTES
        ));
    }
    let mut stream = resp.bytes_stream();
    let mut bytes = Vec::with_capacity(
        content_length.min(super::integration_executor::MAX_EXECUTOR_RESULT_BYTES),
    );
    while let Some(chunk) = stream.next().await {
        let chunk = chunk.map_err(|error| error.to_string())?;
        if bytes.len().saturating_add(chunk.len())
            > super::integration_executor::MAX_EXECUTOR_RESULT_BYTES
        {
            return Err(format!(
                "response too large (max {})",
                super::integration_executor::MAX_EXECUTOR_RESULT_BYTES
            ));
        }
        bytes.extend_from_slice(&chunk);
    }
    String::from_utf8(bytes).map_err(|_| "response is not valid UTF-8".to_string())
}

fn validate_mcp_tool_call_response(body: &Value, execution_id: Uuid) -> Result<(), String> {
    if body.get("jsonrpc").and_then(Value::as_str) != Some("2.0") {
        return Err("Executor MCP response is not a JSON-RPC 2.0 envelope".to_string());
    }
    if body.get("id") != Some(&Value::String(execution_id.to_string())) {
        return Err("Executor MCP response id does not match the prepared execution".to_string());
    }
    if let Some(error) = body.get("error") {
        return Err(mcp_protocol_error_message(error));
    }
    if body.get("result").is_none() {
        return Err("Executor MCP response omitted result".to_string());
    }
    Ok(())
}

fn mcp_protocol_error_message(error: &Value) -> String {
    let message = error
        .get("message")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|message| !message.is_empty())
        .unwrap_or("Executor MCP refused the tool call");
    super::work_package_governance::redact_secret_text(message)
}

fn mcp_result_error_message(result: &Value) -> String {
    result
        .get("content")
        .and_then(Value::as_array)
        .into_iter()
        .flat_map(|items| items.iter())
        .filter(|item| item.get("type").and_then(Value::as_str) == Some("text"))
        .filter_map(|item| item.get("text").and_then(Value::as_str))
        .map(super::work_package_governance::redact_secret_text)
        .find(|text| !text.trim().is_empty())
        .unwrap_or_else(|| "Executor MCP tool reported an error".to_string())
}

#[allow(clippy::too_many_arguments)]
async fn finish_executor_success(
    pool: &sqlx::PgPool,
    prepared: &super::governed_effect::PreparedGovernedEffect,
    request: &super::integration_executor::ExecutorRequest,
    flow: Value,
    public_result: Value,
    http_status: u16,
    remote_tool_name: String,
) -> Result<(StatusCode, Json<Value>), (StatusCode, Json<Value>)> {
    let settlement_state = super::governed_effect::settlement_state(&prepared.effect_class, true);
    let (execution, executor_response) = settle_executor_execution(
        pool,
        prepared,
        request,
        flow,
        "success",
        Some(public_result.clone()),
        None,
        json!({
            "adapter": "executor_mcp",
            "remote_tool": remote_tool_name,
            "http_status": http_status,
            "dispatch_attempted": true,
            "settlement_state": settlement_state,
        }),
    )
    .await?;
    Ok((
        StatusCode::CREATED,
        Json(json!({
            "execution": execution,
            "result": public_result,
            "executor_response": executor_response,
        })),
    ))
}

#[allow(clippy::too_many_arguments)]
async fn finish_executor_failure(
    pool: &sqlx::PgPool,
    prepared: &super::governed_effect::PreparedGovernedEffect,
    request: &super::integration_executor::ExecutorRequest,
    flow: Value,
    message: &str,
    http_status: Option<u16>,
    public_result: Option<Value>,
    executor_response: Value,
    response_status: StatusCode,
) -> Result<(StatusCode, Json<Value>), (StatusCode, Json<Value>)> {
    let settlement_state = super::governed_effect::settlement_state(&prepared.effect_class, false);
    let (execution, _) = settle_executor_execution(
        pool,
        prepared,
        request,
        flow,
        "error",
        public_result.clone(),
        Some(message),
        json!({
            "adapter": "executor_mcp",
            "http_status": http_status,
            "dispatch_attempted": true,
            "settlement_state": settlement_state,
        }),
    )
    .await?;
    Err((
        response_status,
        Json(json!({
            "error": super::work_package_governance::redact_secret_text(message),
            "execution": execution,
            "result": public_result,
            "executor_response": executor_response,
        })),
    ))
}

#[allow(clippy::too_many_arguments)]
async fn settle_executor_execution(
    pool: &sqlx::PgPool,
    prepared: &super::governed_effect::PreparedGovernedEffect,
    request: &super::integration_executor::ExecutorRequest,
    _flow: Value,
    status: &str,
    result: Option<Value>,
    error: Option<&str>,
    dispatch: Value,
) -> Result<(Value, Value), (StatusCode, Json<Value>)> {
    let public_result = result.map(|value| super::work_package_governance::redact_value(&value));
    if let Some(ref value) = public_result {
        super::integration_executor::ensure_bounded_result(value).map_err(|message| {
            (
                StatusCode::BAD_GATEWAY,
                Json(json!({ "error": message, "code": "executor_result_too_large" })),
            )
        })?;
    }
    let error = error.map(super::work_package_governance::redact_secret_text);
    let settlement_state =
        super::governed_effect::settlement_state(&prepared.effect_class, status == "success");
    let mut tx = pool
        .begin()
        .await
        .map_err(|error| super::db_err("Executor MCP terminal", error))?;
    let exec = sqlx::query_as::<_, ExecutorExecutionRow>(
        r#"UPDATE company_tool_executions
              SET status=$2, result=$3, error=$4,
                  flow=jsonb_set(
                      jsonb_set(flow,'{executor,dispatch}',$5::jsonb,true),
                      '{governed_effect,state}',to_jsonb($6::text),true
                  ), updated_at=NOW()
            WHERE id=$1 AND company_id=$7 AND status='running'
            RETURNING id, company_id, tool_key, status, args, flow, result, error,
                      resume_token, resumed_from, created_at::text, updated_at::text"#,
    )
    .bind(prepared.execution_id)
    .bind(status)
    .bind(public_result.clone().map(SqlxJson))
    .bind(error.clone())
    .bind(SqlxJson(dispatch.clone()))
    .bind(settlement_state)
    .bind(prepared.company_id)
    .fetch_optional(&mut *tx)
    .await
    .map_err(|error| super::db_err("Executor MCP terminal", error))?;
    let Some(exec) = exec else {
        return Err((
            StatusCode::CONFLICT,
            Json(json!({ "error": "prepared Executor effect changed before settlement" })),
        ));
    };
    let action = if status == "success" {
        "authored_executor_mcp_tool_executed"
    } else {
        "authored_executor_mcp_tool_failed"
    };
    super::tool_catalog::record_governed_receipt_tx(
        &mut tx,
        prepared.company_id,
        &prepared.actor,
        action,
        "tool_execution",
        &prepared.execution_id.to_string(),
        json!({
            "tool_key": prepared.tool_key,
            "status": status,
            "settlement_state": settlement_state,
            "executor_contract": request.schema,
            "executor_adapter": request.adapter,
            "provider_key": request.provider_key,
            "error": error,
        }),
        &prepared.governance,
    )
    .await?;
    tx.commit()
        .await
        .map_err(|error| super::db_err("Executor MCP terminal commit", error))?;

    let execution = serde_json::to_value(exec).unwrap_or_else(|_| {
        json!({
            "id": prepared.execution_id,
            "company_id": prepared.company_id,
            "tool_key": prepared.tool_key,
            "status": status,
            "error": error,
        })
    });
    let executor_response = super::integration_executor::response_value(
        request,
        status,
        public_result,
        dispatch,
        error,
    );
    Ok((execution, executor_response))
}

// ── Namespace → provider_key ──────────────────────────────────────────────────

fn namespace_to_provider(namespace: &str) -> &str {
    match canonical_executor_namespace(namespace) {
        "google_gmail" => "gmail",
        "google_drive" => "google_drive",
        "google_calendar" => "google_calendar",
        "google_sheets" => "google_sheets",
        "google_docs" => "google_docs",
        "google_slides" => "google_slides",
        "google_analytics" => "google_analytics",
        "google_ads" => "google_ads",
        "google_youtube_data" => "youtube",
        "microsoft_mail" => "microsoft_graph",
        other => other,
    }
}

fn namespace_to_label(namespace: &str) -> &str {
    match canonical_executor_namespace(namespace) {
        "google_gmail" => "Gmail",
        "google_drive" => "Google Drive",
        "google_calendar" => "Google Calendar",
        "google_sheets" => "Google Sheets",
        "google_docs" => "Google Docs",
        "google_slides" => "Google Slides",
        "google_analytics" => "Google Analytics",
        "google_ads" => "Google Ads",
        "google_youtube_data" => "YouTube",
        "microsoft_mail" => "Outlook Mail",
        other => other,
    }
}

/// Normalize the names used by older Company OS projections and older
/// Executor tool catalogs to the current Executor integration/tool identity.
/// The aliases remain accepted so a connection created before the deep-link
/// cutover can still be synced and projected into the same Company OS account.
fn canonical_executor_namespace(namespace: &str) -> &str {
    match namespace {
        "gmail_api" | "gmail" | "google_gmail" => "google_gmail",
        "youtube" | "youtube_data" | "google_youtube_data" => "google_youtube_data",
        "microsoft" | "microsoft_graph" | "microsoft_mail" | "outlook_mail" => "microsoft_mail",
        other => other,
    }
}

/// Return the provider-scoped integration slug used by Executor's browser
/// route. Unknown namespaces intentionally return `None`: they retain the
/// legacy discovery prefill path instead of turning arbitrary input into a
/// browser route that may not exist in Executor.
fn executor_integration_slug(namespace: &str) -> Option<&'static str> {
    match canonical_executor_namespace(namespace) {
        "google_gmail" => Some("google_gmail"),
        "google_drive" => Some("google_drive"),
        "google_calendar" => Some("google_calendar"),
        "google_sheets" => Some("google_sheets"),
        "google_docs" => Some("google_docs"),
        "google_slides" => Some("google_slides"),
        "google_youtube_data" => Some("google_youtube_data"),
        "microsoft_mail" => Some("microsoft_mail"),
        // These namespaces are retained for legacy Google Discovery imports.
        // They are not asserted as current first-party Executor integrations.
        _ => None,
    }
}

fn executor_connections_list_code(integration: &str) -> String {
    let integration = serde_json::to_string(integration)
        .expect("serializing an Executor integration slug cannot fail");
    format!(
        r#"const listed = await tools.executor.coreTools.connections.list({{ integration: {integration} }});
if (!listed.ok) return {{ ok: false, error: listed.error }};
return {{ ok: true, connectionCount: listed.data.connections.length }};"#
    )
}

fn executor_native_error_message(value: &Value) -> String {
    value
        .as_str()
        .or_else(|| value.get("message").and_then(Value::as_str))
        .unwrap_or("Executor connection operation failed")
        .to_string()
}

/// Extract the value returned by Executor's code-mode `execute` MCP tool.
/// Current Executor mirrors the sandbox return in `structuredContent.result`;
/// the text fallback keeps the bridge compatible with MCP clients/hosts that
/// only preserve standard text content.
fn executor_execute_result(tool_result: &McpToolCallResult) -> Result<Value, String> {
    if tool_result.is_error {
        let message = tool_result.text.trim();
        return Err(if message.is_empty() {
            "Executor MCP tool reported an error".to_string()
        } else {
            super::work_package_governance::redact_secret_text(message)
        });
    }

    let value = if let Some(value) = tool_result
        .structured_content
        .as_ref()
        .and_then(|content| content.get("result"))
    {
        value.clone()
    } else {
        let text = tool_result.text.trim();
        if text.is_empty() {
            return Err("Executor MCP execute response omitted its return value".to_string());
        }
        serde_json::from_str(text)
            .map_err(|error| format!("Executor MCP execute result was not valid JSON: {error}"))?
    };

    if value.get("ok").and_then(Value::as_bool) == Some(false) {
        return Err(value
            .get("error")
            .map(executor_native_error_message)
            .unwrap_or_else(|| "Executor connection operation failed".to_string()));
    }
    Ok(value)
}

fn executor_connection_count(value: &Value) -> Result<u64, String> {
    value
        .get("connectionCount")
        .and_then(Value::as_u64)
        .ok_or_else(|| "Executor connections.list omitted connectionCount".to_string())
}

async fn call_executor_execute(code: String) -> Result<Value, String> {
    let mut arguments = Map::new();
    arguments.insert("code".to_owned(), Value::String(code));
    let result = executor_call_tool("execute", arguments).await?;
    executor_execute_result(&result)
}

// ── Router ────────────────────────────────────────────────────────────────────

pub fn router() -> Router<ConsoleState> {
    Router::new()
        .route(
            "/api/company/connectors/executor/status",
            get(executor_status),
        )
        .route(
            "/api/company/connectors/executor/connect-url",
            get(executor_connect_url),
        )
        .route(
            "/api/company/companies/:company_id/connectors/executor/sync",
            post(executor_sync),
        )
}

// ── Status probe ──────────────────────────────────────────────────────────────

async fn executor_status() -> Json<Value> {
    let base = executor_base_url();
    let client = match reqwest::Client::builder()
        .timeout(std::time::Duration::from_secs(3))
        .build()
    {
        Ok(c) => c,
        Err(_) => {
            return Json(
                json!({ "running": false, "url": base, "error": "http client init failed" }),
            );
        }
    };

    // A healthy HTTP process is not sufficient: the integration lane requires
    // a valid JSON-RPC tools/list response from the configured Executor.
    let health_url = format!("{}/health", base);
    let health_ok = client
        .get(&health_url)
        .send()
        .await
        .map(|r| r.status().is_success())
        .unwrap_or(false);

    // Use the initialized, cached MCP session for the authoritative probe.
    // The health result is diagnostic context only when MCP is unavailable.
    match executor_list_tools().await {
        Ok(tools) => Json(json!({
            "running": true,
            "url": base,
            "tool_count": tools.len(),
            "connected_sources": extract_namespaces_from_tools(&tools),
        })),
        Err(error) => Json(json!({
            "running": false,
            "url": base,
            "health_ok": health_ok,
            "error": error,
        })),
    }
}

// ── Connect URL ───────────────────────────────────────────────────────────────

#[derive(Debug, Deserialize)]
struct ConnectUrlQuery {
    /// The Executor tool namespace, accepting current names and legacy aliases.
    #[serde(default)]
    namespace: Option<String>,
    /// Optional prefilled display name for Executor's connection dialog.
    #[serde(default)]
    display_name: Option<String>,
}

/// Returns the Executor web-UI URL that the frontend should open (via `window.open`
/// or an anchor) so the user can complete the Google OAuth flow.
/// This is intentionally navigation only: GET must not dispatch the general
/// Executor `execute` tool, because that would bypass Company OS admission.
async fn executor_connect_url(Query(q): Query<ConnectUrlQuery>) -> Json<Value> {
    let base = executor_base_url();
    let namespace = q
        .namespace
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty());
    let mut query = url::form_urlencoded::Serializer::new(String::new());
    if let Some(namespace) = namespace {
        let canonical = canonical_executor_namespace(namespace);
        query.append_pair("namespace", canonical);
        let label = q
            .display_name
            .as_deref()
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .unwrap_or_else(|| namespace_to_label(canonical));
        query.append_pair("display_name", label);
    }
    let query = query.finish();
    let connect_url = if query.is_empty() {
        format!("{base}/")
    } else {
        format!("{base}/?{query}")
    };
    Json(json!({
        "connect_url": connect_url,
        "executor_url": base,
        "note": "Open connect_url in a browser tab. After OAuth completes, run the admitted sync endpoint to import the connection into Company OS.",
    }))
}

// ── Sync ──────────────────────────────────────────────────────────────────────

#[derive(Debug, Deserialize)]
struct SyncBody {
    /// If true, also upsert discovered tools into company_tool_catalog.
    #[serde(default)]
    sync_tools: bool,
    /// Only sync these namespace prefixes (empty = sync all).
    #[serde(default)]
    namespaces: Vec<String>,
}

#[derive(Debug, Serialize)]
struct SyncResult {
    executor_url: String,
    tool_count: usize,
    namespaces_found: Vec<String>,
    connectors_upserted: Vec<String>,
    accounts_upserted: Vec<String>,
    tools_synced: usize,
    skipped_namespaces: Vec<String>,
}

async fn executor_sync(
    State(st): State<ConsoleState>,
    Path(company_id): Path<Uuid>,
    headers: HeaderMap,
    Extension(admission): Extension<super::http_api::VerifiedMutationAdmission>,
    Json(body): Json<SyncBody>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let Some(ref pool) = st.company_db else {
        return Err(no_db());
    };

    // Verify company exists
    let exists: bool = sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM companies WHERE id = $1)")
        .bind(company_id)
        .fetch_one(pool)
        .await
        .map_err(|e| {
            (
                StatusCode::INTERNAL_SERVER_ERROR,
                Json(json!({ "error": format!("db error: {e}") })),
            )
        })?;
    if !exists {
        return Err((
            StatusCode::NOT_FOUND,
            Json(json!({ "error": "company not found" })),
        ));
    }

    let tools = executor_list_tools().await.map_err(|error| {
        (
            StatusCode::BAD_GATEWAY,
            Json(json!({ "error": error, "code": "executor_protocol_invalid" })),
        )
    })?;

    // Group tools by namespace prefix
    let mut by_namespace: HashMap<String, Vec<Value>> = HashMap::new();
    for tool in &tools {
        let name = tool.get("name").and_then(|n| n.as_str()).unwrap_or("");
        let namespace = extract_namespace(name);
        by_namespace
            .entry(namespace)
            .or_default()
            .push(tool.clone());
    }

    // Apply namespace filter
    let ns_filter: std::collections::HashSet<String> = body
        .namespaces
        .iter()
        .map(|s| s.trim().to_ascii_lowercase())
        .filter(|s| !s.is_empty())
        .collect();

    // Official Executor exposes integrations through its code-mode `execute`
    // tool, so a scoped connection can legitimately have no top-level MCP
    // tool named after the provider. Re-read connections.list at the sync
    // boundary and seed the namespace even when tools/list only advertises
    // Executor's generic execute/search surface.
    for requested_namespace in &ns_filter {
        let canonical_namespace = canonical_executor_namespace(requested_namespace).to_string();
        let integration = executor_integration_slug(&canonical_namespace)
            .unwrap_or(&canonical_namespace)
            .to_string();
        let listed = call_executor_execute(executor_connections_list_code(&integration))
            .await
            .map_err(|error| {
                (
                    StatusCode::BAD_GATEWAY,
                    Json(json!({ "error": error, "code": "executor_connections_failed" })),
                )
            })?;
        if executor_connection_count(&listed).map_err(|error| {
            (
                StatusCode::BAD_GATEWAY,
                Json(json!({ "error": error, "code": "executor_protocol_invalid" })),
            )
        })? > 0
        {
            by_namespace.entry(canonical_namespace).or_default();
        }
    }

    let mut connectors_upserted = Vec::new();
    let mut accounts_upserted = Vec::new();
    let mut skipped_namespaces = Vec::new();
    let mut tools_synced = 0usize;

    // The outbound MCP probe above is complete before the transaction opens: holding a pool
    // connection across an HTTP round-trip is the starvation shape this bead removes. One
    // transaction spans the whole upsert loop so the sync commits atomically.
    let mut tx = pool.begin().await.map_err(|e| {
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "error": format!("db error: {e}") })),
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
    for (namespace, ns_tools) in &by_namespace {
        let canonical_namespace = canonical_executor_namespace(namespace);
        if !ns_filter.is_empty()
            && !ns_filter
                .iter()
                .any(|filter| canonical_executor_namespace(filter) == canonical_namespace)
        {
            skipped_namespaces.push(namespace.clone());
            continue;
        }

        let provider_key = namespace_to_provider(canonical_namespace);
        let label = namespace_to_label(canonical_namespace);
        let connector_key = format!("executor_{}", canonical_namespace);
        let account_ref = format!("executor:{}", canonical_namespace);

        // Upsert company_connectors row
        sqlx::query(
            r#"INSERT INTO company_connectors
                  (company_id, connector_key, label, provider_key, base_url, auth_mode,
                   credential_provider_key, policy, metadata, status)
               VALUES
                  ($1,$2,$3,$4,$5,'executor_managed',$6,$7::jsonb,$8::jsonb,'active')
               ON CONFLICT (company_id, connector_key) DO UPDATE
                  SET label = EXCLUDED.label,
                      provider_key = EXCLUDED.provider_key,
                      base_url = EXCLUDED.base_url,
                      auth_mode = EXCLUDED.auth_mode,
                      status = 'active',
                      updated_at = NOW()"#,
        )
        .bind(company_id)
        .bind(&connector_key)
        .bind(label)
        .bind(provider_key)
        .bind(executor_base_url())
        .bind(&connector_key)
        .bind(SqlxJson(json!({})))
        .bind(SqlxJson(json!({
            "source": "executor",
            "namespace": canonical_namespace,
            "remote_namespace": namespace,
            "tool_count": ns_tools.len(),
            "executor_url": executor_base_url(),
        })))
        .execute(&mut *tx)
        .await
        .map_err(|e| {
            (
                StatusCode::INTERNAL_SERVER_ERROR,
                Json(json!({ "error": format!("connector upsert: {e}") })),
            )
        })?;
        connectors_upserted.push(connector_key.clone());

        // Upsert connector_accounts row
        sqlx::query(
            r#"INSERT INTO connector_accounts
                  (company_id, provider, account_ref, status, config_meta, connector_key,
                   account_label, credential_provider_key, scopes, auth_state)
               VALUES
                  ($1,$2,$3,'active',$4::jsonb,$5,$6,$7,$8::jsonb,$9::jsonb)
               ON CONFLICT (company_id, provider, account_ref) DO UPDATE
                  SET status = 'active',
                      config_meta = EXCLUDED.config_meta,
                      connector_key = EXCLUDED.connector_key,
                      account_label = EXCLUDED.account_label,
                      updated_at = NOW()"#,
        )
        .bind(company_id)
        .bind(provider_key)
        .bind(&account_ref)
        .bind(SqlxJson(json!({
            "executor_namespace": canonical_namespace,
            "remote_namespace": namespace,
            "tool_count": ns_tools.len(),
        })))
        .bind(&connector_key)
        .bind(label)
        .bind(&connector_key)
        .bind(SqlxJson(json!([])))
        .bind(SqlxJson(json!({ "managed_by": "executor" })))
        .execute(&mut *tx)
        .await
        .map_err(|e| {
            (
                StatusCode::INTERNAL_SERVER_ERROR,
                Json(json!({ "error": format!("account upsert: {e}") })),
            )
        })?;
        accounts_upserted.push(account_ref.clone());

        // `company_tool_sources` is the catalog projection's source identity.
        // Keep the source kind as the schema-supported `mcp`; Executor is the
        // adapter/runtime, not a new catalog source kind.
        let source_id: Uuid = sqlx::query_scalar(
            r#"INSERT INTO company_tool_sources
                  (company_id, kind, name, source_url, auth, config, status)
               VALUES
                  ($1, 'mcp', $2, $3, '{}'::jsonb, $4::jsonb, 'active')
               ON CONFLICT (company_id, name) DO UPDATE
                  SET kind = 'mcp',
                      source_url = EXCLUDED.source_url,
                      config = EXCLUDED.config,
                      status = 'active',
                      updated_at = NOW()
               RETURNING id"#,
        )
        .bind(company_id)
        .bind(&connector_key)
        .bind(executor_mcp_endpoint())
        .bind(SqlxJson(json!({
            "adapter": "executor_mcp",
            "provider_key": provider_key,
            "namespace": canonical_namespace,
            "remote_namespace": namespace,
            "executor_contract": super::integration_executor::EXECUTOR_REQUEST_SCHEMA,
        })))
        .fetch_one(&mut *tx)
        .await
        .map_err(|e| {
            (
                StatusCode::INTERNAL_SERVER_ERROR,
                Json(json!({ "error": format!("tool source upsert: {e}") })),
            )
        })?;

        // Optionally sync tools into company_tool_catalog
        if body.sync_tools {
            for tool in ns_tools {
                let tool_name = match tool.get("name").and_then(|n| n.as_str()) {
                    Some(n) => n.to_string(),
                    None => continue,
                };
                let description = tool
                    .get("description")
                    .and_then(|d| d.as_str())
                    .unwrap_or("")
                    .to_string();
                let input_schema = tool
                    .get("inputSchema")
                    .cloned()
                    .unwrap_or_else(|| json!({"type":"object","properties":{}}));
                let display_name = tool
                    .get("title")
                    .or_else(|| tool.get("displayName"))
                    .and_then(|value| value.as_str())
                    .map(str::trim)
                    .filter(|value| !value.is_empty())
                    .unwrap_or(&tool_name);

                sqlx::query(
                    r#"INSERT INTO company_tool_catalog
                          (company_id, source_id, tool_key, display_name, description, schema, meta, active)
                       VALUES
                          ($1,$2,$3,$4,$5,$6::jsonb,$7::jsonb,TRUE)
                       ON CONFLICT (company_id, tool_key) DO UPDATE
                          SET source_id = EXCLUDED.source_id,
                              display_name = EXCLUDED.display_name,
                              description = EXCLUDED.description,
                              schema = EXCLUDED.schema,
                              meta = EXCLUDED.meta,
                              active = TRUE,
                              updated_at = NOW()"#,
                )
                .bind(company_id)
                .bind(source_id)
                .bind(&tool_name)
                .bind(display_name)
                .bind(&description)
                .bind(SqlxJson(input_schema))
                .bind(SqlxJson(json!({
                    "source_kind": "executor_mcp",
                    "source_id": source_id.to_string(),
                    "source_ref": source_id.to_string(),
                    "provider_key": provider_key,
                    "namespace": canonical_namespace,
                    "remote_namespace": namespace,
                    "mcp_tool_name": tool_name,
                    "account_ref": account_ref,
                    "credential_provider_key": connector_key,
                    "executor_managed": true,
                    "executor_endpoint": executor_mcp_endpoint(),
                    "executor_contract": super::integration_executor::EXECUTOR_REQUEST_SCHEMA,
                })))
                .execute(&mut *tx)
                .await
                .map_err(|e| {
                    (
                        StatusCode::INTERNAL_SERVER_ERROR,
                        Json(json!({ "error": format!("tool catalog upsert: {e}") })),
                    )
                })?;
                tools_synced += 1;
            }
        }
    }

    let namespaces_found: Vec<String> = by_namespace.keys().cloned().collect();
    let result = SyncResult {
        executor_url: executor_base_url(),
        tool_count: tools.len(),
        namespaces_found,
        connectors_upserted,
        accounts_upserted,
        tools_synced,
        skipped_namespaces,
    };

    super::tool_catalog::record_governed_receipt_tx(
        &mut tx,
        company_id,
        &actor,
        "executor_connectors_synced",
        "company",
        &company_id.to_string(),
        json!({
            "executor_url": &result.executor_url,
            "tool_count": result.tool_count,
            "namespaces_found": &result.namespaces_found,
            "connectors_upserted": &result.connectors_upserted,
            "accounts_upserted": &result.accounts_upserted,
            "tools_synced": result.tools_synced,
            "skipped_namespaces": &result.skipped_namespaces,
        }),
        &governance,
    )
    .await?;

    tx.commit().await.map_err(|e| {
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "error": format!("db error: {e}") })),
        )
    })?;
    Ok(Json(json!({ "sync": result })))
}

// ── Helpers ───────────────────────────────────────────────────────────────────

/// Extract the namespace prefix from an Executor tool name.
///
/// Executor uses `__` as the separator: `google_gmail__send_message` → `google_gmail`.
/// Some servers use a single `_`: `drive_files_list` → fall back to the whole name
/// if no `__` separator is found.
fn extract_namespace(tool_name: &str) -> String {
    if let Some(idx) = tool_name.find("__") {
        tool_name[..idx].to_ascii_lowercase()
    } else {
        // No double-underscore: treat the whole name as a single-tool namespace
        tool_name.to_ascii_lowercase()
    }
}

fn extract_namespaces_from_tools(tools: &[Value]) -> Vec<String> {
    let mut seen = std::collections::HashSet::new();
    let mut out = Vec::new();
    for tool in tools {
        let name = tool.get("name").and_then(|n| n.as_str()).unwrap_or("");
        let ns = extract_namespace(name);
        if seen.insert(ns.clone()) {
            out.push(ns);
        }
    }
    out.sort();
    out
}

// ── Google Discovery service catalog ─────────────────────────────────────────

/// Public list of Google services supported via Executor + Google Discovery.
/// Used by the connector template list to surface these as first-class connectors.
pub fn google_discovery_templates() -> Vec<Value> {
    vec![
        json!({
            "key": "google_drive",
            "label": "Google Drive",
            "category": "storage",
            "provider_key": "google_drive",
            "auth_mode": "oauth2",
            "native_runtime": "executor_mcp",
            "discovery_url": "https://www.googleapis.com/discovery/v1/apis/drive/v3/rest",
            "executor_namespace": "google_drive",
            "notes": "Files, folders, sharing, and document search via Google Drive API v3.",
        }),
        json!({
            "key": "google_calendar",
            "label": "Google Calendar",
            "category": "productivity",
            "provider_key": "google_calendar",
            "auth_mode": "oauth2",
            "native_runtime": "executor_mcp",
            "discovery_url": "https://www.googleapis.com/discovery/v1/apis/calendar/v3/rest",
            "executor_namespace": "google_calendar",
            "notes": "Events, schedules, and meeting automation via Google Calendar API v3.",
        }),
        json!({
            "key": "google_sheets",
            "label": "Google Sheets",
            "category": "productivity",
            "provider_key": "google_sheets",
            "auth_mode": "oauth2",
            "native_runtime": "executor_mcp",
            "discovery_url": "https://sheets.googleapis.com/$discovery/rest?version=v4",
            "executor_namespace": "google_sheets",
            "notes": "Spreadsheet read/write, formula computation, and data export.",
        }),
        json!({
            "key": "google_docs",
            "label": "Google Docs",
            "category": "productivity",
            "provider_key": "google_docs",
            "auth_mode": "oauth2",
            "native_runtime": "executor_mcp",
            "discovery_url": "https://docs.googleapis.com/$discovery/rest?version=v1",
            "executor_namespace": "google_docs",
            "notes": "Document creation, editing, and export via Google Docs API v1.",
        }),
        json!({
            "key": "google_slides",
            "label": "Google Slides",
            "category": "productivity",
            "provider_key": "google_slides",
            "auth_mode": "oauth2",
            "native_runtime": "executor_mcp",
            "discovery_url": "https://slides.googleapis.com/$discovery/rest?version=v1",
            "executor_namespace": "google_slides",
            "notes": "Presentation creation, editing, and export via Google Slides API v1.",
        }),
        json!({
            "key": "google_analytics",
            "label": "Google Analytics",
            "category": "growth",
            "provider_key": "google_analytics",
            "auth_mode": "oauth2",
            "native_runtime": "executor_mcp",
            "discovery_url": "https://www.googleapis.com/discovery/v1/apis/analytics/v3/rest",
            "executor_namespace": "google_analytics",
            "notes": "Traffic reports, conversion tracking, and audience insights.",
        }),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    fn request() -> super::super::integration_executor::ExecutorRequest {
        super::super::integration_executor::ExecutorRequest {
            schema: super::super::integration_executor::EXECUTOR_REQUEST_SCHEMA,
            execution_id: Uuid::from_u128(42),
            company_id: Uuid::from_u128(43),
            principal: "operator".to_string(),
            task_id: Some("task-1".to_string()),
            run_id: Some("run-1".to_string()),
            provider_key: "stripe".to_string(),
            tool_key: "stripe_post_refund".to_string(),
            source_kind: "executor_mcp".to_string(),
            source_ref: Some("source-1".to_string()),
            credential_ref: Some("stripe-primary".to_string()),
            effect_class: "external_mutation".to_string(),
            args_digest: "sha256:args".to_string(),
            input_digest: "sha256:input".to_string(),
            idempotency_key: Some("refund-1".to_string()),
            adapter: "executor_mcp".to_string(),
        }
    }

    #[test]
    fn mcp_tool_call_payload_is_model_neutral_json_rpc() {
        let request = request();
        let payload = mcp_tool_call_payload(
            request.execution_id,
            "stripe__post_refund",
            &json!({ "invoice": "inv-1" }),
        );

        assert_eq!(payload["jsonrpc"], "2.0");
        assert_eq!(payload["id"], request.execution_id.to_string());
        assert_eq!(payload["method"], "tools/call");
        assert_eq!(payload["params"]["name"], "stripe__post_refund");
        assert_eq!(payload["params"]["arguments"]["invoice"], "inv-1");
        assert!(payload.get("model").is_none());
        assert!(payload.get("llm").is_none());
    }

    #[test]
    fn provider_arguments_remove_control_telemetry_before_dispatch() {
        let arguments = provider_arguments(&json!({
            "amount": 10,
            "idempotency_key": "company-os-key",
            "nested": { "idempotency_key": "provider-data" }
        }))
        .expect("object arguments should be accepted");

        assert_eq!(arguments["amount"], 10);
        assert!(arguments.get("idempotency_key").is_none());
        assert_eq!(arguments["nested"]["idempotency_key"], "provider-data");
        assert!(provider_arguments(&json!("not-an-object")).is_err());
    }

    #[test]
    fn mcp_response_validation_binds_json_rpc_id_and_refuses_provider_errors() {
        let execution_id = Uuid::from_u128(42);
        let success = json!({
            "jsonrpc": "2.0",
            "id": execution_id.to_string(),
            "result": { "content": [{ "type": "text", "text": "ok" }] }
        });
        assert!(validate_mcp_tool_call_response(&success, execution_id).is_ok());

        let wrong_id = json!({ "jsonrpc": "2.0", "id": "other", "result": {} });
        assert!(validate_mcp_tool_call_response(&wrong_id, execution_id).is_err());

        let protocol_error = json!({
            "jsonrpc": "2.0",
            "id": execution_id.to_string(),
            "error": { "code": -32000, "message": "provider denied" }
        });
        assert_eq!(
            validate_mcp_tool_call_response(&protocol_error, execution_id)
                .expect_err("provider error must fail validation"),
            "provider denied"
        );
    }

    #[test]
    fn executor_endpoint_validation_rejects_credentials_and_non_http_schemes() {
        assert!(validate_executor_endpoint("http://127.0.0.1:4788/mcp").is_ok());
        assert!(validate_executor_endpoint("https://executor.example/mcp").is_ok());
        assert!(validate_executor_endpoint("file:///tmp/executor").is_err());
        assert!(validate_executor_endpoint("http://user:pass@executor.example/mcp").is_err());
    }

    #[test]
    fn identity_headers_carry_correlation_without_model_or_secret_values() {
        let request = request();
        let headers = executor_identity_headers(&request).expect("identity is valid");
        let execution_id = request.execution_id.to_string();
        assert_eq!(
            headers
                .get("x-hsm-execution-id")
                .and_then(|value| value.to_str().ok()),
            Some(execution_id.as_str())
        );
        assert_eq!(
            headers
                .get("idempotency-key")
                .and_then(|value| value.to_str().ok()),
            Some("refund-1")
        );
        assert!(headers.get("model").is_none());
    }

    #[test]
    fn namespace_extraction_is_stable_for_executor_tool_names() {
        assert_eq!(extract_namespace("gmail_api__send_message"), "gmail_api");
        assert_eq!(
            extract_namespace("google_drive__files_list"),
            "google_drive"
        );
        assert_eq!(extract_namespace("single_tool"), "single_tool");
        assert_eq!(namespace_to_provider("gmail_api"), "gmail");
        assert_eq!(namespace_to_provider("google_gmail"), "gmail");
        assert_eq!(namespace_to_label("google_calendar"), "Google Calendar");
        assert_eq!(namespace_to_provider("microsoft_mail"), "microsoft_graph");
        assert_eq!(namespace_to_label("microsoft_mail"), "Outlook Mail");
    }

    #[test]
    fn executor_connect_route_uses_current_provider_slugs() {
        assert_eq!(executor_integration_slug("gmail_api"), Some("google_gmail"));
        assert_eq!(
            executor_integration_slug("google_youtube_data"),
            Some("google_youtube_data")
        );
        assert_eq!(
            executor_integration_slug("microsoft_graph"),
            Some("microsoft_mail")
        );
        assert_eq!(executor_integration_slug("custom_namespace"), None);
    }

    #[test]
    fn executor_execute_result_reads_structured_handoff_and_connection_count() {
        let tool_result = McpToolCallResult {
            content: vec![],
            structured_content: Some(json!({
                "status": "completed",
                "result": {
                    "ok": true,
                    "url": "http://127.0.0.1:4788/acme/integrations/google_gmail?addAccount=1",
                    "connectionCount": 2
                },
                "logs": []
            })),
            is_error: false,
            text: "{\"ok\":true}".to_string(),
        };

        let result = executor_execute_result(&tool_result).expect("valid execute result");
        assert_eq!(
            result["url"],
            "http://127.0.0.1:4788/acme/integrations/google_gmail?addAccount=1"
        );
        assert_eq!(executor_connection_count(&result).unwrap(), 2);
    }

    #[test]
    fn executor_execute_result_rejects_failed_native_connection_calls() {
        let tool_result = McpToolCallResult {
            content: vec![],
            structured_content: Some(json!({
                "status": "completed",
                "result": { "ok": false, "error": "integration not found" },
                "logs": []
            })),
            is_error: false,
            text: String::new(),
        };

        assert_eq!(
            executor_execute_result(&tool_result).unwrap_err(),
            "integration not found"
        );
    }
}
