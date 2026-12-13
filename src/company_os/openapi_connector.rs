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
    crate::tools::security::validate_endpoint(
        url_str,
        &crate::tools::security::OutboundTrustProfile::PublicInternet,
    )
    .map(|_| ())
}

pub(super) fn canonical_origin(url_str: &str) -> Option<String> {
    crate::tools::security::canonical_origin_with_port(url_str)
}

#[cfg(test)]
tokio::task_local! {
    pub(super) static WORK_ORDER_LISTENER: std::net::SocketAddr;
}

/// Resolve once, reject any non-public answer, and pin the request client to a
/// vetted address. This closes DNS-rebinding between validation and dispatch.
pub(super) async fn pinned_public_client(url_str: &str) -> Result<reqwest::Client, String> {
    #[cfg(test)]
    if let Ok(addr) = WORK_ORDER_LISTENER.try_with(|addr| *addr) {
        let base = format!("http://contractor.test:{}", addr.port());
        let route = url_str.strip_prefix(&base).unwrap_or_default();
        if !addr.ip().is_loopback()
            || (!matches!(route, "/work-orders" | "/openapi.json")
                && !route
                    .strip_prefix("/work-orders/")
                    .is_some_and(|id| Uuid::parse_str(id).is_ok()))
        {
            return Err("unexpected work order test destination".into());
        }
        return reqwest::Client::builder()
            .no_proxy()
            .redirect(reqwest::redirect::Policy::none())
            .resolve("contractor.test", addr)
            .timeout(std::time::Duration::from_secs(HTTP_TIMEOUT_SECS))
            .build()
            .map_err(|error| error.to_string());
    }
    crate::tools::security::public_internet_client(
        url_str,
        std::time::Duration::from_secs(HTTP_TIMEOUT_SECS),
    )
    .await
}

// ── Spec ingestion ────────────────────────────────────────────────────────────

#[derive(Debug, Deserialize)]
struct IngestBody {
    /// URL of the OpenAPI spec (JSON or YAML).
    spec_url: String,
    /// Human-readable name for this connector (e.g. "GitHub", "Stripe")
    connector_name: String,
    /// Legacy single vault reference. New connectors should declare targets in
    /// `credential_bindings` instead.
    #[serde(default)]
    credential_key: Option<String>,
    /// Vault references and their request targets. Secret values are never
    /// accepted in this contract.
    #[serde(default)]
    credential_bindings: Vec<super::credential_bindings::CredentialBinding>,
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
    /// Operator-selected GET contracts keyed by the mutation's operationId.
    #[serde(default)]
    reconciliation: std::collections::BTreeMap<String, Value>,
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
    let credential_key = body
        .credential_key
        .as_deref()
        .unwrap_or_default()
        .trim()
        .to_ascii_lowercase();
    let bindings = body
        .credential_bindings
        .into_iter()
        .map(super::credential_bindings::CredentialBinding::normalized)
        .collect::<Vec<_>>();
    let has_bindings = !bindings.is_empty();
    let auth_scheme = if has_bindings {
        "bindings".to_string()
    } else {
        body.auth_scheme.clone()
    };
    if spec_url.is_empty()
        || connector_name.is_empty()
        || (!has_bindings && auth_scheme != "none" && credential_key.is_empty())
        || (has_bindings && !credential_key.is_empty())
    {
        return Err((
            StatusCode::BAD_REQUEST,
            Json(
                json!({ "error": "spec_url, connector_name, and either credential_key or credential_bindings are required for authenticated sources" }),
            ),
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
    if has_bindings {
        super::credential_bindings::validate_bindings(&bindings)
            .map_err(|error| (StatusCode::BAD_REQUEST, Json(json!({"error":error}))))?;
    } else {
        validate_auth_scheme(&auth_scheme)?;
    }
    if auth_scheme == "api_key_header" {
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
    let credential_keys = if has_bindings {
        bindings
            .iter()
            .map(|binding| binding.credential_provider_key.clone())
            .collect::<Vec<_>>()
    } else if auth_scheme != "none" {
        vec![credential_key.clone()]
    } else {
        Vec::new()
    };
    if !credential_keys.is_empty() {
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
        for provider_key in &credential_keys {
            let authorized_ref: bool = sqlx::query_scalar(
                r#"SELECT EXISTS(SELECT 1 FROM connector_accounts
               WHERE company_id=$1 AND status='active'
                 AND config_meta->>'connection_source' IS DISTINCT FROM 'native_oauth'
                 AND (lower(provider)=$2 OR lower(credential_provider_key)=$2)
                 AND COALESCE(config_meta->'allowed_origins','[]'::jsonb) ? $3)"#,
            )
            .bind(company_id)
            .bind(provider_key)
            .bind(origin.clone())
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
    }

    // Extract operations
    let filter_tags: std::collections::HashSet<String> = body
        .filter_tags
        .iter()
        .map(|t| t.to_ascii_lowercase())
        .collect();
    let hard_limit = body.limit.unwrap_or(0);

    let operations = extract_operations(&spec, &filter_tags).map_err(|error| {
        (
            StatusCode::UNPROCESSABLE_ENTITY,
            Json(json!({"error":error})),
        )
    })?;
    let operations: Vec<_> = if hard_limit > 0 {
        operations.into_iter().take(hard_limit).collect()
    } else {
        operations
    };

    for (id, lookup) in &body.reconciliation {
        let mut matching = operations
            .iter()
            .filter(|op| op.operation_id.as_ref() == Some(id));
        if auth_scheme != "none"
            || id.is_empty()
            || !matching
                .next()
                .is_some_and(|op| matches!(op.method.as_str(), "POST" | "PUT" | "PATCH" | "DELETE"))
            || matching.next().is_some()
        {
            return Err((
                StatusCode::UNPROCESSABLE_ENTITY,
                Json(
                    json!({"error":"reconciliation requires a unique credential-free mutation operationId"}),
                ),
            ));
        }
        super::tool_catalog::validate_lookup(lookup, &base_url).map_err(|error| {
            (
                StatusCode::UNPROCESSABLE_ENTITY,
                Json(json!({"error":error})),
            )
        })?;
    }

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
        "credential_bindings": bindings,
        "auth_scheme": auth_scheme,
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
        let operation_bindings = if has_bindings && matches!(op.method.as_str(), "GET" | "DELETE") {
            bindings
                .iter()
                .filter(|binding| {
                    !matches!(
                        &binding.target,
                        super::credential_bindings::CredentialBindingTarget::JsonField { .. }
                    )
                })
                .cloned()
                .collect::<Vec<_>>()
        } else {
            bindings.clone()
        };
        let operation_auth_scheme = if has_bindings {
            if operation_bindings.is_empty() {
                "none".to_string()
            } else {
                "bindings".to_string()
            }
        } else {
            auth_scheme.clone()
        };
        let input_schema = super::credential_bindings::schema_without_binding_inputs(
            &op.schema,
            &operation_bindings,
        );
        let tool_identity = credential_keys
            .first()
            .map(String::as_str)
            .filter(|key| !key.is_empty())
            .unwrap_or(&connector_name);
        let tool_key = sanitize_tool_key(&format!(
            "{}_{}_{}",
            tool_identity,
            op.method.to_ascii_lowercase(),
            op.operation_id
                .as_deref()
                .unwrap_or(&sanitize_tool_key(&op.path))
        ));

        let mut meta = json!({
            "source_kind": "openapi_http",
            "connector_name": connector_name,
            "credential_key": credential_key,
            "credential_bindings": operation_bindings,
            "auth_scheme": operation_auth_scheme,
            "api_key_header": body.api_key_header,
            "api_key_param": body.api_key_param,
            "base_url": base_url,
            "path": op.path,
            "method": op.method,
            "operation_id": op.operation_id,
            "content_type": op.content_type,
            "path_params": op.path_params,
            "query_params": op.query_params,
            "capabilities": op.capabilities,
            "cost": op.cost,
        });
        if let Some(lookup) = op
            .operation_id
            .as_ref()
            .and_then(|id| body.reconciliation.get(id))
        {
            meta["reconciliation"] = lookup.clone();
        }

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
        .bind(SqlxJson(input_schema))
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
    bound: Option<Extension<super::run_capability_actions::VerifiedBoundMcpContext>>,
    Json(body): Json<ExecuteBody>,
) -> Result<(StatusCode, Json<Value>), (StatusCode, Json<Value>)> {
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
    let lease =
        super::tool_catalog::verified_worker_lease_assertion(pool, &headers, company_id).await?;
    let mut flow = json!({"idempotency_key":body.idempotency_key});
    if let Some(claims) = lease.as_ref() {
        super::tool_catalog::bind_executor_lease(pool, claims, &tk, &mut flow).await?;
        flow["task_id"] = json!(claims.task_id);
        flow["run_id"] = json!(claims.run_id);
    }
    execute_governed_http_tool(
        pool,
        &headers,
        &admission,
        company_id,
        &tk,
        args,
        flow,
        super::governed_effect::AuthenticatedRunEvidence::from_request(
            company_id,
            bound.as_ref().map(|Extension(bound)| bound),
            lease.as_ref(),
        )?
        .run_capability_grant,
    )
    .await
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
    run_capability_grant: Option<Uuid>,
) -> Result<(StatusCode, Json<Value>), (StatusCode, Json<Value>)> {
    super::integration_executor::execute_catalog_tool(
        pool,
        headers,
        admission,
        company_id,
        tool_key,
        args,
        flow,
        run_capability_grant,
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
    let path_template = meta.get("path").and_then(Value::as_str).unwrap_or("");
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
    let credential_bindings = match meta.get("credential_bindings") {
        None => Vec::new(),
        Some(value) => match serde_json::from_value::<
            Vec<super::credential_bindings::CredentialBinding>,
        >(value.clone())
        {
            Ok(bindings) => bindings
                .into_iter()
                .map(super::credential_bindings::CredentialBinding::normalized)
                .collect::<Vec<_>>(),
            Err(_) => {
                super::integration_executor::reject_prepared_openapi_effect(
                    pool,
                    prepared,
                    "credential binding metadata is invalid",
                )
                .await?;
                return Err((
                    StatusCode::BAD_REQUEST,
                    Json(json!({"error":"credential binding metadata is invalid"})),
                ));
            }
        },
    };
    if let Err(message) = super::credential_bindings::validate_bindings(&credential_bindings) {
        super::integration_executor::reject_prepared_openapi_effect(pool, prepared, &message)
            .await?;
        return Err((StatusCode::BAD_REQUEST, Json(json!({"error":message}))));
    }
    if auth_scheme == "bindings" && credential_bindings.is_empty() {
        super::integration_executor::reject_prepared_openapi_effect(
            pool,
            prepared,
            "credential bindings are missing",
        )
        .await?;
        return Err((
            StatusCode::BAD_REQUEST,
            Json(json!({"error":"credential bindings are missing"})),
        ));
    }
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
                super::integration_executor::reject_prepared_openapi_effect(
                    pool, prepared, &message,
                )
                .await?;
                return Err((StatusCode::BAD_REQUEST, Json(json!({"error":message}))));
            }
        };

    // The original args (including account_id) remain bound to the prepared
    // effect. Only the provider request omits the native account selector.
    let ProviderHttpRequest {
        mut url,
        body: mut body_obj,
        native_account,
    } = match provider_http_request(meta, &args) {
        Ok(request) => request,
        Err(message) => {
            super::integration_executor::reject_prepared_openapi_effect(pool, prepared, message)
                .await?;
            return Err((StatusCode::BAD_REQUEST, Json(json!({"error":message}))));
        }
    };

    // SSRF check on the final outbound URL
    if let Err(error) = is_safe_url(&url) {
        let message = format!("outbound URL blocked: {error}");
        super::integration_executor::reject_prepared_openapi_effect(pool, prepared, &message)
            .await?;
        return Err((StatusCode::FORBIDDEN, Json(json!({"error":message}))));
    }
    if auth_scheme != "none"
        && url::Url::parse(&url)
            .ok()
            .map(|url| url.scheme().to_string())
            .as_deref()
            != Some("https")
    {
        super::integration_executor::reject_prepared_openapi_effect(
            pool,
            prepared,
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

    let executing_agent_id = match verified_company_agent_id(pool, company_id, &prepared.actor)
        .await
    {
        Ok(id) => id,
        Err(error) => {
            super::integration_executor::reject_prepared_openapi_effect(
                pool,
                prepared,
                "connector principal lookup failed",
            )
            .await?;
            tracing::warn!(target:"hsm.openapi_connector",%company_id,%error,"connector agent lookup failed");
            return Err((
                StatusCode::INTERNAL_SERVER_ERROR,
                Json(json!({"error":"connector principal lookup failed"})),
            ));
        }
    };
    if auth_scheme != "none" || !credential_bindings.is_empty() {
        let authorized = match native_account.as_ref() {
            Some(account) => {
                native_connector_account_authorized_for_agent(
                    pool,
                    company_id,
                    account.account_id,
                    executing_agent_id,
                )
                .await
            }
            None if !credential_bindings.is_empty() => {
                credential_bindings_authorized_for_agent(
                    pool,
                    company_id,
                    &credential_bindings,
                    &url,
                    executing_agent_id,
                )
                .await
            }
            None => {
                generic_connector_credential_authorized_for_agent(
                    pool,
                    company_id,
                    &credential_key,
                    &url,
                    executing_agent_id,
                )
                .await
            }
        };
        match authorized {
            Ok(true) => {}
            Ok(false) => {
                super::integration_executor::reject_prepared_openapi_effect(
                    pool,
                    prepared,
                    "connector account is not shared or granted to this agent",
                )
                .await?;
                return Err((
                    StatusCode::FORBIDDEN,
                    Json(json!({"error":"connector account is not available to this agent"})),
                ));
            }
            Err(error) => {
                super::integration_executor::reject_prepared_openapi_effect(
                    pool,
                    prepared,
                    "connector authorization lookup failed",
                )
                .await?;
                tracing::warn!(target:"hsm.openapi_connector",%company_id,%error,"connector authorization lookup failed");
                return Err((
                    StatusCode::INTERNAL_SERVER_ERROR,
                    Json(json!({"error":"connector authorization lookup failed"})),
                ));
            }
        }
    }

    // Resolve credential just-in-time
    let mut native_account_version = None;
    let mut native_stripe_account = None;
    let credential = match native_account.as_ref() {
        Some(account) => {
            resolve_native_oauth_credential(pool, company_id, account, &url, executing_agent_id)
                .await
                .map(|credential| {
                    credential.map(|credential| {
                        native_account_version = Some(credential.observed_updated_at);
                        native_stripe_account = credential.stripe_account;
                        credential.access_token
                    })
                })
        }
        None if !credential_bindings.is_empty() || auth_scheme == "none" => Ok(None),
        None => {
            resolve_credential(pool, company_id, &credential_key, &url, executing_agent_id).await
        }
    };
    let secret = match credential {
        Ok(secret) => secret,
        Err(error) => {
            tracing::warn!(
                target: "hsm.openapi_connector",
                %company_id,
                tool_key,
                %error,
                "credential lookup failed"
            );
            super::integration_executor::reject_prepared_openapi_effect(
                pool,
                prepared,
                "credential lookup failed",
            )
            .await?;
            return Err((
                StatusCode::INTERNAL_SERVER_ERROR,
                Json(json!({"error":"credential lookup failed"})),
            ));
        }
    };
    if credential_bindings.is_empty() && auth_scheme != "none" && secret.is_none() {
        super::integration_executor::reject_prepared_openapi_effect(
            pool,
            prepared,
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
            super::integration_executor::reject_prepared_openapi_effect(pool, prepared, &message)
                .await?;
            return Err((
                StatusCode::INTERNAL_SERVER_ERROR,
                Json(json!({"error":message})),
            ));
        }
    };

    let mut binding_headers = Vec::new();
    let mut resolved_secrets = Vec::new();
    if !credential_bindings.is_empty() {
        if matches!(method.as_str(), "GET" | "DELETE")
            && credential_bindings.iter().any(|binding| {
                matches!(
                    &binding.target,
                    super::credential_bindings::CredentialBindingTarget::JsonField { .. }
                )
            })
        {
            super::integration_executor::reject_prepared_openapi_effect(
                pool,
                prepared,
                "JSON credential fields require a request body",
            )
            .await?;
            return Err((
                StatusCode::BAD_REQUEST,
                Json(json!({"error":"JSON credential fields require a request body"})),
            ));
        }
        if !content_type.contains("json")
            && credential_bindings.iter().any(|binding| {
                matches!(
                    &binding.target,
                    super::credential_bindings::CredentialBindingTarget::JsonField { .. }
                )
            })
        {
            super::integration_executor::reject_prepared_openapi_effect(
                pool,
                prepared,
                "JSON credential fields require a JSON request body",
            )
            .await?;
            return Err((
                StatusCode::BAD_REQUEST,
                Json(json!({"error":"JSON credential fields require a JSON request body"})),
            ));
        }
        let mut request_body = Value::Object(body_obj.clone());
        for binding in &credential_bindings {
            let value = match resolve_credential(
                pool,
                company_id,
                &binding.credential_provider_key,
                &url,
                executing_agent_id,
            )
            .await
            {
                Ok(Some(value)) => value,
                Ok(None) => {
                    super::integration_executor::reject_prepared_openapi_effect(
                        pool,
                        prepared,
                        "company credential binding is missing or not authorized for this host",
                    )
                    .await?;
                    return Err((
                        StatusCode::UNAUTHORIZED,
                        Json(
                            json!({"error":"company credential binding is missing or not authorized for this host"}),
                        ),
                    ));
                }
                Err(error) => {
                    tracing::warn!(target:"hsm.openapi_connector",%company_id,tool_key,%error,"credential binding lookup failed");
                    super::integration_executor::reject_prepared_openapi_effect(
                        pool,
                        prepared,
                        "credential binding lookup failed",
                    )
                    .await?;
                    return Err((
                        StatusCode::INTERNAL_SERVER_ERROR,
                        Json(json!({"error":"credential binding lookup failed"})),
                    ));
                }
            };
            resolved_secrets.push(value.clone());
            if let Err(message) = super::credential_bindings::apply_binding_value(
                binding,
                &value,
                &mut url,
                &mut request_body,
                &mut binding_headers,
            ) {
                super::integration_executor::reject_prepared_openapi_effect(
                    pool, prepared, &message,
                )
                .await?;
                return Err((StatusCode::BAD_REQUEST, Json(json!({"error":message}))));
            }
        }
        body_obj = request_body.as_object().cloned().unwrap_or_default();
    }

    let mut req = match method.as_str() {
        "GET" => client.get(&url),
        "POST" => client.post(&url),
        "PUT" => client.put(&url),
        "PATCH" => client.patch(&url),
        "DELETE" => client.delete(&url),
        other => {
            let message = format!("unsupported method: {other}");
            super::integration_executor::reject_prepared_openapi_effect(pool, prepared, &message)
                .await?;
            return Err((StatusCode::BAD_REQUEST, Json(json!({"error":message}))));
        }
    };

    // Inject credential — never log the secret itself
    if let Some(ref secret_val) = secret {
        resolved_secrets.push(secret_val.clone());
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
    for (name, value) in binding_headers {
        req = req.header(name, value);
    }

    // Reviewed account APIs require provider-specific protocol headers. The
    // caller cannot supply or override these through tool arguments.
    if let Some(account) = native_account.as_ref() {
        req = req.header("User-Agent", "Company-OS");
        if account.provider == "notion" {
            req = req.header("Notion-Version", "2022-06-28");
        }
    }

    if let Some(account) = native_stripe_account {
        req = req.header("Stripe-Account", account);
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
            WHERE id=$1 AND company_id=$3 AND status='running'"#,
    )
    .bind(execution_id)
    .bind(SqlxJson(json!({
        "source_kind":"openapi_http", "url":audit_url, "method":method,
        "sandbox":"outbound_http"
    })))
    .bind(prepared.company_id)
    .execute(pool)
    .await;
    match dispatch_metadata {
        Err(error) => {
            super::integration_executor::reject_prepared_openapi_effect(
                pool,
                prepared,
                "dispatch metadata persistence failed",
            )
            .await?;
            return Err(super::db_err("governed OpenAPI dispatch metadata", error));
        }
        Ok(result) if result.rows_affected() != 1 => {
            return Err((
                StatusCode::CONFLICT,
                Json(json!({"error":"prepared OpenAPI effect changed before dispatch"})),
            ));
        }
        Ok(_) => {}
    }

    if let Some(key) = idempotency_key.as_deref() {
        req = req.header("Idempotency-Key", key);
    }

    let http_resp = match req.send().await {
        Ok(response) => response,
        Err(error) => {
            tracing::warn!(execution_id=%execution_id, error=%super::work_package_governance::redact_secret_text(&error.to_string()), "OpenAPI HTTP dispatch failed");
            let message = "HTTP call failed".to_string();
            return super::integration_executor::settle_terminal(
                pool,
                prepared,
                request,
                super::integration_executor::TerminalOutcome::openapi_failure(message),
            )
            .await;
        }
    };

    let http_status = http_resp.status();
    if http_status == reqwest::StatusCode::UNAUTHORIZED {
        if let (Some(account), Some(version)) = (native_account.as_ref(), native_account_version) {
            // Never replay an admitted provider request. A stale 401 must also
            // not invalidate an account that was refreshed or reconnected while
            // this call was in flight. The response still gives a reconnect hint.
            if let Err(error) =
                mark_native_oauth_reconsent(pool, company_id, account.account_id, version).await
            {
                tracing::warn!(%company_id, account_id=%account.account_id, %error, "could not record native OAuth reconsent state");
            }
            return super::integration_executor::settle_terminal(
                pool,
                prepared,
                request,
                super::integration_executor::TerminalOutcome::openapi_response(
                    json!({
                        "code":"connector_reconnect_required", "account_id":account.account_id,
                        "error":"The provider rejected this account's credentials. Reconnect the account before trying again."
                    }),
                    http_status.as_u16(),
                    &method,
                    false,
                ),
            ).await;
        }
    }
    if http_status == reqwest::StatusCode::FORBIDDEN {
        if let (Some(account), Some(version)) = (native_account.as_ref(), native_account_version) {
            if let Err(error) = record_native_oauth_access_result(
                pool,
                company_id,
                account.account_id,
                version,
                &method,
                http_status.as_u16(),
            )
            .await
            {
                tracing::warn!(%company_id, account_id=%account.account_id, %error, "could not record native OAuth permission failure");
            }
        }
    }
    // `read_response_capped` consumes the response, so headers are taken first.
    let cassette_headers = super::provider_cassette::recorded_headers(http_resp.headers());

    // Read response body with size cap
    let resp_text = match read_response_capped(http_resp, MAX_RESPONSE_BYTES).await {
        Ok(text) => text,
        Err(error) => {
            let message = format!("response read failed: {error}");
            return super::integration_executor::settle_terminal(
                pool,
                prepared,
                request,
                super::integration_executor::TerminalOutcome::openapi_failure(message),
            )
            .await;
        }
    };

    let safe_response_text = super::credential_bindings::redact_bound_secrets(
        &super::work_package_governance::redact_secret_text(&resp_text),
        &resolved_secrets,
    );
    let result: Value = serde_json::from_str(&safe_response_text)
        .unwrap_or_else(|_| json!({ "raw": safe_response_text }));
    let outcome = super::integration_executor::TerminalOutcome::openapi_response(
        result,
        http_status.as_u16(),
        &method,
        native_account
            .as_ref()
            .is_some_and(|a| a.provider == "slack"),
    );

    // A successful status alone does not prove usable data access: record a
    // successful native read only after the complete bounded body was received.
    if outcome.confirmed() && method == "GET" {
        if let (Some(account), Some(version)) = (native_account.as_ref(), native_account_version) {
            if let Err(error) = record_native_oauth_access_result(
                pool,
                company_id,
                account.account_id,
                version,
                &method,
                http_status.as_u16(),
            )
            .await
            {
                tracing::warn!(%company_id, account_id=%account.account_id, %error, "could not record successful native OAuth read");
            }
        }
    }

    super::provider_cassette::record_best_effort(
        tool_key,
        &method,
        &cassette_url,
        &cassette_body,
        idempotency_key.is_some(),
        http_status.as_u16(),
        cassette_headers,
        &safe_response_text,
    )
    .await;

    super::integration_executor::settle_terminal(pool, prepared, request, outcome).await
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
    capabilities: Vec<String>,
    cost: Option<Value>,
}

fn parse_declared_cost(extension: Option<&Value>) -> Result<Option<Value>, String> {
    let Some(extension) = extension else {
        return Ok(None);
    };
    let object = extension
        .as_object()
        .ok_or_else(|| "must be an object".to_string())?;
    let kind = object
        .get("kind")
        .and_then(Value::as_str)
        .ok_or_else(|| "kind must be fixed_per_call or provider_metered".to_string())?;
    match kind {
        "fixed_per_call" => {
            let amount = object
                .get("amount")
                .and_then(Value::as_f64)
                .filter(|amount| amount.is_finite() && *amount >= 0.0)
                .ok_or_else(|| "amount must be a finite non-negative number".to_string())?;
            let currency = object
                .get("currency")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|currency| {
                    currency.len() == 3 && currency.bytes().all(|byte| byte.is_ascii_alphabetic())
                })
                .ok_or_else(|| "currency must be a three-letter code".to_string())?
                .to_ascii_uppercase();
            let unit = object
                .get("unit")
                .and_then(Value::as_str)
                .unwrap_or("request")
                .trim();
            if unit.is_empty() || unit.len() > 64 || unit.chars().any(char::is_control) {
                return Err("unit must be a printable string of at most 64 bytes".into());
            }
            Ok(Some(json!({
                "kind":"fixed_per_call",
                "amount":amount,
                "currency":currency,
                "unit":unit,
            })))
        }
        "provider_metered" => {
            let note = object
                .get("note")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|note| !note.is_empty());
            if note.is_some_and(|note| note.len() > 256 || note.chars().any(char::is_control)) {
                return Err("note must be printable and at most 256 bytes".into());
            }
            Ok(Some(json!({
                "kind":"provider_metered",
                "note":note,
            })))
        }
        _ => Err("kind must be fixed_per_call or provider_metered".into()),
    }
}

fn parse_declared_capabilities(operation: &Value) -> Result<Vec<String>, String> {
    let mut capabilities = match operation.get("x-hsm-capabilities") {
        None => Vec::new(),
        Some(Value::Array(values)) if values.len() <= 32 => values
            .iter()
            .map(|value| {
                value
                    .as_str()
                    .map(str::trim)
                    .filter(|value| {
                        !value.is_empty()
                            && value.len() <= 120
                            && !value.chars().any(char::is_control)
                    })
                    .map(str::to_string)
                    .ok_or_else(|| {
                        "capabilities must be printable strings of at most 120 bytes".to_string()
                    })
            })
            .collect::<Result<Vec<_>, _>>()?,
        Some(Value::Array(_)) => return Err("at most 32 capabilities may be declared".into()),
        Some(_) => return Err("must be an array of strings".into()),
    };
    capabilities.extend(
        operation
            .get("tags")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
            .map(str::trim)
            .filter(|value| !value.is_empty() && value.len() <= 120)
            .map(str::to_string),
    );
    capabilities.sort_unstable();
    capabilities.dedup();
    Ok(capabilities)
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
) -> Result<Vec<Operation>, String> {
    let paths = match spec.get("paths").and_then(|p| p.as_object()) {
        Some(p) => p,
        None => return Ok(vec![]),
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
            let operation_name = operation_id.as_deref().unwrap_or(path);
            let capabilities = parse_declared_capabilities(op_obj).map_err(|error| {
                format!("invalid x-hsm-capabilities for operation {operation_name}: {error}")
            })?;
            let cost = parse_declared_cost(op_obj.get("x-hsm-cost")).map_err(|error| {
                format!("invalid x-hsm-cost for operation {operation_name}: {error}")
            })?;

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
                capabilities,
                cost,
            });
        }
    }

    Ok(ops)
}

// ── Credential resolution ─────────────────────────────────────────────────────

async fn verified_company_agent_id(
    pool: &sqlx::PgPool,
    company_id: Uuid,
    actor: &str,
) -> Result<Option<Uuid>, sqlx::Error> {
    let mut tx = pool.begin().await?;
    sqlx::query("SELECT company_set_tenant_context($1)")
        .bind(company_id)
        .execute(&mut *tx)
        .await?;
    let identity =
        super::work_package_governance::principal_identity_ref_tx(&mut tx, company_id, actor)
            .await?;
    tx.commit().await?;
    Ok(identity
        .filter(|(kind, _)| *kind == "company_agent")
        .map(|(_, id)| id))
}

pub(super) async fn native_connector_account_authorized_for_agent(
    pool: &sqlx::PgPool,
    company_id: Uuid,
    account_id: Uuid,
    agent_id: Option<Uuid>,
) -> Result<bool, sqlx::Error> {
    let mut tx = pool.begin().await?;
    sqlx::query("SELECT company_set_tenant_context($1)")
        .bind(company_id)
        .execute(&mut *tx)
        .await?;
    let authorized = sqlx::query_scalar(
        r#"SELECT EXISTS(
               SELECT 1 FROM connector_accounts account
                WHERE account.company_id=$1 AND account.id=$2 AND account.status='active'
                  AND (NOT EXISTS (
                           SELECT 1 FROM company_connector_account_owners owner
                            WHERE owner.company_id=account.company_id AND owner.account_id=account.id
                       )
                       OR EXISTS (
                           SELECT 1
                             FROM company_connector_account_owners owner
                             JOIN company_human_memberships membership
                               ON membership.company_id=owner.company_id AND membership.id=owner.membership_id
                             JOIN human_identities identity ON identity.id=membership.human_identity_id
                             JOIN company_connector_account_agent_grants grant_row
                               ON grant_row.company_id=owner.company_id AND grant_row.account_id=owner.account_id
                            WHERE owner.company_id=account.company_id AND owner.account_id=account.id
                              AND grant_row.agent_id=$3 AND grant_row.status='active'
                              AND membership.status='active' AND identity.status='active'
                       ))
           )"#,
    )
    .bind(company_id)
    .bind(account_id)
    .bind(agent_id)
    .fetch_one(&mut *tx)
    .await?;
    tx.commit().await?;
    Ok(authorized)
}

pub(super) async fn generic_connector_credential_authorized_for_agent(
    pool: &sqlx::PgPool,
    company_id: Uuid,
    credential_key: &str,
    outbound_url: &str,
    agent_id: Option<Uuid>,
) -> Result<bool, sqlx::Error> {
    let Some(origin) = canonical_origin(outbound_url) else {
        return Ok(false);
    };
    let mut tx = pool.begin().await?;
    sqlx::query("SELECT company_set_tenant_context($1)")
        .bind(company_id)
        .execute(&mut *tx)
        .await?;
    let authorized = sqlx::query_scalar(
        r#"SELECT EXISTS(
               SELECT 1 FROM connector_accounts account
                WHERE account.company_id=$1
                  AND (lower(account.provider)=$2 OR lower(account.credential_provider_key)=$2)
                  AND account.status='active'
                  AND account.config_meta->>'connection_source' IS DISTINCT FROM 'native_oauth'
                  AND COALESCE(account.config_meta->'allowed_origins','[]'::jsonb) ? $3
                  AND (NOT EXISTS (
                           SELECT 1 FROM company_connector_account_owners owner
                            WHERE owner.company_id=account.company_id AND owner.account_id=account.id
                       )
                       OR EXISTS (
                           SELECT 1
                             FROM company_connector_account_owners owner
                             JOIN company_human_memberships membership
                               ON membership.company_id=owner.company_id AND membership.id=owner.membership_id
                             JOIN human_identities identity ON identity.id=membership.human_identity_id
                             JOIN company_connector_account_agent_grants grant_row
                               ON grant_row.company_id=owner.company_id AND grant_row.account_id=owner.account_id
                            WHERE owner.company_id=account.company_id AND owner.account_id=account.id
                              AND grant_row.agent_id=$4 AND grant_row.status='active'
                              AND membership.status='active' AND identity.status='active'
                       ))
           )"#,
    )
    .bind(company_id)
    .bind(credential_key)
    .bind(origin)
    .bind(agent_id)
    .fetch_one(&mut *tx)
    .await?;
    tx.commit().await?;
    Ok(authorized)
}

async fn credential_bindings_authorized_for_agent(
    pool: &sqlx::PgPool,
    company_id: Uuid,
    bindings: &[super::credential_bindings::CredentialBinding],
    outbound_url: &str,
    agent_id: Option<Uuid>,
) -> Result<bool, sqlx::Error> {
    for binding in bindings {
        if !generic_connector_credential_authorized_for_agent(
            pool,
            company_id,
            &binding.credential_provider_key,
            outbound_url,
            agent_id,
        )
        .await?
        {
            return Ok(false);
        }
    }
    Ok(true)
}

#[derive(Debug)]
struct NativeOAuthAccountSelection {
    account_id: Uuid,
    provider: String,
    connector_key: String,
    required_scopes: Vec<String>,
}

#[derive(Debug)]
struct ProviderHttpRequest {
    url: String,
    body: serde_json::Map<String, Value>,
    native_account: Option<NativeOAuthAccountSelection>,
}

/// Native catalog contract: connection_source=native_oauth, credential_key is
/// the canonical provider, connector_key identifies the OAuth grant, and
/// required_scopes matches the reviewed descriptor (Notion uses page capabilities).
/// The top-level args.account_id selects a company account, never a provider
/// path/query/body operand. All other OpenAPI entries retain their old contract.
fn provider_http_request(meta: &Value, args: &Value) -> Result<ProviderHttpRequest, &'static str> {
    let native_account = if meta.get("connection_source").and_then(Value::as_str)
        == Some("native_oauth")
    {
        let account_id = args
            .get("account_id")
            .and_then(Value::as_str)
            .and_then(|value| Uuid::parse_str(value).ok())
            .ok_or("native OAuth calls require an explicit UUID account_id")?;
        let provider = meta
            .get("credential_key")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .ok_or("native OAuth catalog entry requires credential_key")?
            .to_ascii_lowercase();
        let connector_key = meta
            .get("connector_key")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .ok_or("native OAuth catalog entry requires connector_key")?
            .to_ascii_lowercase();
        let required_scopes = meta
            .get("required_scopes")
            .and_then(Value::as_array)
            .filter(|scopes| {
                !scopes.is_empty() || (provider == "notion" && connector_key == "notion")
            })
            .ok_or("native OAuth catalog entry requires reviewed required_scopes")?
            .iter()
            .map(|scope| {
                scope
                    .as_str()
                    .filter(|scope| !scope.is_empty() && !scope.chars().any(char::is_whitespace))
                    .map(str::to_string)
                    .ok_or("native OAuth required_scopes must contain nonempty scope strings")
            })
            .collect::<Result<Vec<_>, _>>()?;
        match meta.get("auth_scheme") {
            None => {}
            Some(Value::String(scheme)) if scheme == "bearer" => {}
            _ => return Err("native OAuth catalog entries require bearer authentication"),
        }
        if meta
            .get("path")
            .and_then(Value::as_str)
            .unwrap_or("")
            .contains("{account_id}")
        {
            return Err("native OAuth account_id cannot be a provider path parameter");
        }
        let spec = super::account_connectors::connector(&connector_key)
            .ok_or("Unreviewed native account connector")?;
        if spec.account_provider != provider
            || meta["base_url"].as_str() != Some(spec.base_url)
            || meta.get("method").and_then(Value::as_str).unwrap_or("GET") != "GET"
            || required_scopes.len() != spec.scopes.len()
            || required_scopes
                .iter()
                .any(|s| !spec.scopes.contains(&s.as_str()))
            || !super::account_connectors::tools(spec)
                .iter()
                .any(|tool| Some(tool.path) == meta["path"].as_str())
        {
            return Err("Native account request differs from the reviewed provider tools");
        }
        Some(NativeOAuthAccountSelection {
            account_id,
            provider,
            connector_key,
            required_scopes,
        })
    } else {
        None
    };

    let parameter_names = |key: &str| -> Vec<&str> {
        meta.get(key)
            .and_then(Value::as_array)
            .map(|names| names.iter().filter_map(Value::as_str).collect())
            .unwrap_or_default()
    };
    let path_params = parameter_names("path_params");
    let query_params = parameter_names("query_params");
    let mut path = meta
        .get("path")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string();
    let mut query_parts = Vec::new();
    let mut body = serde_json::Map::new();
    if let Some(obj) = args.as_object() {
        for (key, value) in obj {
            if key == "idempotency_key" || (native_account.is_some() && key == "account_id") {
                continue;
            }
            let placeholder = format!("{{{key}}}");
            if path.contains(&placeholder) {
                let value = value
                    .as_str()
                    .map(str::to_string)
                    .unwrap_or_else(|| value.to_string());
                path = path.replace(&placeholder, &percent_encode(&value));
            } else if query_params.contains(&key.as_str()) {
                let value = value
                    .as_str()
                    .map(str::to_string)
                    .unwrap_or_else(|| value.to_string());
                query_parts.push(format!(
                    "{}={}",
                    percent_encode(key),
                    percent_encode(&value)
                ));
            } else if !path_params.contains(&key.as_str()) {
                body.insert(key.clone(), value.clone());
            }
        }
    }
    let base_url = meta.get("base_url").and_then(Value::as_str).unwrap_or("");
    let mut url = format!("{}{}", base_url.trim_end_matches('/'), path);
    if !query_parts.is_empty() {
        url = format!("{}?{}", url, query_parts.join("&"));
    }
    Ok(ProviderHttpRequest {
        url,
        body,
        native_account,
    })
}

#[cfg(test)]
mod native_oauth_request_tests {
    use super::*;

    const ACCOUNT_ID: &str = "d2a90991-bd48-48f3-b6ac-a2d62fe98897";

    #[test]
    fn reviewed_notion_and_stripe_reads_keep_account_selection_scoped() {
        for key in ["notion", "stripe"] {
            let spec = super::super::account_connectors::connector(key).unwrap();
            for tool in super::super::account_connectors::tools(spec) {
                let meta = json!({"connection_source":"native_oauth", "credential_key":key,
                    "connector_key":key,"required_scopes":spec.scopes,"base_url":spec.base_url,
                    "path":tool.path,"method":"GET","auth_scheme":"bearer"});
                assert!(
                    provider_http_request(&meta, &json!({"account_id":ACCOUNT_ID})).is_ok(),
                    "reviewed {key} read must be accepted"
                );
                for (field, value) in [
                    ("method", json!("POST")),
                    ("path", json!("/accounts/another_account")),
                    ("base_url", json!("https://other.example")),
                ] {
                    let mut altered = meta.clone();
                    altered[field] = value;
                    assert!(
                        provider_http_request(&altered, &json!({"account_id":ACCOUNT_ID})).is_err(),
                        "must not redirect {key} authority through {field}"
                    );
                }
            }
        }
    }

    fn native_meta() -> Value {
        json!({
            "connection_source":"native_oauth", "credential_key":"microsoft_graph",
            "connector_key":"microsoft_365_mail", "required_scopes":["User.Read", "Mail.Read"],
            "base_url":"https://graph.microsoft.com/v1.0", "path":"/me/messages",
            "auth_scheme":"bearer"
        })
    }

    #[test]
    fn native_oauth_request_requires_an_explicit_uuid() {
        for args in [
            json!({}),
            json!({"account_id":null}),
            json!({"account_id":7}),
            json!({"account_id":"primary"}),
        ] {
            assert_eq!(
                provider_http_request(&native_meta(), &args).unwrap_err(),
                "native OAuth calls require an explicit UUID account_id",
                "invalid selection must not fall back to another account: {args}"
            );
        }
    }

    #[test]
    fn native_oauth_request_requires_a_complete_bearer_contract() {
        for (key, invalid) in [
            ("credential_key", json!("")),
            ("connector_key", Value::Null),
            ("required_scopes", Value::Null),
            ("required_scopes", json!([])),
            ("required_scopes", json!(["Mail.Read", 7])),
            ("required_scopes", json!(["User.Read Mail.Read"])),
            ("auth_scheme", Value::Null),
            ("auth_scheme", json!("none")),
            ("auth_scheme", json!("api_key_query")),
        ] {
            let mut meta = native_meta();
            meta[key] = invalid;
            assert!(
                provider_http_request(&meta, &json!({"account_id":ACCOUNT_ID})).is_err(),
                "invalid native catalog contract must be refused: {meta}"
            );
        }
    }

    #[test]
    fn native_oauth_request_omits_account_id_from_query_and_body() {
        // Both declared query parameters and undeclared body fields used to
        // receive every argument. Neither may receive the native selector.
        for query_params in [json!(["q", "account_id"]), json!(["q"])] {
            let mut meta = native_meta();
            meta["path"] = json!("/me/messages/{message_id}");
            meta["query_params"] = query_params;
            let request = provider_http_request(
                &meta,
                &json!({
                    "account_id":ACCOUNT_ID, "message_id":"message/1", "q":"a b",
                    "subject":"hello", "idempotency_key":"call-1"
                }),
            )
            .unwrap();
            assert_eq!(
                request.url,
                "https://graph.microsoft.com/v1.0/me/messages/message%2F1?q=a%20b"
            );
            assert_eq!(Value::Object(request.body), json!({"subject":"hello"}));
        }
    }

    #[test]
    fn native_oauth_request_refuses_account_id_as_a_provider_path_parameter() {
        let mut meta = native_meta();
        meta["path"] = json!("/users/{account_id}/messages");
        assert_eq!(
            provider_http_request(&meta, &json!({"account_id":ACCOUNT_ID})).unwrap_err(),
            "native OAuth account_id cannot be a provider path parameter"
        );
    }

    #[test]
    fn generic_openapi_request_keeps_account_id_as_a_provider_argument() {
        for (path, query_params, expected_url, expected_body) in [
            (
                "/accounts/{account_id}",
                json!([]),
                "https://api.example.com/accounts/external%2F1",
                json!({}),
            ),
            (
                "/accounts",
                json!(["account_id"]),
                "https://api.example.com/accounts?account_id=external%2F1",
                json!({}),
            ),
            (
                "/accounts",
                json!([]),
                "https://api.example.com/accounts",
                json!({"account_id":"external/1"}),
            ),
        ] {
            let request = provider_http_request(
                &json!({
                    "connection_source":"openapi", "required_scopes":null,
                    "base_url":"https://api.example.com/", "path":path, "query_params":query_params
                }),
                &json!({"account_id":"external/1", "idempotency_key":"call-1"}),
            )
            .unwrap();
            assert_eq!(request.url, expected_url);
            assert_eq!(Value::Object(request.body), expected_body);
            assert!(request.native_account.is_none());
        }
    }
}

// No Debug/Serialize: this is a brokered token, never public execution metadata.
struct NativeOAuthCredential {
    access_token: String,
    stripe_account: Option<String>,
    observed_updated_at: chrono::DateTime<chrono::Utc>,
}

async fn resolve_native_oauth_credential(
    pool: &sqlx::PgPool,
    company_id: Uuid,
    selected: &NativeOAuthAccountSelection,
    outbound_url: &str,
    agent_id: Option<Uuid>,
) -> Result<Option<NativeOAuthCredential>, super::credential_service::CredentialError> {
    // No secrets are read until the selected account passes every predicate.
    // In particular, a provider alias or a newer account can never substitute
    // for this UUID. Refreshing/failed/reconsent/unknown states fail closed;
    // get_access_token may initiate its usual refresh from an eligible `ok` row.
    // Registry precedence matches connector_oauth::registered_service: a
    // company override wins over the platform row, including a disabled row.
    if is_safe_url(outbound_url).is_err() {
        return Ok(None);
    }
    let Some(origin) =
        canonical_origin(outbound_url).filter(|origin| origin.starts_with("https://"))
    else {
        return Ok(None);
    };
    let mut tx = pool.begin().await?;
    sqlx::query("SELECT company_set_tenant_context($1)")
        .bind(company_id)
        .execute(&mut *tx)
        .await?;
    let account: Option<(Uuid, chrono::DateTime<chrono::Utc>, String)> = sqlx::query_as(
        r#"SELECT id, updated_at, account_ref FROM connector_accounts
           WHERE id=$1 AND company_id=$2 AND lower(provider)=$3
             AND connector_key=$4 AND status='active' AND token_refresh_status='ok'
             AND config_meta->>'connection_source'='native_oauth'
             AND jsonb_typeof(scopes)='array' AND scopes @> $5::jsonb
             AND jsonb_typeof(config_meta->'allowed_origins')='array'
             AND (config_meta->'allowed_origins') ? $6
             AND (NOT EXISTS (
                      SELECT 1 FROM company_connector_account_owners owner
                       WHERE owner.company_id=connector_accounts.company_id
                         AND owner.account_id=connector_accounts.id
                  )
                  OR EXISTS (
                      SELECT 1
                        FROM company_connector_account_owners owner
                        JOIN company_human_memberships membership
                          ON membership.company_id=owner.company_id AND membership.id=owner.membership_id
                        JOIN human_identities identity ON identity.id=membership.human_identity_id
                        JOIN company_connector_account_agent_grants grant_row
                          ON grant_row.company_id=owner.company_id AND grant_row.account_id=owner.account_id
                       WHERE owner.company_id=connector_accounts.company_id
                         AND owner.account_id=connector_accounts.id
                         AND grant_row.agent_id=$7 AND grant_row.status='active'
                         AND membership.status='active' AND identity.status='active'
                  ))
             AND NOT EXISTS (
                 SELECT 1 FROM (
                     SELECT provider_key, auth_mode, status FROM company_mcp_connectors
                      WHERE connector_key=$4 AND (company_id=$2 OR company_id IS NULL)
                      ORDER BY (company_id IS NOT NULL) DESC LIMIT 1
                 ) effective
                 WHERE effective.provider_key IS DISTINCT FROM $3
                    OR effective.auth_mode IS DISTINCT FROM 'oauth2'
                    OR effective.status IS DISTINCT FROM 'available'
             )"#,
    )
    .bind(selected.account_id)
    .bind(company_id)
    .bind(&selected.provider)
    .bind(&selected.connector_key)
    .bind(SqlxJson(json!(selected.required_scopes)))
    .bind(origin)
    .bind(agent_id)
    .fetch_optional(&mut *tx)
    .await?;
    tx.commit().await?;
    let Some((account_id, _, account_ref)) = account else {
        return Ok(None);
    };
    let stripe_account = if selected.provider == "stripe" {
        let Some(id) = account_ref
            .strip_prefix("oauth:stripe:")
            .filter(|id| super::connector_oauth::valid_stripe_account(id))
        else {
            return Ok(None);
        };
        Some(id.to_owned())
    } else {
        None
    };
    match super::credential_service::get_access_token_versioned(pool, account_id).await {
        Ok(access_token) => Ok(Some(NativeOAuthCredential {
            access_token: access_token.value,
            stripe_account,
            observed_updated_at: access_token.updated_at,
        })),
        Err(
            super::credential_service::CredentialError::NotFound
            | super::credential_service::CredentialError::NoToken
            | super::credential_service::CredentialError::NeedsReconsent,
        ) => Ok(None),
        Err(error) => Err(error),
    }
}

async fn mark_native_oauth_reconsent(
    pool: &sqlx::PgPool,
    company_id: Uuid,
    account_id: Uuid,
    observed_updated_at: chrono::DateTime<chrono::Utc>,
) -> Result<bool, sqlx::Error> {
    let updated = sqlx::query(
        r#"UPDATE connector_accounts
              SET token_refresh_status='needs_reconsent', last_failure_at=now(),
                  last_error='provider HTTP 401; reconnect required', updated_at=now()
            WHERE id=$1 AND company_id=$2 AND updated_at=$3
              AND status='active' AND token_refresh_status='ok'
              AND config_meta->>'connection_source'='native_oauth'"#,
    )
    .bind(account_id)
    .bind(company_id)
    .bind(observed_updated_at)
    .execute(pool)
    .await?;
    Ok(updated.rows_affected() == 1)
}

async fn record_native_oauth_access_result(
    pool: &sqlx::PgPool,
    company_id: Uuid,
    account_id: Uuid,
    observed_updated_at: chrono::DateTime<chrono::Utc>,
    method: &str,
    http_status: u16,
) -> Result<bool, sqlx::Error> {
    let succeeded = method == "GET" && (200..300).contains(&http_status);
    if !succeeded && http_status != 403 {
        // In particular, an inaccessible/missing document (404) does not
        // revoke the account or replace its last access evidence.
        return Ok(false);
    }
    let updated = sqlx::query(
        r#"UPDATE connector_accounts
              SET last_success_at=CASE WHEN $4 THEN now() ELSE last_success_at END,
                  last_failure_at=CASE WHEN $4 THEN last_failure_at ELSE now() END,
                  last_error=CASE WHEN $4 THEN NULL ELSE 'Provider denied this request; check account permissions.' END,
                  updated_at=now()
            WHERE id=$1 AND company_id=$2 AND updated_at=$3
              AND status='active' AND token_refresh_status='ok'
              AND config_meta->>'connection_source'='native_oauth'"#,
    )
    .bind(account_id)
    .bind(company_id)
    .bind(observed_updated_at)
    .bind(succeeded)
    .execute(pool)
    .await?;
    Ok(updated.rows_affected() == 1)
}

pub(super) async fn resolve_credential(
    pool: &sqlx::PgPool,
    company_id: Uuid,
    credential_key: &str,
    outbound_url: &str,
    agent_id: Option<Uuid>,
) -> Result<Option<String>, super::credential_service::CredentialError> {
    // Company-scoped connector vault only. `credential_key` is caller supplied,
    // so it must never be interpreted as a process environment variable name.
    let Some(origin) = canonical_origin(outbound_url) else {
        return Ok(None);
    };
    let mut tx = pool.begin().await?;
    sqlx::query("SELECT company_set_tenant_context($1)")
        .bind(company_id)
        .execute(&mut *tx)
        .await?;
    let account_id: Option<Uuid> = sqlx::query_scalar(
        r#"SELECT id FROM connector_accounts
           WHERE company_id = $1
             AND (lower(provider) = $2 OR lower(credential_provider_key) = $2)
             AND status = 'active'
             AND config_meta->>'connection_source' IS DISTINCT FROM 'native_oauth'
             AND COALESCE(config_meta->'allowed_origins', '[]'::jsonb) ? $3
             AND (NOT EXISTS (
                      SELECT 1 FROM company_connector_account_owners owner
                       WHERE owner.company_id=connector_accounts.company_id
                         AND owner.account_id=connector_accounts.id
                  )
                  OR EXISTS (
                      SELECT 1
                        FROM company_connector_account_owners owner
                        JOIN company_human_memberships membership
                          ON membership.company_id=owner.company_id AND membership.id=owner.membership_id
                        JOIN human_identities identity ON identity.id=membership.human_identity_id
                        JOIN company_connector_account_agent_grants grant_row
                          ON grant_row.company_id=owner.company_id AND grant_row.account_id=owner.account_id
                       WHERE owner.company_id=connector_accounts.company_id
                         AND owner.account_id=connector_accounts.id
                         AND grant_row.agent_id=$4 AND grant_row.status='active'
                         AND membership.status='active' AND identity.status='active'
                  ))
           ORDER BY updated_at DESC
           LIMIT 1"#,
    )
    .bind(company_id)
    .bind(credential_key)
    .bind(origin)
    .bind(agent_id)
    .fetch_optional(&mut *tx)
    .await?;
    tx.commit().await?;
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
pub(super) mod security_tests {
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

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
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
            None,
        )
        .await;

        std::env::remove_var("HSM_COMPANY_API_BEARER_TOKEN");
        assert_eq!(resolved.unwrap(), None);
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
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
        let resolved = resolve_credential(&pool, a, "billing", "https://api.example.com/v1", None)
            .await
            .unwrap();
        assert_eq!(resolved.as_deref(), Some("token-a"));
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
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
        let resolved = resolve_credential(
            &pool,
            company_id,
            "billing",
            "https://api.example.com/v1",
            None,
        )
        .await
        .unwrap();
        assert_eq!(resolved, None);
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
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

        let error = resolve_credential(
            &pool,
            company_id,
            "billing",
            "https://api.example.com/v1",
            None,
        )
        .await
        .expect_err("credential database failure must not become missing authentication");

        assert!(error.to_string().contains("credential_provider_key"));
    }

    fn native_test_meta() -> Value {
        json!({
            "source_kind":"openapi_http", "connection_source":"native_oauth",
            "credential_key":"microsoft_graph", "connector_key":"microsoft_365_mail",
            "required_scopes":["User.Read","Mail.Read"], "auth_scheme":"bearer",
            "base_url":"https://graph.microsoft.com/v1.0", "path":"/me/messages", "method":"GET"
        })
    }

    pub(in crate::company_os) struct ExecutorLeaseFixture {
        pub(in crate::company_os) context:
            super::super::worker_environment_lease::WorkerEnvironmentLeaseContext,
        _workspace: tempfile::TempDir,
    }

    pub(in crate::company_os) async fn executor_lease_fixture(
        pool: &sqlx::PgPool,
        company_id: Uuid,
        company_agent_id: Uuid,
        task_id: Uuid,
        tool_keys: &[String],
    ) -> ExecutorLeaseFixture {
        let dispatch_generation = Uuid::new_v4();
        let run_id: Uuid = sqlx::query_scalar(
            r#"INSERT INTO agent_runs(
               company_id,task_id,company_agent_id,external_system,status,
               native_session_id,worker_lease_generation,
               worker_lease_expires_at,worker_lease_heartbeat_at,meta
           ) VALUES(
               $1,$2,$3,'hsm','running',$2::uuid::text,$4,
               clock_timestamp()+interval '1 hour',clock_timestamp(),
               jsonb_build_object('dispatch_generation',$4::text)
           ) RETURNING id"#,
        )
        .bind(company_id)
        .bind(task_id)
        .bind(company_agent_id)
        .bind(dispatch_generation)
        .fetch_one(pool)
        .await
        .expect("seed native OAuth worker run");

        let mut owner = super::super::worker_environment_lease::LeaseOwner {
            company_id,
            company_agent_id,
            task_id,
            run_id,
            dispatch_generation,
            lease_id: None,
        };
        let digest =
            super::super::worker_environment_lease::canonical_tool_allowlist_digest(tool_keys);
        let lease_id = super::super::worker_environment_lease::acquire(
            pool,
            &owner,
            &digest,
            "native-oauth-refusal-test-v1",
        )
        .await
        .expect("acquire exact native OAuth worker lease");
        owner.lease_id = Some(lease_id);
        super::super::worker_environment_lease::set_tool_grants(pool, &owner, tool_keys)
            .await
            .expect("install immutable native OAuth Executor grants");

        // Test-only activation: real activation provisions three external
        // resources. The acquire and grant contracts above remain production
        // seams; this single projection fixture avoids creating a browser.
        let mut activation_tx =
            company_os_core::database::begin_tenant_transaction(pool, company_id)
                .await
                .expect("begin native OAuth fixture activation");
        sqlx::query("SET LOCAL ROLE hsm_company_migration_owner")
            .execute(&mut *activation_tx)
            .await
            .expect("enter guarded lease fixture role");
        sqlx::query(
            "UPDATE company_worker_environment_leases SET state='active' \
         WHERE company_id=$1 AND lease_id=$2 AND state='provisioning'",
        )
        .bind(company_id)
        .bind(lease_id)
        .execute(&mut *activation_tx)
        .await
        .expect("activate resource-free native OAuth fixture lease");
        activation_tx
            .commit()
            .await
            .expect("commit native OAuth fixture activation");

        let workspace = tempfile::tempdir().expect("create native OAuth worker workspace");
        let workspace_root = workspace
            .path()
            .canonicalize()
            .expect("canonical native OAuth worker workspace");
        ExecutorLeaseFixture {
            context: super::super::worker_environment_lease::WorkerEnvironmentLeaseContext {
                pool: pool.clone(),
                owner,
                workspace_root,
            },
            _workspace: workspace,
        }
    }

    async fn native_test_company(pool: &sqlx::PgPool) -> Uuid {
        sqlx::query_scalar("INSERT INTO companies(slug,display_name) VALUES($1,'Native OAuth execution test') RETURNING id")
            .bind(format!("native-oauth-{}", Uuid::new_v4())).fetch_one(pool).await.unwrap()
    }

    async fn native_test_account(pool: &sqlx::PgPool, company_id: Uuid, token: &str) -> Uuid {
        sqlx::query_scalar(
            r#"INSERT INTO connector_accounts
               (company_id,provider,account_ref,connector_key,status,token_refresh_status,scopes,
                config_meta,auth_state,token_expires_at)
               VALUES($1,'microsoft_graph',$2,'microsoft_365_mail','active','ok',
                      '["User.Read","Mail.Read"]'::jsonb,
                      '{"connection_source":"native_oauth","allowed_origins":["https://graph.microsoft.com:443"]}'::jsonb,
                      $3,now()+interval '1 hour') RETURNING id"#,
        ).bind(company_id).bind(format!("oauth:microsoft_365_mail:{}",Uuid::new_v4()))
            .bind(SqlxJson(json!({"access_token":token}))).fetch_one(pool).await.unwrap()
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn native_oauth_selects_exact_account_and_generic_lookup_excludes_native_accounts(
        pool: sqlx::PgPool,
    ) {
        let company_id = native_test_company(&pool).await;
        let selected_id = native_test_account(&pool, company_id, "selected-token").await;
        let other_id = native_test_account(&pool, company_id, "other-token").await;
        sqlx::query("UPDATE connector_accounts SET updated_at=now()-interval '1 day' WHERE id=$1")
            .bind(selected_id)
            .execute(&pool)
            .await
            .unwrap();
        let selected =
            provider_http_request(&native_test_meta(), &json!({"account_id":selected_id}))
                .unwrap()
                .native_account
                .unwrap();
        let url = "https://graph.microsoft.com/v1.0/me/messages";
        let credential = resolve_native_oauth_credential(&pool, company_id, &selected, url, None)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(
            credential.access_token, "selected-token",
            "a newer native account must not replace the requested account"
        );
        assert_eq!(
            resolve_credential(&pool, company_id, "microsoft_graph", url, None)
                .await
                .unwrap(),
            None,
            "generic catalog tools cannot implicitly use either native mailbox"
        );

        // A genuinely generic credential remains usable even with newer native
        // accounts for the same provider and allowed host.
        sqlx::query("UPDATE connector_accounts SET config_meta=config_meta-'connection_source',updated_at=now()-interval '2 days' WHERE id=$1")
            .bind(other_id).execute(&pool).await.unwrap();
        assert_eq!(
            resolve_credential(&pool, company_id, "microsoft_graph", url, None)
                .await
                .unwrap()
                .as_deref(),
            Some("other-token")
        );
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn native_oauth_call_refusals_are_receipted_before_provider_io(pool: sqlx::PgPool) {
        let company_id = native_test_company(&pool).await;
        let other_company = native_test_company(&pool).await;
        let selected_id = native_test_account(&pool, company_id, "never-read-token").await;
        let foreign_id = native_test_account(&pool, other_company, "foreign-token").await;
        // An eligible alternative is deliberately present: every refusal must
        // occur without taking the generic latest-account fallback.
        native_test_account(&pool, company_id, "must-not-fallback-token").await;
        let principal_id: Uuid = sqlx::query_scalar("INSERT INTO company_agents(company_id,name,role,status) VALUES($1,'native-owner','owner','active') RETURNING id")
            .bind(company_id).fetch_one(&pool).await.unwrap();
        let grantor: Uuid = sqlx::query_scalar("INSERT INTO company_agents(company_id,name,role,status) VALUES($1,'native-delegation-root','admin','active') RETURNING id")
            .bind(company_id).fetch_one(&pool).await.unwrap();
        sqlx::query("INSERT INTO company_delegations(company_id,grantor,grantee,action_scope,expires_at,grantor_kind,grantor_id,grantee_kind,grantee_id) VALUES($1,'native-delegation-root','native-owner',$2,now()+interval '1 hour','company_agent',$3,'company_agent',$4)")
            .bind(company_id).bind(super::super::work_package_governance::SCOPE_OPENAPI)
            .bind(grantor).bind(principal_id).execute(&pool).await.unwrap();
        let raw = format!("hsmp_{}_test", Uuid::new_v4());
        sqlx::query("INSERT INTO company_principal_tokens(company_id,principal,token_hash,created_by,principal_kind,principal_id) VALUES($1,'native-owner',$2,'native-owner','company_agent',$3)")
            .bind(company_id).bind(super::super::work_package_governance::hash_principal_token(&raw))
            .bind(principal_id).execute(&pool).await.unwrap();
        let mut headers = HeaderMap::new();
        headers.insert(
            super::super::work_package_governance::PRINCIPAL_TOKEN_HEADER,
            raw.parse().unwrap(),
        );
        let admission = super::super::http_api::VerifiedMutationAdmission {
            company_id,
            actor: "native-owner".into(),
            platform_authority: false,
        };
        let cases = [
            (
                "missing",
                json!({}),
                json!({}),
                json!({}),
                StatusCode::BAD_REQUEST,
            ),
            (
                "invalid",
                json!({"account_id":"primary"}),
                json!({}),
                json!({}),
                StatusCode::BAD_REQUEST,
            ),
            (
                "unknown",
                json!({"account_id":Uuid::nil()}),
                json!({}),
                json!({}),
                StatusCode::FORBIDDEN,
            ),
            (
                "foreign",
                json!({"account_id":foreign_id}),
                json!({}),
                json!({}),
                StatusCode::FORBIDDEN,
            ),
            (
                "provider_alias",
                json!({"account_id":selected_id}),
                json!({"provider":"gmail"}),
                json!({}),
                StatusCode::UNAUTHORIZED,
            ),
            (
                "connector",
                json!({"account_id":selected_id}),
                json!({"connector_key":"google_drive"}),
                json!({}),
                StatusCode::UNAUTHORIZED,
            ),
            (
                "configured",
                json!({"account_id":selected_id}),
                json!({"status":"configured"}),
                json!({}),
                StatusCode::FORBIDDEN,
            ),
            (
                "inactive",
                json!({"account_id":selected_id}),
                json!({"status":"disabled"}),
                json!({}),
                StatusCode::FORBIDDEN,
            ),
            (
                "failed",
                json!({"account_id":selected_id}),
                json!({"token_refresh_status":"failed"}),
                json!({}),
                StatusCode::UNAUTHORIZED,
            ),
            (
                "refreshing",
                json!({"account_id":selected_id}),
                json!({"token_refresh_status":"refreshing"}),
                json!({}),
                StatusCode::UNAUTHORIZED,
            ),
            (
                "reconsent",
                json!({"account_id":selected_id}),
                json!({"token_refresh_status":"needs_reconsent"}),
                json!({}),
                StatusCode::UNAUTHORIZED,
            ),
            (
                "scopes",
                json!({"account_id":selected_id}),
                json!({"scopes":["User.Read","mail.read"]}),
                json!({}),
                StatusCode::UNAUTHORIZED,
            ),
            (
                "origin",
                json!({"account_id":selected_id}),
                json!({"allowed_origins":["https://graph.microsoft.com:8443"]}),
                json!({}),
                StatusCode::UNAUTHORIZED,
            ),
            (
                "origin_object",
                json!({"account_id":selected_id}),
                json!({"allowed_origins":{"https://graph.microsoft.com:443":true}}),
                json!({}),
                StatusCode::UNAUTHORIZED,
            ),
            (
                "http",
                json!({"account_id":selected_id}),
                json!({}),
                json!({"base_url":"http://graph.microsoft.com/v1.0"}),
                StatusCode::BAD_REQUEST,
            ),
            (
                "userinfo",
                json!({"account_id":selected_id}),
                json!({}),
                json!({"base_url":"https://user:pass@graph.microsoft.com/v1.0"}),
                StatusCode::BAD_REQUEST,
            ),
            (
                "registry_disabled",
                json!({"account_id":selected_id}),
                json!({}),
                json!({}),
                StatusCode::UNAUTHORIZED,
            ),
        ];
        for (name, _, _, meta_patch, _) in &cases {
            let mut meta = native_test_meta();
            meta.as_object_mut()
                .expect("native test metadata object")
                .extend(
                    meta_patch
                        .as_object()
                        .expect("native metadata patch object")
                        .clone(),
                );
            let tool_key = format!("native_oauth_refusal_{name}");
            sqlx::query(
                "INSERT INTO company_tool_catalog( \
             company_id,tool_key,display_name,schema,meta,active \
         ) VALUES($1,$2,$2,'{}'::jsonb,$3,true)",
            )
            .bind(company_id)
            .bind(&tool_key)
            .bind(SqlxJson(meta))
            .execute(&pool)
            .await
            .expect("seed native OAuth governed tool");
        }
        let admitted_tool_keys = cases
            .iter()
            .map(|(name, _, _, _, _)| format!("native_oauth_refusal_{name}"))
            .collect::<Vec<_>>();
        let task_id: Uuid = sqlx::query_scalar(
            "INSERT INTO tasks(company_id,title,display_number,owner_persona) \
         VALUES($1,'native OAuth governed refusal fixture',1,'native-owner') RETURNING id",
        )
        .bind(company_id)
        .fetch_one(&pool)
        .await
        .expect("seed native OAuth worker task");
        let worker_fixture = executor_lease_fixture(
            &pool,
            company_id,
            principal_id,
            task_id,
            &admitted_tool_keys,
        )
        .await;

        for (name, mut args, account_patch, _meta_patch, expected_status) in cases {
            if name == "registry_disabled" {
                sqlx::query("INSERT INTO company_mcp_connectors(connector_key,label,provider_key,auth_mode,builtin,status) VALUES('microsoft_365_mail','Outlook','microsoft_graph','oauth2',true,'available') ON CONFLICT DO NOTHING")
                    .execute(&pool).await.unwrap();
                sqlx::query("INSERT INTO company_mcp_connectors(company_id,connector_key,label,provider_key,auth_mode,status,endpoint_url) VALUES($1,'microsoft_365_mail','Disabled Outlook','microsoft_graph','oauth2','disabled','https://graph.microsoft.com/v1.0')")
                    .bind(company_id).execute(&pool).await.unwrap();
            }
            let mut account = json!({"provider":"microsoft_graph","connector_key":"microsoft_365_mail",
                "status":"active","token_refresh_status":"ok","scopes":["User.Read","Mail.Read"],
                "allowed_origins":["https://graph.microsoft.com:443"]});
            account
                .as_object_mut()
                .unwrap()
                .extend(account_patch.as_object().unwrap().clone());
            // Account identity is immutable: each refusal case gets its own
            // account rather than rewriting an already provisioned identity.
            let case_account_id: Uuid = sqlx::query_scalar(
                "INSERT INTO connector_accounts(company_id,provider,account_ref,credential_provider_key,connector_key,status,token_refresh_status,scopes,config_meta,auth_state,token_expires_at) \
                 VALUES($1,$2,$3,'microsoft_graph',$4,$5,$6,$7,jsonb_build_object('connection_source','native_oauth','allowed_origins',$8::jsonb),$9,now()+interval '1 hour') RETURNING id",
            )
            .bind(company_id)
            .bind(account["provider"].as_str().unwrap())
            .bind(format!("oauth:refusal:{name}:{}", Uuid::new_v4()))
            .bind(account["connector_key"].as_str().unwrap())
            .bind(account["status"].as_str().unwrap())
            .bind(account["token_refresh_status"].as_str().unwrap())
            .bind(SqlxJson(account["scopes"].clone()))
            .bind(SqlxJson(account["allowed_origins"].clone()))
            .bind(SqlxJson(json!({"access_token":"never-read-token"})))
            .fetch_one(&pool)
            .await
            .expect("seed immutable account for this refusal case");
            if args.get("account_id") == Some(&json!(selected_id)) {
                args["account_id"] = json!(case_account_id);
            }
            let tool_key = format!("native_oauth_refusal_{name}");
            let (status, body) = super::super::worker_environment_lease::with_context(
                worker_fixture.context.clone(),
                execute_governed_http_tool(
                    &pool,
                    &headers,
                    &admission,
                    company_id,
                    &tool_key,
                    args.clone(),
                    json!({}),
                    None,
                ),
            )
            .await
            .expect_err("ineligible native request must stop before provider I/O");
            assert_eq!(
                status, expected_status,
                "wrong refusal for {name}: {}",
                body.0
            );
            if matches!(name, "http" | "userinfo") {
                // Native requests must match the reviewed provider descriptor
                // before they reach the outbound HTTPS and SSRF checks.
                assert_eq!(
                    body.0,
                    json!({"error":"Native account request differs from the reviewed provider tools"}),
                    "altered provider authority was not rejected for {name}"
                );
            }
            if matches!(name, "unknown" | "foreign" | "configured" | "inactive") {
                assert_eq!(
                    body.0,
                    json!({"error":"connector account is not available to this agent"}),
                    "availability refusal changed for {name}"
                );
            }
            let (execution_id,execution_status,recorded_args): (Uuid,String,Value) = sqlx::query_as("SELECT id,status,args FROM company_tool_executions WHERE company_id=$1 AND tool_key=$2")
                .bind(company_id).bind(&tool_key).fetch_one(&pool).await.unwrap();
            assert_eq!(
                execution_status, "error",
                "prepared effect left unsettled for {name}"
            );
            assert_eq!(
                recorded_args.get("account_id"),
                args.get("account_id"),
                "account selection must remain in execution evidence for {name}"
            );
            let receipt: bool = sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM governance_events WHERE company_id=$1 AND action='authored_tool_effect_rejected' AND subject_id=$2 AND payload->>'dispatch_attempted'='false')")
                .bind(company_id).bind(execution_id.to_string()).fetch_one(&pool).await.unwrap();
            assert!(receipt, "missing refusal receipt for {name}");
        }
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn native_oauth_reconsent_does_not_invalidate_a_newer_connection(pool: sqlx::PgPool) {
        let company_id = native_test_company(&pool).await;
        let account_id = native_test_account(&pool, company_id, "old-token").await;
        let old_version =
            sqlx::query_scalar("SELECT updated_at FROM connector_accounts WHERE id=$1")
                .bind(account_id)
                .fetch_one(&pool)
                .await
                .unwrap();
        sqlx::query("UPDATE connector_accounts SET updated_at=updated_at+interval '1 second',auth_state=$2 WHERE id=$1")
            .bind(account_id).bind(SqlxJson(json!({"access_token":"reconnected-token"}))).execute(&pool).await.unwrap();
        assert!(
            !mark_native_oauth_reconsent(&pool, company_id, account_id, old_version)
                .await
                .unwrap(),
            "stale provider 401 cannot invalidate a reconnect"
        );
        let (status, new_version): (String, chrono::DateTime<chrono::Utc>) = sqlx::query_as(
            "SELECT token_refresh_status,updated_at FROM connector_accounts WHERE id=$1",
        )
        .bind(account_id)
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(status, "ok");
        assert!(
            mark_native_oauth_reconsent(&pool, company_id, account_id, new_version)
                .await
                .unwrap()
        );
        let status: String =
            sqlx::query_scalar("SELECT token_refresh_status FROM connector_accounts WHERE id=$1")
                .bind(account_id)
                .fetch_one(&pool)
                .await
                .unwrap();
        assert_eq!(status, "needs_reconsent");
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn native_oauth_read_evidence_preserves_newer_connections_and_document_failures(
        pool: sqlx::PgPool,
    ) {
        let company_id = native_test_company(&pool).await;
        let account_id = native_test_account(&pool, company_id, "read-token").await;
        let version = sqlx::query_scalar("SELECT updated_at FROM connector_accounts WHERE id=$1")
            .bind(account_id)
            .fetch_one(&pool)
            .await
            .unwrap();
        assert!(record_native_oauth_access_result(
            &pool, company_id, account_id, version, "GET", 403
        )
        .await
        .unwrap());
        let denied: Value = sqlx::query_scalar("SELECT jsonb_build_object('success',last_success_at,'failure',last_failure_at,'error',last_error,'refresh',token_refresh_status,'version',updated_at) FROM connector_accounts WHERE id=$1")
            .bind(account_id).fetch_one(&pool).await.unwrap();
        assert!(denied["success"].is_null());
        assert!(!denied["failure"].is_null());
        assert_eq!(
            denied["error"],
            "Provider denied this request; check account permissions."
        );
        assert_eq!(
            denied["refresh"], "ok",
            "403 is a permission failure, not a revoked account"
        );
        let version = sqlx::query_scalar("SELECT updated_at FROM connector_accounts WHERE id=$1")
            .bind(account_id)
            .fetch_one(&pool)
            .await
            .unwrap();
        assert!(!record_native_oauth_access_result(
            &pool, company_id, account_id, version, "GET", 404
        )
        .await
        .unwrap());
        let after_404: Value = sqlx::query_scalar("SELECT jsonb_build_object('success',last_success_at,'failure',last_failure_at,'error',last_error,'refresh',token_refresh_status,'version',updated_at) FROM connector_accounts WHERE id=$1")
            .bind(account_id).fetch_one(&pool).await.unwrap();
        assert_eq!(
            after_404, denied,
            "document 404 must leave account evidence untouched"
        );

        sqlx::query("UPDATE connector_accounts SET updated_at=updated_at+interval '1 second',last_error=NULL WHERE id=$1")
            .bind(account_id).execute(&pool).await.unwrap();
        for status in [200, 403] {
            assert!(
                !record_native_oauth_access_result(
                    &pool, company_id, account_id, version, "GET", status
                )
                .await
                .unwrap(),
                "stale {status} must not overwrite a reconnect"
            );
        }
        let version = sqlx::query_scalar("SELECT updated_at FROM connector_accounts WHERE id=$1")
            .bind(account_id)
            .fetch_one(&pool)
            .await
            .unwrap();
        assert!(
            !record_native_oauth_access_result(&pool, company_id, account_id, version, "POST", 200)
                .await
                .unwrap(),
            "a write is not read-access evidence"
        );
        assert!(record_native_oauth_access_result(
            &pool, company_id, account_id, version, "GET", 200
        )
        .await
        .unwrap());
        let success: Value = sqlx::query_scalar("SELECT jsonb_build_object('success',last_success_at,'error',last_error,'refresh',token_refresh_status) FROM connector_accounts WHERE id=$1")
            .bind(account_id).fetch_one(&pool).await.unwrap();
        assert!(!success["success"].is_null());
        assert!(success["error"].is_null());
        assert_eq!(success["refresh"], "ok");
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
