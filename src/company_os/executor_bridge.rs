//! Executor Bridge — connect Company OS connectors to a local [Executor](https://github.com/tutor-gpt/executor)
//! MCP runtime.
//!
//! Executor runs at `http://127.0.0.1:4788` by default (configurable via `HSM_EXECUTOR_URL`).
//! It speaks the MCP JSON-RPC protocol and manages OAuth flows for Google services
//! (Gmail, Drive, Calendar, Sheets, YouTube, etc.) through its web UI.
//!
//! # How the bridge works
//!
//! 1. **Status probe** — `GET /api/company/connectors/executor/status`
//!    Checks if a local Executor instance is reachable. The UI uses this to decide
//!    whether to show "Connect via Executor" or fall back to manual API-key entry.
//!
//! 2. **OAuth redirect URL** — `GET /api/company/connectors/executor/connect-url`
//!    Returns the Executor web-UI URL the browser should open so the user can complete
//!    the Google OAuth flow for a specific service.  Executor handles scopes, consent, and
//!    token storage; Company OS never sees the raw token.
//!
//! 3. **Sync** — `POST /api/company/companies/:company_id/connectors/executor/sync`
//!    Calls Executor's `tools/list` MCP endpoint, groups the discovered tools by namespace
//!    prefix (e.g. `gmail_api`, `google_drive`), and upserts one `connector_accounts` row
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
//! | `gmail_api`          | `gmail`                 |
//! | `google_drive`       | `google_drive`          |
//! | `google_calendar`    | `google_calendar`       |
//! | `google_sheets`      | `google_sheets`         |
//! | `youtube`            | `youtube`               |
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
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sqlx::types::Json as SqlxJson;
use std::collections::HashMap;
use uuid::Uuid;

use crate::console::ConsoleState;

use super::no_db;

// ── Configuration ─────────────────────────────────────────────────────────────

fn executor_base_url() -> String {
    std::env::var("HSM_EXECUTOR_URL")
        .unwrap_or_else(|_| "http://127.0.0.1:4788".to_string())
        .trim_end_matches('/')
        .to_string()
}

fn executor_mcp_endpoint() -> String {
    format!("{}/mcp", executor_base_url())
}

// ── Namespace → provider_key ──────────────────────────────────────────────────

fn namespace_to_provider(namespace: &str) -> &str {
    match namespace {
        "gmail_api" | "gmail" => "gmail",
        "google_drive" => "google_drive",
        "google_calendar" => "google_calendar",
        "google_sheets" => "google_sheets",
        "google_docs" => "google_docs",
        "google_slides" => "google_slides",
        "google_analytics" => "google_analytics",
        "google_ads" => "google_ads",
        "youtube" | "youtube_data" => "youtube",
        other => other,
    }
}

fn namespace_to_label(namespace: &str) -> &str {
    match namespace {
        "gmail_api" | "gmail" => "Gmail",
        "google_drive" => "Google Drive",
        "google_calendar" => "Google Calendar",
        "google_sheets" => "Google Sheets",
        "google_docs" => "Google Docs",
        "google_slides" => "Google Slides",
        "google_analytics" => "Google Analytics",
        "google_ads" => "Google Ads",
        "youtube" | "youtube_data" => "YouTube",
        other => other,
    }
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

    // Try /health first, then fall back to a lightweight tools/list
    let health_url = format!("{}/health", base);
    let health_ok = client
        .get(&health_url)
        .send()
        .await
        .map(|r| r.status().is_success())
        .unwrap_or(false);

    if health_ok {
        return Json(json!({ "running": true, "url": base }));
    }

    // Probe via MCP tools/list with a 0-tool filter (cheap round-trip)
    let probe = json!({
        "jsonrpc": "2.0",
        "id": "hsm-probe",
        "method": "tools/list",
        "params": {}
    });
    let mcp = executor_mcp_endpoint();
    match client.post(&mcp).json(&probe).send().await {
        Ok(r) if r.status().is_success() => {
            let body: Value = r.json().await.unwrap_or_default();
            let tool_count = body
                .pointer("/result/tools")
                .and_then(|t| t.as_array())
                .map(|a| a.len())
                .unwrap_or(0);
            let namespaces = extract_namespaces_from_tools_list(&body);
            Json(json!({
                "running": true,
                "url": base,
                "tool_count": tool_count,
                "connected_sources": namespaces,
            }))
        }
        Ok(r) => Json(json!({
            "running": false,
            "url": base,
            "error": format!("MCP probe returned HTTP {}", r.status().as_u16()),
        })),
        Err(e) => Json(json!({
            "running": false,
            "url": base,
            "error": format!("not reachable: {e}"),
        })),
    }
}

// ── Connect URL ───────────────────────────────────────────────────────────────

#[derive(Debug, Deserialize)]
struct ConnectUrlQuery {
    /// The Google Discovery namespace to add, e.g. `gmail_api`, `google_drive`
    #[serde(default)]
    namespace: Option<String>,
    /// Optional prefilled display name for Executor's "Add Source" dialog
    #[serde(default)]
    display_name: Option<String>,
    /// Google Discovery REST URL to pre-fill (Executor auto-detects for known names)
    #[serde(default)]
    discovery_url: Option<String>,
}

/// Returns the Executor web-UI URL that the frontend should open (via `window.open`
/// or an anchor) so the user can complete the Google OAuth flow.
///
/// Executor's web UI accepts query-string pre-fill params that auto-populate the
/// "Add Source" dialog, making the flow one-click instead of three.
async fn executor_connect_url(Query(q): Query<ConnectUrlQuery>) -> Json<Value> {
    let base = executor_base_url();
    let mut params: Vec<(&str, String)> = Vec::new();

    if let Some(ns) = q
        .namespace
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        params.push(("namespace", ns.to_string()));
        // Auto-fill display_name if not provided
        let label = q
            .display_name
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| namespace_to_label(ns));
        params.push(("display_name", label.to_string()));
        // Auto-fill known Google Discovery URLs
        if q.discovery_url.is_none() {
            if let Some(url) = google_discovery_url(ns) {
                params.push(("discovery_url", url.to_string()));
            }
        }
    }
    if let Some(durl) = q
        .discovery_url
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        params.push(("discovery_url", durl.to_string()));
    }

    let qs = params
        .iter()
        .map(|(k, v)| format!("{}={}", k, urlencoding_simple(v)))
        .collect::<Vec<_>>()
        .join("&");

    let connect_url = if qs.is_empty() {
        format!("{}/", base)
    } else {
        format!("{}/?{}", base, qs)
    };

    Json(json!({
        "connect_url": connect_url,
        "executor_url": base,
        "note": "Open connect_url in a browser tab. After OAuth completes, call the /sync endpoint to import the connection into Company OS.",
    }))
}

fn google_discovery_url(namespace: &str) -> Option<&'static str> {
    match namespace {
        "gmail_api" | "gmail" => Some("https://www.googleapis.com/discovery/v1/apis/gmail/v1/rest"),
        "google_drive" => Some("https://www.googleapis.com/discovery/v1/apis/drive/v3/rest"),
        "google_calendar" => Some("https://www.googleapis.com/discovery/v1/apis/calendar/v3/rest"),
        "google_sheets" => Some("https://sheets.googleapis.com/$discovery/rest?version=v4"),
        "google_docs" => Some("https://docs.googleapis.com/$discovery/rest?version=v1"),
        "google_slides" => Some("https://slides.googleapis.com/$discovery/rest?version=v1"),
        "google_analytics" => {
            Some("https://www.googleapis.com/discovery/v1/apis/analytics/v3/rest")
        }
        "google_ads" => Some("https://www.googleapis.com/discovery/v1/apis/adwords/v201809/rest"),
        "youtube" | "youtube_data" => {
            Some("https://www.googleapis.com/discovery/v1/apis/youtube/v3/rest")
        }
        _ => None,
    }
}

fn urlencoding_simple(s: &str) -> String {
    // Minimal percent-encoding for query string values
    s.chars()
        .flat_map(|c| match c {
            'A'..='Z' | 'a'..='z' | '0'..='9' | '-' | '_' | '.' | '~' => {
                vec![c]
            }
            ' ' => vec!['+'],
            other => {
                let encoded = format!("%{:02X}", other as u32);
                encoded.chars().collect()
            }
        })
        .collect()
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

    // Call Executor's tools/list
    let mcp = executor_mcp_endpoint();
    let client = reqwest::Client::builder()
        .timeout(std::time::Duration::from_secs(30))
        .build()
        .map_err(|e| {
            (
                StatusCode::INTERNAL_SERVER_ERROR,
                Json(json!({ "error": format!("http client: {e}") })),
            )
        })?;

    let probe = json!({
        "jsonrpc": "2.0",
        "id": "hsm-sync",
        "method": "tools/list",
        "params": {}
    });

    let resp = client.post(&mcp).json(&probe).send().await.map_err(|e| {
        (
            StatusCode::BAD_GATEWAY,
            Json(json!({ "error": format!("Executor not reachable at {mcp}: {e}") })),
        )
    })?;

    if !resp.status().is_success() {
        return Err((
            StatusCode::BAD_GATEWAY,
            Json(
                json!({ "error": format!("Executor MCP returned HTTP {}", resp.status().as_u16()) }),
            ),
        ));
    }

    let body_val: Value = resp.json().await.map_err(|e| {
        (
            StatusCode::BAD_GATEWAY,
            Json(json!({ "error": format!("Executor response parse: {e}") })),
        )
    })?;

    let tools = body_val
        .pointer("/result/tools")
        .and_then(|t| t.as_array())
        .cloned()
        .unwrap_or_default();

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
        if !ns_filter.is_empty() && !ns_filter.contains(namespace) {
            skipped_namespaces.push(namespace.clone());
            continue;
        }

        let provider_key = namespace_to_provider(namespace);
        let label = namespace_to_label(namespace);
        let connector_key = format!("executor_{}", namespace);
        let account_ref = format!("executor:{}", namespace);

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
            "namespace": namespace,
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
            "executor_namespace": namespace,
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
        accounts_upserted.push(account_ref);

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

                sqlx::query(
                    r#"INSERT INTO company_tool_catalog
                          (company_id, name, description, source_kind, source_ref, config, meta, active)
                       VALUES
                          ($1,$2,$3,'executor_mcp',$4,$5::jsonb,$6::jsonb,TRUE)
                       ON CONFLICT (company_id, name) DO UPDATE
                          SET description = EXCLUDED.description,
                              source_ref = EXCLUDED.source_ref,
                              config = EXCLUDED.config,
                              meta = EXCLUDED.meta,
                              active = TRUE,
                              updated_at = NOW()"#,
                )
                .bind(company_id)
                .bind(&tool_name)
                .bind(&description)
                .bind(&connector_key)
                .bind(SqlxJson(json!({
                    "endpoint": executor_mcp_endpoint(),
                    "input_schema": input_schema,
                })))
                .bind(SqlxJson(json!({
                    "provider_key": provider_key,
                    "namespace": namespace,
                    "executor_managed": true,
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
/// Executor uses `__` as the separator: `gmail_api__send_message` → `gmail_api`.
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

fn extract_namespaces_from_tools_list(body: &Value) -> Vec<String> {
    let tools = body
        .pointer("/result/tools")
        .and_then(|t| t.as_array())
        .cloned()
        .unwrap_or_default();
    let mut seen = std::collections::HashSet::new();
    let mut out = Vec::new();
    for tool in &tools {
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
