//! Governed MCP connector lifecycle projection and controls.
//!
//! Connector metadata is the source of truth for capabilities/resources/
//! prompts; this module exposes only redacted projections.  Enable/disable and
//! OAuth-state creation are Company OS-owned mutations. Reconnect and
//! elicitation require a live provider transport, so they return a durable,
//! typed refusal until such an executor is attached.

use async_trait::async_trait;
use axum::{
    extract::{Extension, Path, State},
    http::{HeaderMap, StatusCode},
    routing::{get, post},
    Json, Router,
};
use serde::Deserialize;
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use sqlx::types::Json as SqlxJson;
use std::collections::HashMap;
use std::sync::{Arc, Mutex, OnceLock};
use uuid::Uuid;

use crate::console::ConsoleState;

use super::{db_err, no_db, verify_company};

#[derive(sqlx::FromRow)]
struct ConnectorRow {
    id: Uuid,
    connector_key: String,
    label: String,
    provider_key: String,
    auth_mode: String,
    policy: SqlxJson<Value>,
    status: String,
    metadata: SqlxJson<Value>,
    last_success_at: Option<String>,
    last_failure_at: Option<String>,
    last_error: Option<String>,
}

#[derive(sqlx::FromRow)]
struct OAuthRow {
    state_id: String,
    oauth_state: String,
    callback_verified: bool,
    connected: bool,
    expires_at: Option<String>,
    callback_error: Option<String>,
}

#[derive(Deserialize)]
struct LifecycleBody {
    action: String,
    #[serde(default)]
    idempotency_key: Option<String>,
    #[serde(default)]
    response: Option<Value>,
}

const LIFECYCLE_IDEMPOTENCY_SCOPE: &str = "mcp_lifecycle";
const ELICITATION_IDEMPOTENCY_SCOPE: &str = "mcp_elicitation";
const LIFECYCLE_RECEIPT_ACTION: &str = "mcp_connector_lifecycle";
const ELICITATION_RECEIPT_ACTION: &str = "mcp_elicitation_response";

/// Live connector operations must be registered by the host that owns the MCP
/// transport. No host registers one yet (`register_mcp_lifecycle_executor` is
/// test-only), so shipped builds always take the refusal and metadata-fallback
/// paths. Company OS never fabricates a transport from connector metadata:
/// when no registration exists, effectful lifecycle requests remain typed
/// refusals. Resource/prompt reads have bounded metadata fallbacks below.
#[async_trait]
pub trait McpLifecycleExecutor: Send + Sync + 'static {
    async fn reconnect(&self) -> Result<Value, String>;

    async fn list_resources(&self) -> Result<Value, String> {
        Err("live MCP executor does not expose resources".into())
    }

    async fn list_prompts(&self) -> Result<Value, String> {
        Err("live MCP executor does not expose prompts".into())
    }

    async fn respond_to_elicitation(&self, response: Value) -> Result<Value, String>;
}

struct LiveMcpSession {
    executor: Arc<dyn McpLifecycleExecutor>,
    #[cfg(test)]
    registration_id: Uuid,
}

type LiveMcpRegistry = Mutex<HashMap<(Uuid, String), LiveMcpSession>>;

fn live_mcp_registry() -> &'static LiveMcpRegistry {
    static REGISTRY: OnceLock<LiveMcpRegistry> = OnceLock::new();
    REGISTRY.get_or_init(|| Mutex::new(HashMap::new()))
}

fn live_mcp_registry_lock(
) -> std::sync::MutexGuard<'static, HashMap<(Uuid, String), LiveMcpSession>> {
    live_mcp_registry()
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

/// Registration guard for one company-scoped live MCP connector.
#[cfg(test)]
#[derive(Debug)]
pub struct McpLifecycleSession {
    key: (Uuid, String),
    registration_id: Uuid,
}

#[cfg(test)]
impl Drop for McpLifecycleSession {
    fn drop(&mut self) {
        let mut registry = live_mcp_registry_lock();
        if registry
            .get(&self.key)
            .is_some_and(|session| session.registration_id == self.registration_id)
        {
            registry.remove(&self.key);
        }
    }
}

/// Attach a live MCP transport to the lifecycle/control plane. The returned
/// guard must stay alive for as long as the host owns the transport; dropping
/// it makes subsequent reconnect/elicitation requests fail closed.
#[cfg(test)]
pub fn register_mcp_lifecycle_executor(
    company_id: Uuid,
    connector_id: impl Into<String>,
    executor: Arc<dyn McpLifecycleExecutor>,
) -> McpLifecycleSession {
    let key = (company_id, connector_id.into().trim().to_owned());
    let registration_id = Uuid::new_v4();
    live_mcp_registry_lock().insert(
        key.clone(),
        LiveMcpSession {
            executor,
            registration_id,
        },
    );
    McpLifecycleSession {
        key,
        registration_id,
    }
}

fn live_mcp_executor(
    company_id: Uuid,
    connector_id: &str,
) -> Option<Arc<dyn McpLifecycleExecutor>> {
    live_mcp_registry_lock()
        .get(&(company_id, connector_id.trim().to_owned()))
        .map(|session| Arc::clone(&session.executor))
}

/// Make a JSON request fingerprint stable across object-key insertion order.
/// The fingerprint is persisted as a digest only; the submitted response is
/// never copied into `request_idempotency`.
fn canonical_json(value: &Value) -> Value {
    match value {
        Value::Object(object) => {
            let mut keys: Vec<_> = object.keys().collect();
            keys.sort();
            Value::Object(
                keys.into_iter()
                    .map(|key| (key.clone(), canonical_json(&object[key])))
                    .collect(),
            )
        }
        Value::Array(items) => Value::Array(items.iter().map(canonical_json).collect()),
        other => other.clone(),
    }
}

fn digest_json(value: &Value) -> String {
    format!(
        "{:x}",
        Sha256::digest(canonical_json(value).to_string().as_bytes())
    )
}

/// Persisted receipts may expose the submitted response only after the
/// deterministic structured-payload redaction pass.  The second digest is an
/// opaque identity of the original response, so two different secret-shaped
/// submissions do not silently become the same idempotent request merely
/// because both redact to `[redacted]`.
fn response_snapshot(response: Option<&Value>) -> Value {
    response.map(redacted).unwrap_or(Value::Null)
}

fn response_digest(response: Option<&Value>) -> Option<String> {
    response.map(|value| format!("sha256:{}", digest_json(&redacted(value))))
}

fn lifecycle_fingerprint(connector_id: &str, action: &str, response: Option<&Value>) -> String {
    let canonical = json!({
        "connector_id": connector_id,
        "action": action,
        "response": response.map(|value| {
            json!({
                "redacted": redacted(value),
                "opaque_digest": digest_json(value),
            })
        }),
    });
    digest_json(&canonical)
}

fn lifecycle_key(body: &LifecycleBody) -> Result<Option<String>, (StatusCode, Json<Value>)> {
    let Some(key) = body.idempotency_key.as_deref() else {
        return Ok(None);
    };
    let key = key.trim();
    if key.is_empty() || key.len() > 256 || key.chars().any(char::is_control) {
        return Err((
            StatusCode::BAD_REQUEST,
            Json(
                json!({"error":"invalid_idempotency_key","message":"idempotency_key must be 1-256 non-control characters"}),
            ),
        ));
    }
    Ok(Some(key.to_string()))
}

fn replay_response(
    payload: Value,
    receipt_id: Uuid,
    error_code: &'static str,
) -> Result<Value, (StatusCode, Json<Value>)> {
    let mut response = payload.get("response").cloned().ok_or_else(|| {
        (
            StatusCode::CONFLICT,
            Json(json!({
                "error": error_code,
                "message": "idempotency receipt has no replayable response",
            })),
        )
    })?;
    let Some(object) = response.as_object_mut() else {
        return Err((
            StatusCode::CONFLICT,
            Json(json!({
                "error": error_code,
                "message": "idempotency receipt response is not an object",
            })),
        ));
    };
    let valid_schema = object.get("schema").and_then(Value::as_str)
        == Some(super::runtime_control_protocol::MCP_LIFECYCLE_SCHEMA_V1);
    let valid_status = object.get("accepted").is_some() && object.get("status").is_some();
    if !valid_schema || !valid_status {
        return Err((
            StatusCode::CONFLICT,
            Json(json!({
                "error": error_code,
                "message": "idempotency receipt response has an unsupported lifecycle shape",
            })),
        ));
    }
    object.insert("receipt_id".into(), json!(receipt_id));
    Ok(response)
}

pub(crate) fn router() -> Router<ConsoleState> {
    Router::new()
        .route(
            "/api/company/companies/:company_id/mcp/connectors",
            get(list_connectors),
        )
        .route(
            "/api/company/companies/:company_id/mcp/connectors/:connector_id",
            get(get_connector),
        )
        .route(
            "/api/company/companies/:company_id/mcp/connectors/:connector_id/resources",
            get(get_resources),
        )
        .route(
            "/api/company/companies/:company_id/mcp/connectors/:connector_id/prompts",
            get(get_prompts),
        )
        .route(
            "/api/company/companies/:company_id/mcp/connectors/:connector_id/lifecycle",
            post(post_lifecycle),
        )
        .route(
            "/api/company/companies/:company_id/mcp/connectors/:connector_id/elicitation",
            post(post_elicitation),
        )
}

async fn find_connector(
    pool: &sqlx::PgPool,
    company_id: Uuid,
    connector_id: &str,
) -> Result<Option<ConnectorRow>, (StatusCode, Json<Value>)> {
    sqlx::query_as::<_, ConnectorRow>(
        r#"SELECT id,connector_key,label,provider_key,auth_mode,policy,status,metadata,
                  last_success_at::text,last_failure_at::text,last_error
             FROM company_connectors
            WHERE company_id=$1 AND (connector_key=$2 OR id::text=$2)
            LIMIT 1"#,
    )
    .bind(company_id)
    .bind(connector_id.trim())
    .fetch_optional(pool)
    .await
    .map_err(|error| db_err("mcp connector lookup", error))
}

async fn oauth_state(
    pool: &sqlx::PgPool,
    company_id: Uuid,
    connector_id: Uuid,
) -> Result<Option<OAuthRow>, (StatusCode, Json<Value>)> {
    sqlx::query_as::<_, OAuthRow>(
        r#"SELECT state_id,oauth_state,callback_verified,connected,expires_at::text,callback_error
             FROM company_connector_oauth_states
            WHERE company_id=$1 AND connector_id=$2
            ORDER BY created_at DESC LIMIT 1"#,
    )
    .bind(company_id)
    .bind(connector_id)
    .fetch_optional(pool)
    .await
    .map_err(|error| db_err("mcp oauth lookup", error))
}

fn redacted(value: &Value) -> Value {
    super::work_package_governance::redact_value(value)
}

fn list_values(metadata: &Value, key: &str) -> Vec<Value> {
    metadata
        .get(key)
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default()
        .into_iter()
        .map(|value| redacted(&value))
        .collect()
}

fn projection(row: &ConnectorRow, oauth: Option<&OAuthRow>) -> Value {
    let metadata = &row.metadata.0;
    json!({
        "schema": super::runtime_control_protocol::MCP_LIFECYCLE_SCHEMA_V1,
        "id": row.id,
        "connector_id": row.connector_key,
        "label": row.label,
        "provider": row.provider_key,
        "auth_mode": row.auth_mode,
        "status": row.status,
        "enabled": row.status != "disabled",
        "capabilities": redacted(metadata.get("capabilities").unwrap_or(&json!([]))),
        "resources": list_values(metadata, "resources"),
        "prompts": list_values(metadata, "prompts"),
        "elicitation_pending": metadata.get("elicitation_pending").and_then(Value::as_bool).unwrap_or(false),
        "reconnect_allowed": metadata.get("reconnect_allowed").and_then(Value::as_bool).unwrap_or(false),
        "oauth": oauth.map(|state| json!({
            "state_id":state.state_id,
            "state_digest":format!("sha256:{:x}",Sha256::digest(state.oauth_state.as_bytes())),
            "callback_verified":state.callback_verified,
            "connected":state.connected,
            "expires_at":state.expires_at,
            "callback_error":state.callback_error.as_deref().map(|value| redacted(&Value::String(value.to_string()))),
        })).unwrap_or_else(|| json!({"status":"not_started"})),
        "last_success_at": row.last_success_at,
        "last_failure_at": row.last_failure_at,
        "last_error": row.last_error.as_deref().map(|value| redacted(&Value::String(value.to_string()))),
        "policy": redacted(&row.policy.0),
    })
}

async fn list_connectors(
    State(st): State<ConsoleState>,
    Path(company_id): Path<Uuid>,
    headers: HeaderMap,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let Some(pool) = st.company_db_read_only.as_ref().or(st.company_db.as_ref()) else {
        return Err(no_db());
    };
    let actor = super::http_ops::require_company_read_principal(pool, company_id, &headers).await?;
    verify_company(pool, company_id).await?;
    let rows = sqlx::query_as::<_, ConnectorRow>(
        r#"SELECT id,connector_key,label,provider_key,auth_mode,policy,status,metadata,
                  last_success_at::text,last_failure_at::text,last_error
             FROM company_connectors WHERE company_id=$1 ORDER BY updated_at DESC"#,
    )
    .bind(company_id)
    .fetch_all(pool)
    .await
    .map_err(|error| db_err("mcp connectors", error))?;
    let mut connectors = Vec::with_capacity(rows.len());
    for row in &rows {
        connectors.push(projection(
            row,
            oauth_state(pool, company_id, row.id).await?.as_ref(),
        ));
    }
    Ok(Json(
        json!({"schema":super::runtime_control_protocol::MCP_LIFECYCLE_SCHEMA_V1,"company_id":company_id,"authenticated_principal":actor,"connectors":connectors}),
    ))
}

async fn get_connector(
    State(st): State<ConsoleState>,
    Path((company_id, connector_id)): Path<(Uuid, String)>,
    headers: HeaderMap,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let Some(pool) = st.company_db_read_only.as_ref().or(st.company_db.as_ref()) else {
        return Err(no_db());
    };
    let actor = super::http_ops::require_company_read_principal(pool, company_id, &headers).await?;
    verify_company(pool, company_id).await?;
    let Some(row) = find_connector(pool, company_id, &connector_id).await? else {
        return Err((
            StatusCode::NOT_FOUND,
            Json(json!({"error":"MCP connector not found"})),
        ));
    };
    let oauth = oauth_state(pool, company_id, row.id).await?;
    let mut payload = projection(&row, oauth.as_ref());
    if let Some(object) = payload.as_object_mut() {
        object.insert("authenticated_principal".into(), Value::String(actor));
    }
    Ok(Json(payload))
}

async fn get_resources(
    State(st): State<ConsoleState>,
    Path((company_id, connector_id)): Path<(Uuid, String)>,
    headers: HeaderMap,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let connector = get_connector(State(st), Path((company_id, connector_id)), headers.clone())
        .await?
        .0;
    if let Some(connector_key) = connector.get("connector_id").and_then(Value::as_str) {
        if let Some(executor) = live_mcp_executor(company_id, connector_key) {
            let resources = executor.list_resources().await.map_err(|error| {
                (
                    StatusCode::SERVICE_UNAVAILABLE,
                    Json(json!({
                        "schema":super::runtime_control_protocol::MCP_LIFECYCLE_SCHEMA_V1,
                        "connector":connector_key,
                        "error":"mcp_resources_unavailable",
                        "message":"live MCP executor failed to list resources",
                        "error_digest":format!("sha256:{}",digest_json(&json!(error))),
                    })),
                )
            })?;
            return Ok(Json(json!({
                "schema":super::runtime_control_protocol::MCP_LIFECYCLE_SCHEMA_V1,
                "connector":connector_key,
                "resources":redacted(&resources),
                "source":"live_transport",
            })));
        }
    }
    Ok(Json(
        json!({"schema":super::runtime_control_protocol::MCP_LIFECYCLE_SCHEMA_V1,"connector":connector.get("connector_id"),"resources":connector.get("resources").cloned().unwrap_or_else(||json!([]))}),
    ))
}

async fn get_prompts(
    State(st): State<ConsoleState>,
    Path((company_id, connector_id)): Path<(Uuid, String)>,
    headers: HeaderMap,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let connector = get_connector(State(st), Path((company_id, connector_id)), headers.clone())
        .await?
        .0;
    if let Some(connector_key) = connector.get("connector_id").and_then(Value::as_str) {
        if let Some(executor) = live_mcp_executor(company_id, connector_key) {
            let prompts = executor.list_prompts().await.map_err(|error| {
                (
                    StatusCode::SERVICE_UNAVAILABLE,
                    Json(json!({
                        "schema":super::runtime_control_protocol::MCP_LIFECYCLE_SCHEMA_V1,
                        "connector":connector_key,
                        "error":"mcp_prompts_unavailable",
                        "message":"live MCP executor failed to list prompts",
                        "error_digest":format!("sha256:{}",digest_json(&json!(error))),
                    })),
                )
            })?;
            return Ok(Json(json!({
                "schema":super::runtime_control_protocol::MCP_LIFECYCLE_SCHEMA_V1,
                "connector":connector_key,
                "prompts":redacted(&prompts),
                "source":"live_transport",
            })));
        }
    }
    Ok(Json(
        json!({"schema":super::runtime_control_protocol::MCP_LIFECYCLE_SCHEMA_V1,"connector":connector.get("connector_id"),"prompts":connector.get("prompts").cloned().unwrap_or_else(||json!([]))}),
    ))
}

async fn post_lifecycle(
    State(st): State<ConsoleState>,
    Path((company_id, connector_id)): Path<(Uuid, String)>,
    headers: HeaderMap,
    Extension(admission): Extension<super::http_api::VerifiedMutationAdmission>,
    Json(body): Json<LifecycleBody>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let Some(pool) = st.company_db.as_ref() else {
        return Err(no_db());
    };
    let action = body.action.trim().to_ascii_lowercase();
    let idempotency_key = lifecycle_key(&body)?;
    if !matches!(
        action.as_str(),
        "enable" | "disable" | "reconnect" | "oauth_begin"
    ) {
        return Ok(Json(json!({
            "schema":super::runtime_control_protocol::MCP_LIFECYCLE_SCHEMA_V1,
            "accepted":false,"status":"refused","error_code":"unsupported_lifecycle_action",
            "action":action,"message":"use enable, disable, reconnect, or oauth_begin"
        })));
    }
    admission.require_company(company_id)?;
    let mut tx = pool
        .begin()
        .await
        .map_err(|error| db_err("mcp lifecycle transaction", error))?;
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
    let Some(row) = sqlx::query_as::<_, ConnectorRow>(
        r#"SELECT id,connector_key,label,provider_key,auth_mode,policy,status,metadata,
                  last_success_at::text,last_failure_at::text,last_error
             FROM company_connectors
            WHERE company_id=$1 AND (connector_key=$2 OR id::text=$2)
            FOR UPDATE"#,
    )
    .bind(company_id)
    .bind(connector_id.trim())
    .fetch_optional(&mut *tx)
    .await
    .map_err(|error| db_err("mcp lifecycle connector", error))?
    else {
        return Err((
            StatusCode::NOT_FOUND,
            Json(json!({"error":"MCP connector not found"})),
        ));
    };

    if let Some(key) = idempotency_key.as_deref() {
        let fingerprint =
            lifecycle_fingerprint(&row.connector_key, &action, body.response.as_ref());
        let inserted = sqlx::query_scalar::<_, bool>(
            r#"INSERT INTO request_idempotency(company_id,scope,idempotency_key,request_hash)
               VALUES($1,$2,$3,$4)
               ON CONFLICT(company_id,scope,idempotency_key) DO NOTHING
               RETURNING true"#,
        )
        .bind(company_id)
        .bind(LIFECYCLE_IDEMPOTENCY_SCOPE)
        .bind(key)
        .bind(&fingerprint)
        .fetch_optional(&mut *tx)
        .await
        .map_err(|error| db_err("mcp lifecycle idempotency", error))?;
        if inserted.is_none() {
            let existing_hash: Option<String> = sqlx::query_scalar(
                "SELECT request_hash FROM request_idempotency WHERE company_id=$1 AND scope=$2 AND idempotency_key=$3",
            )
            .bind(company_id)
            .bind(LIFECYCLE_IDEMPOTENCY_SCOPE)
            .bind(key)
            .fetch_optional(&mut *tx)
            .await
            .map_err(|error| db_err("mcp lifecycle idempotency lookup", error))?;
            if existing_hash.as_deref() != Some(fingerprint.as_str()) {
                return Err((
                    StatusCode::CONFLICT,
                    Json(
                        json!({"error":"mcp_lifecycle_idempotency_conflict","message":"idempotency key was already used for a different connector lifecycle request"}),
                    ),
                ));
            }
            let receipt: Option<(Uuid, SqlxJson<Value>)> = sqlx::query_as(
                r#"SELECT id,payload FROM governance_events
                   WHERE company_id=$1 AND action=$2
                     AND subject_id=$3 AND payload->>'idempotency_key'=$4
                   ORDER BY created_at DESC,id DESC LIMIT 1"#,
            )
            .bind(company_id)
            .bind(LIFECYCLE_RECEIPT_ACTION)
            .bind(row.id.to_string())
            .bind(key)
            .fetch_optional(&mut *tx)
            .await
            .map_err(|error| db_err("mcp lifecycle receipt replay", error))?;
            let Some((receipt_id, payload)) = receipt else {
                return Err((
                    StatusCode::CONFLICT,
                    Json(
                        json!({"error":"mcp_lifecycle_receipt_missing","message":"idempotency key exists without a completed lifecycle receipt"}),
                    ),
                ));
            };
            let replay = replay_response(payload.0, receipt_id, "mcp_lifecycle_receipt_invalid")?;
            tx.commit()
                .await
                .map_err(|error| db_err("mcp lifecycle replay commit", error))?;
            return Ok(Json(replay));
        }
    }

    let mut accepted = true;
    let mut status = "completed";
    let mut error_code = Value::Null;
    let mut result = json!({"connector_id":row.connector_key,"action":action});
    match action.as_str() {
        "enable" | "disable" => {
            let next = if action == "enable" {
                "configured"
            } else {
                "disabled"
            };
            sqlx::query("UPDATE company_connectors SET status=$3,updated_at=now() WHERE company_id=$1 AND id=$2")
                .bind(company_id).bind(row.id).bind(next).execute(&mut *tx).await
                .map_err(|error| db_err("mcp lifecycle status", error))?;
            result["status"] = json!(next);
        }
        "oauth_begin" => {
            let state_id = Uuid::new_v4().simple().to_string();
            let oauth_state = format!("hsm_oauth_{}", Uuid::new_v4().simple());
            sqlx::query(
                r#"INSERT INTO company_connector_oauth_states
                   (company_id,connector_id,state_id,oauth_state,expires_at)
                   VALUES($1,$2,$3,$4,now()+interval '10 minutes')"#,
            )
            .bind(company_id)
            .bind(row.id)
            .bind(&state_id)
            .bind(&oauth_state)
            .execute(&mut *tx)
            .await
            .map_err(|error| db_err("mcp oauth begin", error))?;
            result["state_id"] = json!(state_id);
            result["status"] = json!("pending");
            // The opaque nonce is intentionally not returned; an OAuth
            // provider adapter receives it through the governed callback lane.
        }
        "reconnect" => {
            if let Some(executor) = live_mcp_executor(company_id, &row.connector_key) {
                match executor.reconnect().await {
                    Ok(transport) => {
                        result["status"] = json!("connected");
                        result["transport"] = redacted(&transport);
                        sqlx::query(
                            "UPDATE company_connectors SET status='configured',last_success_at=now(),last_error=NULL,updated_at=now() WHERE company_id=$1 AND id=$2",
                        )
                        .bind(company_id)
                        .bind(row.id)
                        .execute(&mut *tx)
                        .await
                        .map_err(|error| db_err("mcp lifecycle reconnect success", error))?;
                    }
                    Err(error) => {
                        accepted = false;
                        status = "refused";
                        error_code = json!("mcp_transport_error");
                        result["message"] = json!("live connector transport rejected reconnect");
                        result["error_digest"] =
                            json!(format!("sha256:{}", digest_json(&json!(error))));
                    }
                }
            } else {
                // Keep the existing typed refusal semantics when a host has
                // not attached a real transport. Metadata is not authority
                // to invent a reconnect effect.
                accepted = false;
                status = "refused";
                error_code = json!("mcp_transport_unavailable");
                result["message"] =
                    json!("Company OS has no live connector transport executor attached");
            }
        }
        _ => unreachable!(),
    }
    let response = json!({
        "schema": super::runtime_control_protocol::MCP_LIFECYCLE_SCHEMA_V1,
        "accepted": accepted,
        "status": status,
        "error_code": if error_code.is_null() { Value::Null } else { error_code.clone() },
        "receipt_id": Value::Null,
        "result": result.clone(),
    });
    let receipt_id = super::tool_catalog::record_governed_receipt_returning_id_tx(
        &mut tx,
        company_id,
        &actor,
        LIFECYCLE_RECEIPT_ACTION,
        "mcp_connector",
        &row.id.to_string(),
        json!({
            "schema": super::runtime_control_protocol::MCP_LIFECYCLE_SCHEMA_V1,
            "action": action,
            "idempotency_key": idempotency_key,
            "request_hash": idempotency_key.as_ref().map(|_| lifecycle_fingerprint(&row.connector_key, &action, body.response.as_ref())),
            "response": response,
        }),
        &governance,
    ).await?;
    let mut response = response;
    response["receipt_id"] = json!(receipt_id);
    tx.commit()
        .await
        .map_err(|error| db_err("mcp lifecycle commit", error))?;
    Ok(Json(response))
}

async fn post_elicitation(
    State(st): State<ConsoleState>,
    Path((company_id, connector_id)): Path<(Uuid, String)>,
    headers: HeaderMap,
    Extension(admission): Extension<super::http_api::VerifiedMutationAdmission>,
    Json(body): Json<LifecycleBody>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let idempotency_key = lifecycle_key(&body)?;
    let submitted_response = response_snapshot(body.response.as_ref());
    let submitted_response_digest = response_digest(body.response.as_ref());
    let Some(pool) = st.company_db.as_ref() else {
        return Err(no_db());
    };
    admission.require_company(company_id)?;
    let mut tx = pool
        .begin()
        .await
        .map_err(|error| db_err("mcp elicitation transaction", error))?;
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
    let Some(connector) = sqlx::query_as::<_, ConnectorRow>(
        r#"SELECT id,connector_key,label,provider_key,auth_mode,policy,status,metadata,
                  last_success_at::text,last_failure_at::text,last_error
             FROM company_connectors
            WHERE company_id=$1 AND (connector_key=$2 OR id::text=$2)
            FOR UPDATE"#,
    )
    .bind(company_id)
    .bind(connector_id.trim())
    .fetch_optional(&mut *tx)
    .await
    .map_err(|error| db_err("mcp elicitation connector", error))?
    else {
        return Err((
            StatusCode::NOT_FOUND,
            Json(json!({"error":"MCP connector not found"})),
        ));
    };
    if let Some(key) = idempotency_key.as_deref() {
        let fingerprint = lifecycle_fingerprint(
            &connector.connector_key,
            "elicitation_response",
            body.response.as_ref(),
        );
        let inserted = sqlx::query_scalar::<_, bool>(
            r#"INSERT INTO request_idempotency(company_id,scope,idempotency_key,request_hash)
               VALUES($1,$2,$3,$4)
               ON CONFLICT(company_id,scope,idempotency_key) DO NOTHING
               RETURNING true"#,
        )
        .bind(company_id)
        .bind(ELICITATION_IDEMPOTENCY_SCOPE)
        .bind(key)
        .bind(&fingerprint)
        .fetch_optional(&mut *tx)
        .await
        .map_err(|error| db_err("mcp elicitation idempotency", error))?;
        if inserted.is_none() {
            let existing_hash: Option<String> = sqlx::query_scalar(
                "SELECT request_hash FROM request_idempotency WHERE company_id=$1 AND scope=$2 AND idempotency_key=$3",
            )
            .bind(company_id)
            .bind(ELICITATION_IDEMPOTENCY_SCOPE)
            .bind(key)
            .fetch_optional(&mut *tx)
            .await
            .map_err(|error| db_err("mcp elicitation idempotency lookup", error))?;
            if existing_hash.as_deref() != Some(fingerprint.as_str()) {
                return Err((
                    StatusCode::CONFLICT,
                    Json(
                        json!({"error":"mcp_elicitation_idempotency_conflict","message":"idempotency key was already used for a different elicitation response"}),
                    ),
                ));
            }
            let receipt: Option<(Uuid, SqlxJson<Value>)> = sqlx::query_as(
                r#"SELECT id,payload FROM governance_events
                   WHERE company_id=$1 AND action=$2
                     AND subject_id=$3 AND payload->>'idempotency_key'=$4
                   ORDER BY created_at DESC,id DESC LIMIT 1"#,
            )
            .bind(company_id)
            .bind(ELICITATION_RECEIPT_ACTION)
            .bind(connector.id.to_string())
            .bind(key)
            .fetch_optional(&mut *tx)
            .await
            .map_err(|error| db_err("mcp elicitation receipt replay", error))?;
            let Some((receipt_id, payload)) = receipt else {
                return Err((
                    StatusCode::CONFLICT,
                    Json(
                        json!({"error":"mcp_elicitation_receipt_missing","message":"idempotency key exists without a completed elicitation receipt"}),
                    ),
                ));
            };
            let replay = replay_response(payload.0, receipt_id, "mcp_elicitation_receipt_invalid")?;
            tx.commit()
                .await
                .map_err(|error| db_err("mcp elicitation replay commit", error))?;
            return Ok(Json(replay));
        }
    }
    let (accepted, status, error_code, transport_response) = if let Some(executor) =
        live_mcp_executor(company_id, &connector.connector_key)
    {
        match executor
            .respond_to_elicitation(body.response.clone().unwrap_or(Value::Null))
            .await
        {
            Ok(value) => {
                sqlx::query(
                        "UPDATE company_connectors SET status='configured',last_success_at=now(),last_error=NULL,updated_at=now() WHERE company_id=$1 AND id=$2",
                    )
                    .bind(company_id)
                    .bind(connector.id)
                    .execute(&mut *tx)
                    .await
                    .map_err(|error| db_err("mcp elicitation success", error))?;
                (true, "completed", Value::Null, Some(redacted(&value)))
            }
            Err(error) => (
                false,
                "refused",
                json!("elicitation_transport_error"),
                Some(json!({
                    "error_digest":format!("sha256:{}",digest_json(&json!(error))),
                })),
            ),
        }
    } else {
        (
            false,
            "refused",
            json!("elicitation_transport_unavailable"),
            None,
        )
    };
    let response = json!({
        "schema": super::runtime_control_protocol::MCP_LIFECYCLE_SCHEMA_V1,
        "accepted": accepted,
        "status": status,
        "error_code": error_code,
        "receipt_id": Value::Null,
        "response_received": body.response.is_some(),
        "response_digest": submitted_response_digest,
        "response": submitted_response.clone(),
        "transport_response": transport_response,
    });
    let receipt_id = super::tool_catalog::record_governed_receipt_returning_id_tx(
        &mut tx,
        company_id,
        &actor,
        ELICITATION_RECEIPT_ACTION,
        "mcp_connector",
        &connector.id.to_string(),
        json!({
            "schema": super::runtime_control_protocol::MCP_LIFECYCLE_SCHEMA_V1,
            "action": "elicitation_response",
            "idempotency_key": idempotency_key,
            "request_hash": idempotency_key.as_ref().map(|_| lifecycle_fingerprint(&connector.connector_key, "elicitation_response", body.response.as_ref())),
            "response": response,
            "message": if accepted { "elicitation response delivered to live provider-bound MCP session" } else { "elicitation requires a live provider-bound MCP session" },
        }),
        &governance,
    ).await?;
    let mut response = response;
    response["receipt_id"] = json!(receipt_id);
    tx.commit()
        .await
        .map_err(|error| db_err("mcp elicitation commit", error))?;
    Ok(Json(response))
}

#[cfg(test)]
mod tests {
    use axum::extract::{Extension, Path, State};
    use axum::http::HeaderMap;
    use axum::Json;
    use sqlx::types::Json as SqlxJson;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::Arc;

    use super::*;

    struct TestMcpExecutor {
        reconnects: AtomicUsize,
        elicitations: AtomicUsize,
    }

    #[async_trait::async_trait]
    impl McpLifecycleExecutor for TestMcpExecutor {
        async fn reconnect(&self) -> Result<Value, String> {
            self.reconnects.fetch_add(1, Ordering::SeqCst);
            Ok(json!({"status":"connected","api_key":"must-redact"}))
        }

        async fn list_resources(&self) -> Result<Value, String> {
            Ok(json!([{"uri":"resource://fixture","token":"must-redact"}]))
        }

        async fn list_prompts(&self) -> Result<Value, String> {
            Ok(json!([{"name":"fixture","secret":"must-redact"}]))
        }

        async fn respond_to_elicitation(&self, _response: Value) -> Result<Value, String> {
            self.elicitations.fetch_add(1, Ordering::SeqCst);
            Ok(json!({"accepted":true,"access_token":"must-redact"}))
        }
    }

    struct Fixture {
        company_id: Uuid,
        connector_id: Uuid,
        headers: HeaderMap,
        admission: super::super::http_api::VerifiedMutationAdmission,
    }

    async fn seed_fixture(pool: &sqlx::PgPool, slug: &str) -> Fixture {
        let company_id: Uuid = sqlx::query_scalar(
            "INSERT INTO companies(slug,display_name) VALUES($1,'MCP lifecycle') RETURNING id",
        )
        .bind(slug)
        .fetch_one(pool)
        .await
        .expect("seed company");
        let principal_id: Uuid = sqlx::query_scalar(
            "INSERT INTO company_agents(company_id,name,role,status) VALUES($1,'mcp-owner','owner','active') RETURNING id",
        )
        .bind(company_id)
        .fetch_one(pool)
        .await
        .expect("seed principal");
        let token = format!("hsmp_mcp_{}", Uuid::new_v4().simple());
        sqlx::query(
            "INSERT INTO company_principal_tokens(company_id,principal,token_hash,created_by,principal_kind,principal_id) VALUES($1,'mcp-owner',$2,'mcp-owner','company_agent',$3)",
        )
        .bind(company_id)
        .bind(super::super::work_package_governance::hash_principal_token(&token))
        .bind(principal_id)
        .execute(pool)
        .await
        .expect("seed principal token");
        let connector_id: Uuid = sqlx::query_scalar(
            "INSERT INTO company_connectors(company_id,connector_key,label,provider_key) VALUES($1,'github','GitHub','github') RETURNING id",
        )
        .bind(company_id)
        .fetch_one(pool)
        .await
        .expect("seed connector");
        let mut headers = HeaderMap::new();
        headers.insert(
            super::super::work_package_governance::PRINCIPAL_TOKEN_HEADER,
            token.parse().expect("principal token header"),
        );
        Fixture {
            company_id,
            connector_id,
            headers,
            admission: super::super::http_api::VerifiedMutationAdmission {
                company_id,
                actor: "mcp-owner".into(),
                platform_authority: false,
            },
        }
    }

    fn state(pool: &sqlx::PgPool) -> ConsoleState {
        ConsoleState::new(
            std::path::PathBuf::from("/tmp/hsm-mcp-lifecycle-tests"),
            Some(pool.clone()),
        )
    }

    async fn lifecycle_call(
        state: ConsoleState,
        fixture: &Fixture,
        body: LifecycleBody,
    ) -> Result<Value, (StatusCode, Json<Value>)> {
        post_lifecycle(
            State(state),
            Path((fixture.company_id, fixture.connector_id.to_string())),
            fixture.headers.clone(),
            Extension(fixture.admission.clone()),
            Json(body),
        )
        .await
        .map(|Json(value)| value)
    }

    async fn elicitation_call(
        state: ConsoleState,
        fixture: &Fixture,
        body: LifecycleBody,
    ) -> Result<Value, (StatusCode, Json<Value>)> {
        post_elicitation(
            State(state),
            Path((fixture.company_id, fixture.connector_id.to_string())),
            fixture.headers.clone(),
            Extension(fixture.admission.clone()),
            Json(body),
        )
        .await
        .map(|Json(value)| value)
    }

    #[test]
    fn fingerprints_are_order_independent_and_scope_bound() {
        let first = json!({"answer":"yes","nested":{"a":1,"b":2}});
        let reordered = json!({"nested":{"b":2,"a":1},"answer":"yes"});
        assert_eq!(
            lifecycle_fingerprint("github", "elicitation_response", Some(&first)),
            lifecycle_fingerprint("github", "elicitation_response", Some(&reordered))
        );
        assert_ne!(
            lifecycle_fingerprint("github", "elicitation_response", Some(&first)),
            lifecycle_fingerprint(
                "github",
                "elicitation_response",
                Some(&json!({"answer":"no"}))
            )
        );
        assert_ne!(
            lifecycle_fingerprint("github", "elicitation_response", Some(&first)),
            lifecycle_fingerprint("slack", "elicitation_response", Some(&first))
        );
        assert_ne!(
            lifecycle_fingerprint(
                "github",
                "elicitation_response",
                Some(&json!({"api_key":"secret-a"}))
            ),
            lifecycle_fingerprint(
                "github",
                "elicitation_response",
                Some(&json!({"api_key":"secret-b"}))
            )
        );
    }

    #[test]
    fn response_snapshot_redacts_without_dropping_shape() {
        let response = json!({
            "answer": "yes",
            "api_key": "sk-live-not-for-a-receipt",
            "nested": {"password": "secret"},
        });
        let snapshot = response_snapshot(Some(&response));
        assert_eq!(snapshot["answer"], "yes");
        assert_eq!(snapshot["api_key"], "[redacted]");
        assert_eq!(snapshot["nested"]["password"], "[redacted]");
        assert_eq!(
            response_digest(Some(&response)),
            Some(format!("sha256:{}", digest_json(&snapshot)))
        );
    }

    #[test]
    fn replay_response_reconstructs_the_original_api_shape() {
        let receipt_id = Uuid::new_v4();
        let payload = json!({
            "idempotency_key": "mcp-once",
            "response": {
                "schema": super::super::runtime_control_protocol::MCP_LIFECYCLE_SCHEMA_V1,
                "accepted": false,
                "status": "refused",
                "receipt_id": null,
                "response": {"answer": "yes"},
            }
        });
        let replay = replay_response(payload, receipt_id, "invalid_receipt").unwrap();
        assert_eq!(replay["receipt_id"], json!(receipt_id));
        assert_eq!(replay["response"]["answer"], "yes");
    }

    #[test]
    fn replay_response_fails_closed_when_receipt_shape_is_not_replayable() {
        let error = replay_response(
            json!({"idempotency_key":"mcp-once"}),
            Uuid::new_v4(),
            "invalid_receipt",
        )
        .expect_err("missing response must not be replayed");
        assert_eq!(error.0, StatusCode::CONFLICT);
        assert_eq!(error.1 .0["error"], "invalid_receipt");

        let invalid_shape = replay_response(
            json!({"response":{"schema":"wrong","accepted":true,"status":"completed"}}),
            Uuid::new_v4(),
            "invalid_receipt",
        )
        .expect_err("unsupported response schemas must not be replayed");
        assert_eq!(invalid_shape.0, StatusCode::CONFLICT);
        assert_eq!(invalid_shape.1 .0["error"], "invalid_receipt");
    }

    #[test]
    fn lifecycle_keys_trim_and_reject_control_characters() {
        let trimmed = lifecycle_key(&LifecycleBody {
            action: "disable".into(),
            idempotency_key: Some("  mcp-once  ".into()),
            response: None,
        })
        .unwrap();
        assert_eq!(trimmed.as_deref(), Some("mcp-once"));

        let invalid = lifecycle_key(&LifecycleBody {
            action: "disable".into(),
            idempotency_key: Some("mcp\n-once".into()),
            response: None,
        })
        .expect_err("control characters must be rejected");
        assert_eq!(invalid.0, StatusCode::BAD_REQUEST);
    }

    #[tokio::test]
    async fn live_mcp_registration_is_company_scoped_and_guarded() {
        let company_id = Uuid::new_v4();
        let executor = Arc::new(TestMcpExecutor {
            reconnects: AtomicUsize::new(0),
            elicitations: AtomicUsize::new(0),
        });
        assert!(live_mcp_executor(company_id, "fixture").is_none());
        let registration =
            register_mcp_lifecycle_executor(company_id, " fixture ", executor.clone());
        let live = live_mcp_executor(company_id, "fixture").expect("live session");
        let reconnect = live.reconnect().await.expect("reconnect");
        assert_eq!(reconnect["status"], "connected");
        let resources = live.list_resources().await.expect("resources");
        assert_eq!(resources[0]["uri"], "resource://fixture");
        assert_eq!(resources[0]["token"], "must-redact");
        let prompts = live.list_prompts().await.expect("prompts");
        assert_eq!(prompts[0]["name"], "fixture");
        live.respond_to_elicitation(json!({"answer":"yes"}))
            .await
            .expect("elicitation response");
        assert_eq!(executor.reconnects.load(Ordering::SeqCst), 1);
        assert_eq!(executor.elicitations.load(Ordering::SeqCst), 1);

        assert!(live_mcp_executor(Uuid::new_v4(), "fixture").is_none());
        drop(registration);
        assert!(live_mcp_executor(company_id, "fixture").is_none());
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn lifecycle_replay_is_shape_stable_and_conflicts_on_reuse(pool: sqlx::PgPool) {
        let fixture = seed_fixture(&pool, "mcp-lifecycle-replay").await;
        let first = lifecycle_call(
            state(&pool),
            &fixture,
            LifecycleBody {
                action: "disable".into(),
                idempotency_key: Some("lifecycle-once".into()),
                response: None,
            },
        )
        .await
        .expect("first lifecycle call");
        let replay = lifecycle_call(
            state(&pool),
            &fixture,
            LifecycleBody {
                action: "disable".into(),
                idempotency_key: Some("lifecycle-once".into()),
                response: None,
            },
        )
        .await
        .expect("lifecycle replay");
        assert_eq!(replay, first);
        assert_eq!(first["result"]["status"], "disabled");

        let conflict = lifecycle_call(
            state(&pool),
            &fixture,
            LifecycleBody {
                action: "enable".into(),
                idempotency_key: Some("lifecycle-once".into()),
                response: None,
            },
        )
        .await
        .expect_err("same key with a different operation must conflict");
        assert_eq!(conflict.0, StatusCode::CONFLICT);
        assert_eq!(conflict.1 .0["error"], "mcp_lifecycle_idempotency_conflict");

        let receipts: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM governance_events WHERE company_id=$1 AND action=$2 AND subject_id=$3",
        )
        .bind(fixture.company_id)
        .bind(LIFECYCLE_RECEIPT_ACTION)
        .bind(fixture.connector_id.to_string())
        .fetch_one(&pool)
        .await
        .expect("count lifecycle receipts");
        assert_eq!(receipts, 1);
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn elicitation_replay_preserves_only_the_redacted_response_payload(pool: sqlx::PgPool) {
        let fixture = seed_fixture(&pool, "mcp-elicitation-replay").await;
        let body = LifecycleBody {
            action: "elicitation_response".into(),
            idempotency_key: Some("elicitation-once".into()),
            response: Some(json!({
                "answer": "yes",
                "api_key": "sk-live-not-for-a-receipt",
            })),
        };
        let first = elicitation_call(state(&pool), &fixture, body)
            .await
            .expect("first elicitation");
        assert_eq!(first["response"]["answer"], "yes");
        assert_eq!(first["response"]["api_key"], "[redacted]");
        assert!(first["response_digest"].as_str().is_some());

        let replay = elicitation_call(
            state(&pool),
            &fixture,
            LifecycleBody {
                action: "elicitation_response".into(),
                idempotency_key: Some("elicitation-once".into()),
                response: Some(json!({
                    "answer": "yes",
                    "api_key": "sk-live-not-for-a-receipt",
                })),
            },
        )
        .await
        .expect("elicitation replay");
        assert_eq!(replay, first);

        let stored: (SqlxJson<Value>,) = sqlx::query_as(
            "SELECT payload FROM governance_events WHERE company_id=$1 AND action=$2 AND subject_id=$3",
        )
        .bind(fixture.company_id)
        .bind(ELICITATION_RECEIPT_ACTION)
        .bind(fixture.connector_id.to_string())
        .fetch_one(&pool)
        .await
        .expect("load elicitation receipt");
        assert_eq!(stored.0["response"]["response"]["api_key"], "[redacted]");
        assert!(!stored.0.to_string().contains("sk-live-not-for-a-receipt"));

        let conflict = elicitation_call(
            state(&pool),
            &fixture,
            LifecycleBody {
                action: "elicitation_response".into(),
                idempotency_key: Some("elicitation-once".into()),
                response: Some(json!({"answer":"no"})),
            },
        )
        .await
        .expect_err("same key with a different response must conflict");
        assert_eq!(conflict.0, StatusCode::CONFLICT);
        assert_eq!(
            conflict.1 .0["error"],
            "mcp_elicitation_idempotency_conflict"
        );
    }
}
