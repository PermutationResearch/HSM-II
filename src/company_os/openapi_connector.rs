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
//! - Credentials fetched just-in-time only from company-scoped `connector_accounts`
//!   vault entries whose `config_meta.allowed_origins` includes the exact destination origin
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
    extract::{Extension, Path, State},
    http::{HeaderMap, StatusCode},
    routing::{get, post},
    Json, Router,
};
use futures_util::StreamExt;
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

pub(super) fn is_safe_url(url_str: &str) -> Result<(), String> {
    let parsed = url::Url::parse(url_str).map_err(|e| format!("invalid URL: {e}"))?;

    if !parsed.username().is_empty() || parsed.password().is_some() {
        return Err("URL userinfo is forbidden".to_string());
    }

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
                && !v4.is_multicast()
                && !v4.is_broadcast()
                && !v4.is_unspecified()
                && !v4.is_documentation()
                && v4.octets()[0] < 240
                && !(v4.octets()[0] == 198 && (v4.octets()[1] == 18 || v4.octets()[1] == 19))
                // 100.64.0.0/10 (CGNAT)
                && !(v4.octets()[0] == 100 && (v4.octets()[1] & 0xC0) == 64)
        }
        // Left in the "reject these, then require global unicast" shape clippy
        // wants to De Morgan into one negated disjunction. This is the SSRF
        // allowlist; each clause is annotated with the RFC it implements, and
        // the collapsed form loses that line-by-line correspondence for a
        // reviewer checking the ranges against the RFCs.
        #[allow(clippy::nonminimal_bool)]
        std::net::IpAddr::V6(v6) => {
            !v6.is_loopback() && !v6.is_unspecified()
            // Simplified: block all non-global unicast
            && (v6.segments()[0] & 0xE000) == 0x2000
            // RFC 3849 documentation prefix 2001:db8::/32
            && !(v6.segments()[0] == 0x2001 && v6.segments()[1] == 0x0db8)
        }
    }
}

pub(super) fn canonical_origin(url_str: &str) -> Option<String> {
    let url = url::Url::parse(url_str).ok()?;
    Some(format!(
        "{}://{}:{}",
        url.scheme(),
        url.host_str()?.to_ascii_lowercase(),
        url.port_or_known_default()?
    ))
}

/// Resolve once, reject any non-public answer, and pin the request client to a
/// vetted address. This closes DNS-rebinding between validation and dispatch.
pub(super) async fn pinned_public_client(url_str: &str) -> Result<reqwest::Client, String> {
    is_safe_url(url_str)?;
    let parsed = url::Url::parse(url_str).map_err(|e| format!("invalid URL: {e}"))?;
    let host = parsed.host_str().ok_or("URL has no host")?.to_string();
    let port = parsed
        .port_or_known_default()
        .ok_or("URL has no usable port")?;
    let addresses = tokio::net::lookup_host((host.as_str(), port))
        .await
        .map_err(|e| format!("DNS resolution failed: {e}"))?
        .collect::<Vec<_>>();
    if addresses.is_empty() {
        return Err("DNS resolution returned no addresses".to_string());
    }
    if let Some(blocked) = addresses.iter().find(|addr| !ip_is_global(&addr.ip())) {
        return Err(format!("DNS resolved to non-public IP: {}", blocked.ip()));
    }
    reqwest::Client::builder()
        .timeout(std::time::Duration::from_secs(HTTP_TIMEOUT_SECS))
        .redirect(reqwest::redirect::Policy::none())
        .resolve(&host, addresses[0])
        .build()
        .map_err(|e| e.to_string())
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
    headers: HeaderMap,
    Json(body): Json<IngestBody>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let Some(ref pool) = st.company_db else {
        return Err(no_db());
    };
    super::tool_catalog::require_governed_principal(
        pool,
        company_id,
        &headers,
        "company_os:openapi",
    )
    .await?;

    let spec_url = body.spec_url.trim().to_string();
    let connector_name = body.connector_name.trim().to_string();
    let credential_key = body.credential_key.trim().to_ascii_lowercase();
    if spec_url.is_empty()
        || connector_name.is_empty()
        || (body.auth_scheme != "none" && credential_key.is_empty())
    {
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
    if body.auth_scheme == "api_key_header" {
        let header = body.api_key_header.as_deref().unwrap_or("X-API-Key");
        let normalized = header.trim().to_ascii_lowercase();
        if normalized.parse::<reqwest::header::HeaderName>().is_err()
            || matches!(
                normalized.as_str(),
                "host"
                    | "content-length"
                    | "connection"
                    | "transfer-encoding"
                    | "proxy-authorization"
                    | "cookie"
                    | "set-cookie"
            )
        {
            return Err((
                StatusCode::BAD_REQUEST,
                Json(json!({
                    "error":"api_key_header is invalid or security-sensitive"
                })),
            ));
        }
    }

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
    if body.auth_scheme != "none" {
        if url::Url::parse(&base_url)
            .ok()
            .map(|url| url.scheme().to_string())
            .as_deref()
            != Some("https")
        {
            return Err((
                StatusCode::BAD_REQUEST,
                Json(json!({"error":"credential-bearing OpenAPI sources require HTTPS"})),
            ));
        }
        let origin = canonical_origin(&base_url).ok_or_else(|| {
            (
                StatusCode::BAD_REQUEST,
                Json(json!({"error":"authenticated OpenAPI source requires an absolute base URL"})),
            )
        })?;
        let authorized_ref: bool = sqlx::query_scalar(
            r#"SELECT EXISTS(SELECT 1 FROM connector_accounts
               WHERE company_id=$1 AND status='active'
                 AND (lower(provider)=$2 OR lower(credential_provider_key)=$2)
                 AND COALESCE(config_meta->'allowed_origins','[]'::jsonb) ? $3)"#,
        )
        .bind(company_id)
        .bind(&credential_key)
        .bind(origin)
        .fetch_one(pool)
        .await
        .map_err(|e| {
            (
                StatusCode::INTERNAL_SERVER_ERROR,
                Json(json!({"error":e.to_string()})),
            )
        })?;
        if !authorized_ref {
            return Err((
                StatusCode::BAD_REQUEST,
                Json(json!({
                    "error":"company credential reference is missing or not authorized for the OpenAPI host"
                })),
            ));
        }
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

    // Source refresh is all-or-nothing. Removed operations are deactivated,
    // and another source can never silently steal this source's tool key.
    let mut tx = pool.begin().await.map_err(|e| {
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({"error": e.to_string()})),
        )
    })?;
    super::http_api::lock_mutation_authority_tx(
        &mut tx,
        company_id,
        super::work_package_governance::SCOPE_TOOLS,
    )
    .await?;
    let (actor, governance) = super::tool_catalog::require_governed_principal_tx(
        &mut tx,
        company_id,
        &headers,
        "company_os:openapi",
    )
    .await?;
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
    .fetch_one(&mut *tx)
    .await
    .map_err(|e| {
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "error": e.to_string() })),
        )
    })?;

    sqlx::query("UPDATE company_tool_catalog SET active=FALSE, updated_at=NOW() WHERE company_id=$1 AND source_id=$2")
        .bind(company_id).bind(source_id).execute(&mut *tx).await
        .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, Json(json!({"error": e.to_string()}))))?;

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

        let result = sqlx::query(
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
                 updated_at   = NOW()
               WHERE company_tool_catalog.source_id = EXCLUDED.source_id"#,
        )
        .bind(company_id)
        .bind(source_id)
        .bind(&tool_key)
        .bind(op.display_name.as_deref().unwrap_or(&tool_key))
        .bind(op.description.as_deref())
        .bind(SqlxJson(op.schema.clone()))
        .bind(SqlxJson(meta))
        .execute(&mut *tx)
        .await
        .map_err(|e| {
            (
                StatusCode::INTERNAL_SERVER_ERROR,
                Json(json!({ "error": e.to_string() })),
            )
        })?;

        if result.rows_affected() != 1 {
            return Err((
                StatusCode::CONFLICT,
                Json(json!({
                    "error": format!("tool key {tool_key} is owned by another source")
                })),
            ));
        }
        ingested += 1;
    }

    sqlx::query(
        "UPDATE company_tool_sources SET last_ingested_at = NOW(), updated_at = NOW() WHERE id = $1",
    )
    .bind(source_id)
    .execute(&mut *tx)
    .await
    .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, Json(json!({"error": e.to_string()}))))?;
    super::tool_catalog::record_governed_receipt_tx(
        &mut tx,
        company_id,
        &actor,
        "authored_openapi_source_ingested",
        "tool_source",
        &source_id.to_string(),
        json!({"operations":ingested}),
        &governance,
    )
    .await?;
    tx.commit().await.map_err(|e| {
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({"error": e.to_string()})),
        )
    })?;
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
    #[serde(default)]
    idempotency_key: Option<String>,
}

async fn execute_openapi_tool(
    State(st): State<ConsoleState>,
    Path(company_id): Path<Uuid>,
    headers: HeaderMap,
    Extension(admission): Extension<super::http_api::VerifiedMutationAdmission>,
    Json(body): Json<ExecuteBody>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let Some(ref pool) = st.company_db else {
        return Err(no_db());
    };
    admission.require_company(company_id)?;
    let mut authority_tx = pool
        .begin()
        .await
        .map_err(|error| super::db_err("OpenAPI handler admission", error))?;
    super::http_api::lock_mutation_authority_tx(
        &mut authority_tx,
        company_id,
        super::work_package_governance::SCOPE_OPENAPI,
    )
    .await?;
    super::http_api::revalidate_mutation_admission_tx(
        &mut authority_tx,
        &headers,
        &admission,
        super::work_package_governance::SCOPE_OPENAPI,
    )
    .await?;
    authority_tx
        .commit()
        .await
        .map_err(|error| super::db_err("OpenAPI handler admission commit", error))?;
    let tk = sanitize_tool_key(&body.tool_key);
    let args = body.args.unwrap_or_else(|| json!({}));
    let (_, Json(response)) = execute_governed_http_tool(
        pool,
        &headers,
        &admission,
        company_id,
        &tk,
        args,
        json!({"idempotency_key":body.idempotency_key}),
    )
    .await?;
    Ok(Json(response))
}

/// Compatibility entrypoint for the dedicated OpenAPI route. The catalog call
/// itself is prepared and dispatched by the shared Executor seam so direct
/// OpenAPI callers and `company_tool_call` cannot grow separate authority paths.
pub async fn execute_governed_http_tool(
    pool: &sqlx::PgPool,
    headers: &HeaderMap,
    admission: &super::http_api::VerifiedMutationAdmission,
    company_id: Uuid,
    tool_key: &str,
    args: Value,
    flow: Value,
) -> Result<(StatusCode, Json<Value>), (StatusCode, Json<Value>)> {
    super::integration_executor::execute_catalog_tool(
        pool,
        headers,
        admission,
        company_id,
        tool_key,
        args,
        flow,
        Some("openapi_http"),
        super::work_package_governance::SCOPE_OPENAPI,
    )
    .await
}

/// OpenAPI is one concrete Executor adapter. Company OS has already prepared
/// the immutable effect and attached the typed Executor request before this
/// function is reached; this function only resolves credentials and performs
/// the provider HTTP call.
pub(super) async fn execute_prepared_governed_http_tool(
    pool: &sqlx::PgPool,
    prepared: &super::governed_effect::PreparedGovernedEffect,
    args: Value,
    mut flow: Value,
    request: &super::integration_executor::ExecutorRequest,
) -> Result<(StatusCode, Json<Value>), (StatusCode, Json<Value>)> {
    let company_id = prepared.company_id;
    let tool_key = prepared.tool_key.as_str();
    if !flow.is_object() {
        flow = json!({"caller_flow":flow});
    }
    flow["governance"] = prepared.governance.clone();
    flow["governed_effect"] = json!({
        "execution_id":prepared.execution_id,
        "state":"prepared",
        "input_digest":prepared.input_digest.clone(),
        "catalog_digest":prepared.catalog_digest.clone(),
        "descriptor_digest":prepared.descriptor_digest.clone(),
        "effect_class":prepared.effect_class.clone(),
    });
    let requested_idempotency_key =
        super::integration_executor::requested_idempotency_key(&flow, &args);
    let meta = &prepared.catalog_meta;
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
    let idempotency_key =
        match validated_idempotency_key(&method, requested_idempotency_key.as_deref()) {
            Ok(key) => key,
            Err(message) => {
                reject_prepared_openapi_effect(pool, &prepared, &message).await?;
                return Err((StatusCode::BAD_REQUEST, Json(json!({"error":message}))));
            }
        };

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
            if k == "idempotency_key" {
                continue;
            }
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
    if let Err(error) = is_safe_url(&url) {
        let message = format!("outbound URL blocked: {error}");
        reject_prepared_openapi_effect(pool, &prepared, &message).await?;
        return Err((StatusCode::FORBIDDEN, Json(json!({"error":message}))));
    }
    if auth_scheme != "none"
        && url::Url::parse(&url)
            .ok()
            .map(|url| url.scheme().to_string())
            .as_deref()
            != Some("https")
    {
        reject_prepared_openapi_effect(
            pool,
            &prepared,
            "credential-bearing OpenAPI calls require HTTPS",
        )
        .await?;
        return Err((
            StatusCode::FORBIDDEN,
            Json(json!({"error":"credential-bearing OpenAPI calls require HTTPS"})),
        ));
    }

    // Captured before any credential is resolved or injected: `api_key_query`
    // auth rewrites `url` with the live secret below, so the cassette recorder
    // must never be handed the post-injection URL.
    let cassette_url = url.clone();
    let cassette_body = body_obj.clone();

    // Resolve credential just-in-time
    let secret = match resolve_credential(pool, company_id, &credential_key, &url).await {
        Ok(secret) => secret,
        Err(error) => {
            tracing::warn!(
                target: "hsm.openapi_connector",
                %company_id,
                tool_key,
                %error,
                "credential lookup failed"
            );
            reject_prepared_openapi_effect(pool, &prepared, "credential lookup failed").await?;
            return Err((
                StatusCode::INTERNAL_SERVER_ERROR,
                Json(json!({"error":"credential lookup failed"})),
            ));
        }
    };
    if auth_scheme != "none" && secret.is_none() {
        reject_prepared_openapi_effect(
            pool,
            &prepared,
            "company credential is missing or not authorized for this host",
        )
        .await?;
        return Err((
            StatusCode::UNAUTHORIZED,
            Json(json!({
                "error": "company credential is missing or not authorized for this host"
            })),
        ));
    }

    let client = match pinned_public_client(&url).await {
        Ok(client) => client,
        Err(error) => {
            let message = error.to_string();
            reject_prepared_openapi_effect(pool, &prepared, &message).await?;
            return Err((
                StatusCode::INTERNAL_SERVER_ERROR,
                Json(json!({"error":message})),
            ));
        }
    };

    let mut req = match method.as_str() {
        "GET" => client.get(&url),
        "POST" => client.post(&url),
        "PUT" => client.put(&url),
        "PATCH" => client.patch(&url),
        "DELETE" => client.delete(&url),
        other => {
            let message = format!("unsupported method: {other}");
            reject_prepared_openapi_effect(pool, &prepared, &message).await?;
            return Err((StatusCode::BAD_REQUEST, Json(json!({"error":message}))));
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

    // The governed-effect boundary already committed a redacted, digest-bound
    // prepared claim before any credential was resolved or request dispatched.
    let audit_url = url::Url::parse(&base_url)
        .ok()
        .and_then(|base| {
            Some(format!(
                "{}://{}{}",
                base.scheme(),
                base.host_str()?,
                path_template
            ))
        })
        .unwrap_or_else(|| "[redacted]".to_string());
    let execution_id = prepared.execution_id;
    let dispatch_metadata = sqlx::query(
        r#"UPDATE company_tool_executions
              SET flow = flow || $2::jsonb
            WHERE id=$1 AND status='running'"#,
    )
    .bind(execution_id)
    .bind(SqlxJson(json!({
        "source_kind":"openapi_http", "url":audit_url, "method":method,
        "sandbox":"outbound_http"
    })))
    .execute(pool)
    .await;
    if let Err(error) = dispatch_metadata {
        reject_prepared_openapi_effect(pool, &prepared, "dispatch metadata persistence failed")
            .await?;
        return Err(super::db_err("governed OpenAPI dispatch metadata", error));
    }

    if let Some(key) = idempotency_key.as_deref() {
        req = req.header("Idempotency-Key", key);
    }

    let http_resp = match req.send().await {
        Ok(response) => response,
        Err(error) => {
            tracing::warn!(execution_id=%execution_id, error=%super::work_package_governance::redact_secret_text(&error.to_string()), "OpenAPI HTTP dispatch failed");
            let message = "HTTP call failed".to_string();
            finalize_openapi_failure(pool, company_id, execution_id, tool_key, &message, &flow)
                .await?;
            return Err((StatusCode::BAD_GATEWAY, Json(json!({"error":message}))));
        }
    };

    let http_status = http_resp.status();
    let succeeded = http_status.is_success();
    // `read_response_capped` consumes the response, so headers are taken first.
    let cassette_headers = super::provider_cassette::recorded_headers(http_resp.headers());

    // Read response body with size cap
    let resp_text = match read_response_capped(http_resp, MAX_RESPONSE_BYTES).await {
        Ok(text) => text,
        Err(error) => {
            let message = format!("response read failed: {error}");
            finalize_openapi_failure(pool, company_id, execution_id, tool_key, &message, &flow)
                .await?;
            return Err((StatusCode::BAD_GATEWAY, Json(json!({"error":message}))));
        }
    };

    super::provider_cassette::record_best_effort(
        tool_key,
        &method,
        &cassette_url,
        &cassette_body,
        idempotency_key.is_some(),
        http_status.as_u16(),
        cassette_headers,
        &resp_text,
    )
    .await;

    let result: Value =
        serde_json::from_str(&resp_text).unwrap_or_else(|_| json!({ "raw": resp_text }));
    let public_result = super::work_package_governance::redact_value(&result);

    let exec_status = if succeeded { "success" } else { "error" };
    let settlement_state =
        super::governed_effect::settlement_state(&prepared.effect_class, succeeded);

    let mut tx = pool.begin().await.map_err(|e| {
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({"error":e.to_string()})),
        )
    })?;
    let exec = sqlx::query_as::<_, ExecRow>(
        r#"UPDATE company_tool_executions
           SET status=$2, result=$3, error=$4,
               flow=jsonb_set(
                    jsonb_set(flow,'{http_status}',$5::jsonb,true),
                    '{governed_effect,state}',to_jsonb($6::text),true
               ), updated_at=NOW()
           WHERE id=$1
           RETURNING id, company_id, tool_key, status, args, flow, result, error, resume_token, resumed_from,
                     created_at::text, updated_at::text"#,
    )
    .bind(execution_id)
    .bind(exec_status)
    .bind(Some(SqlxJson(super::work_package_governance::redact_value(
        &result,
    ))))
    .bind(if succeeded { None } else { Some(format!("HTTP {}", http_status.as_u16())) })
    .bind(SqlxJson(json!(http_status.as_u16())))
    .bind(settlement_state)
    .fetch_one(&mut *tx)
    .await
    .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, Json(json!({ "error": e.to_string() }))))?;
    if let Some(governance) = flow.get("governance") {
        let actor = governance
            .pointer("/identity/actor")
            .and_then(Value::as_str)
            .unwrap_or("authenticated_principal");
        super::tool_catalog::record_governed_receipt_tx(
            &mut tx,
            company_id,
            actor,
            "authored_openapi_tool_executed",
            "tool_execution",
            &execution_id.to_string(),
            json!({
                "tool_key":tool_key,
                "status":exec_status,
                "settlement_state":settlement_state,
                "executor_contract": request.schema,
                "executor_adapter": request.adapter,
                "provider_key": request.provider_key,
            }),
            governance,
        )
        .await?;
    }
    tx.commit().await.map_err(|e| {
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({"error":e.to_string()})),
        )
    })?;

    let executor_response = super::integration_executor::response_value(
        request,
        exec_status,
        Some(public_result.clone()),
        json!({
            "adapter": "openapi_http",
            "sandbox": "outbound_http",
            "http_status": http_status.as_u16(),
            "settlement_state": settlement_state,
        }),
        if succeeded {
            None
        } else {
            Some(format!("HTTP {}", http_status.as_u16()))
        },
    );

    Ok((
        if succeeded {
            StatusCode::CREATED
        } else {
            StatusCode::BAD_GATEWAY
        },
        Json(json!({
            "execution": exec,
            "result": public_result,
            "sandbox": "outbound_http",
            "http_status": http_status.as_u16(),
            "executor_response": executor_response,
        })),
    ))
}

async fn finalize_openapi_failure(
    pool: &sqlx::PgPool,
    company_id: Uuid,
    execution_id: Uuid,
    tool_key: &str,
    message: &str,
    flow: &Value,
) -> Result<(), (StatusCode, Json<Value>)> {
    let mut tx = pool.begin().await.map_err(|e| {
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({"error":e.to_string()})),
        )
    })?;
    let effect_class = flow
        .pointer("/governed_effect/effect_class")
        .and_then(Value::as_str)
        .unwrap_or("unclassified_mutation");
    let settlement_state = super::governed_effect::settlement_state(effect_class, false);
    sqlx::query(
        r#"UPDATE company_tool_executions
              SET status='error',error=$2,
                  flow=jsonb_set(flow,'{governed_effect,state}',to_jsonb($3::text),true),
                  updated_at=NOW()
            WHERE id=$1"#,
    )
    .bind(execution_id)
    .bind(message)
    .bind(settlement_state)
    .execute(&mut *tx)
    .await
    .map_err(|e| {
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({"error":e.to_string()})),
        )
    })?;
    if let Some(governance) = flow.get("governance") {
        let actor = governance
            .pointer("/identity/actor")
            .and_then(Value::as_str)
            .unwrap_or("authenticated_principal");
        super::tool_catalog::record_governed_receipt_tx(
            &mut tx,
            company_id,
            actor,
            "authored_openapi_tool_failed",
            "tool_execution",
            &execution_id.to_string(),
            json!({"tool_key":tool_key,"error":message,"settlement_state":settlement_state}),
            governance,
        )
        .await?;
    }
    tx.commit().await.map_err(|e| {
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({"error":e.to_string()})),
        )
    })?;
    Ok(())
}

async fn reject_prepared_openapi_effect(
    pool: &sqlx::PgPool,
    prepared: &super::governed_effect::PreparedGovernedEffect,
    message: &str,
) -> Result<(), (StatusCode, Json<Value>)> {
    let message = super::work_package_governance::redact_secret_text(message);
    let mut tx = pool
        .begin()
        .await
        .map_err(|error| super::db_err("OpenAPI prepared-effect rejection", error))?;
    let updated = sqlx::query(
        r#"UPDATE company_tool_executions
              SET status='error',error=$2,
                  flow=jsonb_set(flow,'{governed_effect,state}',to_jsonb('failed'::text),true),
                  updated_at=NOW()
            WHERE id=$1 AND company_id=$3 AND status='running'"#,
    )
    .bind(prepared.execution_id)
    .bind(&message)
    .bind(prepared.company_id)
    .execute(&mut *tx)
    .await
    .map_err(|error| super::db_err("OpenAPI prepared-effect rejection", error))?;
    if updated.rows_affected() != 1 {
        return Err((
            StatusCode::CONFLICT,
            Json(json!({"error":"prepared OpenAPI effect changed before rejection settlement"})),
        ));
    }
    super::tool_catalog::record_governed_receipt_tx(
        &mut tx,
        prepared.company_id,
        &prepared.actor,
        "authored_tool_effect_rejected",
        "tool_execution",
        &prepared.execution_id.to_string(),
        json!({
            "tool_key":prepared.tool_key,
            "settlement_state":"failed",
            "dispatch_attempted":false,
            "reason":message,
        }),
        &prepared.governance,
    )
    .await?;
    tx.commit()
        .await
        .map_err(|error| super::db_err("OpenAPI prepared-effect rejection commit", error))?;
    Ok(())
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

pub(super) async fn resolve_credential(
    pool: &sqlx::PgPool,
    company_id: Uuid,
    credential_key: &str,
    outbound_url: &str,
) -> Result<Option<String>, super::credential_service::CredentialError> {
    // Company-scoped connector vault only. `credential_key` is caller supplied,
    // so it must never be interpreted as a process environment variable name.
    let Some(origin) = canonical_origin(outbound_url) else {
        return Ok(None);
    };
    let account_id: Option<Uuid> = sqlx::query_scalar(
        r#"SELECT id FROM connector_accounts
           WHERE company_id = $1
             AND (lower(provider) = $2 OR lower(credential_provider_key) = $2)
             AND status = 'active'
             AND COALESCE(config_meta->'allowed_origins', '[]'::jsonb) ? $3
           ORDER BY updated_at DESC
           LIMIT 1"#,
    )
    .bind(company_id)
    .bind(credential_key)
    .bind(origin)
    .fetch_optional(pool)
    .await?;
    let Some(account_id) = account_id else {
        return Ok(None);
    };

    match super::credential_service::get_access_token(pool, account_id).await {
        Ok(token) => Ok(Some(token)),
        Err(
            super::credential_service::CredentialError::NotFound
            | super::credential_service::CredentialError::NoToken
            | super::credential_service::CredentialError::NeedsReconsent,
        ) => Ok(None),
        Err(error) => Err(error),
    }
}

fn validated_idempotency_key(method: &str, key: Option<&str>) -> Result<Option<String>, String> {
    let mutating = matches!(method, "POST" | "PUT" | "PATCH" | "DELETE");
    let key = key.map(str::trim).filter(|value| !value.is_empty());
    if mutating && key.is_none() {
        return Err("idempotency_key is required for mutating OpenAPI calls".to_string());
    }
    if key.is_some_and(|value| value.len() > 256 || value.chars().any(char::is_control)) {
        return Err("idempotency_key must be at most 256 printable characters".to_string());
    }
    Ok(key.map(str::to_string))
}

// ── Helpers ───────────────────────────────────────────────────────────────────

async fn fetch_spec(url: &str) -> Result<String, String> {
    let client = pinned_public_client(url).await?;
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
pub(super) async fn read_response_capped(
    resp: reqwest::Response,
    max_bytes: usize,
) -> Result<String, String> {
    let content_length = resp.content_length().unwrap_or(0) as usize;
    if content_length > max_bytes {
        return Err(format!(
            "response too large: {content_length} bytes (max {max_bytes})"
        ));
    }

    let mut stream = resp.bytes_stream();
    let mut bytes = Vec::with_capacity(content_length.min(max_bytes));
    while let Some(chunk) = stream.next().await {
        let chunk = chunk.map_err(|e| e.to_string())?;
        if bytes.len().saturating_add(chunk.len()) > max_bytes {
            return Err(format!("response too large (max {max_bytes})"));
        }
        bytes.extend_from_slice(&chunk);
    }
    String::from_utf8(bytes).map_err(|_| "response is not valid UTF-8".to_string())
}

#[cfg(test)]
#[expect(
    clippy::items_after_test_module,
    reason = "URL security tests stay beside response validation while connector execution follows"
)]
mod security_tests {
    use super::*;

    #[test]
    fn outbound_urls_reject_embedded_userinfo() {
        let result = is_safe_url("https://operator:secret@api.example.com/v1");
        assert!(
            result.is_err(),
            "credential-bearing URL userinfo must be rejected"
        );
    }

    #[test]
    fn credential_permission_origin_includes_scheme_and_effective_port() {
        assert_eq!(
            canonical_origin("https://API.Example.com/v1").as_deref(),
            Some("https://api.example.com:443")
        );
        assert_eq!(
            canonical_origin("https://api.example.com:8443/v1").as_deref(),
            Some("https://api.example.com:8443")
        );
        assert_ne!(
            canonical_origin("http://api.example.com"),
            canonical_origin("https://api.example.com")
        );
    }

    #[test]
    fn mutating_openapi_methods_require_a_bounded_idempotency_key() {
        for method in ["POST", "PUT", "PATCH", "DELETE"] {
            assert!(validated_idempotency_key(method, None).is_err());
            assert_eq!(
                validated_idempotency_key(method, Some("call-42")).unwrap(),
                Some("call-42".into())
            );
        }
        assert_eq!(validated_idempotency_key("GET", None).unwrap(), None);
        assert!(validated_idempotency_key("POST", Some(&"x".repeat(257))).is_err());
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn credential_resolution_never_reads_process_environment(pool: sqlx::PgPool) {
        let _env = super::super::workspace_catalog::credential_env_lock().await;
        let company_id = sqlx::query_scalar::<_, Uuid>(
            "INSERT INTO companies (slug, display_name) VALUES ('openapi-env-isolation', 'OpenAPI env isolation') RETURNING id",
        )
        .fetch_one(&pool)
        .await
        .unwrap();
        // This is a process credential used by Company OS itself. It must never
        // be selectable through a caller-controlled OpenAPI credential key.
        std::env::set_var("HSM_COMPANY_API_BEARER_TOKEN", "must-not-be-exfiltrated");

        let resolved = resolve_credential(
            &pool,
            company_id,
            "hsm_company_api_bearer",
            "https://api.example.com/v1",
        )
        .await;

        std::env::remove_var("HSM_COMPANY_API_BEARER_TOKEN");
        assert_eq!(resolved.unwrap(), None);
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn credential_resolution_is_company_scoped_and_reads_legacy_vault_rows(
        pool: sqlx::PgPool,
    ) {
        let a: Uuid = sqlx::query_scalar(
            "INSERT INTO companies(slug,display_name) VALUES('vault-a','Vault A') RETURNING id",
        )
        .fetch_one(&pool)
        .await
        .unwrap();
        let b: Uuid = sqlx::query_scalar(
            "INSERT INTO companies(slug,display_name) VALUES('vault-b','Vault B') RETURNING id",
        )
        .fetch_one(&pool)
        .await
        .unwrap();
        for (company, secret) in [(a, "token-a"), (b, "token-b")] {
            sqlx::query("INSERT INTO connector_accounts(company_id,provider,account_ref,auth_state,config_meta) VALUES($1,'billing','primary',$2,$3)")
                .bind(company).bind(SqlxJson(json!({"access_token":secret})))
                .bind(SqlxJson(json!({"allowed_origins":["https://api.example.com:443"]})))
                .execute(&pool).await.unwrap();
        }
        let resolved = resolve_credential(&pool, a, "billing", "https://api.example.com/v1")
            .await
            .unwrap();
        assert_eq!(resolved.as_deref(), Some("token-a"));
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn credential_resolution_does_not_return_an_expired_unrefreshable_token(
        pool: sqlx::PgPool,
    ) {
        let company_id: Uuid = sqlx::query_scalar(
            "INSERT INTO companies(slug,display_name) VALUES('openapi-expired','Expired') RETURNING id",
        )
        .fetch_one(&pool)
        .await
        .unwrap();
        sqlx::query(
            r#"INSERT INTO connector_accounts
               (company_id,provider,account_ref,auth_state,config_meta,token_expires_at)
               VALUES($1,'billing','primary',$2,$3,now()-interval '1 minute')"#,
        )
        .bind(company_id)
        .bind(SqlxJson(json!({"access_token":"expired-token"})))
        .bind(SqlxJson(
            json!({"allowed_origins":["https://api.example.com:443"]}),
        ))
        .execute(&pool)
        .await
        .unwrap();
        let resolved =
            resolve_credential(&pool, company_id, "billing", "https://api.example.com/v1")
                .await
                .unwrap();
        assert_eq!(resolved, None);
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn credential_lookup_database_failure_is_not_reported_as_missing_auth(
        pool: sqlx::PgPool,
    ) {
        let company_id: Uuid = sqlx::query_scalar(
            "INSERT INTO companies(slug,display_name) VALUES('openapi-credential-db-error','Credential DB Error') RETURNING id",
        )
        .fetch_one(&pool)
        .await
        .expect("seed company");
        sqlx::query(
            "ALTER TABLE connector_accounts RENAME COLUMN credential_provider_key TO broken_credential_provider_key",
        )
        .execute(&pool)
        .await
        .expect("break only the credential account lookup");

        let error = resolve_credential(&pool, company_id, "billing", "https://api.example.com/v1")
            .await
            .expect_err("credential database failure must not become missing authentication");

        assert!(error.to_string().contains("credential_provider_key"));
    }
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
