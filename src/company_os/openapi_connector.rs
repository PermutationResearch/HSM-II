//! OpenAPI Connector — universal HTTP integration layer.
//!
//! Any API with an OpenAPI 3.x or Swagger 2.0 spec can be connected by
//! pointing this module at the spec URL.  Operations are ingested into
//! `company_tool_catalog` as first-class tools.  Execution is sandboxed:
//! credentials are fetched just-in-time, used for one outbound HTTP call,
//! and not retained.
//!
//! # Sandbox model
//!
//! - No local code execution — only outbound HTTP
//! - Credentials fetched just-in-time from env vars or `connector_accounts`
//! - One credential lookup per call; nothing cached in process memory
//! - Full audit record written to `company_tool_executions` after every call
//! - SSRF protection: spec URLs and base URLs must be public internet (no RFC-1918, no link-local)
//! - Response body capped at 4 MiB to prevent OOM
//!
//! # Routes
//!
//! | Method | Path | Purpose |
//! |--------|------|---------|
//! | POST | `…/openapi/ingest` | Parse spec URL, ingest operations as tools |
//! | GET  | `…/openapi/sources` | List ingested OpenAPI sources for a company |
//! | POST | `…/openapi/execute` | Execute any ingested operation (sandboxed HTTP) |

use axum::{
    extract::{Path, State},
    http::StatusCode,
    routing::{get, post},
    Json, Router,
};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sqlx::types::Json as SqlxJson;
use uuid::Uuid;

use crate::console::ConsoleState;

use super::no_db;

/// Max response body size from external APIs (4 MiB).
const MAX_RESPONSE_BYTES: usize = 4 * 1024 * 1024;

/// Max spec file size (16 MiB — GitHub's OpenAPI spec is ~12 MiB).
const MAX_SPEC_BYTES: usize = 16 * 1024 * 1024;

/// Default HTTP timeout for external calls.
const HTTP_TIMEOUT_SECS: u64 = 30;

#[derive(Debug, Serialize, sqlx::FromRow)]
struct ExecRow {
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

// ── Router ────────────────────────────────────────────────────────────────────

pub fn router() -> Router<ConsoleState> {
    Router::new()
        .route(
            "/api/company/companies/:company_id/openapi/ingest",
            post(ingest_openapi_spec),
        )
        .route(
            "/api/company/companies/:company_id/openapi/sources",
            get(list_openapi_sources),
        )
        .route(
            "/api/company/companies/:company_id/openapi/execute",
            post(execute_openapi_tool),
        )
}

// ── SSRF protection ──────────────────────────────────────────────────────────

fn is_safe_url(url_str: &str) -> Result<(), String> {
    let parsed = url::Url::parse(url_str).map_err(|e| format!("invalid URL: {e}"))?;

    match parsed.scheme() {
        "http" | "https" => {}
        other => return Err(format!("disallowed scheme: {other}")),
    }

    let host = parsed.host_str().ok_or("URL has no host")?;

    // Block obvious internal targets
    if host == "localhost"
        || host == "127.0.0.1"
        || host == "::1"
        || host == "[::1]"
        || host == "0.0.0.0"
        || host.ends_with(".local")
        || host.ends_with(".internal")
    {
        return Err(format!("blocked host: {host}"));
    }

    // Block RFC-1918 / link-local by parsing the IP
    if let Ok(ip) = host.parse::<std::net::IpAddr>() {
        if !ip_is_global(&ip) {
            return Err(format!("non-public IP: {ip}"));
        }
    }

    // Block common cloud metadata endpoints
    if host == "169.254.169.254" || host == "metadata.google.internal" {
        return Err(format!("blocked metadata endpoint: {host}"));
    }

    Ok(())
}

fn ip_is_global(ip: &std::net::IpAddr) -> bool {
    match ip {
        std::net::IpAddr::V4(v4) => {
            !v4.is_private()
                && !v4.is_loopback()
                && !v4.is_link_local()
                && !v4.is_broadcast()
                && !v4.is_unspecified()
                && !v4.is_documentation()
                // 100.64.0.0/10 (CGNAT)
                && !(v4.octets()[0] == 100 && (v4.octets()[1] & 0xC0) == 64)
        }
        std::net::IpAddr::V6(v6) => {
            !v6.is_loopback() && !v6.is_unspecified()
            // Simplified: block all non-global unicast
            && (v6.segments()[0] & 0xE000) == 0x2000
        }
    }
}

// ── Spec ingestion ────────────────────────────────────────────────────────────

#[derive(Debug, Deserialize)]
struct IngestBody {
    /// URL of the OpenAPI spec (JSON or YAML).
    spec_url: String,
    /// Human-readable name for this connector (e.g. "GitHub", "Stripe")
    connector_name: String,
    /// Vault provider key used to look up credentials at execution time
    credential_key: String,
    /// How the credential is injected: bearer | api_key_header | api_key_query | basic | none
    #[serde(default = "default_auth_scheme")]
    auth_scheme: String,
    /// Header name for api_key_header scheme (default: "X-API-Key")
    #[serde(default)]
    api_key_header: Option<String>,
    /// Query param name for api_key_query scheme (default: "api_key")
    #[serde(default)]
    api_key_param: Option<String>,
    /// Base URL override (uses spec's servers[0].url by default)
    #[serde(default)]
    base_url_override: Option<String>,
    /// Only ingest operations with these tags (empty = ingest all)
    #[serde(default)]
    filter_tags: Vec<String>,
    /// Max operations to ingest (0 = unlimited)
    #[serde(default)]
    limit: Option<usize>,
}

fn default_auth_scheme() -> String {
    "bearer".to_string()
}

#[derive(Debug, Serialize, sqlx::FromRow)]
struct ToolSourceRow {
    id: Uuid,
    kind: String,
    name: String,
    source_url: Option<String>,
    status: String,
    last_ingested_at: Option<chrono::DateTime<chrono::Utc>>,
    created_at: String,
    updated_at: String,
}

async fn ingest_openapi_spec(
    State(st): State<ConsoleState>,
    Path(company_id): Path<Uuid>,
    Json(body): Json<IngestBody>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let Some(ref pool) = st.company_db else {
        return Err(no_db());
    };

    let spec_url = body.spec_url.trim().to_string();
    let connector_name = body.connector_name.trim().to_string();
    let credential_key = body.credential_key.trim().to_ascii_lowercase();
    if spec_url.is_empty() || connector_name.is_empty() || credential_key.is_empty() {
        return Err((
            StatusCode::BAD_REQUEST,
            Json(json!({ "error": "spec_url, connector_name, and credential_key are required" })),
        ));
    }

    // SSRF check on spec_url
    is_safe_url(&spec_url).map_err(|e| {
        (
            StatusCode::BAD_REQUEST,
            Json(json!({ "error": format!("spec_url blocked: {e}") })),
        )
    })?;

    // SSRF check on base_url_override if provided
    if let Some(ref burl) = body.base_url_override {
        if !burl.trim().is_empty() {
            is_safe_url(burl.trim()).map_err(|e| {
                (
                    StatusCode::BAD_REQUEST,
                    Json(json!({ "error": format!("base_url_override blocked: {e}") })),
                )
            })?;
        }
    }

    // Validate auth_scheme
    validate_auth_scheme(&body.auth_scheme)?;

    // Fetch the spec
    let spec_text = fetch_spec(&spec_url).await.map_err(|e| {
        (
            StatusCode::BAD_GATEWAY,
            Json(json!({ "error": format!("spec fetch failed: {e}") })),
        )
    })?;

    // Parse JSON or YAML
    let spec: Value = if spec_url.ends_with(".yaml")
        || spec_url.ends_with(".yml")
        || spec_text.trim_start().starts_with("openapi:")
        || spec_text.trim_start().starts_with("swagger:")
    {
        serde_yaml::from_str(&spec_text).map_err(|e| {
            (
                StatusCode::UNPROCESSABLE_ENTITY,
                Json(json!({ "error": format!("YAML parse: {e}") })),
            )
        })?
    } else {
        serde_json::from_str(&spec_text).map_err(|e| {
            (
                StatusCode::UNPROCESSABLE_ENTITY,
                Json(json!({ "error": format!("JSON parse: {e}") })),
            )
        })?
    };

    // Resolve base URL
    let base_url = body
        .base_url_override
        .as_deref()
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .or_else(|| resolve_base_url(&spec))
        .unwrap_or_default();

    // SSRF check on resolved base_url (from spec itself)
    if !base_url.is_empty() {
        is_safe_url(&base_url).map_err(|e| {
            (
                StatusCode::BAD_REQUEST,
                Json(json!({ "error": format!("spec base_url blocked: {e}") })),
            )
        })?;
    }

    // Extract operations
    let filter_tags: std::collections::HashSet<String> = body
        .filter_tags
        .iter()
        .map(|t| t.to_ascii_lowercase())
        .collect();
    let hard_limit = body.limit.unwrap_or(0);

    let operations = extract_operations(&spec, &filter_tags);
    let operations: Vec<_> = if hard_limit > 0 {
        operations.into_iter().take(hard_limit).collect()
    } else {
        operations
    };

    // Upsert the tool source row
    let source_id: Uuid = sqlx::query_scalar(
        r#"INSERT INTO company_tool_sources
               (company_id, kind, name, source_url, auth, config, status)
               VALUES ($1, 'openapi_http', $2, $3, '{}'::jsonb, $4::jsonb, 'active')
               ON CONFLICT (company_id, name) DO UPDATE SET
                 kind       = 'openapi_http',
                 source_url = EXCLUDED.source_url,
                 config     = EXCLUDED.config,
                 status     = 'active',
                 updated_at = NOW()
               RETURNING id"#,
    )
    .bind(company_id)
    .bind(&connector_name)
    .bind(&spec_url)
    .bind(SqlxJson(json!({
        "credential_key": credential_key,
        "auth_scheme": body.auth_scheme,
        "api_key_header": body.api_key_header,
        "api_key_param": body.api_key_param,
        "base_url": base_url,
        "connector_name": connector_name,
    })))
    .fetch_one(pool)
    .await
    .map_err(|e| {
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "error": e.to_string() })),
        )
    })?;

    // Ingest each operation as a tool
    let mut ingested = 0usize;
    for op in &operations {
        let tool_key = sanitize_tool_key(&format!(
            "{}_{}_{}",
            credential_key,
            op.method.to_ascii_lowercase(),
            op.operation_id
                .as_deref()
                .unwrap_or(&sanitize_tool_key(&op.path))
        ));

        let meta = json!({
            "source_kind": "openapi_http",
            "connector_name": connector_name,
            "credential_key": credential_key,
            "auth_scheme": body.auth_scheme,
            "api_key_header": body.api_key_header,
            "api_key_param": body.api_key_param,
            "base_url": base_url,
            "path": op.path,
            "method": op.method,
            "operation_id": op.operation_id,
            "content_type": op.content_type,
            "path_params": op.path_params,
            "query_params": op.query_params,
        });

        sqlx::query(
            r#"INSERT INTO company_tool_catalog
               (company_id, source_id, tool_key, display_name, description, schema, meta, active)
               VALUES ($1, $2, $3, $4, $5, $6, $7, TRUE)
               ON CONFLICT (company_id, tool_key) DO UPDATE SET
                 source_id    = EXCLUDED.source_id,
                 display_name = EXCLUDED.display_name,
                 description  = EXCLUDED.description,
                 schema       = EXCLUDED.schema,
                 meta         = EXCLUDED.meta,
                 active       = TRUE,
                 updated_at   = NOW()"#,
        )
        .bind(company_id)
        .bind(source_id)
        .bind(&tool_key)
        .bind(op.display_name.as_deref().unwrap_or(&tool_key))
        .bind(op.description.as_deref())
        .bind(SqlxJson(op.schema.clone()))
        .bind(SqlxJson(meta))
        .execute(pool)
        .await
        .map_err(|e| {
            (
                StatusCode::INTERNAL_SERVER_ERROR,
                Json(json!({ "error": e.to_string() })),
            )
        })?;

        ingested += 1;
    }

    let _ = sqlx::query(
        "UPDATE company_tool_sources SET last_ingested_at = NOW(), updated_at = NOW() WHERE id = $1",
    )
    .bind(source_id)
    .execute(pool)
    .await;

    Ok(Json(json!({
        "ok": true,
        "source_id": source_id,
        "connector_name": connector_name,
        "base_url": base_url,
        "operations_found": operations.len(),
        "ingested": ingested,
    })))
}

async fn list_openapi_sources(
    State(st): State<ConsoleState>,
    Path(company_id): Path<Uuid>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let Some(ref pool) = st.company_db else {
        return Err(no_db());
    };
    let rows = sqlx::query_as::<_, ToolSourceRow>(
        r#"SELECT id, kind, name, source_url, status, last_ingested_at,
                  created_at::text, updated_at::text
           FROM company_tool_sources
           WHERE company_id = $1 AND kind = 'openapi_http'
           ORDER BY updated_at DESC"#,
    )
    .bind(company_id)
    .fetch_all(pool)
    .await
    .map_err(|e| {
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "error": e.to_string() })),
        )
    })?;
    Ok(Json(json!({ "sources": rows })))
}

// ── HTTP sandbox execution ────────────────────────────────────────────────────

#[derive(Debug, Deserialize)]
struct ExecuteBody {
    tool_key: String,
    #[serde(default)]
    args: Option<Value>,
}

async fn execute_openapi_tool(
    State(st): State<ConsoleState>,
    Path(company_id): Path<Uuid>,
    Json(body): Json<ExecuteBody>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let Some(ref pool) = st.company_db else {
        return Err(no_db());
    };

    let tk = sanitize_tool_key(&body.tool_key);
    let row: Option<(String, SqlxJson<Value>)> = sqlx::query_as(
        "SELECT tool_key, meta FROM company_tool_catalog WHERE company_id = $1 AND tool_key = $2 AND active = TRUE",
    )
    .bind(company_id)
    .bind(&tk)
    .fetch_optional(pool)
    .await
    .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, Json(json!({ "error": e.to_string() }))))?;

    let Some((_tool_key, meta)) = row else {
        return Err((
            StatusCode::NOT_FOUND,
            Json(json!({ "error": "tool not found" })),
        ));
    };

    let args = body.args.unwrap_or_else(|| json!({}));
    execute_http_tool(pool, company_id, &tk, &meta.0, args, json!({}))
        .await
        .map(|(_, j)| j)
}

/// Called from `tool_catalog::call_tool` when `meta.source_kind == "openapi_http"`.
/// Performs a sandboxed outbound HTTP call with just-in-time credential lookup.
pub async fn execute_http_tool(
    pool: &sqlx::PgPool,
    company_id: Uuid,
    tool_key: &str,
    meta: &Value,
    args: Value,
    _flow: Value,
) -> Result<(StatusCode, Json<Value>), (StatusCode, Json<Value>)> {
    let base_url = meta
        .get("base_url")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string();
    let path_template = meta
        .get("path")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string();
    let method = meta
        .get("method")
        .and_then(|v| v.as_str())
        .unwrap_or("GET")
        .to_uppercase();
    let credential_key = meta
        .get("credential_key")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string();
    let auth_scheme = meta
        .get("auth_scheme")
        .and_then(|v| v.as_str())
        .unwrap_or("bearer")
        .to_string();
    let api_key_header = meta
        .get("api_key_header")
        .and_then(|v| v.as_str())
        .unwrap_or("X-API-Key")
        .to_string();
    let api_key_param = meta
        .get("api_key_param")
        .and_then(|v| v.as_str())
        .unwrap_or("api_key")
        .to_string();
    let content_type = meta
        .get("content_type")
        .and_then(|v| v.as_str())
        .unwrap_or("application/json")
        .to_string();

    // Separate path params, query params, and body args
    let path_params: Vec<String> = meta
        .get("path_params")
        .and_then(|v| v.as_array())
        .map(|a| {
            a.iter()
                .filter_map(|x| x.as_str().map(str::to_string))
                .collect()
        })
        .unwrap_or_default();
    let query_params: Vec<String> = meta
        .get("query_params")
        .and_then(|v| v.as_array())
        .map(|a| {
            a.iter()
                .filter_map(|x| x.as_str().map(str::to_string))
                .collect()
        })
        .unwrap_or_default();

    // Build URL: substitute path params (percent-encode values for safety)
    let mut path = path_template.clone();
    let mut query_parts: Vec<String> = Vec::new();
    let mut body_obj = serde_json::Map::new();

    if let Some(obj) = args.as_object() {
        for (k, v) in obj {
            let placeholder = format!("{{{k}}}");
            if path.contains(&placeholder) {
                let val = v
                    .as_str()
                    .map(str::to_string)
                    .unwrap_or_else(|| v.to_string());
                path = path.replace(&placeholder, &percent_encode(&val));
            } else if query_params.contains(k) {
                let val = v
                    .as_str()
                    .map(str::to_string)
                    .unwrap_or_else(|| v.to_string());
                query_parts.push(format!("{}={}", percent_encode(k), percent_encode(&val)));
            } else if !path_params.contains(k) {
                body_obj.insert(k.clone(), v.clone());
            }
        }
    }

    let mut url = format!("{}{}", base_url.trim_end_matches('/'), path);
    if !query_parts.is_empty() {
        url = format!("{}?{}", url, query_parts.join("&"));
    }

    // SSRF check on the final outbound URL
    is_safe_url(&url).map_err(|e| {
        (
            StatusCode::FORBIDDEN,
            Json(json!({ "error": format!("outbound URL blocked: {e}") })),
        )
    })?;

    // Resolve credential just-in-time
    let secret = resolve_credential(pool, company_id, &credential_key).await;

    let client = reqwest::Client::builder()
        .timeout(std::time::Duration::from_secs(HTTP_TIMEOUT_SECS))
        .redirect(reqwest::redirect::Policy::none())
        .build()
        .map_err(|e| {
            (
                StatusCode::INTERNAL_SERVER_ERROR,
                Json(json!({ "error": e.to_string() })),
            )
        })?;

    let mut req = match method.as_str() {
        "GET" => client.get(&url),
        "POST" => client.post(&url),
        "PUT" => client.put(&url),
        "PATCH" => client.patch(&url),
        "DELETE" => client.delete(&url),
        other => {
            return Err((
                StatusCode::BAD_REQUEST,
                Json(json!({ "error": format!("unsupported method: {other}") })),
            ))
        }
    };

    // Inject credential — never log the secret itself
    if let Some(ref secret_val) = secret {
        match auth_scheme.as_str() {
            "bearer" => {
                req = req.header("Authorization", format!("Bearer {secret_val}"));
            }
            "api_key_header" => {
                req = req.header(&api_key_header, secret_val.as_str());
            }
            "api_key_query" => {
                let sep = if url.contains('?') { '&' } else { '?' };
                url = format!(
                    "{url}{sep}{}={}",
                    percent_encode(&api_key_param),
                    percent_encode(secret_val)
                );
                req = client.request(method.parse().unwrap_or(reqwest::Method::GET), &url);
            }
            "basic" => {
                let parts: Vec<&str> = secret_val.splitn(2, ':').collect();
                let (user, pass) = (
                    parts.first().copied().unwrap_or(""),
                    parts.get(1).copied().unwrap_or(""),
                );
                req = req.basic_auth(user, Some(pass));
            }
            _ => {} // "none" or unknown — no credential injection
        }
    }

    // Attach body for non-GET methods
    if !matches!(method.as_str(), "GET" | "DELETE") && !body_obj.is_empty() {
        if content_type.contains("json") {
            req = req.json(&body_obj);
        } else {
            req = req.form(&body_obj);
        }
    }

    let http_resp = req.send().await.map_err(|e| {
        (
            StatusCode::BAD_GATEWAY,
            Json(json!({ "error": format!("HTTP call failed: {e}") })),
        )
    })?;

    let http_status = http_resp.status();
    let succeeded = http_status.is_success();

    // Read response body with size cap
    let resp_text = read_response_capped(http_resp, MAX_RESPONSE_BYTES)
        .await
        .map_err(|e| {
            (
                StatusCode::BAD_GATEWAY,
                Json(json!({ "error": format!("response read failed: {e}") })),
            )
        })?;

    let result: Value =
        serde_json::from_str(&resp_text).unwrap_or_else(|_| json!({ "raw": resp_text }));

    let exec_status = if succeeded { "success" } else { "failed" };

    // Audit log: record URL without credentials
    let audit_url = redact_url_secret(&url, &api_key_param);

    let exec = sqlx::query_as::<_, ExecRow>(
        r#"INSERT INTO company_tool_executions
           (company_id, tool_key, status, args, flow, result, error, resume_token, resumed_from)
           VALUES ($1, $2, $3, $4, $5, $6, $7, NULL, NULL)
           RETURNING id, company_id, tool_key, status, args, flow, result, error, resume_token, resumed_from,
                     created_at::text, updated_at::text"#,
    )
    .bind(company_id)
    .bind(tool_key)
    .bind(exec_status)
    .bind(SqlxJson(args))
    .bind(SqlxJson(json!({
        "source_kind": "openapi_http",
        "url": audit_url,
        "method": method,
        "http_status": http_status.as_u16(),
        "sandbox": "outbound_http",
    })))
    .bind(Some(SqlxJson(result.clone())))
    .bind(if succeeded { None } else { Some(format!("HTTP {}", http_status.as_u16())) })
    .fetch_one(pool)
    .await
    .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, Json(json!({ "error": e.to_string() }))))?;

    Ok((
        if succeeded {
            StatusCode::CREATED
        } else {
            StatusCode::BAD_GATEWAY
        },
        Json(json!({
            "execution": exec,
            "sandbox": "outbound_http",
            "http_status": http_status.as_u16(),
        })),
    ))
}

// ── OpenAPI spec parsing ──────────────────────────────────────────────────────

#[derive(Debug)]
struct Operation {
    path: String,
    method: String,
    operation_id: Option<String>,
    display_name: Option<String>,
    description: Option<String>,
    content_type: String,
    path_params: Vec<String>,
    query_params: Vec<String>,
    schema: Value,
}

fn resolve_base_url(spec: &Value) -> Option<String> {
    // OpenAPI 3.x
    if let Some(url) = spec
        .get("servers")
        .and_then(|s| s.as_array())
        .and_then(|a| a.first())
        .and_then(|s| s.get("url"))
        .and_then(|u| u.as_str())
    {
        return Some(url.to_string());
    }
    // Swagger 2.0
    let scheme = spec
        .get("schemes")
        .and_then(|s| s.as_array())
        .and_then(|a| a.first())
        .and_then(|s| s.as_str())
        .unwrap_or("https");
    let host = spec.get("host").and_then(|h| h.as_str())?;
    let base_path = spec.get("basePath").and_then(|b| b.as_str()).unwrap_or("");
    Some(format!("{scheme}://{host}{base_path}"))
}

fn extract_operations(
    spec: &Value,
    filter_tags: &std::collections::HashSet<String>,
) -> Vec<Operation> {
    let paths = match spec.get("paths").and_then(|p| p.as_object()) {
        Some(p) => p,
        None => return vec![],
    };

    let mut ops = Vec::new();

    for (path, path_item) in paths {
        let methods = ["get", "post", "put", "patch", "delete", "head", "options"];
        for method in methods {
            let Some(op_obj) = path_item.get(method) else {
                continue;
            };

            // Tag filter
            if !filter_tags.is_empty() {
                let op_tags: std::collections::HashSet<String> = op_obj
                    .get("tags")
                    .and_then(|t| t.as_array())
                    .map(|a| {
                        a.iter()
                            .filter_map(|t| t.as_str().map(|s| s.to_ascii_lowercase()))
                            .collect()
                    })
                    .unwrap_or_default();
                if op_tags.is_disjoint(filter_tags) {
                    continue;
                }
            }

            let operation_id = op_obj
                .get("operationId")
                .and_then(|v| v.as_str())
                .map(str::to_string);
            let summary = op_obj
                .get("summary")
                .and_then(|v| v.as_str())
                .map(str::to_string);
            let description = op_obj
                .get("description")
                .and_then(|v| v.as_str())
                .or_else(|| op_obj.get("summary").and_then(|v| v.as_str()))
                .map(str::to_string);

            // Build JSON schema from parameters
            let mut properties = serde_json::Map::new();
            let mut required_fields: Vec<Value> = Vec::new();
            let mut path_params = Vec::new();
            let mut query_params = Vec::new();

            let empty_arr = vec![];
            let params = op_obj
                .get("parameters")
                .and_then(|p| p.as_array())
                .unwrap_or(&empty_arr);

            for param in params {
                let name = match param.get("name").and_then(|n| n.as_str()) {
                    Some(n) => n.to_string(),
                    None => continue,
                };
                let location = param.get("in").and_then(|i| i.as_str()).unwrap_or("query");
                let required = param
                    .get("required")
                    .and_then(|r| r.as_bool())
                    .unwrap_or(false);
                let param_desc = param.get("description").and_then(|d| d.as_str());

                let param_schema = param.get("schema").cloned().unwrap_or_else(|| {
                    json!({ "type": param.get("type").and_then(|t| t.as_str()).unwrap_or("string") })
                });

                let mut prop = param_schema.as_object().cloned().unwrap_or_default();
                if let Some(desc) = param_desc {
                    prop.insert("description".to_string(), json!(desc));
                }
                properties.insert(name.clone(), Value::Object(prop));

                match location {
                    "path" => path_params.push(name.clone()),
                    "query" => query_params.push(name.clone()),
                    _ => {}
                }
                if required {
                    required_fields.push(json!(name));
                }
            }

            // Request body (OAS3)
            let content_type = if let Some(body_schema) = op_obj
                .get("requestBody")
                .and_then(|rb| rb.get("content"))
                .and_then(|c| c.as_object())
            {
                let ct = body_schema
                    .keys()
                    .find(|k| k.contains("json"))
                    .or_else(|| body_schema.keys().next())
                    .map(|s| s.as_str())
                    .unwrap_or("application/json")
                    .to_string();

                if let Some(schema) = body_schema
                    .get(&ct)
                    .and_then(|m| m.get("schema"))
                    .and_then(|s| s.get("properties"))
                    .and_then(|p| p.as_object())
                {
                    for (k, v) in schema {
                        properties.insert(k.clone(), v.clone());
                    }
                }
                ct
            } else {
                "application/json".to_string()
            };

            let schema = json!({
                "type": "object",
                "properties": properties,
                "required": required_fields,
            });

            ops.push(Operation {
                path: path.clone(),
                method: method.to_uppercase(),
                operation_id,
                display_name: summary,
                description,
                content_type,
                path_params,
                query_params,
                schema,
            });
        }
    }

    ops
}

// ── Credential resolution ─────────────────────────────────────────────────────

async fn resolve_credential(
    pool: &sqlx::PgPool,
    company_id: Uuid,
    credential_key: &str,
) -> Option<String> {
    // Priority 1: env var (e.g. GITHUB_API_KEY, STRIPE_SECRET_KEY)
    let normalized = credential_key.to_uppercase().replace('-', "_");
    let env_candidates = [
        format!("{normalized}_API_KEY"),
        format!("{normalized}_SECRET_KEY"),
        format!("{normalized}_TOKEN"),
        normalized,
    ];
    for candidate in &env_candidates {
        if let Ok(val) = std::env::var(candidate) {
            if !val.trim().is_empty() {
                return Some(val.trim().to_string());
            }
        }
    }

    // Priority 2: connector_accounts.auth_state["access_token"] for this company + provider
    let token: Option<Value> = sqlx::query_scalar(
        r#"SELECT auth_state FROM connector_accounts
           WHERE company_id = $1
             AND (lower(provider) = $2 OR lower(credential_provider_key) = $2)
             AND status = 'active'
           ORDER BY updated_at DESC
           LIMIT 1"#,
    )
    .bind(company_id)
    .bind(credential_key)
    .fetch_optional(pool)
    .await
    .ok()
    .flatten();

    token
        .as_ref()
        .and_then(|v| v.get("access_token"))
        .and_then(|t| t.as_str())
        .filter(|s| !s.is_empty())
        .map(str::to_string)
}

// ── Helpers ───────────────────────────────────────────────────────────────────

async fn fetch_spec(url: &str) -> Result<String, String> {
    let client = reqwest::Client::builder()
        .timeout(std::time::Duration::from_secs(HTTP_TIMEOUT_SECS))
        .redirect(reqwest::redirect::Policy::none())
        .build()
        .map_err(|e| e.to_string())?;
    let resp = client.get(url).send().await.map_err(|e| e.to_string())?;
    if resp.status().is_redirection() {
        return Err(format!(
            "redirects are blocked by SSRF policy (HTTP {})",
            resp.status().as_u16()
        ));
    }
    if !resp.status().is_success() {
        return Err(format!("HTTP {}", resp.status().as_u16()));
    }
    read_response_capped(resp, MAX_SPEC_BYTES).await
}

/// Read response body up to a max size, returning an error if exceeded.
async fn read_response_capped(resp: reqwest::Response, max_bytes: usize) -> Result<String, String> {
    let content_length = resp.content_length().unwrap_or(0) as usize;
    if content_length > max_bytes {
        return Err(format!(
            "response too large: {content_length} bytes (max {max_bytes})"
        ));
    }

    let bytes = resp.bytes().await.map_err(|e| e.to_string())?;
    if bytes.len() > max_bytes {
        return Err(format!(
            "response too large: {} bytes (max {max_bytes})",
            bytes.len()
        ));
    }

    String::from_utf8(bytes.to_vec()).map_err(|_| "response is not valid UTF-8".to_string())
}

/// RFC 3986 percent-encoding for path/query values.
fn percent_encode(input: &str) -> String {
    let mut encoded = String::with_capacity(input.len());
    for byte in input.as_bytes() {
        match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                encoded.push(*byte as char);
            }
            _ => {
                encoded.push_str(&format!("%{:02X}", byte));
            }
        }
    }
    encoded
}

/// Strip credential values from URL for audit logging.
fn redact_url_secret(url: &str, api_key_param: &str) -> String {
    // Redact api_key_query credentials from the URL
    if let Some(qmark) = url.find('?') {
        let (base, query) = url.split_at(qmark + 1);
        let redacted_params: Vec<String> = query
            .split('&')
            .map(|pair| {
                if let Some(eq) = pair.find('=') {
                    let key = &pair[..eq];
                    if key == api_key_param
                        || key.to_ascii_lowercase().contains("key")
                        || key.to_ascii_lowercase().contains("token")
                        || key.to_ascii_lowercase().contains("secret")
                    {
                        return format!("{key}=REDACTED");
                    }
                }
                pair.to_string()
            })
            .collect();
        format!("{base}{}", redacted_params.join("&"))
    } else {
        url.to_string()
    }
}

fn sanitize_tool_key(raw: &str) -> String {
    raw.trim()
        .to_ascii_lowercase()
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '_' || c == '-' {
                c
            } else {
                '_'
            }
        })
        .collect::<String>()
        .trim_matches('_')
        .to_string()
}

fn validate_auth_scheme(scheme: &str) -> Result<(), (StatusCode, Json<Value>)> {
    match scheme {
        "bearer" | "api_key_header" | "api_key_query" | "basic" | "none" => Ok(()),
        _ => Err((
            StatusCode::BAD_REQUEST,
            Json(
                json!({ "error": format!("invalid auth_scheme '{}'; must be bearer, api_key_header, api_key_query, basic, or none", scheme) }),
            ),
        )),
    }
}
