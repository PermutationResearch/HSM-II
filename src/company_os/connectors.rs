use axum::{
    extract::{Extension, Path, Query, State},
    http::{HeaderMap, StatusCode},
    routing::{delete, get, post, put},
    Json, Router,
};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sqlx::types::Json as SqlxJson;
use uuid::Uuid;

use crate::console::ConsoleState;

mod support;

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
            "/api/company/companies/:company_id/connector-accounts/:account_id/agent-grants",
            get(list_connector_account_agent_grants).post(grant_connector_account_agent),
        )
        .route(
            "/api/company/companies/:company_id/connector-accounts/:account_id/agent-grants/:grant_id",
            delete(revoke_connector_account_agent_grant),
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
        .map(|_| "configured".to_string())
}

fn redacted_auth_state(auth: &Value) -> Value {
    if auth.get("__encrypted").is_some() {
        return json!({"redacted": true});
    }
    fn sensitive_key(key: &str) -> bool {
        super::work_package_governance::key_is_sensitive(key)
            || matches!(key.to_ascii_lowercase().as_str(), "cookie" | "session")
    }

    fn redact_value(key: Option<&str>, value: &Value) -> Value {
        if key.map(sensitive_key).unwrap_or(false) {
            return json!({ "redacted": true });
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

fn encrypt_auth_state(
    company_id: Uuid,
    provider: &str,
    account_ref: &str,
    auth: &Value,
) -> Result<Value, String> {
    let serialized = serde_json::to_string(auth).map_err(|e| e.to_string())?;
    let context = super::workspace_catalog::connector_secret_context(
        company_id,
        provider,
        account_ref,
        "auth_state",
    );
    let encrypted = super::workspace_catalog::encrypt_credential_secret_for(&context, &serialized)?;
    if encrypted.starts_with("enc:v2:") {
        Ok(json!({"__encrypted": encrypted}))
    } else {
        Err("connector vault writes require HSM_COMPANY_CREDENTIALS_KEY".to_string())
    }
}

pub(crate) fn decrypt_auth_state_stored(
    company_id: Uuid,
    provider: &str,
    account_ref: &str,
    auth: &Value,
) -> Result<Value, String> {
    let Some(envelope) = auth.get("__encrypted").and_then(Value::as_str) else {
        return Ok(auth.clone());
    };
    let context = super::workspace_catalog::connector_secret_context(
        company_id,
        provider,
        account_ref,
        "auth_state",
    );
    let plain = super::workspace_catalog::decrypt_company_secret_stored_for(&context, envelope)?;
    serde_json::from_str(&plain).map_err(|e| format!("invalid encrypted auth_state: {e}"))
}

fn redact_public_value(value: &Value) -> Value {
    let redacted = super::work_package_governance::redact_value(value);
    match redacted {
        Value::String(ref text) => match url::Url::parse(text) {
            Ok(url) if !url.username().is_empty() || url.password().is_some() => {
                Value::String("[redacted]".to_string())
            }
            _ => redacted,
        },
        Value::Array(items) => Value::Array(items.iter().map(redact_public_value).collect()),
        Value::Object(object) => Value::Object(
            object
                .iter()
                .map(|(key, value)| (key.clone(), redact_public_value(value)))
                .collect(),
        ),
        _ => redacted,
    }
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
        "config_meta": redact_public_value(&row.config_meta.0),
        "connector_key": row.connector_key,
        "user_ref": row.user_ref,
        "account_label": row.account_label,
        "credential_provider_key": row.credential_provider_key,
        "scopes": row.scopes.0,
        "auth_state": redacted_auth_state(&row.auth_state.0),
        "has_auth_state": has_auth_state,
        "token_refresh_status": row.token_refresh_status,
        "token_expires_at": row.token_expires_at,
        "access_token_hint": row.access_token_hint.map(|_| "[redacted]"),
        "last_success_at": row.last_success_at,
        "last_failure_at": row.last_failure_at,
        "last_error": row.last_error.map(|error| {
            super::work_package_governance::redact_value(&Value::String(error))
                .as_str().unwrap_or("[redacted]").to_string()
        }),
        "created_at": row.created_at,
        "updated_at": row.updated_at,
    })
}

fn public_trigger_subscription(row: TriggerSubscriptionRow) -> Value {
    let mut value = serde_json::to_value(row).unwrap_or_else(|_| json!({}));
    for field in ["filter_spec", "action_payload", "last_error"] {
        if let Some(raw) = value.get(field).cloned() {
            value[field] = redact_public_value(&raw);
        }
    }
    value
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
    executor_namespace: Option<&'static str>,
    notes: &'static str,
}

fn connector_templates() -> Vec<ConnectorTemplate> {
    vec![
        ConnectorTemplate {
            key: "github",
            label: "GitHub",
            category: "dev",
            provider_key: "github",
            auth_mode: "oauth2",
            trigger_kinds: &["webhook", "poll"],
            native_runtime: "openapi_http",
            executor_namespace: None,
            notes: "Code hosting, PRs, issues, and repo automation.",
        },
        ConnectorTemplate {
            key: "slack",
            label: "Slack",
            category: "comms",
            provider_key: "slack",
            auth_mode: "oauth2",
            trigger_kinds: &["webhook", "poll"],
            native_runtime: "openapi_http",
            executor_namespace: None,
            notes: "Messaging, notifications, and incident-room automation.",
        },
        ConnectorTemplate {
            key: "notion",
            label: "Notion",
            category: "knowledge",
            provider_key: "notion",
            auth_mode: "oauth2",
            trigger_kinds: &["poll"],
            native_runtime: "openapi_http",
            executor_namespace: None,
            notes: "Docs, databases, and operational knowledge sync.",
        },
        ConnectorTemplate {
            key: "gmail_business",
            label: "Gmail Business",
            category: "email",
            provider_key: "gmail",
            auth_mode: "oauth2",
            trigger_kinds: &["webhook", "poll"],
            native_runtime: "executor_mcp",
            executor_namespace: Some("google_gmail"),
            notes: "Mailbox workflows, operator queues, and outbound email automation.",
        },
        ConnectorTemplate {
            key: "google_ads",
            label: "Google Ads",
            category: "growth",
            provider_key: "google_ads",
            auth_mode: "oauth2",
            trigger_kinds: &["poll"],
            native_runtime: "executor_mcp",
            executor_namespace: Some("google_ads"),
            notes: "Campaign metrics, budget reads, and reporting triggers.",
        },
        ConnectorTemplate {
            key: "stripe",
            label: "Stripe",
            category: "finance",
            provider_key: "stripe",
            auth_mode: "oauth2",
            trigger_kinds: &["webhook"],
            native_runtime: "openapi_http",
            executor_namespace: None,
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
            executor_namespace: None,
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
            executor_namespace: None,
            notes: "Self-hosted Chromium sessions via BaseLayer /v1 with CDP connect, release, logs, artifacts, regions, runtime profiles, and idempotency.",
        },
    ]
}

fn discovery_templates() -> Vec<ConnectorTemplate> {
    let mut templates = connector_templates();
    for app in super::account_connectors::catalog_templates() {
        let Some(spec) = app["key"]
            .as_str()
            .and_then(super::account_connectors::connector)
        else {
            continue;
        };
        templates.retain(|row| row.key != spec.key);
        templates.push(ConnectorTemplate {
            key: spec.key,
            label: spec.display_name,
            category: spec.category,
            provider_key: spec.account_provider,
            auth_mode: "oauth2",
            trigger_kinds: &["manual"],
            native_runtime: if super::account_connectors::tools(spec).is_empty() {
                "executor_mcp"
            } else {
                "openapi_http"
            },
            executor_namespace: None,
            notes: spec.notes,
        });
    }
    templates
}

/// Renders the compile-time built-ins in the served catalog shape.
///
/// Only reached when the registry table is absent or unseeded; the rows in
/// `company_mcp_connectors` are the source of truth everywhere else.
///
/// Does not fill in `configured_connectors` / `linked_accounts` /
/// `catalog_tools` — the caller's post-`merge_catalog` pass unconditionally
/// overwrites those three fields on every row from the same count maps, so
/// computing them here was dead work.
fn static_catalog_templates() -> Vec<Value> {
    connector_templates()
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
                "executor_namespace": t.executor_namespace,
                "notes": t.notes,
                "endpoint_url": Value::Null,
                "builtin": true,
                "scope": "platform",
            })
        })
        .collect()
}

/// True when the registry migration has not been applied to this database.
///
/// `42P01` is `undefined_table`. Every other database error is a real failure
/// and must not be answered with a stale catalog.
fn registry_table_missing(error: &sqlx::Error) -> bool {
    matches!(error, sqlx::Error::Database(db) if db.code().as_deref() == Some("42P01"))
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

type ApiError = (StatusCode, Json<Value>);

#[derive(Clone, Copy, Debug, Default)]
pub(super) struct ConnectorCallerIdentity {
    pub(super) membership_id: Option<Uuid>,
    pub(super) company_agent_id: Option<Uuid>,
}

#[derive(Debug, Serialize, sqlx::FromRow)]
struct ConnectorAgentGrantRow {
    id: Uuid,
    agent_id: Uuid,
    agent_name: String,
    agent_role: String,
    status: String,
    revision: i64,
    granted_at: chrono::DateTime<chrono::Utc>,
    revoked_at: Option<chrono::DateTime<chrono::Utc>>,
    updated_at: chrono::DateTime<chrono::Utc>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct GrantConnectorAccountAgentBody {
    agent_id: Uuid,
}

pub(super) async fn connector_caller_identity_tx(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    company_id: Uuid,
    actor: &str,
) -> Result<Option<ConnectorCallerIdentity>, sqlx::Error> {
    let Some((kind, id)) =
        super::work_package_governance::principal_identity_ref_tx(tx, company_id, actor).await?
    else {
        return Ok(None);
    };
    Ok(Some(match kind {
        "human_membership" => ConnectorCallerIdentity {
            membership_id: Some(id),
            company_agent_id: None,
        },
        "company_agent" => ConnectorCallerIdentity {
            membership_id: None,
            company_agent_id: Some(id),
        },
        // Runtime bindings can still use company-shared accounts, but member
        // accounts are granted only to the stable company-agent registry.
        _ => ConnectorCallerIdentity::default(),
    }))
}

pub(super) async fn visible_connector_account_choices_tx(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    company_id: Uuid,
    caller: ConnectorCallerIdentity,
    provider: Option<&str>,
    connector_key: Option<&str>,
) -> Result<Vec<(Uuid, String)>, sqlx::Error> {
    sqlx::query_as(
        r#"SELECT account.id,COALESCE(account.account_label,account.provider||' account')
             FROM connector_accounts account
            WHERE account.company_id=$1
              AND account.status='active'
              AND account.config_meta->>'connection_source'='native_oauth'
              AND ($4::text IS NULL OR lower(account.provider)=$4)
              AND ($5::text IS NULL OR lower(account.connector_key)=$5)
              AND (NOT EXISTS (
                       SELECT 1 FROM company_connector_account_owners owner
                        WHERE owner.company_id=account.company_id AND owner.account_id=account.id
                   )
                   OR EXISTS (
                       SELECT 1 FROM company_connector_account_owners owner
                        WHERE owner.company_id=account.company_id AND owner.account_id=account.id
                          AND owner.membership_id=$2
                   )
                   OR EXISTS (
                       SELECT 1
                         FROM company_connector_account_agent_grants grant_row
                         JOIN company_connector_account_owners owner
                           ON owner.company_id=grant_row.company_id AND owner.account_id=grant_row.account_id
                         JOIN company_human_memberships membership
                           ON membership.company_id=owner.company_id AND membership.id=owner.membership_id
                         JOIN human_identities identity
                           ON identity.id=membership.human_identity_id
                        WHERE grant_row.company_id=account.company_id
                          AND grant_row.account_id=account.id
                          AND grant_row.agent_id=$3
                          AND grant_row.status='active'
                          AND membership.status='active'
                          AND identity.status='active'
                   ))
            ORDER BY lower(account.provider),lower(account.account_label),account.id"#,
    )
    .bind(company_id)
    .bind(caller.membership_id)
    .bind(caller.company_agent_id)
    .bind(provider.map(str::to_ascii_lowercase))
    .bind(connector_key.map(str::to_ascii_lowercase))
    .fetch_all(&mut **tx)
    .await
}

async fn connector_reader_tx(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    company_id: Uuid,
    headers: &HeaderMap,
) -> Result<(String, ConnectorCallerIdentity), ApiError> {
    let token = headers
        .get(super::work_package_governance::PRINCIPAL_TOKEN_HEADER)
        .and_then(|value| value.to_str().ok())
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .ok_or_else(|| {
            (
                StatusCode::UNAUTHORIZED,
                Json(json!({"error":"an authenticated company principal is required"})),
            )
        })?;
    let Some((_, actor)) =
        super::work_package_governance::verify_principal_token_read_only_tx(tx, company_id, token)
            .await
            .map_err(|error| db_err("connector account reader", error))?
    else {
        return Err((
            StatusCode::UNAUTHORIZED,
            Json(json!({"error":"invalid, expired, revoked, or inactive principal token"})),
        ));
    };
    let identity = connector_caller_identity_tx(tx, company_id, &actor)
        .await
        .map_err(|error| db_err("connector account reader identity", error))?
        .ok_or_else(|| {
            (
                StatusCode::FORBIDDEN,
                Json(json!({"error":"an active company member or agent is required"})),
            )
        })?;
    Ok((actor, identity))
}

#[derive(Debug, Deserialize)]
pub(super) struct PutConnectorAccountBody {
    provider: String,
    account_ref: String,
    #[serde(default)]
    connector_key: Option<String>,
    #[serde(default)]
    user_ref: Option<String>,
    #[serde(default)]
    visibility: Option<String>,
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

fn public_connector_session(row: ConnectorSessionRow) -> Value {
    let mut value = serde_json::to_value(row).unwrap_or_else(|_| json!({}));
    for field in ["linked_accounts", "context_meta"] {
        if let Some(raw) = value.get(field).cloned() {
            value[field] = redact_public_value(&raw);
        }
    }
    value
}

fn public_connector_template(row: ConnectorSessionTemplateRow) -> Value {
    let mut value = serde_json::to_value(row).unwrap_or_else(|_| json!({}));
    for field in ["linked_accounts", "context_meta"] {
        if let Some(raw) = value.get(field).cloned() {
            value[field] = redact_public_value(&raw);
        }
    }
    value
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

    // Resolve registry overrides first, then add reviewed account apps missing
    // from older seeds. Disabled overrides must survive until that merge.
    let registry = super::mcp_registry::effective_connector_rows(pool, company_id).await;
    let templates = match registry {
        Ok(rows) if !rows.is_empty() => rows
            .into_iter()
            .map(|row| {
                json!({
                    "key": row.connector_key,
                    "label": row.label,
                    "category": row.category,
                    "provider_key": row.provider_key,
                    "auth_mode": row.auth_mode,
                    "trigger_kinds": row.trigger_kinds,
                    "native_runtime": row.native_runtime,
                    "executor_namespace": row.executor_namespace,
                    "notes": row.notes,
                    "endpoint_url": row.endpoint_url,
                    "builtin": row.builtin,
                    "scope": if row.company_id.is_none() { "platform" } else { "company" },
                    "status": row.status,
                })
            })
            .collect::<Vec<_>>(),
        Ok(_) => static_catalog_templates(),
        Err(error) if registry_table_missing(&error) => static_catalog_templates(),
        Err(error) => return Err(db_err("connectors", error)),
    };
    // Keep disabled descriptors visible for diagnosis, without restoring them
    // to the executable/discovery catalog.
    let unavailable = templates
        .iter()
        .filter(|row| row["status"] == "disabled")
        .cloned()
        .collect::<Vec<_>>();
    let templates = super::account_connectors::merge_catalog(templates)
        .into_iter()
        .chain(unavailable)
        .map(support::classify)
        .map(|mut row| {
            let provider = row["provider_key"].as_str().unwrap_or_default().to_string();
            row["configured_connectors"] =
                json!(connector_map.get(&provider).copied().unwrap_or(0));
            row["linked_accounts"] = json!(account_map.get(&provider).copied().unwrap_or(0));
            row["catalog_tools"] = json!(tool_map.get(&provider).copied().unwrap_or(0));
            row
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
    headers: HeaderMap,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let Some(ref pool) = st.company_db else {
        return Err(no_db());
    };
    verify_company(pool, company_id).await?;
    let mut tx = pool
        .begin()
        .await
        .map_err(|error| db_err("connector account list begin", error))?;
    sqlx::query("SELECT company_set_tenant_context($1)")
        .bind(company_id)
        .execute(&mut *tx)
        .await
        .map_err(|error| db_err("connector account list tenant", error))?;
    let (_, caller) = connector_reader_tx(&mut tx, company_id, &headers).await?;
    let rows = sqlx::query_as::<_, ConnectorAccountRow>(
        r#"SELECT id, company_id, provider, account_ref, status, config_meta,
                  connector_key, user_ref, account_label, credential_provider_key,
                  scopes, auth_state, token_refresh_status, token_expires_at, access_token_hint,
                  last_success_at, last_failure_at, last_error,
                  created_at::text, updated_at::text
           FROM connector_accounts account
           WHERE company_id = $1
             AND (NOT EXISTS (
                      SELECT 1 FROM company_connector_account_owners owner
                       WHERE owner.company_id=account.company_id AND owner.account_id=account.id
                  )
                  OR EXISTS (
                      SELECT 1 FROM company_connector_account_owners owner
                       WHERE owner.company_id=account.company_id AND owner.account_id=account.id
                         AND owner.membership_id=$2
                  )
                  OR EXISTS (
                      SELECT 1
                        FROM company_connector_account_agent_grants grant_row
                        JOIN company_connector_account_owners owner
                          ON owner.company_id=grant_row.company_id AND owner.account_id=grant_row.account_id
                        JOIN company_human_memberships membership
                          ON membership.company_id=owner.company_id AND membership.id=owner.membership_id
                        JOIN human_identities identity ON identity.id=membership.human_identity_id
                       WHERE grant_row.company_id=account.company_id
                         AND grant_row.account_id=account.id
                         AND grant_row.agent_id=$3
                         AND grant_row.status='active'
                         AND membership.status='active'
                         AND identity.status='active'
                  ))
           ORDER BY lower(provider), lower(account_ref)"#,
    )
    .bind(company_id)
    .bind(caller.membership_id)
    .bind(caller.company_agent_id)
    .fetch_all(&mut *tx)
    .await
    .map_err(|e| db_err("connectors", e))?;
    let account_ids = rows.iter().map(|row| row.id).collect::<Vec<_>>();
    let owners: Vec<(Uuid, Uuid)> = sqlx::query_as(
        "SELECT account_id,membership_id FROM company_connector_account_owners WHERE company_id=$1 AND account_id=ANY($2)",
    )
    .bind(company_id)
    .bind(&account_ids)
    .fetch_all(&mut *tx)
    .await
    .map_err(|error| db_err("connector account ownership", error))?;
    let owners = owners
        .into_iter()
        .collect::<std::collections::HashMap<_, _>>();
    let accounts = rows
        .into_iter()
        .map(|row| {
            let owner = owners.get(&row.id).copied();
            let can_manage_agent_grants =
                row.status == "active" && owner.is_some() && owner == caller.membership_id;
            let mut account = public_connector_account(row);
            account["ownership_scope"] = json!(if owner.is_some() {
                "member_owned"
            } else {
                "company_shared"
            });
            account["can_manage_agent_grants"] = json!(can_manage_agent_grants);
            account
        })
        .collect::<Vec<_>>();
    tx.commit()
        .await
        .map_err(|error| db_err("connector account list commit", error))?;
    Ok(Json(json!({ "accounts": accounts })))
}

async fn require_member_owned_account_tx(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    company_id: Uuid,
    actor: &str,
    account_id: Uuid,
) -> Result<Uuid, ApiError> {
    let caller = connector_caller_identity_tx(tx, company_id, actor)
        .await
        .map_err(|error| db_err("connector grant principal", error))?
        .ok_or_else(|| {
            (
                StatusCode::FORBIDDEN,
                Json(json!({"error":"an active company member is required"})),
            )
        })?;
    let membership_id = caller.membership_id.ok_or_else(|| {
        (
            StatusCode::FORBIDDEN,
            Json(json!({"error":"only the authenticated member who owns this account can manage its agent grants"})),
        )
    })?;
    let owns_active_account: bool = sqlx::query_scalar(
        r#"SELECT EXISTS(
               SELECT 1
                 FROM connector_accounts account
                 JOIN company_connector_account_owners owner
                   ON owner.company_id=account.company_id AND owner.account_id=account.id
                 JOIN company_human_memberships membership
                   ON membership.company_id=owner.company_id AND membership.id=owner.membership_id
                 JOIN human_identities identity ON identity.id=membership.human_identity_id
                WHERE account.company_id=$1 AND account.id=$2
                  AND owner.membership_id=$3 AND account.status='active'
                  AND membership.status='active' AND identity.status='active'
           )"#,
    )
    .bind(company_id)
    .bind(account_id)
    .bind(membership_id)
    .fetch_one(&mut **tx)
    .await
    .map_err(|error| db_err("connector grant ownership", error))?;
    if !owns_active_account {
        return Err((
            StatusCode::NOT_FOUND,
            Json(json!({"error":"active member-owned connector account not found"})),
        ));
    }
    Ok(membership_id)
}

async fn list_connector_account_agent_grants(
    State(st): State<ConsoleState>,
    Path((company_id, account_id)): Path<(Uuid, Uuid)>,
    headers: HeaderMap,
) -> Result<Json<Value>, ApiError> {
    let Some(pool) = st.company_db.as_ref() else {
        return Err(no_db());
    };
    verify_company(pool, company_id).await?;
    let mut tx = pool
        .begin()
        .await
        .map_err(|error| db_err("connector grant list begin", error))?;
    sqlx::query("SELECT company_set_tenant_context($1)")
        .bind(company_id)
        .execute(&mut *tx)
        .await
        .map_err(|error| db_err("connector grant list tenant", error))?;
    let (actor, _) = connector_reader_tx(&mut tx, company_id, &headers).await?;
    let membership_id =
        require_member_owned_account_tx(&mut tx, company_id, &actor, account_id).await?;
    let agents: Vec<(Uuid, String, String)> = sqlx::query_as(
        r#"SELECT id,name,role FROM company_agents
            WHERE company_id=$1 AND status='active' AND adapter_type IS NOT NULL
            ORDER BY lower(name),id"#,
    )
    .bind(company_id)
    .fetch_all(&mut *tx)
    .await
    .map_err(|error| db_err("connector grant agent list", error))?;
    let grants = sqlx::query_as::<_, ConnectorAgentGrantRow>(
        r#"SELECT grant_row.id,grant_row.agent_id,agent.name AS agent_name,
                  agent.role AS agent_role,grant_row.status,grant_row.revision,
                  grant_row.granted_at,grant_row.revoked_at,grant_row.updated_at
             FROM company_connector_account_agent_grants grant_row
             JOIN company_agents agent
               ON agent.company_id=grant_row.company_id AND agent.id=grant_row.agent_id
            WHERE grant_row.company_id=$1 AND grant_row.account_id=$2
            ORDER BY lower(agent.name),grant_row.id"#,
    )
    .bind(company_id)
    .bind(account_id)
    .fetch_all(&mut *tx)
    .await
    .map_err(|error| db_err("connector grant list", error))?;
    tx.commit()
        .await
        .map_err(|error| db_err("connector grant list commit", error))?;
    Ok(Json(json!({
        "account_id": account_id,
        "owner_membership_id": membership_id,
        "agents": agents.into_iter().map(|(id,name,role)| json!({"id":id,"name":name,"role":role})).collect::<Vec<_>>(),
        "grants": grants,
    })))
}

async fn grant_connector_account_agent(
    State(st): State<ConsoleState>,
    Path((company_id, account_id)): Path<(Uuid, Uuid)>,
    headers: HeaderMap,
    Extension(admission): Extension<super::http_api::VerifiedMutationAdmission>,
    Json(body): Json<GrantConnectorAccountAgentBody>,
) -> Result<(StatusCode, Json<Value>), ApiError> {
    let Some(pool) = st.company_db.as_ref() else {
        return Err(no_db());
    };
    admission.require_company(company_id)?;
    verify_company(pool, company_id).await?;
    let mut tx = pool
        .begin()
        .await
        .map_err(|error| db_err("connector grant begin", error))?;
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
    let membership_id =
        require_member_owned_account_tx(&mut tx, company_id, &actor, account_id).await?;
    let agent: Option<(String, String)> = sqlx::query_as(
        r#"SELECT name,role FROM company_agents
            WHERE company_id=$1 AND id=$2 AND status='active' AND adapter_type IS NOT NULL
            FOR SHARE"#,
    )
    .bind(company_id)
    .bind(body.agent_id)
    .fetch_optional(&mut *tx)
    .await
    .map_err(|error| db_err("connector grant target", error))?;
    let Some((agent_name, agent_role)) = agent else {
        return Err((
            StatusCode::NOT_FOUND,
            Json(json!({"error":"active model-backed company agent not found"})),
        ));
    };
    let (grant_id, revision): (Uuid, i64) = sqlx::query_as(
        r#"INSERT INTO company_connector_account_agent_grants
              (company_id,account_id,agent_id,granted_by_membership_id)
           VALUES($1,$2,$3,$4)
           ON CONFLICT(company_id,account_id,agent_id) DO UPDATE
              SET status='active',revision=company_connector_account_agent_grants.revision+1,
                  granted_by_membership_id=EXCLUDED.granted_by_membership_id,
                  revoked_by_membership_id=NULL,granted_at=clock_timestamp(),revoked_at=NULL,
                  updated_at=clock_timestamp()
           RETURNING id,revision"#,
    )
    .bind(company_id)
    .bind(account_id)
    .bind(body.agent_id)
    .bind(membership_id)
    .fetch_one(&mut *tx)
    .await
    .map_err(|error| db_err("connector grant upsert", error))?;
    super::tool_catalog::record_governed_receipt_tx(
        &mut tx,
        company_id,
        &actor,
        "connector_account_agent_granted",
        "connector_account_agent_grant",
        &grant_id.to_string(),
        json!({"account_id":account_id,"agent_id":body.agent_id,"agent_name":agent_name,
            "agent_role":agent_role,"revision":revision,"owner_membership_id":membership_id}),
        &governance,
    )
    .await?;
    tx.commit()
        .await
        .map_err(|error| db_err("connector grant commit", error))?;
    Ok((
        StatusCode::CREATED,
        Json(
            json!({"grant_id":grant_id,"account_id":account_id,"agent_id":body.agent_id,
            "agent_name":agent_name,"revision":revision,"status":"active"}),
        ),
    ))
}

async fn revoke_connector_account_agent_grant(
    State(st): State<ConsoleState>,
    Path((company_id, account_id, grant_id)): Path<(Uuid, Uuid, Uuid)>,
    headers: HeaderMap,
    Extension(admission): Extension<super::http_api::VerifiedMutationAdmission>,
) -> Result<Json<Value>, ApiError> {
    let Some(pool) = st.company_db.as_ref() else {
        return Err(no_db());
    };
    admission.require_company(company_id)?;
    verify_company(pool, company_id).await?;
    let mut tx = pool
        .begin()
        .await
        .map_err(|error| db_err("connector grant revoke begin", error))?;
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
    let membership_id =
        require_member_owned_account_tx(&mut tx, company_id, &actor, account_id).await?;
    let revoked: Option<(Uuid, String, i64)> = sqlx::query_as(
        r#"UPDATE company_connector_account_agent_grants grant_row
              SET status='revoked',revision=grant_row.revision+1,
                  revoked_by_membership_id=$4,revoked_at=clock_timestamp(),updated_at=clock_timestamp()
             FROM company_agents agent
            WHERE grant_row.company_id=$1 AND grant_row.account_id=$2 AND grant_row.id=$3
              AND grant_row.status='active'
              AND agent.company_id=grant_row.company_id AND agent.id=grant_row.agent_id
           RETURNING grant_row.agent_id,agent.name,grant_row.revision"#,
    )
    .bind(company_id)
    .bind(account_id)
    .bind(grant_id)
    .bind(membership_id)
    .fetch_optional(&mut *tx)
    .await
    .map_err(|error| db_err("connector grant revoke", error))?;
    let Some((agent_id, agent_name, revision)) = revoked else {
        let exists: bool = sqlx::query_scalar(
            "SELECT EXISTS(SELECT 1 FROM company_connector_account_agent_grants WHERE company_id=$1 AND account_id=$2 AND id=$3)",
        )
        .bind(company_id)
        .bind(account_id)
        .bind(grant_id)
        .fetch_one(&mut *tx)
        .await
        .map_err(|error| db_err("connector grant revoke replay", error))?;
        if !exists {
            return Err((
                StatusCode::NOT_FOUND,
                Json(json!({"error":"connector agent grant not found"})),
            ));
        }
        tx.commit()
            .await
            .map_err(|error| db_err("connector grant revoke replay commit", error))?;
        return Ok(Json(json!({"revoked":false,"grant_id":grant_id})));
    };
    super::tool_catalog::record_governed_receipt_tx(
        &mut tx,
        company_id,
        &actor,
        "connector_account_agent_revoked",
        "connector_account_agent_grant",
        &grant_id.to_string(),
        json!({"account_id":account_id,"agent_id":agent_id,"agent_name":agent_name,
            "revision":revision,"owner_membership_id":membership_id}),
        &governance,
    )
    .await?;
    tx.commit()
        .await
        .map_err(|error| db_err("connector grant revoke commit", error))?;
    Ok(Json(
        json!({"revoked":true,"grant_id":grant_id,"agent_id":agent_id,
        "agent_name":agent_name,"revision":revision}),
    ))
}

pub(super) async fn put_connector_account(
    State(st): State<ConsoleState>,
    Path(company_id): Path<Uuid>,
    headers: HeaderMap,
    Json(body): Json<PutConnectorAccountBody>,
) -> Result<(StatusCode, Json<Value>), (StatusCode, Json<Value>)> {
    put_connector_account_inner(st, company_id, headers, body, None).await
}

/// Only the verified provider callback can atomically activate bundled account
/// tools. Public account edits cannot request provisioning with a metadata flag.
pub(super) async fn put_oauth_connector_account(
    st: ConsoleState,
    company_id: Uuid,
    headers: HeaderMap,
    body: PutConnectorAccountBody,
    spec: super::account_connectors::AccountConnector,
    access_verified: bool,
) -> Result<(StatusCode, Json<Value>), (StatusCode, Json<Value>)> {
    put_connector_account_inner(st, company_id, headers, body, Some((spec, access_verified))).await
}

async fn put_connector_account_inner(
    st: ConsoleState,
    company_id: Uuid,
    headers: HeaderMap,
    body: PutConnectorAccountBody,
    oauth: Option<(super::account_connectors::AccountConnector, bool)>,
) -> Result<(StatusCode, Json<Value>), (StatusCode, Json<Value>)> {
    let Some(ref pool) = st.company_db else {
        return Err(no_db());
    };
    verify_company(pool, company_id).await?;
    let mut tx = pool.begin().await.map_err(|e| db_err("connectors", e))?;
    super::http_api::lock_mutation_authority_tx(
        &mut tx,
        company_id,
        super::work_package_governance::SCOPE_CONNECTORS,
    )
    .await?;
    let (actor, governance) = if oauth.is_some() {
        super::tool_catalog::require_governed_principal_revalidation_tx(
            &mut tx,
            company_id,
            &headers,
            "company_os:connectors",
        )
        .await?
    } else {
        super::tool_catalog::require_governed_principal_tx(
            &mut tx,
            company_id,
            &headers,
            "company_os:connectors",
        )
        .await?
    };
    let caller = connector_caller_identity_tx(&mut tx, company_id, &actor)
        .await
        .map_err(|error| db_err("connector account owner identity", error))?
        .ok_or_else(|| {
            (
                StatusCode::FORBIDDEN,
                Json(json!({"error":"an active company member or agent is required"})),
            )
        })?;
    let requested_visibility = body.visibility.as_deref().map(str::trim);
    if requested_visibility.is_some_and(|value| !matches!(value, "member" | "company_shared")) {
        return Err((
            StatusCode::BAD_REQUEST,
            Json(json!({"error":"visibility must be member or company_shared"})),
        ));
    }
    let can_share_with_company: bool = if let Some(membership_id) = caller.membership_id {
        sqlx::query_scalar(
            "SELECT EXISTS(SELECT 1 FROM company_human_memberships membership JOIN human_identities identity ON identity.id=membership.human_identity_id WHERE membership.company_id=$1 AND membership.id=$2 AND membership.status='active' AND identity.status='active' AND membership.role IN ('owner','admin'))",
        )
        .bind(company_id)
        .bind(membership_id)
        .fetch_one(&mut *tx)
        .await
        .map_err(|error| db_err("connector account sharing authority", error))?
    } else {
        sqlx::query_scalar(
            "SELECT EXISTS(SELECT 1 FROM company_agents WHERE company_id=$1 AND name=$2 AND status='active' AND lower(role) IN ('owner','admin') AND adapter_type IS NULL)",
        )
        .bind(company_id)
        .bind(&actor)
        .fetch_one(&mut *tx)
        .await
        .map_err(|error| db_err("connector account sharing authority", error))?
    };
    if requested_visibility == Some("member") && caller.membership_id.is_none() {
        return Err((
            StatusCode::FORBIDDEN,
            Json(
                json!({"error":"member-owned connector accounts require an authenticated human membership"}),
            ),
        ));
    }
    if requested_visibility == Some("company_shared") && !can_share_with_company {
        return Err((
            StatusCode::FORBIDDEN,
            Json(
                json!({"error":"sharing a connector account with the company requires owner or admin authority"}),
            ),
        ));
    }
    if let Some((spec, _)) = oauth {
        if super::connector_oauth::registered_service(&mut tx, company_id, spec.key)
            .await?
            .is_none()
        {
            return Err((
                StatusCode::CONFLICT,
                Json(
                    json!({"error":"This connector was disabled or changed during sign-in. The account was not activated."}),
                ),
            ));
        }
    }
    let provider = body.provider.trim().to_ascii_lowercase();
    let account_ref = body.account_ref.trim().to_string();
    if provider.is_empty() || account_ref.is_empty() {
        return Err((
            StatusCode::BAD_REQUEST,
            Json(json!({ "error": "provider and account_ref required" })),
        ));
    }
    if body
        .config_meta
        .as_ref()
        .is_some_and(|value| super::work_package_governance::redact_value(value) != *value)
    {
        return Err((
            StatusCode::BAD_REQUEST,
            Json(json!({
                "error": "config_meta contains credential material; put secrets in auth_state"
            })),
        ));
    }
    let status = body
        .status
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("active");
    let ownership_lock = format!("connector-account-upsert:{company_id}:{provider}:{account_ref}");
    sqlx::query("SELECT pg_advisory_xact_lock(hashtextextended($1,0))")
        .bind(ownership_lock)
        .execute(&mut *tx)
        .await
        .map_err(|error| db_err("connector account ownership lock", error))?;
    let existing: Option<(SqlxJson<Value>, Option<String>)> = sqlx::query_as(
        "SELECT auth_state, refresh_token FROM connector_accounts WHERE company_id=$1 AND provider=$2 AND account_ref=$3 FOR UPDATE",
    )
    .bind(company_id).bind(&provider).bind(&account_ref).fetch_optional(&mut *tx).await
    .map_err(|e| db_err("connectors", e))?;
    let existing_owner_membership_id: Option<Uuid> = sqlx::query_scalar(
        r#"SELECT owner.membership_id
             FROM connector_accounts account
             JOIN company_connector_account_owners owner
               ON owner.company_id=account.company_id AND owner.account_id=account.id
            WHERE account.company_id=$1 AND account.provider=$2 AND account.account_ref=$3"#,
    )
    .bind(company_id)
    .bind(&provider)
    .bind(&account_ref)
    .fetch_optional(&mut *tx)
    .await
    .map_err(|error| db_err("connector account existing owner", error))?;
    if existing_owner_membership_id.is_some()
        && existing_owner_membership_id != caller.membership_id
    {
        return Err((
            StatusCode::FORBIDDEN,
            Json(
                json!({"error":"only the owning company member can update this connector account"}),
            ),
        ));
    }
    let existing_visibility = if existing_owner_membership_id.is_some() {
        "member"
    } else {
        "company_shared"
    };
    if existing.is_some()
        && requested_visibility.is_some_and(|visibility| visibility != existing_visibility)
    {
        return Err((
            StatusCode::CONFLICT,
            Json(
                json!({"error":"connector account ownership cannot be changed during an update; create a new account with the intended visibility"}),
            ),
        ));
    }
    let owner_membership_id_for_new = if existing.is_none() {
        match requested_visibility {
            Some("company_shared") => None,
            Some("member") => caller.membership_id,
            _ => caller.membership_id,
        }
    } else {
        existing_owner_membership_id
    };
    let legacy_auth_needs_rewrap = body.auth_state.is_none()
        && existing.as_ref().is_some_and(|(auth, _)| {
            auth.0.as_object().is_some_and(|object| {
                !object.is_empty()
                    && object
                        .get("__encrypted")
                        .and_then(Value::as_str)
                        .is_none_or(|stored| !stored.starts_with("enc:v2:"))
            })
        });
    let auth_state_supplied = body.auth_state.is_some() || legacy_auth_needs_rewrap;
    let config_meta_supplied = body.config_meta.is_some();
    let raw_auth_state = match body.auth_state.clone() {
        Some(value) => value,
        None if legacy_auth_needs_rewrap => {
            let stored = &existing.as_ref().unwrap().0 .0;
            if stored.get("__encrypted").is_some() {
                decrypt_auth_state_stored(company_id, &provider, &account_ref, stored)
                    .map_err(|e| (StatusCode::FAILED_DEPENDENCY, Json(json!({"error":e}))))?
            } else {
                stored.clone()
            }
        }
        None => json!({}),
    };
    let has_access = raw_auth_state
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
    let access_hint = access_token_hint(&raw_auth_state);
    let auth_state = if auth_state_supplied {
        encrypt_auth_state(company_id, &provider, &account_ref, &raw_auth_state)
            .map_err(|e| (StatusCode::SERVICE_UNAVAILABLE, Json(json!({"error": e}))))?
    } else {
        json!({})
    };
    let refresh_trim = body
        .refresh_token
        .as_ref()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty());
    let refresh_context = super::workspace_catalog::connector_secret_context(
        company_id,
        &provider,
        &account_ref,
        "refresh_token",
    );
    if body.refresh_token.is_none() && oauth.is_none() {
        if let Some(stored) = existing
            .as_ref()
            .and_then(|(_, refresh)| refresh.as_deref())
            .filter(|stored| stored.starts_with("enc:v2:"))
        {
            super::workspace_catalog::decrypt_company_secret_stored_for(&refresh_context, stored)
                .map_err(|e| (StatusCode::FAILED_DEPENDENCY, Json(json!({"error":e}))))?;
        }
    }
    let refresh_for_write = match refresh_trim {
        Some(value) => Some(value),
        None if oauth.is_some() => None,
        None => existing
            .as_ref()
            .and_then(|(_, refresh)| refresh.as_deref())
            .filter(|value| !value.starts_with("enc:v2:"))
            .map(|stored| {
                if stored.starts_with("enc:") {
                    super::workspace_catalog::decrypt_company_secret_stored_for(
                        &refresh_context,
                        stored,
                    )
                } else {
                    Ok(stored.to_string())
                }
            })
            .transpose()
            .map_err(|e| (StatusCode::FAILED_DEPENDENCY, Json(json!({"error":e}))))?,
    };
    let encrypted_refresh = refresh_for_write
        .as_deref()
        .map(|secret| {
            super::workspace_catalog::encrypt_credential_secret_for(&refresh_context, secret)
        })
        .transpose()
        .map_err(|e| (StatusCode::SERVICE_UNAVAILABLE, Json(json!({"error": e}))))?;
    if encrypted_refresh
        .as_deref()
        .is_some_and(|value| !value.starts_with("enc:v2:"))
    {
        return Err((
            StatusCode::SERVICE_UNAVAILABLE,
            Json(json!({
                "error": "connector vault writes require HSM_COMPANY_CREDENTIALS_KEY"
            })),
        ));
    }

    let mut row = sqlx::query_as::<_, ConnectorAccountRow>(
        r#"INSERT INTO connector_accounts
              (company_id, provider, account_ref, status, config_meta, connector_key, user_ref,
               account_label, credential_provider_key, scopes, auth_state,
               refresh_token, token_expires_at, token_refresh_status, access_token_hint)
           VALUES
              ($1,$2,$3,$4,$5::jsonb,$6,$7,$8,$9,$10::jsonb,$11::jsonb,$12,$13,
               COALESCE(NULLIF($14::text, ''), 'not_configured'),
               $15)
           ON CONFLICT (company_id, provider, account_ref) DO UPDATE
              SET status = EXCLUDED.status,
                  config_meta = CASE WHEN $17 THEN EXCLUDED.config_meta ELSE connector_accounts.config_meta END,
                  connector_key = EXCLUDED.connector_key,
                  user_ref = EXCLUDED.user_ref,
                  account_label = EXCLUDED.account_label,
                  credential_provider_key = EXCLUDED.credential_provider_key,
                  scopes = EXCLUDED.scopes,
                  auth_state = CASE WHEN $16 THEN EXCLUDED.auth_state ELSE connector_accounts.auth_state END,
                  refresh_token = CASE WHEN $19 THEN EXCLUDED.refresh_token ELSE COALESCE(EXCLUDED.refresh_token, connector_accounts.refresh_token) END,
                  token_refresh_claim = CASE WHEN $16 OR $18 THEN NULL ELSE connector_accounts.token_refresh_claim END,
                  token_refresh_generation = connector_accounts.token_refresh_generation + CASE WHEN $16 OR $18 THEN 1 ELSE 0 END,
                  token_expires_at = CASE WHEN $19 THEN EXCLUDED.token_expires_at ELSE COALESCE(EXCLUDED.token_expires_at, connector_accounts.token_expires_at) END,
                  -- Gated on the same $16 (auth_state_supplied) flag as
                  -- auth_state itself: when the caller replaces auth_state
                  -- with a version that has no access_token, the hint must
                  -- clear to NULL along with it rather than keep advertising
                  -- a hint for a token no longer in the vault.
                  access_token_hint = CASE WHEN $16 THEN EXCLUDED.access_token_hint ELSE connector_accounts.access_token_hint END,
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
    .bind(encrypted_refresh.as_deref())
    .bind(body.token_expires_at)
    .bind(token_refresh_update.as_deref())
    .bind(access_hint.as_deref())
    .bind(auth_state_supplied)
    .bind(config_meta_supplied)
    .bind(has_refresh)
    .bind(oauth.is_some())
    .fetch_one(&mut *tx)
    .await
    .map_err(|e| db_err("connectors", e))?;
    if existing.is_none() {
        if let Some(membership_id) = owner_membership_id_for_new {
            sqlx::query(
                "INSERT INTO company_connector_account_owners(company_id,account_id,membership_id) VALUES($1,$2,$3)",
            )
            .bind(company_id)
            .bind(row.id)
            .bind(membership_id)
            .execute(&mut *tx)
            .await
            .map_err(|error| db_err("connector account owner create", error))?;
        }
    }
    let owner_membership_id = existing_owner_membership_id.or(owner_membership_id_for_new);
    if body.auth_state.is_none() {
        if let Some(stored) = existing
            .as_ref()
            .and_then(|(auth, _)| auth.0.get("__encrypted"))
            .and_then(Value::as_str)
            .filter(|stored| stored.starts_with("enc:v2:"))
        {
            let wrapped = json!({"__encrypted":stored});
            decrypt_auth_state_stored(company_id, &provider, &account_ref, &wrapped)
                .map_err(|e| (StatusCode::FAILED_DEPENDENCY, Json(json!({"error":e}))))?;
        }
    }
    let installed_tools = if let Some((spec, access_verified)) = oauth {
        if provider != spec.account_provider || row.connector_key.as_deref() != Some(spec.key) {
            return Err((
                StatusCode::BAD_REQUEST,
                Json(json!({"error":"OAuth account identity does not match the connector."})),
            ));
        }
        let keys = super::account_connectors::install_tools_tx(&mut tx, company_id, spec).await?;
        row.last_success_at = sqlx::query_scalar("UPDATE connector_accounts SET last_success_at=CASE WHEN $3 THEN NOW() ELSE NULL END,last_failure_at=NULL,last_error=NULL WHERE id=$1 AND company_id=$2 RETURNING last_success_at")
            .bind(row.id).bind(company_id).bind(access_verified).fetch_one(&mut *tx).await.map_err(|e| db_err("OAuth account verification",e))?;
        row.last_error = None;
        row.last_failure_at = None;
        keys
    } else {
        vec![]
    };
    sqlx::query("INSERT INTO governance_events(company_id,actor,action,subject_type,subject_id,payload,origin) VALUES($1,$2,'authored_connector_account_upserted','connector_account',$3,$4,'system')")
        .bind(company_id).bind(&actor).bind(row.id.to_string())
        .bind(SqlxJson(super::work_package_governance::with_governance(
            json!({"provider":provider,"account_ref":account_ref,"installed_tools":installed_tools,
                "ownership_scope":if owner_membership_id.is_some() { "member_owned" } else { "company_shared" }}), &governance)))
        .execute(&mut *tx).await.map_err(|e| db_err("connectors", e))?;
    tx.commit().await.map_err(|e| db_err("connectors", e))?;
    let can_manage_agent_grants = row.status == "active"
        && owner_membership_id.is_some()
        && owner_membership_id == caller.membership_id;
    let mut public_account = public_connector_account(row);
    public_account["ownership_scope"] = json!(if owner_membership_id.is_some() {
        "member_owned"
    } else {
        "company_shared"
    });
    public_account["can_manage_agent_grants"] = json!(can_manage_agent_grants);
    Ok((
        StatusCode::CREATED,
        Json(json!({ "account": public_account })),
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
    Ok(Json(
        json!({ "sessions": rows.into_iter().map(public_connector_session).collect::<Vec<_>>() }),
    ))
}

async fn put_connector_session(
    State(st): State<ConsoleState>,
    Path((company_id, session_key)): Path<(Uuid, String)>,
    headers: HeaderMap,
    Json(body): Json<PutConnectorSessionBody>,
) -> Result<(StatusCode, Json<Value>), (StatusCode, Json<Value>)> {
    let Some(ref pool) = st.company_db else {
        return Err(no_db());
    };
    verify_company(pool, company_id).await?;
    let mut tx = pool.begin().await.map_err(|e| db_err("connectors", e))?;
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
        super::work_package_governance::SCOPE_CONNECTORS,
    )
    .await?;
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
    .bind(
        body.user_ref
            .as_deref()
            .map(str::trim)
            .map(super::work_package_governance::redact_secret_text),
    )
    .bind(
        body.thread_id
            .as_deref()
            .map(str::trim)
            .map(super::work_package_governance::redact_secret_text),
    )
    .bind(SqlxJson(redact_public_value(&json!(body
        .linked_accounts
        .unwrap_or_default()))))
    .bind(SqlxJson(redact_public_value(&json!(body
        .preferred_connectors
        .unwrap_or_default()))))
    .bind(SqlxJson(redact_public_value(&json!(body
        .allowed_toolkits
        .unwrap_or_default()))))
    .bind(SqlxJson(super::work_package_governance::redact_value(
        &body.context_meta.unwrap_or_else(|| json!({})),
    )))
    .bind(status)
    .fetch_one(&mut *tx)
    .await
    .map_err(|e| db_err("connectors", e))?;
    super::tool_catalog::record_governed_receipt_tx(
        &mut tx,
        company_id,
        &actor,
        "authored_connector_session_upserted",
        "connector_session",
        &row.id.to_string(),
        json!({"session_key":session_key}),
        &governance,
    )
    .await?;
    tx.commit().await.map_err(|e| db_err("connectors", e))?;
    Ok((
        StatusCode::CREATED,
        Json(json!({ "session": public_connector_session(row) })),
    ))
}

#[cfg(test)]
#[expect(
    clippy::items_after_test_module,
    reason = "connector lifecycle tests stay beside the mutation route while additional connector operations follow"
)]
mod tests {
    use super::*;

    /// The built-ins exist twice: as Rust structs (the unmigrated-database
    /// fallback) and as seeded rows (the source of truth). Drift between them
    /// would show a different catalog depending on migration state, so this
    /// pins them together.
    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn seeded_builtin_rows_match_the_compile_time_fallback(pool: sqlx::PgPool) {
        let company_id = sqlx::query_scalar::<_, Uuid>(
            "INSERT INTO companies (slug, display_name) VALUES ('builtin-drift', 'Builtin drift') RETURNING id",
        )
        .fetch_one(&pool)
        .await
        .unwrap();

        let rows = super::super::mcp_registry::connector_catalog_rows(&pool, company_id)
            .await
            .unwrap();
        let statics = connector_templates();
        let mut expected_keys: Vec<&str> = statics.iter().map(|row| row.key).collect();
        expected_keys.push("chrome_devtools");
        expected_keys.sort_unstable();
        let mut actual_keys: Vec<&str> =
            rows.iter().map(|row| row.connector_key.as_str()).collect();
        actual_keys.sort_unstable();
        assert_eq!(
            actual_keys, expected_keys,
            "the base and governed Chrome catalog are complete"
        );
        let chrome = rows
            .iter()
            .find(|row| row.connector_key == "chrome_devtools")
            .unwrap();
        assert!(chrome.builtin);
        assert_eq!(chrome.label, "Chrome DevTools for agents");
        assert_eq!(chrome.category, "browser");
        assert_eq!(chrome.provider_key, "chrome_devtools");
        assert_eq!(chrome.auth_mode, "none");
        assert_eq!(chrome.native_runtime, "mcp");
        assert_eq!(chrome.transport, "stdio");
        assert_eq!(chrome.command.as_deref(), Some("npx"));
        assert_eq!(chrome.source_version.as_deref(), Some("1.9.0"));
        assert_eq!(
            chrome.source_digest.as_deref(),
            Some("sha256:ad8225630685cf4fe77d81398632059764b6eb6b0adba27cb8bd8255f8bc2c66")
        );
        assert_eq!(chrome.trust_state, "trusted");
        assert_eq!(chrome.auth_state, "not_required");
        assert_eq!(
            chrome.args,
            [
                "-y",
                "chrome-devtools-mcp@1.9.0",
                "--headless",
                "--isolated",
                "--no-performance-crux",
                "--no-usage-statistics",
                "--redact-network-headers"
            ]
        );
        assert!(chrome.env_refs.is_empty());
        for template in statics {
            let row = rows
                .iter()
                .find(|row| row.connector_key == template.key)
                .unwrap_or_else(|| panic!("built-in `{}` is not seeded", template.key));
            assert_eq!(row.label, template.label, "{} label", template.key);
            assert_eq!(row.category, template.category, "{} category", template.key);
            assert_eq!(
                row.provider_key, template.provider_key,
                "{} provider_key",
                template.key
            );
            assert_eq!(
                row.auth_mode, template.auth_mode,
                "{} auth_mode",
                template.key
            );
            assert_eq!(
                row.native_runtime, template.native_runtime,
                "{} native_runtime",
                template.key
            );
            assert_eq!(
                row.executor_namespace.as_deref(),
                template.executor_namespace,
                "{} executor_namespace",
                template.key
            );
            assert_eq!(row.notes, template.notes, "{} notes", template.key);
            assert_eq!(
                row.trigger_kinds,
                template.trigger_kinds.to_vec(),
                "{} trigger_kinds",
                template.key
            );
            assert!(row.builtin, "{} is a platform row", template.key);
        }
    }

    async fn credential_env_lock() -> tokio::sync::MutexGuard<'static, ()> {
        super::super::workspace_catalog::credential_env_lock().await
    }

    async fn governed_headers(pool: &sqlx::PgPool, company_id: Uuid) -> HeaderMap {
        let principal_id: Uuid = sqlx::query_scalar("INSERT INTO company_agents(company_id,name,role,status) VALUES($1,'connector-owner','owner','active') RETURNING id")
            .bind(company_id).fetch_one(pool).await.unwrap();
        let raw = format!("hsmp_{}_test", Uuid::new_v4());
        sqlx::query("INSERT INTO company_principal_tokens(company_id,principal,token_hash,created_by,principal_kind,principal_id) VALUES($1,'connector-owner',$2,'connector-owner','company_agent',$3)")
            .bind(company_id).bind(super::super::work_package_governance::hash_principal_token(&raw))
            .bind(principal_id).execute(pool).await.unwrap();
        // tbh.1 fail-closed default: grant the connectors scope.
        let grantor_id: Uuid = sqlx::query_scalar(
            "INSERT INTO company_agents(company_id,name,role,status) VALUES($1,'delegation-root','owner','active') ON CONFLICT(company_id,name) DO UPDATE SET status='active', role='owner' RETURNING id",
        )
        .bind(company_id).fetch_one(pool).await.unwrap();
        sqlx::query(
            r#"INSERT INTO company_delegations
               (company_id,grantor,grantee,action_scope,expires_at,
                grantor_kind,grantor_id,grantee_kind,grantee_id)
               VALUES ($1,'delegation-root','connector-owner',$2,now()+interval '1 hour',
                       'company_agent',$3,'company_agent',$4)
               ON CONFLICT DO NOTHING"#,
        )
        .bind(company_id)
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
    async fn notification_draft_requires_configured_connector_and_stays_disabled(
        pool: sqlx::PgPool,
    ) {
        let company_id = sqlx::query_scalar::<_, Uuid>(
            "INSERT INTO companies (slug, display_name) VALUES ('notification-draft', 'Notification draft') RETURNING id",
        )
        .fetch_one(&pool)
        .await
        .unwrap();
        let state = ConsoleState::new(
            std::path::PathBuf::from("/tmp/hsm-notification-draft"),
            Some(pool.clone()),
        );
        let headers = governed_headers(&pool, company_id).await;
        let body = || CreateTriggerSubscriptionBody {
            connector_key: "slack".into(),
            provider_key: "slack".into(),
            event_type: "approval_required".into(),
            action_type: "send_notification".into(),
            account_ref: None,
            trigger_kind: Some("manual".into()),
            filter_spec: None,
            action_payload: Some(json!({"target":"#company-os"})),
            target_session_key: None,
        };

        let (missing_status, missing_body) = create_trigger_subscription(
            State(state.clone()),
            Path(company_id),
            headers.clone(),
            Json(body()),
        )
        .await
        .unwrap_err();
        assert_eq!(missing_status, StatusCode::BAD_REQUEST);
        assert!(missing_body.0["error"]
            .as_str()
            .unwrap_or_default()
            .contains("configured connector"));

        sqlx::query(
            "INSERT INTO connector_accounts(company_id,provider,account_ref,status) VALUES($1,'slack','primary','active')",
        )
        .bind(company_id)
        .execute(&pool)
        .await
        .unwrap();
        let (_, created) =
            create_trigger_subscription(State(state), Path(company_id), headers, Json(body()))
                .await
                .unwrap();
        assert_eq!(created.0["subscription"]["status"], "disabled");
        assert_eq!(created.0["draft"], true);
        assert_eq!(created.0["delivery_activated"], false);
        let stored: String = sqlx::query_scalar(
            "SELECT status FROM company_trigger_subscriptions WHERE company_id=$1 AND action_type='send_notification'",
        )
        .bind(company_id)
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(stored, "disabled");
    }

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
        assert!(redacted["access_token"].get("hint").is_none());
        assert_eq!(redacted["nested"]["api_key"]["redacted"], true);
        assert!(!redacted.to_string().contains("bl_key_123456789"));
        assert!(!redacted.to_string().contains("baselayer-secret-token"));
    }

    #[test]
    fn redacts_legacy_plaintext_auth_state_session_and_header_fields() {
        let auth = json!({
            "authorization": "Bearer legacy-secret",
            "cookie": "sid=legacy-secret",
            "session": "legacy-session",
            "nested": {
                "accessToken": "legacy-token",
                "sessionId": "legacy-session-id",
                "cookieHeader": "sid=legacy-cookie-header",
                "apiKeyValue": "legacy-api-key-value",
                "credentialValue": "legacy-credential-value",
                "passwordHash": "legacy-password-hash",
                "refreshTokenValue": "legacy-refresh-token-value",
                "clientSecretValue": "legacy-client-secret-value",
                "region": "ca"
            }
        });
        let redacted = redacted_auth_state(&auth);
        for key in ["authorization", "cookie", "session"] {
            assert_eq!(redacted[key]["redacted"], true, "{key} must be redacted");
        }
        for key in [
            "accessToken",
            "sessionId",
            "cookieHeader",
            "apiKeyValue",
            "credentialValue",
            "passwordHash",
            "refreshTokenValue",
            "clientSecretValue",
        ] {
            assert_eq!(
                redacted["nested"][key]["redacted"], true,
                "{key} must be redacted"
            );
        }
        assert_eq!(redacted["nested"]["region"], "ca");
        assert!(!redacted.to_string().contains("legacy-secret"));
        assert!(!redacted.to_string().contains("legacy-session"));
        assert!(!redacted.to_string().contains("legacy-token"));
        assert!(!redacted.to_string().contains("legacy-api-key-value"));
        assert!(!redacted.to_string().contains("legacy-credential-value"));
        assert!(!redacted.to_string().contains("legacy-password-hash"));
        assert!(!redacted.to_string().contains("legacy-refresh-token-value"));
        assert!(!redacted.to_string().contains("legacy-client-secret-value"));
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

    #[test]
    fn connector_public_projection_redacts_config_and_errors() {
        let row = ConnectorAccountRow {
            id: Uuid::nil(),
            company_id: Uuid::nil(),
            provider: "demo".into(),
            account_ref: "primary".into(),
            status: "active".into(),
            config_meta: SqlxJson(json!({
                "authorization": "Bearer secret-value", "region": "ca",
                "endpoint": "https://operator:secret@api.example.com"
            })),
            connector_key: None,
            user_ref: None,
            account_label: None,
            credential_provider_key: None,
            scopes: SqlxJson(json!([])),
            auth_state: SqlxJson(json!({})),
            token_refresh_status: None,
            token_expires_at: None,
            access_token_hint: None,
            last_success_at: None,
            last_failure_at: None,
            last_error: Some("request failed with ghp_abcdefghijklmnop".into()),
            created_at: "now".into(),
            updated_at: "now".into(),
        };

        let public = public_connector_account(row);
        assert_eq!(public["config_meta"]["authorization"], "[redacted]");
        assert_eq!(public["config_meta"]["region"], "ca");
        assert_eq!(public["config_meta"]["endpoint"], "[redacted]");
        assert!(!public["last_error"]
            .as_str()
            .unwrap_or_default()
            .contains("ghp_"));
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn omitted_auth_state_preserves_existing_vault_material(pool: sqlx::PgPool) {
        let _env = credential_env_lock().await;
        std::env::set_var(
            "HSM_COMPANY_CREDENTIALS_KEY",
            "base64:AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA=",
        );
        let company_id = sqlx::query_scalar::<_, Uuid>(
            "INSERT INTO companies (slug, display_name) VALUES ('connector-patch-auth', 'Connector patch auth') RETURNING id",
        ).fetch_one(&pool).await.unwrap();
        sqlx::query("INSERT INTO connector_accounts (company_id, provider, account_ref, auth_state) VALUES ($1, 'github', 'primary', $2)")
            .bind(company_id).bind(SqlxJson(json!({"access_token":"vault-secret"})))
            .execute(&pool).await.unwrap();
        let state = ConsoleState::new(
            std::path::PathBuf::from("/tmp/hsm-connector-patch-auth"),
            Some(pool.clone()),
        );
        let headers = governed_headers(&pool, company_id).await;

        let _ = put_connector_account(
            State(state),
            Path(company_id),
            headers,
            Json(PutConnectorAccountBody {
                provider: "github".into(),
                account_ref: "primary".into(),
                connector_key: None,
                user_ref: None,
                visibility: None,
                account_label: Some("Primary".into()),
                credential_provider_key: None,
                scopes: None,
                auth_state: None,
                config_meta: None,
                status: None,
                refresh_token: None,
                token_expires_at: None,
                token_refresh_status: None,
            }),
        )
        .await
        .unwrap();

        let stored = sqlx::query_scalar::<_, SqlxJson<Value>>(
            "SELECT auth_state FROM connector_accounts WHERE company_id=$1 AND provider='github' AND account_ref='primary'"
        ).bind(company_id).fetch_one(&pool).await.unwrap().0;
        let envelope = stored["__encrypted"].as_str().expect("encrypted envelope");
        assert!(envelope.starts_with("enc:v2:"));
        let decrypted =
            decrypt_auth_state_stored(company_id, "github", "primary", &stored).unwrap();
        assert_eq!(decrypted["access_token"], "vault-secret");
        std::env::remove_var("HSM_COMPANY_CREDENTIALS_KEY");
    }

    #[tokio::test]
    async fn connector_vault_write_fails_closed_without_encryption_key() {
        let _env = credential_env_lock().await;
        std::env::remove_var("HSM_COMPANY_CREDENTIALS_KEY");
        assert!(encrypt_auth_state(
            Uuid::new_v4(),
            "github",
            "primary",
            &json!({"access_token":"secret"})
        )
        .is_err());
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
    Ok(Json(json!({
        "subscriptions": rows.into_iter().map(public_trigger_subscription).collect::<Vec<_>>()
    })))
}

async fn create_trigger_subscription(
    State(st): State<ConsoleState>,
    Path(company_id): Path<Uuid>,
    headers: HeaderMap,
    Json(body): Json<CreateTriggerSubscriptionBody>,
) -> Result<(StatusCode, Json<Value>), (StatusCode, Json<Value>)> {
    let Some(ref pool) = st.company_db else {
        return Err(no_db());
    };
    verify_company(pool, company_id).await?;
    let mut tx = pool.begin().await.map_err(|e| db_err("connectors", e))?;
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
    let notification_draft = action_type.eq_ignore_ascii_case("send_notification");
    if notification_draft {
        let account_ref = body
            .account_ref
            .as_deref()
            .map(str::trim)
            .filter(|value| !value.is_empty());
        let configured: bool = sqlx::query_scalar(
            r#"SELECT EXISTS(
                 SELECT 1 FROM connector_accounts
                 WHERE company_id = $1
                   AND lower(provider) = $2
                   AND status = 'active'
                   AND ($3::text IS NULL OR account_ref = $3)
               )"#,
        )
        .bind(company_id)
        .bind(&provider_key)
        .bind(account_ref)
        .fetch_one(&mut *tx)
        .await
        .map_err(|e| db_err("connectors.notification_draft_account", e))?;
        if !configured {
            return Err((
                StatusCode::BAD_REQUEST,
                Json(json!({
                    "error": "a configured connector account is required before saving a notification draft",
                    "delivery_activated": false
                })),
            ));
        }
    }
    let persisted_status = if notification_draft {
        "disabled"
    } else {
        "active"
    };
    let trigger_kind = body
        .trigger_kind
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("webhook");
    super::trigger_delivery::validate_schedule_filter(body.filter_spec.as_ref())
        .map_err(|error| (StatusCode::BAD_REQUEST, Json(json!({ "error": error }))))?;
    let script_run = super::script_run::is_script_run(&action_type);
    if script_run {
        if trigger_kind == "webhook" {
            return Err((
                StatusCode::BAD_REQUEST,
                Json(json!({
                    "error": "company_script_run subscriptions cannot use webhook triggers; use schedule, poll, or manual"
                })),
            ));
        }
        super::script_run::parse_spec(body.action_payload.as_ref().unwrap_or(&Value::Null))
            .map_err(|error| (StatusCode::BAD_REQUEST, Json(json!({ "error": error }))))?;
    }
    let action_type = if script_run {
        super::script_run::ACTION_TYPE.to_string()
    } else {
        action_type
    };
    for (field, value) in [
        ("filter_spec", body.filter_spec.as_ref()),
        ("action_payload", body.action_payload.as_ref()),
    ] {
        if value.is_some_and(|value| super::work_package_governance::redact_value(value) != *value)
        {
            return Err((
                StatusCode::BAD_REQUEST,
                Json(json!({
                    "error": format!("{field} contains inline credential material; store it in the connector vault and pass a reference")
                })),
            ));
        }
    }
    if let Some(filter_spec) = body.filter_spec.as_ref() {
        super::operator_notice::validate_subscription_check_tx(&mut tx, company_id, filter_spec)
            .await?;
    }
    let row = sqlx::query_as::<_, TriggerSubscriptionRow>(
        r#"INSERT INTO company_trigger_subscriptions
              (company_id, connector_key, provider_key, account_ref, event_type, trigger_kind,
               filter_spec, action_type, action_payload, target_session_key, status, created_by)
           VALUES
              ($1,$2,$3,$4,$5,$6,$7::jsonb,$8,$9::jsonb,$10,$11,$12)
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
    .bind(persisted_status)
    // The governed actor resolved above, never a caller-supplied identity —
    // otherwise a caller could attribute a subscription to anyone.
    .bind(&actor)
    .fetch_one(&mut *tx)
    .await
    .map_err(|e| db_err("connectors", e))?;
    super::tool_catalog::record_governed_receipt_tx(
        &mut tx,
        company_id,
        &actor,
        "authored_trigger_subscription_created",
        "trigger_subscription",
        &row.id.to_string(),
        json!({
            "connector_key":connector_key,
            "event_type":event_type,
            "status":persisted_status,
            "delivery_activated":!notification_draft
        }),
        &governance,
    )
    .await?;
    tx.commit().await.map_err(|e| db_err("connectors", e))?;
    Ok((
        StatusCode::CREATED,
        Json(json!({
            "subscription": public_trigger_subscription(row),
            "draft": notification_draft,
            "delivery_activated": !notification_draft
        })),
    ))
}

async fn discover_connectors(
    State(st): State<ConsoleState>,
    Path(company_id): Path<Uuid>,
    headers: HeaderMap,
    Extension(admission): Extension<super::http_api::VerifiedMutationAdmission>,
    Json(body): Json<DiscoverConnectorsBody>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let Some(ref pool) = st.company_db else {
        return Err(no_db());
    };
    verify_company(pool, company_id).await?;

    let mut tx = pool.begin().await.map_err(|error| {
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "error": error.to_string() })),
        )
    })?;
    admission.require_company(company_id)?;
    super::http_api::lock_mutation_authority_tx(
        &mut tx,
        company_id,
        super::work_package_governance::SCOPE_CONNECTORS,
    )
    .await?;
    let (actor, _) = super::http_api::revalidate_mutation_admission_tx(
        &mut tx,
        &headers,
        &admission,
        super::work_package_governance::SCOPE_CONNECTORS,
    )
    .await?;
    let caller = connector_caller_identity_tx(&mut tx, company_id, &actor)
        .await
        .map_err(|error| db_err("connector discovery principal", error))?
        .ok_or_else(|| {
            (
                StatusCode::FORBIDDEN,
                Json(json!({"error":"an active company member or agent is required"})),
            )
        })?;
    let configured = sqlx::query_as::<_, ConnectorSummaryRow>(
        r#"SELECT provider_key, COUNT(*)::bigint AS connector_count
           FROM company_connectors
           WHERE company_id = $1
           GROUP BY provider_key"#,
    )
    .bind(company_id)
    .fetch_all(&mut *tx)
    .await
    .map_err(|e| db_err("connectors", e))?;
    let configured_map = configured
        .into_iter()
        .map(|r| (r.provider_key, r.connector_count))
        .collect::<std::collections::HashMap<_, _>>();

    let accounts = sqlx::query_as::<_, ConnectorAccountRow>(
        r#"SELECT id, company_id, provider, account_ref, status, config_meta,
                  connector_key, user_ref, account_label, credential_provider_key,
                  scopes, auth_state, token_refresh_status, token_expires_at, access_token_hint,
                  last_success_at, last_failure_at, last_error,
                  created_at::text, updated_at::text
           FROM connector_accounts account
           WHERE company_id = $1
             AND account.status = 'active'
             AND (NOT EXISTS (
                      SELECT 1 FROM company_connector_account_owners owner
                       WHERE owner.company_id=account.company_id AND owner.account_id=account.id
                  )
                  OR EXISTS (
                      SELECT 1 FROM company_connector_account_owners owner
                       WHERE owner.company_id=account.company_id AND owner.account_id=account.id
                         AND owner.membership_id=$2
                  )
                  OR EXISTS (
                      SELECT 1
                        FROM company_connector_account_agent_grants grant_row
                        JOIN company_connector_account_owners owner
                          ON owner.company_id=grant_row.company_id AND owner.account_id=grant_row.account_id
                        JOIN company_human_memberships membership
                          ON membership.company_id=owner.company_id AND membership.id=owner.membership_id
                        JOIN human_identities identity ON identity.id=membership.human_identity_id
                       WHERE grant_row.company_id=account.company_id
                         AND grant_row.account_id=account.id
                         AND grant_row.agent_id=$3
                         AND grant_row.status='active'
                         AND membership.status='active'
                         AND identity.status='active'
                  ))
           ORDER BY lower(provider), lower(account_ref)"#,
    )
    .bind(company_id)
    .bind(caller.membership_id)
    .bind(caller.company_agent_id)
    .fetch_all(&mut *tx)
    .await
    .map_err(|e| db_err("connectors", e))?;

    // No `session_key` supplied means no restriction. A `session_key` that
    // *is* supplied but matches no row must not collapse to that same "no
    // restriction" state — that would fail open to the full catalog for a
    // mistyped or deleted session instead of reporting the missing session.
    let allowed_toolkits = match body
        .session_key
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        Some(session_key) => {
            let session_allowed: Option<Value> = sqlx::query_scalar::<_, Value>(
                r#"SELECT allowed_toolkits
                   FROM company_connector_sessions
                   WHERE company_id = $1 AND session_key = $2"#,
            )
            .bind(company_id)
            .bind(session_key)
            .fetch_optional(&mut *tx)
            .await
            .map_err(|e| db_err("connectors", e))?;
            let Some(session_allowed) = session_allowed else {
                return Err((
                    StatusCode::NOT_FOUND,
                    Json(json!({ "error": "session_key not found" })),
                ));
            };
            session_allowed
                .as_array()
                .cloned()
                .unwrap_or_default()
                .into_iter()
                .filter_map(|v| v.as_str().map(|s| s.to_string()))
                .collect::<std::collections::HashSet<_>>()
        }
        None => std::collections::HashSet::new(),
    };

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
            acc.entry(row.provider.clone())
                .or_default()
                .push(redact_public_value(&json!({
                    "account_id": row.id,
                    "account_ref": row.account_ref,
                    "label": row.account_label,
                    "connector_key": row.connector_key,
                    "status": row.status,
                    "scopes": row.scopes.0,
                    "token_refresh_status": row.token_refresh_status,
                    "token_expires_at": row.token_expires_at,
                    "access_token_hint": row.access_token_hint.as_ref().map(|_| "[redacted]"),
                })));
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
    .fetch_all(&mut *tx)
    .await
    .map_err(|e| db_err("connectors", e))?;

    let catalog_map: std::collections::HashMap<String, (i64, i64)> = catalog_rows
        .into_iter()
        .map(|r| (r.provider_key, (r.active_tools, r.query_matches)))
        .collect();

    let template_provider_keys: std::collections::HashSet<&'static str> = discovery_templates()
        .iter()
        .map(|t| t.provider_key)
        .collect();

    let mut matches = discovery_templates()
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
                "linked_accounts": redact_public_value(&Value::Array(linked_accounts)),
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
                "linked_accounts": redact_public_value(&Value::Array(linked)),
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
    let matches = matches
        .into_iter()
        .map(support::classify)
        .collect::<Vec<_>>();

    tx.commit().await.map_err(|error| {
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "error": error.to_string() })),
        )
    })?;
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
    let lim = q.limit.unwrap_or(50).clamp(1, 200);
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
    let deliveries = rows
        .into_iter()
        .filter_map(|row| serde_json::to_value(row).ok())
        .map(|mut value| {
            if let Some(detail) = value.get("detail").cloned() {
                value["detail"] = redact_public_value(&detail);
            }
            value
        })
        .collect::<Vec<_>>();
    Ok(Json(json!({ "deliveries": deliveries })))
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
    Ok(Json(
        json!({ "templates": rows.into_iter().map(public_connector_template).collect::<Vec<_>>() }),
    ))
}

async fn put_connector_session_template(
    State(st): State<ConsoleState>,
    Path((company_id, role_key)): Path<(Uuid, String)>,
    headers: HeaderMap,
    Json(body): Json<PutConnectorSessionTemplateBody>,
) -> Result<(StatusCode, Json<Value>), (StatusCode, Json<Value>)> {
    let Some(ref pool) = st.company_db else {
        return Err(no_db());
    };
    verify_company(pool, company_id).await?;
    let mut tx = pool.begin().await.map_err(|e| db_err("connectors", e))?;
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
        super::work_package_governance::SCOPE_CONNECTORS,
    )
    .await?;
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
    .bind(body.label.as_deref().map(str::trim).map(super::work_package_governance::redact_secret_text))
    .bind(SqlxJson(redact_public_value(&json!(body.linked_accounts.unwrap_or_default()))))
    .bind(SqlxJson(redact_public_value(&json!(body
        .preferred_connectors
        .unwrap_or_default()))))
    .bind(SqlxJson(redact_public_value(&json!(body.allowed_toolkits.unwrap_or_default()))))
    .bind(SqlxJson(super::work_package_governance::redact_value(
        &body.context_meta.unwrap_or_else(|| json!({})),
    )))
    .fetch_one(&mut *tx)
    .await
    .map_err(|e| db_err("connectors", e))?;
    super::tool_catalog::record_governed_receipt_tx(
        &mut tx,
        company_id,
        &actor,
        "authored_connector_session_template_upserted",
        "connector_session_template",
        &role_key,
        json!({"role_key":role_key}),
        &governance,
    )
    .await?;
    tx.commit().await.map_err(|e| db_err("connectors", e))?;
    Ok((
        StatusCode::CREATED,
        Json(json!({ "template": public_connector_template(row) })),
    ))
}

async fn apply_connector_session_role_template(
    State(st): State<ConsoleState>,
    Path(company_id): Path<Uuid>,
    headers: HeaderMap,
    Json(body): Json<ApplyRoleTemplateBody>,
) -> Result<(StatusCode, Json<Value>), (StatusCode, Json<Value>)> {
    let Some(ref pool) = st.company_db else {
        return Err(no_db());
    };
    verify_company(pool, company_id).await?;
    let mut tx = pool.begin().await.map_err(|e| db_err("connectors", e))?;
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
        super::work_package_governance::SCOPE_CONNECTORS,
    )
    .await?;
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
    .fetch_optional(&mut *tx)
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
    .bind(
        body.user_ref
            .as_deref()
            .map(str::trim)
            .map(super::work_package_governance::redact_secret_text),
    )
    .bind(
        body.thread_id
            .as_deref()
            .map(str::trim)
            .map(super::work_package_governance::redact_secret_text),
    )
    .bind(SqlxJson(redact_public_value(&json!(linked))))
    .bind(SqlxJson(redact_public_value(&json!(preferred))))
    .bind(SqlxJson(redact_public_value(&json!(toolkits))))
    .bind(SqlxJson(redact_public_value(&tmpl.context_meta.0)))
    .bind("active")
    .fetch_one(&mut *tx)
    .await
    .map_err(|e| db_err("connectors", e))?;
    super::tool_catalog::record_governed_receipt_tx(
        &mut tx,
        company_id,
        &actor,
        "authored_connector_session_template_applied",
        "connector_session",
        &row.id.to_string(),
        json!({"session_key":session_key,"role_key":role_key}),
        &governance,
    )
    .await?;
    tx.commit().await.map_err(|e| db_err("connectors", e))?;
    Ok((
        StatusCode::CREATED,
        Json(json!({ "session": public_connector_session(row), "applied_role": role_key })),
    ))
}
