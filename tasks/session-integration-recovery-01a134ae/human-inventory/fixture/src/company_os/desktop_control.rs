//! Optional high-risk desktop control plane.
//!
//! The ordinary Company OS MCP surface never owns host input authority. A
//! separately registered adapter supplies observations/effects, while this
//! module binds every effect to an immutable frame or UI snapshot, the exact
//! run grant, adapter generation, safe-mode generation, and durable receipts.

use std::{
    collections::HashMap,
    sync::{Arc, Mutex, OnceLock},
};

use async_trait::async_trait;
use axum::{
    extract::{Extension, Path, State},
    http::{HeaderMap, StatusCode},
    routing::{get, post},
    Json, Router,
};
use chrono::{DateTime, Duration, Utc};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use sqlx::{types::Json as SqlxJson, Row};
use uuid::Uuid;

use crate::console::ConsoleState;

pub mod local_adapter;
pub use local_adapter::register_local_desktop_adapter_from_environment;

const OBSERVE_TOOL: &str = "company_os_desktop_observe";
const COMPUTER_TOOL: &str = "company_os_desktop_computer";
const REQUIRED_NATIVE_TOOL: &str = "desktop_control";
const FRAME_TTL_SECONDS: i64 = 60;
/// Max age of a client-reported `captured_at` accepted at ingest. Kept smaller than
/// `FRAME_TTL_SECONDS` so a just-accepted observation always has headroom left before its
/// persisted `expires_at` (computed from `captured_at`) lapses; otherwise an observation
/// admitted right at the old, shared boundary could already be expired on arrival.
pub(crate) const OBSERVATION_MAX_AGE_SECONDS: i64 = 30;

type ApiError = (StatusCode, Json<Value>);

fn error(status: StatusCode, code: &str, message: impl Into<String>) -> ApiError {
    (
        status,
        Json(json!({ "error": code, "message": message.into() })),
    )
}

#[derive(Clone, Debug, Serialize)]
pub struct DesktopAdapterHealth {
    pub adapter_id: Uuid,
    pub generation: i64,
    pub platform: String,
    pub protocol_version: String,
    pub capabilities: Vec<String>,
    pub status: String,
    pub observed_at: DateTime<Utc>,
}

impl DesktopAdapterHealth {
    fn is_healthy(&self, now: DateTime<Utc>) -> bool {
        self.status == "healthy"
            && self.generation > 0
            && now.signed_duration_since(self.observed_at) <= Duration::seconds(30)
            && self.capabilities.iter().any(|value| value == "observe")
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct DesktopFrameObservation {
    pub width: i32,
    pub height: i32,
    pub scale_factor: f64,
    pub display_origin_x: i32,
    pub display_origin_y: i32,
    pub screenshot_digest: String,
    pub artifact_ref: Option<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct DesktopUiObservation {
    pub tree_digest: String,
    pub node_count: i32,
    pub artifact_ref: Option<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct DesktopObservation {
    pub captured_at: DateTime<Utc>,
    pub frame: DesktopFrameObservation,
    pub snapshot: Option<DesktopUiObservation>,
    /// Bounded screenshot/accessibility evidence, returned only under the run grant.
    #[serde(default)]
    pub content: Value,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DesktopComputerRequest {
    pub schema: String,
    pub idempotency_key: String,
    #[serde(default)]
    pub action_id: Option<Uuid>,
    pub operation: String,
    #[serde(default)]
    pub frame_id: Option<Uuid>,
    #[serde(default)]
    pub snapshot_id: Option<Uuid>,
    #[serde(default)]
    pub node_ref: Option<String>,
    #[serde(default)]
    pub x: Option<i32>,
    #[serde(default)]
    pub y: Option<i32>,
    #[serde(default)]
    pub delta_x: Option<i32>,
    #[serde(default)]
    pub delta_y: Option<i32>,
    #[serde(default)]
    pub text: Option<String>,
    #[serde(default)]
    pub key: Option<String>,
    #[serde(default)]
    pub postcondition: Option<Value>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct DesktopActionResult {
    pub outcome: String,
    pub result_digest: String,
    pub post_observation: Option<DesktopObservation>,
}

#[async_trait]
pub trait DesktopControlAdapter: Send + Sync + 'static {
    fn authorizes_principal(&self, _principal: &str) -> bool {
        false
    }
    async fn health(&self) -> Result<DesktopAdapterHealth, String>;
    async fn operator_status(&self) -> Result<Value, String> {
        Ok(json!({"adapter":self.health().await?}))
    }
    async fn observe(&self, run_id: Uuid) -> Result<DesktopObservation, String>;
    async fn observe_target(
        &self,
        run_id: Uuid,
        target: Option<&str>,
    ) -> Result<DesktopObservation, String> {
        if target.is_some() {
            return Err("this desktop adapter does not support app selection".into());
        }
        self.observe(run_id).await
    }
    fn bind_observation(
        &self,
        _run_id: Uuid,
        _frame_id: Uuid,
        _snapshot_id: Option<Uuid>,
        _observation: &DesktopObservation,
    ) -> Result<(), String> {
        Ok(())
    }
    fn bound_observation(&self, _run_id: Uuid, _frame_id: Uuid) -> Option<DesktopObservation> {
        None
    }
    async fn execute(
        &self,
        run_id: Uuid,
        request: &DesktopComputerRequest,
    ) -> Result<DesktopActionResult, String>;
}

struct RegisteredAdapter {
    registration_id: Uuid,
    adapter: Arc<dyn DesktopControlAdapter>,
}

fn adapter_registry() -> &'static Mutex<HashMap<Uuid, RegisteredAdapter>> {
    static REGISTRY: OnceLock<Mutex<HashMap<Uuid, RegisteredAdapter>>> = OnceLock::new();
    REGISTRY.get_or_init(|| Mutex::new(HashMap::new()))
}

fn adapter_registry_lock() -> std::sync::MutexGuard<'static, HashMap<Uuid, RegisteredAdapter>> {
    adapter_registry()
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

pub struct DesktopAdapterRegistration {
    company_id: Uuid,
    registration_id: Uuid,
}

impl Drop for DesktopAdapterRegistration {
    fn drop(&mut self) {
        let mut registry = adapter_registry_lock();
        if registry
            .get(&self.company_id)
            .is_some_and(|entry| entry.registration_id == self.registration_id)
        {
            registry.remove(&self.company_id);
        }
    }
}

/// Register a company-bound adapter owned by the host process. Registration
/// grants no action authority; every request still needs the signed run grant
/// and online Company OS authorization below.
pub fn register_desktop_adapter(
    company_id: Uuid,
    adapter: Arc<dyn DesktopControlAdapter>,
) -> DesktopAdapterRegistration {
    let registration_id = Uuid::new_v4();
    adapter_registry_lock().insert(
        company_id,
        RegisteredAdapter {
            registration_id,
            adapter,
        },
    );
    DesktopAdapterRegistration {
        company_id,
        registration_id,
    }
}

fn registered_adapter(company_id: Uuid) -> Option<Arc<dyn DesktopControlAdapter>> {
    adapter_registry_lock()
        .get(&company_id)
        .map(|entry| Arc::clone(&entry.adapter))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ObserveBody {
    schema: String,
    idempotency_key: String,
    #[serde(default)]
    target_bundle_id: Option<String>,
}

pub(crate) fn router() -> Router<ConsoleState> {
    Router::new()
        .route(
            "/api/company/companies/:company_id/desktop/local-status",
            get(local_status),
        )
        .route(
            "/api/company/companies/:company_id/desktop-control/readiness",
            get(readiness),
        )
        .route(
            "/api/company/companies/:company_id/agent-runs/:run_id/desktop-control/observe",
            post(observe),
        )
        .route(
            "/api/company/companies/:company_id/agent-runs/:run_id/desktop-control/computer",
            post(computer),
        )
}

async fn local_status(
    State(state): State<ConsoleState>,
    Path(company_id): Path<Uuid>,
    headers: HeaderMap,
) -> Result<Json<Value>, ApiError> {
    let pool = state.company_db.as_ref().ok_or_else(super::no_db)?;
    super::verify_company(pool, company_id).await?;
    let mut tx = company_os_core::database::begin_tenant_transaction(pool, company_id)
        .await
        .map_err(|err| super::db_err("desktop local status", err))?;
    let actor =
        super::http_ops::require_company_read_principal_tx(&mut tx, company_id, &headers).await?;
    tx.commit()
        .await
        .map_err(|err| super::db_err("desktop local status commit", err))?;
    let mut status = json!({"schema":"hsm.company_os.desktop_local_status.v1",
        "company_id":company_id,"configured":false,"authorized_for_principal":false});
    if let Some(adapter) = registered_adapter(company_id) {
        status["configured"] = json!(true);
        status["authorized_for_principal"] = json!(adapter.authorizes_principal(&actor));
        if !adapter.authorizes_principal(&actor) {
            return Ok(Json(status));
        }
        match adapter.operator_status().await {
            Ok(Value::Object(fields)) => {
                for key in ["adapter", "allowed_bundle_ids", "native", "stopped"] {
                    if let Some(value) = fields.get(key) {
                        status[key] = value.clone();
                    }
                }
            }
            Ok(_) => status["error"] = json!("desktop adapter returned invalid status"),
            Err(message) => status["error"] = json!(message),
        }
    }
    Ok(Json(status))
}

fn canonical_json(value: &Value) -> Value {
    match value {
        Value::Object(object) => {
            let mut keys = object.keys().collect::<Vec<_>>();
            keys.sort_unstable();
            Value::Object(
                keys.into_iter()
                    .map(|key| (key.clone(), canonical_json(&object[key])))
                    .collect(),
            )
        }
        Value::Array(values) => Value::Array(values.iter().map(canonical_json).collect()),
        other => other.clone(),
    }
}

fn json_digest(value: &Value) -> String {
    format!(
        "sha256:{:x}",
        Sha256::digest(canonical_json(value).to_string().as_bytes())
    )
}

fn valid_digest(value: &str) -> bool {
    value.len() == 71
        && value.starts_with("sha256:")
        && value[7..]
            .bytes()
            .all(|byte| byte.is_ascii_hexdigit() && !byte.is_ascii_uppercase())
}

fn bounded(value: &str, max: usize, label: &str) -> Result<String, ApiError> {
    let value = value.trim();
    if value.is_empty() || value.len() > max || value.chars().any(char::is_control) {
        return Err(error(
            StatusCode::BAD_REQUEST,
            "desktop_control_invalid_request",
            format!("{label} must be 1-{max} non-control characters"),
        ));
    }
    Ok(value.to_owned())
}

fn grant_headers(headers: &HeaderMap) -> Result<(&str, &str), ApiError> {
    let payload = headers
        .get(super::run_capability_actions::RUN_CAPABILITY_GRANT_HEADER)
        .and_then(|value| value.to_str().ok())
        .ok_or_else(|| {
            error(
                StatusCode::UNAUTHORIZED,
                "desktop_control_grant_missing",
                "signed run grant is required",
            )
        })?;
    let signature = headers
        .get(super::run_capability_actions::RUN_CAPABILITY_SIGNATURE_HEADER)
        .and_then(|value| value.to_str().ok())
        .ok_or_else(|| {
            error(
                StatusCode::UNAUTHORIZED,
                "desktop_control_signature_missing",
                "signed run grant signature is required",
            )
        })?;
    Ok((payload, signature))
}

fn adapter_binding_headers(headers: &HeaderMap) -> Result<(Uuid, i64), ApiError> {
    let adapter_id = headers
        .get("x-hsm-desktop-adapter-id")
        .and_then(|value| value.to_str().ok())
        .and_then(|value| Uuid::parse_str(value.trim()).ok())
        .ok_or_else(|| {
            error(
                StatusCode::BAD_REQUEST,
                "desktop_adapter_binding_invalid",
                "x-hsm-desktop-adapter-id must be a UUID",
            )
        })?;
    let generation = headers
        .get("x-hsm-desktop-adapter-generation")
        .and_then(|value| value.to_str().ok())
        .and_then(|value| value.trim().parse::<i64>().ok())
        .filter(|value| *value > 0)
        .ok_or_else(|| {
            error(
                StatusCode::BAD_REQUEST,
                "desktop_adapter_binding_invalid",
                "x-hsm-desktop-adapter-generation must be a positive integer",
            )
        })?;
    Ok((adapter_id, generation))
}

fn require_adapter_binding(
    health: &DesktopAdapterHealth,
    binding: (Uuid, i64),
) -> Result<(), ApiError> {
    if health.adapter_id != binding.0 || health.generation != binding.1 {
        return Err(error(
            StatusCode::CONFLICT,
            "desktop_adapter_binding_stale",
            "desktop adapter binding is stale or names another adapter generation",
        ));
    }
    Ok(())
}

fn require_tool_ceiling(
    claims: &super::run_capability_grant::RunCapabilityClaims,
    tool: &str,
) -> Result<(), ApiError> {
    if !claims.mcp_tools.iter().any(|value| value == tool)
        || !claims
            .native_tools
            .iter()
            .any(|value| value == REQUIRED_NATIVE_TOOL)
    {
        return Err(error(
            StatusCode::FORBIDDEN,
            "desktop_control_outside_grant",
            "desktop control is outside the signed MCP/native tool ceiling",
        ));
    }
    Ok(())
}

fn principal_authorized(
    adapter: &dyn DesktopControlAdapter,
    actor: &str,
    grant_principal: &str,
) -> bool {
    actor == grant_principal && adapter.authorizes_principal(actor)
}

/// Called only after the admission transaction has committed or rolled back.
async fn principal_refusal(
    state: &ConsoleState,
    company_id: Uuid,
    run_id: Uuid,
    task_id: Option<Uuid>,
    actor: &str,
) -> ApiError {
    let refusal = error(
        StatusCode::FORBIDDEN,
        "desktop_control_outside_grant",
        "desktop control requires the host-pinned operator and their matching signed grant",
    );
    if let Some(task_id) = task_id {
        super::http_worker::record_dispatch_refusal(
            state,
            company_id,
            task_id,
            Some(actor.to_owned()),
            hsm_agent_runtime::RuntimeSurface::Console,
            refusal.0,
            &refusal.1 .0,
            None,
        )
        .await;
    } else if let Some(pool) = state.company_db.as_ref() {
        let recorded = async {
            let mut tx = company_os_core::database::begin_tenant_transaction(pool, company_id).await?;
            sqlx::query("INSERT INTO governance_events(company_id,actor,action,subject_type,subject_id,payload,severity,origin) VALUES($1,$2,'desktop_control_refused','agent_run',$3,$4,'warning','system')")
                .bind(company_id).bind(actor).bind(run_id.to_string())
                .bind(SqlxJson(json!({"reason":"desktop_control_outside_grant","http_status":403})))
                .execute(&mut *tx).await?;
            tx.commit().await
        }.await;
        if let Err(err) = recorded {
            tracing::warn!(%company_id, %err, "desktop principal refusal receipt failed");
        }
    }
    refusal
}

async fn healthy_adapter(
    company_id: Uuid,
) -> Result<(Arc<dyn DesktopControlAdapter>, DesktopAdapterHealth), ApiError> {
    let adapter = registered_adapter(company_id).ok_or_else(|| {
        error(
            StatusCode::SERVICE_UNAVAILABLE,
            "desktop_adapter_unavailable",
            "no company-bound desktop adapter is registered",
        )
    })?;
    let health = adapter.health().await.map_err(|message| {
        error(
            StatusCode::SERVICE_UNAVAILABLE,
            "desktop_adapter_unhealthy",
            message,
        )
    })?;
    if !health.is_healthy(Utc::now()) {
        return Err(error(
            StatusCode::SERVICE_UNAVAILABLE,
            "desktop_adapter_unhealthy",
            "desktop adapter is stale, unhealthy, or lacks observe capability",
        ));
    }
    Ok((adapter, health))
}

async fn readiness(
    State(state): State<ConsoleState>,
    Path(company_id): Path<Uuid>,
    headers: HeaderMap,
) -> Result<Json<Value>, ApiError> {
    let pool = state.company_db.as_ref().ok_or_else(super::no_db)?;
    super::verify_company(pool, company_id).await?;
    let mut tx = company_os_core::database::begin_tenant_transaction(pool, company_id)
        .await
        .map_err(|error_value| super::db_err("desktop readiness transaction", error_value))?;
    let actor =
        super::http_ops::require_company_read_principal_tx(&mut tx, company_id, &headers).await?;
    let (grant_payload, grant_signature) = grant_headers(&headers)?;
    let claims = super::run_capability_actions::validate_live_grant_tx(
        &mut tx,
        company_id,
        super::run_capability_grant::verify_encoded_run_capability_grant_from_environment(
            grant_payload,
            grant_signature,
            Utc::now().timestamp(),
        )
        .map_err(|message| {
            error(
                StatusCode::UNAUTHORIZED,
                "desktop_control_grant_invalid",
                message,
            )
        })?
        .run_id,
        grant_payload,
        grant_signature,
        true,
    )
    .await?;
    require_tool_ceiling(&claims, OBSERVE_TOOL)?;
    let adapter_binding = adapter_binding_headers(&headers)?;
    tx.commit()
        .await
        .map_err(|error_value| super::db_err("desktop readiness commit", error_value))?;
    let (adapter, health) = healthy_adapter(company_id).await?;
    if !principal_authorized(adapter.as_ref(), &actor, &claims.principal) {
        return Err(
            principal_refusal(&state, company_id, claims.run_id, claims.task_id, &actor).await,
        );
    }
    require_adapter_binding(&health, adapter_binding)?;
    Ok(Json(json!({
        "schema":"hsm.company_os.desktop_control_readiness.v1",
        "company_id":company_id,
        "run_id":claims.run_id,
        "observed_at":Utc::now(),
        "surface":"separate_high_risk_desktop_mcp",
        "healthy":true,
        "adapter_id":health.adapter_id,
        "adapter_generation":health.generation,
        "adapter":health,
        "evidence":"live_adapter_health",
    })))
}

async fn persist_observation_tx(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    company_id: Uuid,
    run_id: Uuid,
    health: &DesktopAdapterHealth,
    observation: &DesktopObservation,
) -> Result<(Uuid, Option<Uuid>), ApiError> {
    if !valid_digest(&observation.frame.screenshot_digest)
        || observation
            .snapshot
            .as_ref()
            .is_some_and(|snapshot| !valid_digest(&snapshot.tree_digest))
    {
        return Err(error(
            StatusCode::BAD_GATEWAY,
            "desktop_adapter_invalid_observation",
            "adapter returned a malformed content digest",
        ));
    }
    if observation.frame.width <= 0
        || observation.frame.height <= 0
        || observation.frame.width > 32768
        || observation.frame.height > 32768
        || !observation.frame.scale_factor.is_finite()
        || observation.frame.scale_factor <= 0.0
        || observation.frame.scale_factor > 16.0
        || observation.content.to_string().len() > 700_000
        || observation.captured_at > Utc::now() + Duration::seconds(2)
        || observation.captured_at < Utc::now() - Duration::seconds(OBSERVATION_MAX_AGE_SECONDS)
    {
        return Err(error(
            StatusCode::BAD_GATEWAY,
            "desktop_adapter_invalid_observation",
            "adapter returned invalid display geometry",
        ));
    }
    sqlx::query(
        "UPDATE company_desktop_adapters SET is_current=false,updated_at=transaction_timestamp() WHERE company_id=$1 AND adapter_id=$2 AND is_current AND generation<>$3",
    )
    .bind(company_id)
    .bind(health.adapter_id)
    .bind(health.generation)
    .execute(&mut **tx)
    .await
    .map_err(|error_value| super::db_err("desktop adapter generation fence", error_value))?;
    sqlx::query(
        r#"INSERT INTO company_desktop_adapters(
             company_id,adapter_id,generation,platform,status,capabilities,protocol_version,
             last_heartbeat_at,is_current,last_error
           ) VALUES($1,$2,$3,$4,$5,$6,$7,$8,true,NULL)
           ON CONFLICT(company_id,adapter_id,generation) DO UPDATE SET
             platform=EXCLUDED.platform,status=EXCLUDED.status,capabilities=EXCLUDED.capabilities,
             protocol_version=EXCLUDED.protocol_version,last_heartbeat_at=EXCLUDED.last_heartbeat_at,
             is_current=true,last_error=NULL,updated_at=transaction_timestamp()"#,
    )
    .bind(company_id)
    .bind(health.adapter_id)
    .bind(health.generation)
    .bind(&health.platform)
    .bind(&health.status)
    .bind(SqlxJson(json!(health.capabilities)))
    .bind(&health.protocol_version)
    .bind(health.observed_at)
    .execute(&mut **tx)
    .await
    .map_err(|error_value| super::db_err("desktop adapter observation", error_value))?;
    sqlx::query(
        "UPDATE company_desktop_frames SET is_current=false WHERE company_id=$1 AND adapter_id=$2 AND adapter_generation=$3 AND is_current",
    )
    .bind(company_id)
    .bind(health.adapter_id)
    .bind(health.generation)
    .execute(&mut **tx)
    .await
    .map_err(|error_value| super::db_err("desktop frame head", error_value))?;
    sqlx::query(
        "UPDATE company_desktop_ui_snapshots SET is_current=false WHERE company_id=$1 AND adapter_id=$2 AND adapter_generation=$3 AND is_current",
    )
    .bind(company_id)
    .bind(health.adapter_id)
    .bind(health.generation)
    .execute(&mut **tx)
    .await
    .map_err(|error_value| super::db_err("desktop snapshot head", error_value))?;
    let sequence: i64 = sqlx::query_scalar(
        "SELECT COALESCE(max(sequence),0)+1 FROM company_desktop_frames WHERE company_id=$1 AND adapter_id=$2 AND adapter_generation=$3",
    )
    .bind(company_id)
    .bind(health.adapter_id)
    .bind(health.generation)
    .fetch_one(&mut **tx)
    .await
    .map_err(|error_value| super::db_err("desktop frame sequence", error_value))?;
    let frame_id = Uuid::new_v4();
    let expires_at = observation.captured_at + Duration::seconds(FRAME_TTL_SECONDS);
    sqlx::query(
        r#"INSERT INTO company_desktop_frames(
             company_id,frame_id,run_id,adapter_id,adapter_generation,sequence,width,height,
             scale_factor,display_origin_x,display_origin_y,screenshot_digest,artifact_ref,
             captured_at,expires_at,is_current
           ) VALUES($1,$2,$3,$4,$5,$6,$7,$8,$9,$10,$11,$12,$13,$14,$15,true)"#,
    )
    .bind(company_id)
    .bind(frame_id)
    .bind(run_id)
    .bind(health.adapter_id)
    .bind(health.generation)
    .bind(sequence)
    .bind(observation.frame.width)
    .bind(observation.frame.height)
    .bind(observation.frame.scale_factor)
    .bind(observation.frame.display_origin_x)
    .bind(observation.frame.display_origin_y)
    .bind(&observation.frame.screenshot_digest)
    .bind(&observation.frame.artifact_ref)
    .bind(observation.captured_at)
    .bind(expires_at)
    .execute(&mut **tx)
    .await
    .map_err(|error_value| super::db_err("desktop frame insert", error_value))?;
    let snapshot_id = if let Some(snapshot) = observation.snapshot.as_ref() {
        let snapshot_id = Uuid::new_v4();
        sqlx::query(
            r#"INSERT INTO company_desktop_ui_snapshots(
                 company_id,snapshot_id,frame_id,run_id,adapter_id,adapter_generation,tree_digest,
                 node_count,artifact_ref,captured_at,expires_at,is_current
               ) VALUES($1,$2,$3,$4,$5,$6,$7,$8,$9,$10,$11,true)"#,
        )
        .bind(company_id)
        .bind(snapshot_id)
        .bind(frame_id)
        .bind(run_id)
        .bind(health.adapter_id)
        .bind(health.generation)
        .bind(&snapshot.tree_digest)
        .bind(snapshot.node_count)
        .bind(&snapshot.artifact_ref)
        .bind(observation.captured_at)
        .bind(expires_at)
        .execute(&mut **tx)
        .await
        .map_err(|error_value| super::db_err("desktop snapshot insert", error_value))?;
        Some(snapshot_id)
    } else {
        None
    };
    Ok((frame_id, snapshot_id))
}

async fn observe(
    State(state): State<ConsoleState>,
    Path((company_id, run_id)): Path<(Uuid, Uuid)>,
    headers: HeaderMap,
    Extension(admission): Extension<super::http_api::VerifiedMutationAdmission>,
    Json(body): Json<ObserveBody>,
) -> Result<Json<Value>, ApiError> {
    if body.schema != "hsm.company_os.desktop_observe.v1" {
        return Err(error(
            StatusCode::BAD_REQUEST,
            "desktop_control_invalid_schema",
            "unsupported observe schema",
        ));
    }
    let idempotency_key = bounded(&body.idempotency_key, 256, "idempotency_key")?;
    if let Some(target) = body.target_bundle_id.as_deref() {
        bounded(target, 255, "target_bundle_id")?;
    }
    let (adapter, health) = healthy_adapter(company_id).await?;
    require_adapter_binding(&health, adapter_binding_headers(&headers)?)?;
    let pool = state.company_db.as_ref().ok_or_else(super::no_db)?;
    let mut tx = company_os_core::database::begin_tenant_transaction(pool, company_id)
        .await
        .map_err(|error_value| super::db_err("desktop observe transaction", error_value))?;
    super::http_api::lock_mutation_authority_tx(
        &mut tx,
        company_id,
        super::work_package_governance::SCOPE_TASKS,
    )
    .await?;
    let (actor, governance) = super::http_api::revalidate_mutation_admission_tx(
        &mut tx,
        &headers,
        &admission,
        super::work_package_governance::SCOPE_TASKS,
    )
    .await?;
    let (grant_payload, grant_signature) = grant_headers(&headers)?;
    let claims = super::run_capability_actions::validate_live_grant_tx(
        &mut tx,
        company_id,
        run_id,
        grant_payload,
        grant_signature,
        true,
    )
    .await?;
    require_tool_ceiling(&claims, OBSERVE_TOOL)?;
    if !principal_authorized(adapter.as_ref(), &actor, &claims.principal) {
        let _ = tx.rollback().await;
        return Err(principal_refusal(&state, company_id, run_id, claims.task_id, &actor).await);
    }
    if let Some(existing) = sqlx::query(
        r#"SELECT payload FROM governance_events WHERE company_id=$1
           AND action='desktop_observation_recorded' AND payload->>'idempotency_key'=$2
           AND payload->>'run_id'=$3
           ORDER BY created_at DESC,id DESC LIMIT 1"#,
    )
    .bind(company_id)
    .bind(&idempotency_key)
    .bind(run_id.to_string())
    .fetch_optional(&mut *tx)
    .await
    .map_err(|error_value| super::db_err("desktop observe replay", error_value))?
    {
        let payload: SqlxJson<Value> = existing.get("payload");
        if payload.0.get("target_bundle_id").and_then(Value::as_str)
            != body.target_bundle_id.as_deref()
        {
            return Err(error(
                StatusCode::CONFLICT,
                "desktop_observe_replay_conflict",
                "idempotency key is bound to a different desktop target",
            ));
        }
        let frame_id = payload.0.get("frame_id").cloned().unwrap_or(Value::Null);
        let snapshot_id = payload.0.get("snapshot_id").cloned().unwrap_or(Value::Null);
        let display = frame_id
            .as_str()
            .and_then(|value| value.parse::<Uuid>().ok())
            .and_then(|id| adapter.bound_observation(run_id, id));
        tx.commit()
            .await
            .map_err(|error_value| super::db_err("desktop observe replay commit", error_value))?;
        return Ok(Json(json!({
            "idempotent":true,
            "frame_id":frame_id,
            "snapshot_id":snapshot_id,
            "observation":payload.0,
            "display":display,
        })));
    }
    let observation = adapter
        .observe_target(run_id, body.target_bundle_id.as_deref())
        .await
        .map_err(|message| error(StatusCode::BAD_GATEWAY, "desktop_observe_failed", message))?;
    let (frame_id, snapshot_id) =
        persist_observation_tx(&mut tx, company_id, run_id, &health, &observation).await?;
    adapter
        .bind_observation(run_id, frame_id, snapshot_id, &observation)
        .map_err(|message| {
            error(
                StatusCode::BAD_GATEWAY,
                "desktop_observation_binding_failed",
                message,
            )
        })?;
    let receipt_payload = json!({
        "schema":"hsm.company_os.desktop_observation_receipt.v1",
        "idempotency_key":idempotency_key,
        "target_bundle_id":body.target_bundle_id,
        "run_id":run_id,
        "adapter_id":health.adapter_id,
        "adapter_generation":health.generation,
        "frame_id":frame_id,
        "snapshot_id":snapshot_id,
        "screenshot_digest":observation.frame.screenshot_digest,
        "tree_digest":observation.snapshot.as_ref().map(|value| value.tree_digest.clone()),
        "captured_at":observation.captured_at,
        "expires_at":observation.captured_at + Duration::seconds(FRAME_TTL_SECONDS),
    });
    let receipt_id = super::tool_catalog::record_governed_receipt_returning_id_tx(
        &mut tx,
        company_id,
        &actor,
        "desktop_observation_recorded",
        "desktop_frame",
        &frame_id.to_string(),
        receipt_payload.clone(),
        &governance,
    )
    .await?;
    tx.commit()
        .await
        .map_err(|error_value| super::db_err("desktop observe commit", error_value))?;
    Ok(Json(json!({
        "idempotent":false,
        "receipt_id":receipt_id,
        "frame_id":frame_id,
        "snapshot_id":snapshot_id,
        "observation":receipt_payload,
        "display":observation,
    })))
}

fn validate_computer_request(request: &DesktopComputerRequest) -> Result<Value, ApiError> {
    if request.schema != "hsm.company_os.desktop_computer.v1" {
        return Err(error(
            StatusCode::BAD_REQUEST,
            "desktop_control_invalid_schema",
            "unsupported computer schema",
        ));
    }
    bounded(&request.idempotency_key, 256, "idempotency_key")?;
    if let Some(value) = request.node_ref.as_deref() {
        bounded(value, 256, "node_ref")?;
    }
    if let Some(value) = request.text.as_deref() {
        if value.chars().count() > 16000 {
            return Err(error(
                StatusCode::BAD_REQUEST,
                "desktop_control_invalid_request",
                "text exceeds 16000 characters",
            ));
        }
    }
    if let Some(value) = request.key.as_deref() {
        bounded(value, 100, "key")?;
    }
    if request
        .postcondition
        .as_ref()
        .is_some_and(|value| value.to_string().len() > 8192)
    {
        return Err(error(
            StatusCode::BAD_REQUEST,
            "desktop_control_invalid_request",
            "postcondition exceeds 8192 bytes",
        ));
    }
    let coordinate = matches!(
        request.operation.as_str(),
        "click" | "double_click" | "move" | "scroll"
    );
    let semantic = matches!(request.operation.as_str(), "focus_node" | "set_value");
    let text_or_key = matches!(request.operation.as_str(), "type_text" | "key");
    if !coordinate && !semantic && !text_or_key {
        return Err(error(
            StatusCode::BAD_REQUEST,
            "desktop_control_invalid_operation",
            "unsupported desktop operation",
        ));
    }
    if coordinate && (request.frame_id.is_none() || request.x.is_none() || request.y.is_none()) {
        return Err(error(
            StatusCode::BAD_REQUEST,
            "desktop_control_frame_required",
            "coordinate actions require frame_id, x, and y",
        ));
    }
    if semantic && (request.snapshot_id.is_none() || request.node_ref.is_none()) {
        return Err(error(
            StatusCode::BAD_REQUEST,
            "desktop_control_snapshot_required",
            "semantic actions require snapshot_id and node_ref",
        ));
    }
    if text_or_key && request.frame_id.is_none() && request.snapshot_id.is_none() {
        return Err(error(
            StatusCode::BAD_REQUEST,
            "desktop_control_observation_required",
            "input actions require frame_id or snapshot_id",
        ));
    }
    if request.operation == "type_text" && request.text.is_none() {
        return Err(error(
            StatusCode::BAD_REQUEST,
            "desktop_control_text_required",
            "type_text requires text",
        ));
    }
    if request.operation == "key" && request.key.is_none() {
        return Err(error(
            StatusCode::BAD_REQUEST,
            "desktop_control_key_required",
            "key requires key",
        ));
    }
    serde_json::to_value(request).map_err(|error_value| {
        error(
            StatusCode::BAD_REQUEST,
            "desktop_control_invalid_request",
            error_value.to_string(),
        )
    })
}

async fn computer(
    State(state): State<ConsoleState>,
    Path((company_id, run_id)): Path<(Uuid, Uuid)>,
    headers: HeaderMap,
    Extension(admission): Extension<super::http_api::VerifiedMutationAdmission>,
    Json(request): Json<DesktopComputerRequest>,
) -> Result<Json<Value>, ApiError> {
    let request_value = validate_computer_request(&request)?;
    if request
        .postcondition
        .as_ref()
        .is_some_and(|value| !value.is_null())
    {
        return Err(error(
            StatusCode::BAD_REQUEST,
            "desktop_postcondition_unsupported",
            "desktop postconditions are not supported; inspect the returned observation",
        ));
    }
    let request_digest = json_digest(&request_value);
    let postcondition_digest = request.postcondition.as_ref().map(json_digest);
    let (adapter, health) = healthy_adapter(company_id).await?;
    require_adapter_binding(&health, adapter_binding_headers(&headers)?)?;
    if !health.capabilities.iter().any(|value| value == "computer") {
        return Err(error(
            StatusCode::SERVICE_UNAVAILABLE,
            "desktop_adapter_unhealthy",
            "desktop adapter does not expose computer capability",
        ));
    }
    let pool = state.company_db.as_ref().ok_or_else(super::no_db)?;
    let (grant_payload, grant_signature) = grant_headers(&headers)?;

    // Prepare and durably claim before crossing the external desktop boundary.
    let mut tx = company_os_core::database::begin_tenant_transaction(pool, company_id)
        .await
        .map_err(|error_value| super::db_err("desktop action prepare", error_value))?;
    super::http_api::lock_mutation_authority_tx(
        &mut tx,
        company_id,
        super::work_package_governance::SCOPE_TASKS,
    )
    .await?;
    let (actor, governance) = super::http_api::revalidate_mutation_admission_tx(
        &mut tx,
        &headers,
        &admission,
        super::work_package_governance::SCOPE_TASKS,
    )
    .await?;
    let claims = super::run_capability_actions::validate_live_grant_tx(
        &mut tx,
        company_id,
        run_id,
        grant_payload,
        grant_signature,
        true,
    )
    .await?;
    require_tool_ceiling(&claims, COMPUTER_TOOL)?;
    if !principal_authorized(adapter.as_ref(), &actor, &claims.principal) {
        let _ = tx.rollback().await;
        return Err(principal_refusal(&state, company_id, run_id, claims.task_id, &actor).await);
    }
    let safe_mode_generation: i64 = sqlx::query_scalar(
        "SELECT COALESCE((SELECT safe_mode_generation FROM company_runtime_controls WHERE company_id=$1),0)",
    )
    .bind(company_id)
    .fetch_one(&mut *tx)
    .await
    .map_err(|error_value| super::db_err("desktop safe mode generation", error_value))?;
    // Replays return the original receipt before freshness checks: the original
    // input may itself have superseded its frame. Authority and exact binding
    // are still revalidated, and an omitted action_id reuses the stored identity.
    let existing_action = sqlx::query(
        "SELECT action_id,binding_digest,state,outcome,result_digest,latest_receipt_id FROM company_desktop_actions WHERE company_id=$1 AND idempotency_key=$2 FOR UPDATE",
    )
    .bind(company_id)
    .bind(request.idempotency_key.trim())
    .fetch_optional(&mut *tx)
    .await
    .map_err(|error_value| super::db_err("desktop action replay", error_value))?;
    let action_id = request
        .action_id
        .or_else(|| {
            existing_action
                .as_ref()
                .map(|row| row.get::<Uuid, _>("action_id"))
        })
        .unwrap_or_else(Uuid::new_v4);
    let binding = json!({
        "schema":"hsm.company_os.desktop_action_binding.v1",
        "company_id":company_id,
        "run_id":run_id,
        "grant_id":claims.grant_id,
        "action_id":action_id,
        "adapter_id":health.adapter_id,
        "adapter_generation":health.generation,
        "frame_id":request.frame_id,
        "snapshot_id":request.snapshot_id,
        "request_digest":request_digest,
        "postcondition_digest":postcondition_digest,
        "safe_mode_generation":safe_mode_generation,
    });
    let binding_digest = json_digest(&binding);
    if let Some(row) = existing_action {
        let existing_digest: String = row.get("binding_digest");
        if existing_digest != binding_digest {
            return Err(error(
                StatusCode::CONFLICT,
                "desktop_action_replay_conflict",
                "idempotency key is bound to a different desktop action",
            ));
        }
        let state: String = row.get("state");
        if state == "settled" {
            tx.commit().await.map_err(|error_value| {
                super::db_err("desktop action replay commit", error_value)
            })?;
            return Ok(Json(json!({
                "idempotent":true,
                "action_id":row.get::<Uuid,_>("action_id"),
                "binding_digest":binding_digest,
                "state":state,
                "outcome":row.get::<Option<String>,_>("outcome"),
                "result_digest":row.get::<Option<String>,_>("result_digest"),
                "receipt_id":row.get::<Option<Uuid>,_>("latest_receipt_id"),
            })));
        }
        return Err(error(
            StatusCode::CONFLICT,
            "desktop_action_incomplete",
            "matching desktop action requires reconciliation before replay",
        ));
    }
    let frame = if let Some(frame_id) = request.frame_id {
        let row = sqlx::query(
            r#"SELECT adapter_id,adapter_generation,width,height,expires_at
               FROM company_desktop_frames
               WHERE company_id=$1 AND frame_id=$2 AND run_id=$3 AND is_current=true
               FOR UPDATE"#,
        )
        .bind(company_id)
        .bind(frame_id)
        .bind(run_id)
        .fetch_optional(&mut *tx)
        .await
        .map_err(|error_value| super::db_err("desktop frame fence", error_value))?
        .ok_or_else(|| {
            error(
                StatusCode::CONFLICT,
                "desktop_frame_stale",
                "frame is absent, foreign, or no longer current",
            )
        })?;
        let adapter_id: Uuid = row.get("adapter_id");
        let adapter_generation: i64 = row.get("adapter_generation");
        let width: i32 = row.get("width");
        let height: i32 = row.get("height");
        let expires_at: DateTime<Utc> = row.get("expires_at");
        if adapter_id != health.adapter_id
            || adapter_generation != health.generation
            || expires_at <= Utc::now()
        {
            return Err(error(
                StatusCode::CONFLICT,
                "desktop_frame_stale",
                "frame adapter generation or expiry is stale",
            ));
        }
        if let (Some(x), Some(y)) = (request.x, request.y) {
            if x < 0 || y < 0 || x >= width || y >= height {
                return Err(error(
                    StatusCode::BAD_REQUEST,
                    "desktop_coordinates_out_of_bounds",
                    "coordinates are outside the immutable frame bounds",
                ));
            }
        }
        Some(frame_id)
    } else {
        None
    };
    let snapshot = if let Some(snapshot_id) = request.snapshot_id {
        let row = sqlx::query(
            r#"SELECT frame_id,adapter_id,adapter_generation,expires_at
               FROM company_desktop_ui_snapshots
               WHERE company_id=$1 AND snapshot_id=$2 AND run_id=$3 AND is_current=true
               FOR UPDATE"#,
        )
        .bind(company_id)
        .bind(snapshot_id)
        .bind(run_id)
        .fetch_optional(&mut *tx)
        .await
        .map_err(|error_value| super::db_err("desktop snapshot fence", error_value))?
        .ok_or_else(|| {
            error(
                StatusCode::CONFLICT,
                "desktop_snapshot_stale",
                "snapshot is absent, foreign, or no longer current",
            )
        })?;
        let snapshot_frame: Uuid = row.get("frame_id");
        let adapter_id: Uuid = row.get("adapter_id");
        let adapter_generation: i64 = row.get("adapter_generation");
        let expires_at: DateTime<Utc> = row.get("expires_at");
        if adapter_id != health.adapter_id
            || adapter_generation != health.generation
            || expires_at <= Utc::now()
        {
            return Err(error(
                StatusCode::CONFLICT,
                "desktop_snapshot_stale",
                "snapshot adapter generation or expiry is stale",
            ));
        }
        if frame.is_some_and(|frame_id| frame_id != snapshot_frame) {
            return Err(error(
                StatusCode::CONFLICT,
                "desktop_observation_mismatch",
                "snapshot does not belong to the named frame",
            ));
        }
        Some(snapshot_id)
    } else {
        None
    };
    let claim_token = Uuid::new_v4().to_string();
    let claim_token_digest = format!("sha256:{:x}", Sha256::digest(claim_token.as_bytes()));
    let prepared_receipt = super::tool_catalog::record_governed_receipt_returning_id_tx(
        &mut tx,
        company_id,
        &actor,
        "desktop_action_prepared",
        "desktop_action",
        &action_id.to_string(),
        json!({"binding":binding,"binding_digest":binding_digest,"state":"prepared"}),
        &governance,
    )
    .await?;
    sqlx::query(
        r#"INSERT INTO company_desktop_actions(
             company_id,action_id,run_id,adapter_id,adapter_generation,frame_id,snapshot_id,
             operation,binding_digest,request_digest,postcondition_digest,safe_mode_generation,
             state,state_version,claim_generation,claim_token_digest,claimed_at,latest_receipt_id,
             idempotency_key
           ) VALUES($1,$2,$3,$4,$5,$6,$7,$8,$9,$10,$11,$12,'claimed',2,1,$13,transaction_timestamp(),$14,$15)"#,
    )
    .bind(company_id)
    .bind(action_id)
    .bind(run_id)
    .bind(health.adapter_id)
    .bind(health.generation)
    .bind(frame)
    .bind(snapshot)
    .bind(&request.operation)
    .bind(&binding_digest)
    .bind(&request_digest)
    .bind(&postcondition_digest)
    .bind(safe_mode_generation)
    .bind(&claim_token_digest)
    .bind(prepared_receipt)
    .bind(request.idempotency_key.trim())
    .execute(&mut *tx)
    .await
    .map_err(|error_value| super::db_err("desktop action claim", error_value))?;
    let claim_receipt = super::tool_catalog::record_governed_receipt_returning_id_tx(
        &mut tx,
        company_id,
        &actor,
        "desktop_action_claimed",
        "desktop_action",
        &action_id.to_string(),
        json!({"binding_digest":binding_digest,"claim_generation":1,"claim_token_digest":claim_token_digest}),
        &governance,
    )
    .await?;
    sqlx::query("UPDATE company_desktop_actions SET latest_receipt_id=$3 WHERE company_id=$1 AND action_id=$2")
        .bind(company_id)
        .bind(action_id)
        .bind(claim_receipt)
        .execute(&mut *tx)
        .await
        .map_err(|error_value| super::db_err("desktop action claim receipt", error_value))?;
    tx.commit()
        .await
        .map_err(|error_value| super::db_err("desktop action prepare commit", error_value))?;

    // Re-take the authority lock immediately before input and hold it across
    // the external effect. Safe-mode activation waits for this transaction;
    // if the process dies after input, the durable claim remains unsettled.
    let mut effect_tx = company_os_core::database::begin_tenant_transaction(pool, company_id)
        .await
        .map_err(|error_value| super::db_err("desktop action effect", error_value))?;
    super::http_api::lock_mutation_authority_tx(
        &mut effect_tx,
        company_id,
        super::work_package_governance::SCOPE_TASKS,
    )
    .await?;
    let live_generation: i64 = sqlx::query_scalar(
        "SELECT COALESCE((SELECT safe_mode_generation FROM company_runtime_controls WHERE company_id=$1),0)",
    )
    .bind(company_id)
    .fetch_one(&mut *effect_tx)
    .await
    .map_err(|error_value| super::db_err("desktop action generation recheck", error_value))?;
    if live_generation != safe_mode_generation {
        return Err(error(
            StatusCode::CONFLICT,
            "desktop_safe_mode_generation_changed",
            "safe-mode generation changed after desktop action claim",
        ));
    }
    let (effect_actor, _) = super::http_api::revalidate_mutation_admission_tx(
        &mut effect_tx,
        &headers,
        &admission,
        super::work_package_governance::SCOPE_TASKS,
    )
    .await?;
    let effect_claims = super::run_capability_actions::validate_live_grant_tx(
        &mut effect_tx,
        company_id,
        run_id,
        grant_payload,
        grant_signature,
        true,
    )
    .await?;
    if !principal_authorized(adapter.as_ref(), &effect_actor, &effect_claims.principal) {
        let _ = effect_tx.rollback().await;
        return Err(principal_refusal(
            &state,
            company_id,
            run_id,
            effect_claims.task_id,
            &effect_actor,
        )
        .await);
    }
    let claimed: Option<String> = sqlx::query_scalar(
        "SELECT claim_token_digest FROM company_desktop_actions WHERE company_id=$1 AND action_id=$2 AND state='claimed' AND binding_digest=$3 FOR UPDATE",
    )
    .bind(company_id)
    .bind(action_id)
    .bind(&binding_digest)
    .fetch_optional(&mut *effect_tx)
    .await
    .map_err(|error_value| super::db_err("desktop action claim recheck", error_value))?;
    if claimed.as_deref() != Some(claim_token_digest.as_str()) {
        return Err(error(
            StatusCode::CONFLICT,
            "desktop_action_claim_lost",
            "desktop action claim is no longer current",
        ));
    }
    let result = adapter.execute(run_id, &request).await;
    match result {
        Ok(result) => {
            if !matches!(result.outcome.as_str(), "success" | "error" | "cancelled")
                || !valid_digest(&result.result_digest)
            {
                return Err(error(
                    StatusCode::BAD_GATEWAY,
                    "desktop_adapter_invalid_result",
                    "adapter returned an invalid result receipt",
                ));
            }
            let (post_frame_id, post_snapshot_id) =
                if let Some(observation) = result.post_observation.as_ref() {
                    let (frame_id, snapshot_id) = persist_observation_tx(
                        &mut effect_tx,
                        company_id,
                        run_id,
                        &health,
                        observation,
                    )
                    .await?;
                    adapter
                        .bind_observation(run_id, frame_id, snapshot_id, observation)
                        .map_err(|message| {
                            error(
                                StatusCode::BAD_GATEWAY,
                                "desktop_observation_binding_failed",
                                message,
                            )
                        })?;
                    (Some(frame_id), snapshot_id)
                } else {
                    (None, None)
                };
            let settlement = json!({
                "schema":"hsm.company_os.desktop_action_settlement.v1",
                "action_id":action_id,
                "binding_digest":binding_digest,
                "claim_generation":1,
                "outcome":result.outcome,
                "result_digest":result.result_digest,
                "post_frame_id":post_frame_id,
                "post_snapshot_id":post_snapshot_id,
            });
            let receipt_id = super::tool_catalog::record_governed_receipt_returning_id_tx(
                &mut effect_tx,
                company_id,
                &actor,
                "desktop_action_settled",
                "desktop_action",
                &action_id.to_string(),
                settlement.clone(),
                &governance,
            )
            .await?;
            sqlx::query(
                r#"UPDATE company_desktop_actions SET state='settled',state_version=state_version+1,
                   outcome=$3,result_digest=$4,post_frame_id=$5,post_snapshot_id=$6,
                   latest_receipt_id=$7,settled_at=transaction_timestamp(),updated_at=transaction_timestamp()
                   WHERE company_id=$1 AND action_id=$2 AND state='claimed' AND claim_token_digest=$8"#,
            )
            .bind(company_id)
            .bind(action_id)
            .bind(&result.outcome)
            .bind(&result.result_digest)
            .bind(post_frame_id)
            .bind(post_snapshot_id)
            .bind(receipt_id)
            .bind(&claim_token_digest)
            .execute(&mut *effect_tx)
            .await
            .map_err(|error_value| super::db_err("desktop action settlement", error_value))?;
            effect_tx.commit().await.map_err(|error_value| {
                super::db_err("desktop action settlement commit", error_value)
            })?;
            Ok(Json(json!({
                "idempotent":false,
                "action_id":action_id,
                "binding_digest":binding_digest,
                "state":"settled",
                "receipt_id":receipt_id,
                "settlement":settlement,
                "display":result.post_observation,
            })))
        }
        Err(message) => {
            let result_digest = format!("sha256:{:x}", Sha256::digest(message.as_bytes()));
            let receipt_id = super::tool_catalog::record_governed_receipt_returning_id_tx(
                &mut effect_tx,
                company_id,
                &actor,
                "desktop_action_reconciliation_required",
                "desktop_action",
                &action_id.to_string(),
                json!({
                    "binding_digest":binding_digest,
                    "claim_generation":1,
                    "outcome":"unknown",
                    "result_digest":result_digest,
                    "reason":"adapter outcome was not safely classifiable",
                }),
                &governance,
            )
            .await?;
            sqlx::query(
                r#"UPDATE company_desktop_actions SET state='reconcile_required',state_version=state_version+1,
                   outcome='unknown',result_digest=$3,latest_receipt_id=$4,settled_at=transaction_timestamp(),
                   updated_at=transaction_timestamp()
                   WHERE company_id=$1 AND action_id=$2 AND state='claimed' AND claim_token_digest=$5"#,
            )
            .bind(company_id)
            .bind(action_id)
            .bind(&result_digest)
            .bind(receipt_id)
            .bind(&claim_token_digest)
            .execute(&mut *effect_tx)
            .await
            .map_err(|error_value| super::db_err("desktop action reconciliation", error_value))?;
            effect_tx.commit().await.map_err(|error_value| {
                super::db_err("desktop action reconciliation commit", error_value)
            })?;
            Err(error(
                StatusCode::BAD_GATEWAY,
                "desktop_action_reconciliation_required",
                format!("adapter outcome is unknown; receipt {receipt_id}"),
            ))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use sqlx::PgPool;

    fn coordinate_request() -> DesktopComputerRequest {
        DesktopComputerRequest {
            schema: "hsm.company_os.desktop_computer.v1".into(),
            idempotency_key: "desktop-click-1".into(),
            action_id: Some(Uuid::nil()),
            operation: "click".into(),
            frame_id: Some(Uuid::from_u128(1)),
            snapshot_id: None,
            node_ref: None,
            x: Some(40),
            y: Some(20),
            delta_x: None,
            delta_y: None,
            text: None,
            key: None,
            postcondition: Some(json!({"kind":"window_title_contains","value":"Company OS"})),
        }
    }

    #[test]
    fn coordinate_and_semantic_actions_require_immutable_observation_identity() {
        let request = coordinate_request();
        assert!(validate_computer_request(&request).is_ok());

        let mut missing_frame = request.clone();
        missing_frame.frame_id = None;
        assert_eq!(
            validate_computer_request(&missing_frame)
                .expect_err("coordinate action without a frame must fail")
                .1
                 .0["error"],
            "desktop_control_frame_required"
        );

        let mut semantic = request;
        semantic.operation = "focus_node".into();
        semantic.frame_id = None;
        semantic.x = None;
        semantic.y = None;
        semantic.snapshot_id = Some(Uuid::from_u128(2));
        semantic.node_ref = Some("window/save-button".into());
        assert!(validate_computer_request(&semantic).is_ok());
        semantic.snapshot_id = None;
        assert_eq!(
            validate_computer_request(&semantic)
                .expect_err("semantic action without a snapshot must fail")
                .1
                 .0["error"],
            "desktop_control_snapshot_required"
        );
    }

    #[test]
    fn request_digest_changes_with_every_observation_binding() {
        let original = serde_json::to_value(coordinate_request()).unwrap();
        let mut changed = coordinate_request();
        changed.frame_id = Some(Uuid::from_u128(3));
        let changed = serde_json::to_value(changed).unwrap();
        assert_ne!(json_digest(&original), json_digest(&changed));
    }

    #[test]
    fn adapter_health_is_fresh_and_capability_bound() {
        let now = Utc::now();
        let mut health = DesktopAdapterHealth {
            adapter_id: Uuid::new_v4(),
            generation: 1,
            platform: "windows".into(),
            protocol_version: "1".into(),
            capabilities: vec!["observe".into(), "computer".into()],
            status: "healthy".into(),
            observed_at: now,
        };
        assert!(health.is_healthy(now));
        health.observed_at = now - Duration::seconds(31);
        assert!(!health.is_healthy(now));
        health.observed_at = now;
        health.capabilities.clear();
        assert!(!health.is_healthy(now));
    }

    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn frame_and_snapshot_evidence_is_immutable_except_for_supersession(pool: PgPool) {
        let company_id: Uuid = sqlx::query_scalar(
            "INSERT INTO companies(slug,display_name) VALUES('desktop-immutable','Desktop immutable') RETURNING id",
        )
        .fetch_one(&pool)
        .await
        .unwrap();
        let run_id: Uuid = sqlx::query_scalar(
            "INSERT INTO agent_runs(company_id,status,external_system) VALUES($1,'running','desktop-test') RETURNING id",
        )
        .bind(company_id)
        .fetch_one(&pool)
        .await
        .unwrap();
        let adapter_id = Uuid::new_v4();
        sqlx::query(
            r#"INSERT INTO company_desktop_adapters(
                   company_id,adapter_id,generation,platform,status,capabilities,
                   protocol_version,last_heartbeat_at)
               VALUES($1,$2,1,'windows','healthy','["observe","computer"]','desktop_mcp_v1',clock_timestamp())"#,
        )
        .bind(company_id)
        .bind(adapter_id)
        .execute(&pool)
        .await
        .unwrap();
        let frame_id = Uuid::new_v4();
        sqlx::query(
            r#"INSERT INTO company_desktop_frames(
                   company_id,frame_id,run_id,adapter_id,adapter_generation,sequence,
                   width,height,scale_factor,screenshot_digest,captured_at,expires_at)
               VALUES($1,$2,$3,$4,1,1,1920,1080,1.0,$5,clock_timestamp(),clock_timestamp()+interval '30 seconds')"#,
        )
        .bind(company_id)
        .bind(frame_id)
        .bind(run_id)
        .bind(adapter_id)
        .bind(format!("sha256:{}", "a".repeat(64)))
        .execute(&pool)
        .await
        .unwrap();
        let snapshot_id = Uuid::new_v4();
        sqlx::query(
            r#"INSERT INTO company_desktop_ui_snapshots(
                   company_id,snapshot_id,frame_id,run_id,adapter_id,adapter_generation,
                   tree_digest,node_count,captured_at,expires_at)
               VALUES($1,$2,$3,$4,$5,1,$6,12,clock_timestamp(),clock_timestamp()+interval '30 seconds')"#,
        )
        .bind(company_id)
        .bind(snapshot_id)
        .bind(frame_id)
        .bind(run_id)
        .bind(adapter_id)
        .bind(format!("sha256:{}", "b".repeat(64)))
        .execute(&pool)
        .await
        .unwrap();

        let frame_mutation = sqlx::query(
            "UPDATE company_desktop_frames SET width=1280 WHERE company_id=$1 AND frame_id=$2",
        )
        .bind(company_id)
        .bind(frame_id)
        .execute(&pool)
        .await
        .expect_err("frame geometry must be immutable");
        assert_eq!(
            frame_mutation
                .as_database_error()
                .and_then(|error| error.code()),
            Some(std::borrow::Cow::Borrowed("55000"))
        );
        let snapshot_mutation = sqlx::query(
            "UPDATE company_desktop_ui_snapshots SET node_count=13 WHERE company_id=$1 AND snapshot_id=$2",
        )
        .bind(company_id)
        .bind(snapshot_id)
        .execute(&pool)
        .await
        .expect_err("snapshot evidence must be immutable");
        assert_eq!(
            snapshot_mutation
                .as_database_error()
                .and_then(|error| error.code()),
            Some(std::borrow::Cow::Borrowed("55000"))
        );

        sqlx::query(
            "UPDATE company_desktop_frames SET is_current=false WHERE company_id=$1 AND frame_id=$2",
        )
        .bind(company_id)
        .bind(frame_id)
        .execute(&pool)
        .await
        .expect("a current frame may be superseded exactly once");
        let replay = sqlx::query(
            "UPDATE company_desktop_frames SET is_current=true WHERE company_id=$1 AND frame_id=$2",
        )
        .bind(company_id)
        .bind(frame_id)
        .execute(&pool)
        .await
        .expect_err("superseded frame identity must never be revived");
        assert_eq!(
            replay.as_database_error().and_then(|error| error.code()),
            Some(std::borrow::Cow::Borrowed("55000"))
        );
    }
}
