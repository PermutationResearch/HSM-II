use axum::{
    extract::{Path, Query, State},
    http::StatusCode,
    routing::{get, post, put},
    Json, Router,
};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sqlx::types::Json as SqlxJson;
use uuid::Uuid;

use crate::console::ConsoleState;

use super::no_db;
use super::{db_err, verify_company};

pub fn router() -> Router<ConsoleState> {
    Router::new()
        .route(
            "/api/company/companies/:company_id/connectors/catalog",
            get(get_connector_catalog),
        )
        .route(
            "/api/company/companies/:company_id/connector-accounts",
            get(list_connector_accounts).put(put_connector_account),
        )
        .route(
            "/api/company/companies/:company_id/connector-session-templates",
            get(list_connector_session_templates),
        )
        .route(
            "/api/company/companies/:company_id/connector-session-templates/:role_key",
            put(put_connector_session_template),
        )
        .route(
            "/api/company/companies/:company_id/connector-sessions/apply-role-template",
            post(apply_connector_session_role_template),
        )
        .route(
            "/api/company/companies/:company_id/connector-sessions",
            get(list_connector_sessions),
        )
        .route(
            "/api/company/companies/:company_id/connector-sessions/:session_key",
            put(put_connector_session),
        )
        .route(
            "/api/company/companies/:company_id/trigger-subscriptions",
            get(list_trigger_subscriptions).post(create_trigger_subscription),
        )
        .route(
            "/api/company/companies/:company_id/trigger-delivery-log",
            get(list_trigger_delivery_log),
        )
        .route(
            "/api/company/companies/:company_id/connectors/discover",
            post(discover_connectors),
        )
}

fn access_token_hint(auth: &Value) -> Option<String> {
    auth.get("access_token")
        .and_then(|v| v.as_str())
        .filter(|s| !s.is_empty())
        .map(|s| {
            let p: String = s.chars().take(8).collect();
            format!("{p}…")
        })
}

fn redacted_auth_state(auth: &Value) -> Value {
    fn sensitive_key(key: &str) -> bool {
        let k = key.to_ascii_lowercase();
        k.contains("access_token")
            || k.contains("refresh_token")
            || k.contains("secret")
            || k.contains("password")
            || k == "token"
            || k.ends_with("_token")
            || k.contains("api_key")
            || k.contains("apikey")
            || k.contains("private_key")
    }

    fn redact_value(key: Option<&str>, value: &Value) -> Value {
        if key.map(sensitive_key).unwrap_or(false) {
            return match value.as_str().filter(|s| !s.is_empty()) {
                Some(s) => json!({
                    "redacted": true,
                    "hint": format!("{}…", s.chars().take(8).collect::<String>()),
                }),
                None => json!({ "redacted": true }),
            };
        }
        match value {
            Value::Object(obj) => Value::Object(
                obj.iter()
                    .map(|(k, v)| (k.clone(), redact_value(Some(k), v)))
                    .collect::<serde_json::Map<_, _>>(),
            ),
            Value::Array(items) => {
                Value::Array(items.iter().map(|v| redact_value(None, v)).collect())
            }
            _ => value.clone(),
        }
    }

    redact_value(None, auth)
}

fn public_connector_account(row: ConnectorAccountRow) -> Value {
    let has_auth_state = row
        .auth_state
        .0
        .as_object()
        .map(|o| !o.is_empty())
        .unwrap_or(false);
    json!({
        "id": row.id,
        "company_id": row.company_id,
        "provider": row.provider,
        "account_ref": row.account_ref,
        "status": row.status,
        "config_meta": row.config_meta.0,
        "connector_key": row.connector_key,
        "user_ref": row.user_ref,
        "account_label": row.account_label,
        "credential_provider_key": row.credential_provider_key,
        "scopes": row.scopes.0,
        "auth_state": redacted_auth_state(&row.auth_state.0),
        "has_auth_state": has_auth_state,
        "token_refresh_status": row.token_refresh_status,
        "token_expires_at": row.token_expires_at,
        "access_token_hint": row.access_token_hint,
        "last_success_at": row.last_success_at,
        "last_failure_at": row.last_failure_at,
        "last_error": row.last_error,
        "created_at": row.created_at,
        "updated_at": row.updated_at,
    })
}

#[derive(Debug, Serialize)]
struct ConnectorTemplate {
    key: &'static str,
    label: &'static str,
    category: &'static str,
    provider_key: &'static str,
    auth_mode: &'static str,
    trigger_kinds: &'static [&'static str],
    native_runtime: &'static str,
    notes: &'static str,
}

fn connector_templates() -> Vec<ConnectorTemplate> {
    vec![
        ConnectorTemplate {
            key: "github",
            label: "GitHub",
            category: "dev",
            provider_key: "github",
            auth_mode: "bearer",
            trigger_kinds: &["webhook", "poll"],
            native_runtime: "native_or_mcp",
            notes: "Code hosting, PRs, issues, and repo automation.",
        },
        ConnectorTemplate {
            key: "slack",
            label: "Slack",
            category: "comms",
            provider_key: "slack",
            auth_mode: "bearer",
            trigger_kinds: &["webhook", "poll"],
            native_runtime: "mcp_or_http",
            notes: "Messaging, notifications, and incident-room automation.",
        },
        ConnectorTemplate {
            key: "notion",
            label: "Notion",
            category: "knowledge",
            provider_key: "notion",
            auth_mode: "bearer",
            trigger_kinds: &["poll"],
            native_runtime: "mcp_or_http",
            notes: "Docs, databases, and operational knowledge sync.",
        },
        ConnectorTemplate {
            key: "gmail_business",
            label: "Gmail Business",
            category: "email",
            provider_key: "gmail",
            auth_mode: "oauth2",
            trigger_kinds: &["webhook", "poll"],
            native_runtime: "mcp_or_http",
            notes: "Mailbox workflows, operator queues, and outbound email automation.",
        },
        ConnectorTemplate {
            key: "google_ads",
            label: "Google Ads",
            category: "growth",
            provider_key: "google_ads",
            auth_mode: "oauth2",
            trigger_kinds: &["poll"],
            native_runtime: "http",
            notes: "Campaign metrics, budget reads, and reporting triggers.",
        },
        ConnectorTemplate {
            key: "stripe",
            label: "Stripe",
            category: "finance",
            provider_key: "stripe",
            auth_mode: "bearer",
            trigger_kinds: &["webhook"],
            native_runtime: "http",
            notes: "Billing events, subscriptions, and payment operations.",
        },
        ConnectorTemplate {
            key: "openapi",
            label: "Generic OpenAPI",
            category: "generic",
            provider_key: "openapi",
            auth_mode: "api_key",
            trigger_kinds: &["manual"],
            native_runtime: "tool_source",
            notes: "Import custom APIs into the Company OS tool catalog.",
        },
        ConnectorTemplate {
            key: "baselayer_browser",
            label: "BaseLayer Browser Hosting",
            category: "browser",
            provider_key: "baselayer",
            auth_mode: "api_key",
            trigger_kinds: &["manual", "poll"],
            native_runtime: "provider_api",
            notes: "Self-hosted Chromium sessions via BaseLayer /v1 with CDP connect, release, logs, artifacts, regions, runtime profiles, and idempotency.",
        },
    ]
}

#[derive(Debug, Serialize, sqlx::FromRow)]
struct ConnectorAccountRow {
    id: Uuid,
    company_id: Uuid,
    provider: String,
    account_ref: String,
    status: String,
    config_meta: SqlxJson<Value>,
    connector_key: Option<String>,
    user_ref: Option<String>,
    account_label: Option<String>,
    credential_provider_key: Option<String>,
    scopes: SqlxJson<Value>,
    auth_state: SqlxJson<Value>,
    token_refresh_status: Option<String>,
    token_expires_at: Option<chrono::DateTime<chrono::Utc>>,
    access_token_hint: Option<String>,
    last_success_at: Option<chrono::DateTime<chrono::Utc>>,
    last_failure_at: Option<chrono::DateTime<chrono::Utc>>,
    last_error: Option<String>,
    created_at: String,
    updated_at: String,
}

#[derive(Debug, Deserialize)]
struct PutConnectorAccountBody {
    provider: String,
    account_ref: String,
    #[serde(default)]
    connector_key: Option<String>,
    #[serde(default)]
    user_ref: Option<String>,
    #[serde(default)]
    account_label: Option<String>,
    #[serde(default)]
    credential_provider_key: Option<String>,
    #[serde(default)]
    scopes: Option<Vec<String>>,
    #[serde(default)]
    auth_state: Option<Value>,
    #[serde(default)]
    config_meta: Option<Value>,
    #[serde(default)]
    status: Option<String>,
    #[serde(default)]
    refresh_token: Option<String>,
    #[serde(default)]
    token_expires_at: Option<chrono::DateTime<chrono::Utc>>,
    #[serde(default)]
    token_refresh_status: Option<String>,
}

#[derive(Debug, Serialize, sqlx::FromRow)]
struct ConnectorSessionRow {
    id: Uuid,
    company_id: Uuid,
    session_key: String,
    user_ref: Option<String>,
    thread_id: Option<String>,
    linked_accounts: SqlxJson<Value>,
    preferred_connectors: SqlxJson<Value>,
    allowed_toolkits: SqlxJson<Value>,
    context_meta: SqlxJson<Value>,
    status: String,
    last_active_at: chrono::DateTime<chrono::Utc>,
    created_at: String,
    updated_at: String,
}

#[derive(Debug, Deserialize)]
struct PutConnectorSessionBody {
    #[serde(default)]
    user_ref: Option<String>,
    #[serde(default)]
    thread_id: Option<String>,
    #[serde(default)]
    linked_accounts: Option<Vec<String>>,
    #[serde(default)]
    preferred_connectors: Option<Vec<String>>,
    #[serde(default)]
    allowed_toolkits: Option<Vec<String>>,
    #[serde(default)]
    context_meta: Option<Value>,
    #[serde(default)]
    status: Option<String>,
}

#[derive(Debug, Serialize, sqlx::FromRow)]
struct TriggerSubscriptionRow {
    id: Uuid,
    company_id: Uuid,
    connector_key: String,
    provider_key: String,
    account_ref: Option<String>,
    event_type: String,
    trigger_kind: String,
    filter_spec: SqlxJson<Value>,
    action_type: String,
    action_payload: SqlxJson<Value>,
    target_session_key: Option<String>,
    status: String,
    last_delivered_at: Option<chrono::DateTime<chrono::Utc>>,
    last_error: Option<String>,
    created_by: Option<String>,
    created_at: String,
    updated_at: String,
}

#[derive(Debug, Deserialize)]
struct CreateTriggerSubscriptionBody {
    connector_key: String,
    provider_key: String,
    event_type: String,
    action_type: String,
    #[serde(default)]
    account_ref: Option<String>,
    #[serde(default)]
    trigger_kind: Option<String>,
    #[serde(default)]
    filter_spec: Option<Value>,
    #[serde(default)]
    action_payload: Option<Value>,
    #[serde(default)]
    target_session_key: Option<String>,
    #[serde(default)]
    created_by: Option<String>,
}

#[derive(Debug, Deserialize)]
struct DiscoverConnectorsBody {
    #[serde(default)]
    query: Option<String>,
    #[serde(default)]
    session_key: Option<String>,
    #[serde(default)]
    user_ref: Option<String>,
    #[serde(default)]
    category: Option<String>,
    #[serde(default)]
    limit: Option<usize>,
}

#[derive(Debug, Serialize, sqlx::FromRow)]
struct ConnectorSessionTemplateRow {
    company_id: Uuid,
    role_key: String,
    label: Option<String>,
    linked_accounts: SqlxJson<Value>,
    preferred_connectors: SqlxJson<Value>,
    allowed_toolkits: SqlxJson<Value>,
    context_meta: SqlxJson<Value>,
    created_at: String,
    updated_at: String,
}

#[derive(Debug, Deserialize)]
struct PutConnectorSessionTemplateBody {
    #[serde(default)]
    label: Option<String>,
    #[serde(default)]
    linked_accounts: Option<Vec<String>>,
    #[serde(default)]
    preferred_connectors: Option<Vec<String>>,
    #[serde(default)]
    allowed_toolkits: Option<Vec<String>>,
    #[serde(default)]
    context_meta: Option<Value>,
}

#[derive(Debug, Deserialize)]
struct ApplyRoleTemplateBody {
    session_key: String,
    role_key: String,
    #[serde(default)]
    user_ref: Option<String>,
    #[serde(default)]
    thread_id: Option<String>,
}

#[derive(Debug, Serialize, sqlx::FromRow)]
struct CatalogToolAggRow {
    provider_key: String,
    active_tools: i64,
    query_matches: i64,
}

#[derive(Debug, Serialize, sqlx::FromRow)]
struct TriggerDeliveryLogRow {
    id: Uuid,
    company_id: Uuid,
    subscription_id: Uuid,
    outcome: String,
    detail: SqlxJson<Value>,
    created_at: String,
}

#[derive(Debug, Deserialize)]
struct DeliveryLogQuery {
    #[serde(default)]
    limit: Option<i64>,
}

#[derive(Debug, Serialize, sqlx::FromRow)]
struct ToolSourceSummaryRow {
    provider_key: String,
    tool_count: i64,
}

#[derive(Debug, Serialize, sqlx::FromRow)]
struct ConnectorSummaryRow {
    provider_key: String,
    connector_count: i64,
}

#[derive(Debug, Serialize, sqlx::FromRow)]
struct AccountSummaryRow {
    provider: String,
    account_count: i64,
}

async fn get_connector_catalog(
    State(st): State<ConsoleState>,
    Path(company_id): Path<Uuid>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let Some(ref pool) = st.company_db else {
        return Err(no_db());
    };
    verify_company(pool, company_id).await?;

    let connectors = sqlx::query_as::<_, ConnectorSummaryRow>(
        r#"SELECT provider_key, COUNT(*)::bigint AS connector_count
           FROM company_connectors
           WHERE company_id = $1
           GROUP BY provider_key"#,
    )
    .bind(company_id)
    .fetch_all(pool)
    .await
    .map_err(|e| db_err("connectors", e))?;

    let accounts = sqlx::query_as::<_, AccountSummaryRow>(
        r#"SELECT provider, COUNT(*)::bigint AS account_count
           FROM connector_accounts
           WHERE company_id = $1
           GROUP BY provider"#,
    )
    .bind(company_id)
    .fetch_all(pool)
    .await
    .map_err(|e| db_err("connectors", e))?;

    let tool_sources = sqlx::query_as::<_, ToolSourceSummaryRow>(
        r#"SELECT pk AS provider_key, COUNT(*)::bigint AS tool_count
           FROM (
             SELECT COALESCE(
                      NULLIF(lower(ctc.meta->>'provider_key'), ''),
                      NULLIF(lower(cts.config->>'provider_key'), ''),
                      NULLIF(lower(cts.name), ''),
                      'custom'
                    ) AS pk
             FROM company_tool_catalog ctc
             LEFT JOIN company_tool_sources cts
               ON cts.id = ctc.source_id AND cts.company_id = ctc.company_id
             WHERE ctc.company_id = $1 AND ctc.active = TRUE
           ) t
           GROUP BY pk"#,
    )
    .bind(company_id)
    .fetch_all(pool)
    .await
    .map_err(|e| db_err("connectors", e))?;

    let sessions: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM company_connector_sessions WHERE company_id = $1 AND status = 'active'",
    )
    .bind(company_id)
    .fetch_one(pool)
    .await
    .map_err(|e| db_err("connectors", e))?;

    let triggers: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM company_trigger_subscriptions WHERE company_id = $1 AND status = 'active'",
    )
    .bind(company_id)
    .fetch_one(pool)
    .await
    .map_err(|e| db_err("connectors", e))?;

    let connector_map = connectors
        .into_iter()
        .map(|r| (r.provider_key, r.connector_count))
        .collect::<std::collections::HashMap<_, _>>();
    let account_map = accounts
        .into_iter()
        .map(|r| (r.provider, r.account_count))
        .collect::<std::collections::HashMap<_, _>>();
    let tool_map = tool_sources
        .into_iter()
        .map(|r| (r.provider_key, r.tool_count))
        .collect::<std::collections::HashMap<_, _>>();

    let templates = connector_templates()
        .into_iter()
        .map(|t| {
            json!({
                "key": t.key,
                "label": t.label,
                "category": t.category,
                "provider_key": t.provider_key,
                "auth_mode": t.auth_mode,
                "trigger_kinds": t.trigger_kinds,
                "native_runtime": t.native_runtime,
                "notes": t.notes,
                "configured_connectors": connector_map.get(t.provider_key).copied().unwrap_or(0),
                "linked_accounts": account_map.get(t.provider_key).copied().unwrap_or(0),
                "catalog_tools": tool_map.get(t.provider_key).copied().unwrap_or(0),
            })
        })
        .collect::<Vec<_>>();

    Ok(Json(json!({
        "templates": templates,
        "summary": {
            "active_sessions": sessions,
            "active_triggers": triggers,
            "mcp_gateway_url": std::env::var("HSM_MCP_GATEWAY_URL").ok().filter(|s| !s.trim().is_empty()),
        }
    })))
}

async fn list_connector_accounts(
    State(st): State<ConsoleState>,
    Path(company_id): Path<Uuid>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let Some(ref pool) = st.company_db else {
        return Err(no_db());
    };
    verify_company(pool, company_id).await?;
    let rows = sqlx::query_as::<_, ConnectorAccountRow>(
        r#"SELECT id, company_id, provider, account_ref, status, config_meta,
                  connector_key, user_ref, account_label, credential_provider_key,
                  scopes, auth_state, token_refresh_status, token_expires_at, access_token_hint,
                  last_success_at, last_failure_at, last_error,
                  created_at::text, updated_at::text
           FROM connector_accounts
           WHERE company_id = $1
           ORDER BY lower(provider), lower(account_ref)"#,
    )
    .bind(company_id)
    .fetch_all(pool)
    .await
    .map_err(|e| db_err("connectors", e))?;
    let accounts = rows
        .into_iter()
        .map(public_connector_account)
        .collect::<Vec<_>>();
    Ok(Json(json!({ "accounts": accounts })))
}

async fn put_connector_account(
    State(st): State<ConsoleState>,
    Path(company_id): Path<Uuid>,
    Json(body): Json<PutConnectorAccountBody>,
) -> Result<(StatusCode, Json<Value>), (StatusCode, Json<Value>)> {
    let Some(ref pool) = st.company_db else {
        return Err(no_db());
    };
    verify_company(pool, company_id).await?;
    let provider = body.provider.trim().to_ascii_lowercase();
    let account_ref = body.account_ref.trim().to_string();
    if provider.is_empty() || account_ref.is_empty() {
        return Err((
            StatusCode::BAD_REQUEST,
            Json(json!({ "error": "provider and account_ref required" })),
        ));
    }
    let status = body
        .status
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("active");
    let auth_state = body.auth_state.clone().unwrap_or_else(|| json!({}));
    let has_access = auth_state
        .get("access_token")
        .and_then(|v| v.as_str())
        .map(|s| !s.is_empty())
        .unwrap_or(false);
    let has_refresh = body
        .refresh_token
        .as_ref()
        .map(|s| !s.trim().is_empty())
        .unwrap_or(false);
    let token_refresh_update: Option<String> = body
        .token_refresh_status
        .as_ref()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .or_else(|| {
            if has_access || has_refresh {
                Some("ok".to_string())
            } else {
                None
            }
        });
    let access_hint = access_token_hint(&auth_state);
    let refresh_trim = body
        .refresh_token
        .as_ref()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty());

    let row = sqlx::query_as::<_, ConnectorAccountRow>(
        r#"INSERT INTO connector_accounts
              (company_id, provider, account_ref, status, config_meta, connector_key, user_ref,
               account_label, credential_provider_key, scopes, auth_state,
               refresh_token, token_expires_at, token_refresh_status, access_token_hint)
           VALUES
              ($1,$2,$3,$4,$5::jsonb,$6,$7,$8,$9,$10::jsonb,$11::jsonb,$12,$13,
               COALESCE(NULLIF($14::text, ''), 'ok'),
               $15)
           ON CONFLICT (company_id, provider, account_ref) DO UPDATE
              SET status = EXCLUDED.status,
                  config_meta = EXCLUDED.config_meta,
                  connector_key = EXCLUDED.connector_key,
                  user_ref = EXCLUDED.user_ref,
                  account_label = EXCLUDED.account_label,
                  credential_provider_key = EXCLUDED.credential_provider_key,
                  scopes = EXCLUDED.scopes,
                  auth_state = EXCLUDED.auth_state,
                  refresh_token = COALESCE(EXCLUDED.refresh_token, connector_accounts.refresh_token),
                  token_expires_at = COALESCE(EXCLUDED.token_expires_at, connector_accounts.token_expires_at),
                  access_token_hint = COALESCE(EXCLUDED.access_token_hint, connector_accounts.access_token_hint),
                  token_refresh_status = CASE
                    WHEN $14::text IS NULL THEN connector_accounts.token_refresh_status
                    ELSE COALESCE(NULLIF($14::text, ''), connector_accounts.token_refresh_status)
                  END,
                  updated_at = NOW()
           RETURNING id, company_id, provider, account_ref, status, config_meta,
                     connector_key, user_ref, account_label, credential_provider_key,
                     scopes, auth_state, token_refresh_status, token_expires_at, access_token_hint,
                     last_success_at, last_failure_at, last_error,
                     created_at::text, updated_at::text"#,
    )
    .bind(company_id)
    .bind(&provider)
    .bind(&account_ref)
    .bind(status)
    .bind(SqlxJson(body.config_meta.unwrap_or_else(|| json!({}))))
    .bind(
        body.connector_key
            .as_deref()
            .map(|s| s.trim().to_ascii_lowercase()),
    )
    .bind(body.user_ref.as_deref().map(str::trim))
    .bind(body.account_label.as_deref().map(str::trim))
    .bind(
        body.credential_provider_key
            .as_deref()
            .map(|s| s.trim().to_ascii_lowercase()),
    )
    .bind(SqlxJson(json!(body.scopes.unwrap_or_default())))
    .bind(SqlxJson(auth_state))
    .bind(refresh_trim.as_deref())
    .bind(body.token_expires_at)
    .bind(token_refresh_update.as_deref())
    .bind(access_hint.as_deref())
    .fetch_one(pool)
    .await
    .map_err(|e| db_err("connectors", e))?;
    Ok((
        StatusCode::CREATED,
        Json(json!({ "account": public_connector_account(row) })),
    ))
}

async fn list_connector_sessions(
    State(st): State<ConsoleState>,
    Path(company_id): Path<Uuid>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let Some(ref pool) = st.company_db else {
        return Err(no_db());
    };
    verify_company(pool, company_id).await?;
    let rows = sqlx::query_as::<_, ConnectorSessionRow>(
        r#"SELECT id, company_id, session_key, user_ref, thread_id, linked_accounts,
                  preferred_connectors, allowed_toolkits, context_meta, status, last_active_at,
                  created_at::text, updated_at::text
           FROM company_connector_sessions
           WHERE company_id = $1
           ORDER BY last_active_at DESC"#,
    )
    .bind(company_id)
    .fetch_all(pool)
    .await
    .map_err(|e| db_err("connectors", e))?;
    Ok(Json(json!({ "sessions": rows })))
}

async fn put_connector_session(
    State(st): State<ConsoleState>,
    Path((company_id, session_key)): Path<(Uuid, String)>,
    Json(body): Json<PutConnectorSessionBody>,
) -> Result<(StatusCode, Json<Value>), (StatusCode, Json<Value>)> {
    let Some(ref pool) = st.company_db else {
        return Err(no_db());
    };
    verify_company(pool, company_id).await?;
    let session_key = session_key.trim().to_string();
    if session_key.is_empty() {
        return Err((
            StatusCode::BAD_REQUEST,
            Json(json!({ "error": "session_key required" })),
        ));
    }
    let status = body
        .status
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("active");
    let row = sqlx::query_as::<_, ConnectorSessionRow>(
        r#"INSERT INTO company_connector_sessions
              (company_id, session_key, user_ref, thread_id, linked_accounts,
               preferred_connectors, allowed_toolkits, context_meta, status, last_active_at)
           VALUES
              ($1,$2,$3,$4,$5::jsonb,$6::jsonb,$7::jsonb,$8::jsonb,$9,NOW())
           ON CONFLICT (company_id, session_key) DO UPDATE
              SET user_ref = EXCLUDED.user_ref,
                  thread_id = EXCLUDED.thread_id,
                  linked_accounts = EXCLUDED.linked_accounts,
                  preferred_connectors = EXCLUDED.preferred_connectors,
                  allowed_toolkits = EXCLUDED.allowed_toolkits,
                  context_meta = EXCLUDED.context_meta,
                  status = EXCLUDED.status,
                  last_active_at = NOW(),
                  updated_at = NOW()
           RETURNING id, company_id, session_key, user_ref, thread_id, linked_accounts,
                     preferred_connectors, allowed_toolkits, context_meta, status, last_active_at,
                     created_at::text, updated_at::text"#,
    )
    .bind(company_id)
    .bind(&session_key)
    .bind(body.user_ref.as_deref().map(str::trim))
    .bind(body.thread_id.as_deref().map(str::trim))
    .bind(SqlxJson(json!(body.linked_accounts.unwrap_or_default())))
    .bind(SqlxJson(json!(body
        .preferred_connectors
        .unwrap_or_default())))
    .bind(SqlxJson(json!(body.allowed_toolkits.unwrap_or_default())))
    .bind(SqlxJson(body.context_meta.unwrap_or_else(|| json!({}))))
    .bind(status)
    .fetch_one(pool)
    .await
    .map_err(|e| db_err("connectors", e))?;
    Ok((StatusCode::CREATED, Json(json!({ "session": row }))))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn redacts_nested_auth_state_secrets() {
        let auth = json!({
            "access_token": "baselayer-secret-token",
            "safe": "region-us-east-2",
            "nested": {
                "api_key": "bl_key_123456789",
                "public_label": "demo"
            }
        });
        let redacted = redacted_auth_state(&auth);
        assert_eq!(redacted["safe"], "region-us-east-2");
        assert_eq!(redacted["nested"]["public_label"], "demo");
        assert_eq!(redacted["access_token"]["redacted"], true);
        assert_eq!(redacted["access_token"]["hint"], "baselaye…");
        assert_eq!(redacted["nested"]["api_key"]["redacted"], true);
        assert!(!redacted.to_string().contains("bl_key_123456789"));
        assert!(!redacted.to_string().contains("baselayer-secret-token"));
    }

    #[test]
    fn connector_catalog_includes_baselayer_browser_provider() {
        let t = connector_templates()
            .into_iter()
            .find(|t| t.provider_key == "baselayer")
            .expect("baselayer template");
        assert_eq!(t.key, "baselayer_browser");
        assert_eq!(t.category, "browser");
        assert!(t.trigger_kinds.contains(&"manual"));
        assert!(t.notes.contains("/v1"));
    }
}

async fn list_trigger_subscriptions(
    State(st): State<ConsoleState>,
    Path(company_id): Path<Uuid>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let Some(ref pool) = st.company_db else {
        return Err(no_db());
    };
    verify_company(pool, company_id).await?;
    let rows = sqlx::query_as::<_, TriggerSubscriptionRow>(
        r#"SELECT id, company_id, connector_key, provider_key, account_ref, event_type,
                  trigger_kind, filter_spec, action_type, action_payload, target_session_key,
                  status, last_delivered_at, last_error, created_by, created_at::text, updated_at::text
           FROM company_trigger_subscriptions
           WHERE company_id = $1
           ORDER BY updated_at DESC"#,
    )
    .bind(company_id)
    .fetch_all(pool)
    .await
    .map_err(|e| db_err("connectors", e))?;
    Ok(Json(json!({ "subscriptions": rows })))
}

async fn create_trigger_subscription(
    State(st): State<ConsoleState>,
    Path(company_id): Path<Uuid>,
    Json(body): Json<CreateTriggerSubscriptionBody>,
) -> Result<(StatusCode, Json<Value>), (StatusCode, Json<Value>)> {
    let Some(ref pool) = st.company_db else {
        return Err(no_db());
    };
    verify_company(pool, company_id).await?;
    let connector_key = body.connector_key.trim().to_ascii_lowercase();
    let provider_key = body.provider_key.trim().to_ascii_lowercase();
    let event_type = body.event_type.trim().to_string();
    let action_type = body.action_type.trim().to_string();
    if connector_key.is_empty()
        || provider_key.is_empty()
        || event_type.is_empty()
        || action_type.is_empty()
    {
        return Err((
            StatusCode::BAD_REQUEST,
            Json(
                json!({ "error": "connector_key, provider_key, event_type, and action_type are required" }),
            ),
        ));
    }
    let trigger_kind = body
        .trigger_kind
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("webhook");
    let row = sqlx::query_as::<_, TriggerSubscriptionRow>(
        r#"INSERT INTO company_trigger_subscriptions
              (company_id, connector_key, provider_key, account_ref, event_type, trigger_kind,
               filter_spec, action_type, action_payload, target_session_key, created_by)
           VALUES
              ($1,$2,$3,$4,$5,$6,$7::jsonb,$8,$9::jsonb,$10,$11)
           RETURNING id, company_id, connector_key, provider_key, account_ref, event_type,
                     trigger_kind, filter_spec, action_type, action_payload, target_session_key,
                     status, last_delivered_at, last_error, created_by, created_at::text, updated_at::text"#,
    )
    .bind(company_id)
    .bind(&connector_key)
    .bind(&provider_key)
    .bind(body.account_ref.as_deref().map(str::trim))
    .bind(&event_type)
    .bind(trigger_kind)
    .bind(SqlxJson(body.filter_spec.unwrap_or_else(|| json!({}))))
    .bind(&action_type)
    .bind(SqlxJson(body.action_payload.unwrap_or_else(|| json!({}))))
    .bind(body.target_session_key.as_deref().map(str::trim))
    .bind(body.created_by.as_deref().map(str::trim))
    .fetch_one(pool)
    .await
    .map_err(|e| db_err("connectors", e))?;
    Ok((StatusCode::CREATED, Json(json!({ "subscription": row }))))
}

async fn discover_connectors(
    State(st): State<ConsoleState>,
    Path(company_id): Path<Uuid>,
    Json(body): Json<DiscoverConnectorsBody>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let Some(ref pool) = st.company_db else {
        return Err(no_db());
    };
    verify_company(pool, company_id).await?;

    let configured = sqlx::query_as::<_, ConnectorSummaryRow>(
        r#"SELECT provider_key, COUNT(*)::bigint AS connector_count
           FROM company_connectors
           WHERE company_id = $1
           GROUP BY provider_key"#,
    )
    .bind(company_id)
    .fetch_all(pool)
    .await
    .map_err(|e| db_err("connectors", e))?;
    let configured_map = configured
        .into_iter()
        .map(|r| (r.provider_key, r.connector_count))
        .collect::<std::collections::HashMap<_, _>>();

    let accounts = if let Some(user_ref) = body
        .user_ref
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        sqlx::query_as::<_, ConnectorAccountRow>(
            r#"SELECT id, company_id, provider, account_ref, status, config_meta,
                      connector_key, user_ref, account_label, credential_provider_key,
                      scopes, auth_state, token_refresh_status, token_expires_at, access_token_hint,
                      last_success_at, last_failure_at, last_error,
                      created_at::text, updated_at::text
               FROM connector_accounts
               WHERE company_id = $1 AND (user_ref = $2 OR user_ref IS NULL)
               ORDER BY lower(provider), lower(account_ref)"#,
        )
        .bind(company_id)
        .bind(user_ref)
        .fetch_all(pool)
        .await
        .map_err(|e| db_err("connectors", e))?
    } else {
        sqlx::query_as::<_, ConnectorAccountRow>(
            r#"SELECT id, company_id, provider, account_ref, status, config_meta,
                      connector_key, user_ref, account_label, credential_provider_key,
                      scopes, auth_state, token_refresh_status, token_expires_at, access_token_hint,
                      last_success_at, last_failure_at, last_error,
                      created_at::text, updated_at::text
               FROM connector_accounts
               WHERE company_id = $1
               ORDER BY lower(provider), lower(account_ref)"#,
        )
        .bind(company_id)
        .fetch_all(pool)
        .await
        .map_err(|e| db_err("connectors", e))?
    };

    let session_allowed = if let Some(session_key) = body
        .session_key
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        sqlx::query_scalar::<_, Value>(
            r#"SELECT allowed_toolkits
               FROM company_connector_sessions
               WHERE company_id = $1 AND session_key = $2"#,
        )
        .bind(company_id)
        .bind(session_key)
        .fetch_optional(pool)
        .await
        .map_err(|e| db_err("connectors", e))?
    } else {
        None
    };

    let allowed_toolkits = session_allowed
        .as_ref()
        .and_then(|v| v.as_array().cloned())
        .unwrap_or_default()
        .into_iter()
        .filter_map(|v| v.as_str().map(|s| s.to_string()))
        .collect::<std::collections::HashSet<_>>();

    let q = body
        .query
        .as_deref()
        .map(|s| s.trim().to_ascii_lowercase())
        .unwrap_or_default();
    let category_filter = body
        .category
        .as_deref()
        .map(|s| s.trim().to_ascii_lowercase());
    let limit = body.limit.unwrap_or(8).clamp(1, 50);

    let account_map = accounts.iter().fold(
        std::collections::HashMap::<String, Vec<Value>>::new(),
        |mut acc, row| {
            acc.entry(row.provider.clone()).or_default().push(json!({
                "account_ref": row.account_ref,
                "label": row.account_label,
                "connector_key": row.connector_key,
                "status": row.status,
                "scopes": row.scopes.0,
                "token_refresh_status": row.token_refresh_status,
                "token_expires_at": row.token_expires_at,
                "access_token_hint": row.access_token_hint,
            }));
            acc
        },
    );

    let catalog_rows = sqlx::query_as::<_, CatalogToolAggRow>(
        r#"SELECT pk AS provider_key,
                  COUNT(*)::bigint AS active_tools,
                  COUNT(*) FILTER (
                    WHERE $2 = ''
                       OR lower(tool_key) LIKE '%' || $2 || '%'
                       OR lower(display_name) LIKE '%' || $2 || '%'
                       OR lower(COALESCE(description, '')) LIKE '%' || $2 || '%'
                  )::bigint AS query_matches
           FROM (
             SELECT COALESCE(
                      NULLIF(lower(ctc.meta->>'provider_key'), ''),
                      NULLIF(lower(cts.config->>'provider_key'), ''),
                      NULLIF(lower(cts.name), ''),
                      'custom'
                    ) AS pk,
                    ctc.tool_key,
                    ctc.display_name,
                    ctc.description
             FROM company_tool_catalog ctc
             LEFT JOIN company_tool_sources cts
               ON cts.id = ctc.source_id AND cts.company_id = ctc.company_id
             WHERE ctc.company_id = $1 AND ctc.active = TRUE
           ) s
           GROUP BY pk"#,
    )
    .bind(company_id)
    .bind(&q)
    .fetch_all(pool)
    .await
    .map_err(|e| db_err("connectors", e))?;

    let catalog_map: std::collections::HashMap<String, (i64, i64)> = catalog_rows
        .into_iter()
        .map(|r| (r.provider_key, (r.active_tools, r.query_matches)))
        .collect();

    let template_provider_keys: std::collections::HashSet<&'static str> = connector_templates()
        .iter()
        .map(|t| t.provider_key)
        .collect();

    let mut matches = connector_templates()
        .into_iter()
        .filter(|t| {
            if let Some(ref category) = category_filter {
                if t.category != category {
                    return false;
                }
            }
            let cat_q = catalog_map
                .get(t.provider_key)
                .map(|(_, qm)| *qm)
                .unwrap_or(0);
            let text_match = q.is_empty()
                || t.key.contains(&q)
                || t.label.to_ascii_lowercase().contains(&q)
                || t.category.contains(&q)
                || t.provider_key.contains(&q)
                || t.notes.to_ascii_lowercase().contains(&q);
            if !q.is_empty() && !text_match && cat_q == 0 {
                return false;
            }
            if !allowed_toolkits.is_empty()
                && !allowed_toolkits.contains(t.key)
                && !allowed_toolkits.contains(t.provider_key)
            {
                return false;
            }
            true
        })
        .map(|t| {
            let linked_accounts = account_map.get(t.provider_key).cloned().unwrap_or_default();
            let configured_count = configured_map.get(t.provider_key).copied().unwrap_or(0);
            let (active_tools, query_matches) =
                catalog_map.get(t.provider_key).copied().unwrap_or((0, 0));
            let score = (if configured_count > 0 { 3 } else { 0 })
                + (if !linked_accounts.is_empty() { 5 } else { 0 })
                + (if !q.is_empty()
                    && (t.key.contains(&q) || t.label.to_ascii_lowercase().contains(&q))
                {
                    2
                } else {
                    0
                })
                + (query_matches.min(12) * 2)
                + (if active_tools > 0 { 1 } else { 0 });
            json!({
                "key": t.key,
                "label": t.label,
                "category": t.category,
                "provider_key": t.provider_key,
                "auth_mode": t.auth_mode,
                "trigger_kinds": t.trigger_kinds,
                "notes": t.notes,
                "configured_connectors": configured_count,
                "linked_accounts": linked_accounts,
                "catalog_active_tools": active_tools,
                "catalog_query_matches": query_matches,
                "score": score,
            })
        })
        .collect::<Vec<_>>();

    let allow_synthetic = category_filter
        .as_ref()
        .map(|c| c == "custom" || c == "generic")
        .unwrap_or(true);
    if allow_synthetic {
        for (pk, (active_tools, query_matches)) in &catalog_map {
            if *active_tools <= 0 {
                continue;
            }
            if !q.is_empty() && *query_matches <= 0 {
                continue;
            }
            if template_provider_keys.contains(pk.as_str()) {
                continue;
            }
            if !allowed_toolkits.is_empty() && !allowed_toolkits.contains(pk.as_str()) {
                continue;
            }
            let linked = account_map.get(pk).cloned().unwrap_or_default();
            let score = 1 + (*query_matches).min(12) * 2 + i64::from(!linked.is_empty()) * 4;
            matches.push(json!({
                "key": pk,
                "label": pk,
                "category": "custom",
                "provider_key": pk,
                "auth_mode": "api_key",
                "trigger_kinds": ["manual"],
                "notes": "Matched from live company_tool_catalog",
                "configured_connectors": configured_map.get(pk).copied().unwrap_or(0),
                "linked_accounts": linked,
                "catalog_active_tools": active_tools,
                "catalog_query_matches": query_matches,
                "score": score,
                "from_tool_catalog": true,
            }));
        }
    }

    matches.sort_by(|a, b| {
        b.get("score")
            .and_then(|v| v.as_i64())
            .cmp(&a.get("score").and_then(|v| v.as_i64()))
    });
    matches.truncate(limit);

    Ok(Json(json!({
        "query": body.query,
        "session_key": body.session_key,
        "user_ref": body.user_ref,
        "results": matches,
    })))
}

async fn list_trigger_delivery_log(
    State(st): State<ConsoleState>,
    Path(company_id): Path<Uuid>,
    Query(q): Query<DeliveryLogQuery>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let Some(ref pool) = st.company_db else {
        return Err(no_db());
    };
    verify_company(pool, company_id).await?;
    let lim = q.limit.unwrap_or(50).clamp(1, 200) as i64;
    let rows = sqlx::query_as::<_, TriggerDeliveryLogRow>(
        r#"SELECT id, company_id, subscription_id, outcome, detail, created_at::text
           FROM company_trigger_delivery_log
           WHERE company_id = $1
           ORDER BY created_at DESC
           LIMIT $2"#,
    )
    .bind(company_id)
    .bind(lim)
    .fetch_all(pool)
    .await
    .map_err(|e| db_err("connectors", e))?;
    Ok(Json(json!({ "deliveries": rows })))
}

async fn list_connector_session_templates(
    State(st): State<ConsoleState>,
    Path(company_id): Path<Uuid>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let Some(ref pool) = st.company_db else {
        return Err(no_db());
    };
    verify_company(pool, company_id).await?;
    let rows = sqlx::query_as::<_, ConnectorSessionTemplateRow>(
        r#"SELECT company_id, role_key, label, linked_accounts, preferred_connectors,
                  allowed_toolkits, context_meta, created_at::text, updated_at::text
           FROM company_connector_session_templates
           WHERE company_id = $1
           ORDER BY role_key"#,
    )
    .bind(company_id)
    .fetch_all(pool)
    .await
    .map_err(|e| db_err("connectors", e))?;
    Ok(Json(json!({ "templates": rows })))
}

async fn put_connector_session_template(
    State(st): State<ConsoleState>,
    Path((company_id, role_key)): Path<(Uuid, String)>,
    Json(body): Json<PutConnectorSessionTemplateBody>,
) -> Result<(StatusCode, Json<Value>), (StatusCode, Json<Value>)> {
    let Some(ref pool) = st.company_db else {
        return Err(no_db());
    };
    verify_company(pool, company_id).await?;
    let role_key = role_key.trim().to_ascii_lowercase();
    if role_key.is_empty() {
        return Err((
            StatusCode::BAD_REQUEST,
            Json(json!({ "error": "role_key required" })),
        ));
    }
    let row = sqlx::query_as::<_, ConnectorSessionTemplateRow>(
        r#"INSERT INTO company_connector_session_templates
              (company_id, role_key, label, linked_accounts, preferred_connectors, allowed_toolkits, context_meta)
           VALUES ($1, $2, $3, $4::jsonb, $5::jsonb, $6::jsonb, $7::jsonb)
           ON CONFLICT (company_id, role_key) DO UPDATE
              SET label = EXCLUDED.label,
                  linked_accounts = EXCLUDED.linked_accounts,
                  preferred_connectors = EXCLUDED.preferred_connectors,
                  allowed_toolkits = EXCLUDED.allowed_toolkits,
                  context_meta = EXCLUDED.context_meta,
                  updated_at = now()
           RETURNING company_id, role_key, label, linked_accounts, preferred_connectors,
                     allowed_toolkits, context_meta, created_at::text, updated_at::text"#,
    )
    .bind(company_id)
    .bind(&role_key)
    .bind(body.label.as_deref().map(str::trim))
    .bind(SqlxJson(json!(body.linked_accounts.unwrap_or_default())))
    .bind(SqlxJson(json!(body
        .preferred_connectors
        .unwrap_or_default())))
    .bind(SqlxJson(json!(body.allowed_toolkits.unwrap_or_default())))
    .bind(SqlxJson(body.context_meta.unwrap_or_else(|| json!({}))))
    .fetch_one(pool)
    .await
    .map_err(|e| db_err("connectors", e))?;
    Ok((StatusCode::CREATED, Json(json!({ "template": row }))))
}

async fn apply_connector_session_role_template(
    State(st): State<ConsoleState>,
    Path(company_id): Path<Uuid>,
    Json(body): Json<ApplyRoleTemplateBody>,
) -> Result<(StatusCode, Json<Value>), (StatusCode, Json<Value>)> {
    let Some(ref pool) = st.company_db else {
        return Err(no_db());
    };
    verify_company(pool, company_id).await?;
    let session_key = body.session_key.trim().to_string();
    let role_key = body.role_key.trim().to_ascii_lowercase();
    if session_key.is_empty() || role_key.is_empty() {
        return Err((
            StatusCode::BAD_REQUEST,
            Json(json!({ "error": "session_key and role_key required" })),
        ));
    }
    let tmpl = sqlx::query_as::<_, ConnectorSessionTemplateRow>(
        r#"SELECT company_id, role_key, label, linked_accounts, preferred_connectors,
                  allowed_toolkits, context_meta, created_at::text, updated_at::text
           FROM company_connector_session_templates
           WHERE company_id = $1 AND role_key = $2"#,
    )
    .bind(company_id)
    .bind(&role_key)
    .fetch_optional(pool)
    .await
    .map_err(|e| db_err("connectors", e))?;
    let Some(tmpl) = tmpl else {
        return Err((
            StatusCode::NOT_FOUND,
            Json(json!({ "error": "session template not found for role_key" })),
        ));
    };
    let linked: Vec<String> =
        serde_json::from_value(tmpl.linked_accounts.0.clone()).unwrap_or_default();
    let preferred: Vec<String> =
        serde_json::from_value(tmpl.preferred_connectors.0.clone()).unwrap_or_default();
    let toolkits: Vec<String> =
        serde_json::from_value(tmpl.allowed_toolkits.0.clone()).unwrap_or_default();

    let row = sqlx::query_as::<_, ConnectorSessionRow>(
        r#"INSERT INTO company_connector_sessions
              (company_id, session_key, user_ref, thread_id, linked_accounts,
               preferred_connectors, allowed_toolkits, context_meta, status, last_active_at)
           VALUES
              ($1,$2,$3,$4,$5::jsonb,$6::jsonb,$7::jsonb,$8::jsonb,$9,NOW())
           ON CONFLICT (company_id, session_key) DO UPDATE
              SET user_ref = EXCLUDED.user_ref,
                  thread_id = EXCLUDED.thread_id,
                  linked_accounts = EXCLUDED.linked_accounts,
                  preferred_connectors = EXCLUDED.preferred_connectors,
                  allowed_toolkits = EXCLUDED.allowed_toolkits,
                  context_meta = EXCLUDED.context_meta,
                  status = EXCLUDED.status,
                  last_active_at = NOW(),
                  updated_at = NOW()
           RETURNING id, company_id, session_key, user_ref, thread_id, linked_accounts,
                     preferred_connectors, allowed_toolkits, context_meta, status, last_active_at,
                     created_at::text, updated_at::text"#,
    )
    .bind(company_id)
    .bind(&session_key)
    .bind(body.user_ref.as_deref().map(str::trim))
    .bind(body.thread_id.as_deref().map(str::trim))
    .bind(SqlxJson(json!(linked)))
    .bind(SqlxJson(json!(preferred)))
    .bind(SqlxJson(json!(toolkits)))
    .bind(SqlxJson(tmpl.context_meta.0.clone()))
    .bind("active")
    .fetch_one(pool)
    .await
    .map_err(|e| db_err("connectors", e))?;
    Ok((
        StatusCode::CREATED,
        Json(json!({ "session": row, "applied_role": role_key })),
    ))
}
