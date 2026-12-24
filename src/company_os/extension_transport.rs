//! Shared lifecycle state machine and transport codecs for universal extensions.
//!
//! HTTP, WebSocket, and stdio are codecs only. They must feed the same
//! [`ExtensionLifecycleDispatcher`], which owns negotiation and lifecycle
//! transition semantics. Production invocation authority remains in the
//! token-aware host wrappers in [`super::extension_host_dispatch`].

use async_trait::async_trait;
use axum::{
    extract::{
        ws::{Message, WebSocket},
        DefaultBodyLimit, Extension, Path, Query, State, WebSocketUpgrade,
    },
    http::HeaderMap,
    response::IntoResponse,
    routing::{get, post},
    Json, Router,
};
use futures_util::StreamExt;
use hsm_api_contract::extension::{
    CapabilityToken, ExtensionEffect, ExtensionFeatureSet, ExtensionInvocation,
    ExtensionLifecycleMethod, ExtensionLifecycleRequest, ExtensionLifecycleResponse,
    ExtensionNegotiationRequest, ExtensionNegotiationResponse, EXTENSION_LIFECYCLE_SCHEMA,
};
use hsm_api_contract::extension_policy::ExtensionPolicyAdvice;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use uuid::Uuid;

use super::extension_host::CapabilityRequest;
use super::extension_trust::CapabilityTokenContext;
use crate::console::ConsoleState;
use crate::tools::ToolRegistry;

pub const MAX_LIFECYCLE_FRAME_BYTES: usize = 256 * 1024;
pub const LIFECYCLE_SESSION_TTL: Duration = Duration::from_secs(15 * 60);
const MAX_LIFECYCLE_SESSIONS: usize = 1024;
const MAX_SESSION_INVOCATIONS: usize = 1024;

#[derive(Clone)]
struct CompanyOsLifecycleRuntime {
    sessions: ExtensionLifecycleSessions,
    registry: Arc<tokio::sync::Mutex<ToolRegistry>>,
    cancellations: Arc<Mutex<HashMap<CancellationKey, tokio::sync::watch::Sender<bool>>>>,
}

impl Default for CompanyOsLifecycleRuntime {
    fn default() -> Self {
        let mut registry = ToolRegistry::new();
        crate::tools::register_all_tools(&mut registry);
        Self {
            sessions: ExtensionLifecycleSessions::default(),
            registry: Arc::new(tokio::sync::Mutex::new(registry)),
            cancellations: Arc::new(Mutex::new(HashMap::new())),
        }
    }
}

/// Production Company OS lifecycle routes. The company path selects the tenant,
/// while all invocation authority still comes from a server-minted capability
/// token validated by [`CompanyOsLifecycleHost`].
pub fn company_os_lifecycle_router() -> Router<ConsoleState> {
    Router::new()
        .route(
            "/api/company/companies/:company_id/extensions/lifecycle",
            post(company_os_http_lifecycle),
        )
        .route(
            "/api/company/companies/:company_id/extensions/applications",
            get(company_os_application_inspect).post(company_os_application),
        )
        .route(
            "/api/company/companies/:company_id/extensions/lifecycle/ws",
            get(company_os_websocket_upgrade),
        )
        .layer(DefaultBodyLimit::max(MAX_LIFECYCLE_FRAME_BYTES))
        .layer(Extension(CompanyOsLifecycleRuntime::default()))
}

/// A single request for embedded application tools. Uses the same token-aware
/// host as lifecycle transports, without a disposable negotiation session.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct ApplicationRequest {
    invocation_id: Uuid,
    token: CapabilityToken,
    input: Value,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct ApplicationInspection {
    namespace: String,
    application_id: String,
}

async fn company_os_application_inspect(
    State(state): State<ConsoleState>,
    Extension(runtime): Extension<CompanyOsLifecycleRuntime>,
    Path(company_id): Path<Uuid>,
    headers: HeaderMap,
    Query(query): Query<ApplicationInspection>,
) -> Result<Json<Value>, (axum::http::StatusCode, Json<Value>)> {
    use base64::Engine;
    let encoded = headers
        .get("x-hsm-extension-capability-token")
        .and_then(|value| value.to_str().ok())
        .filter(|value| value.len() <= 48 * 1024)
        .ok_or_else(|| {
            (
                axum::http::StatusCode::UNAUTHORIZED,
                Json(json!({"error":"application read authority required"})),
            )
        })?;
    let token = base64::engine::general_purpose::STANDARD
        .decode(encoded)
        .ok()
        .and_then(|bytes| serde_json::from_slice::<CapabilityToken>(&bytes).ok())
        .ok_or_else(|| {
            (
                axum::http::StatusCode::UNAUTHORIZED,
                Json(json!({"error":"invalid application read authority"})),
            )
        })?;
    company_os_application(
        State(state),
        Extension(runtime),
        Path(company_id),
        Json(ApplicationRequest {
            invocation_id: Uuid::new_v4(),
            token,
            input: json!({"operation":"application","namespace":query.namespace,
            "applicationId":query.application_id,"action":{"action":"inspect"}}),
        }),
    )
    .await
}

async fn company_os_application(
    State(state): State<ConsoleState>,
    Extension(runtime): Extension<CompanyOsLifecycleRuntime>,
    Path(company_id): Path<Uuid>,
    Json(request): Json<ApplicationRequest>,
) -> Result<Json<Value>, (axum::http::StatusCode, Json<Value>)> {
    if request.input.get("operation").and_then(Value::as_str) != Some("application") {
        return Err((
            axum::http::StatusCode::BAD_REQUEST,
            Json(json!({"error":"application operation required"})),
        ));
    }
    let namespace = request
        .input
        .get("namespace")
        .and_then(Value::as_str)
        .unwrap_or("");
    let application_id = request
        .input
        .get("applicationId")
        .and_then(Value::as_str)
        .unwrap_or("");
    let read = matches!(
        request
            .input
            .pointer("/action/action")
            .and_then(Value::as_str),
        Some("inspect" | "preview" | "call")
    );
    // Native canonicalization avoids cross-language number/hash discrepancies.
    let invocation = ExtensionInvocation {
        schema: hsm_api_contract::extension::EXTENSION_INVOCATION_SCHEMA.into(),
        invocation_id: request.invocation_id,
        capability: if read { "state:read" } else { "state:write" }.into(),
        resource: hsm_api_contract::extension::ExtensionResourceScope::Exact {
            resource_type: "extension_state".into(),
            resource_id: format!("{namespace}/{application_id}"),
        },
        token: request.token,
        idempotency_key: request.invocation_id.to_string(),
        input_digest: hsm_api_contract::extension::canonical_input_digest(&request.input),
        input: request.input,
    };
    let pool = state.company_db.ok_or_else(super::no_db)?;
    super::verify_company(&pool, company_id).await?;
    let host = CompanyOsLifecycleHost::new(pool.clone(), company_id, runtime.registry);
    let extension_id = invocation.token.extension_id.clone();
    let extension_version = invocation.token.extension_version.clone();
    let payload = serde_json::to_value(invocation).map_err(|error| {
        (
            axum::http::StatusCode::BAD_REQUEST,
            Json(json!({"error":error.to_string()})),
        )
    })?;
    match host
        .invoke(payload, &extension_id, &extension_version)
        .await
    {
        Ok(result) => Ok(Json(result)),
        Err(error) => {
            // This also covers invalid outer envelopes which never reach the
            // application dispatcher. Receipt failure does not mask refusal.
            let _ = sqlx::query("INSERT INTO governance_events(company_id,actor,action,subject_type,subject_id,payload) VALUES($1,'application_host','extension_application_refused','company_extension',$2,$3)")
                .bind(company_id).bind(&extension_id)
                .bind(sqlx::types::Json(json!({"reason_code":"extension_application_refused"})))
                .execute(&pool).await;
            Err((
                axum::http::StatusCode::UNPROCESSABLE_ENTITY,
                Json(json!({"code":error.code,"error":error.message})),
            ))
        }
    }
}

async fn company_os_http_lifecycle(
    State(state): State<ConsoleState>,
    Extension(runtime): Extension<CompanyOsLifecycleRuntime>,
    Path(company_id): Path<Uuid>,
    headers: HeaderMap,
    Json(request): Json<ExtensionLifecycleRequest>,
) -> Result<Json<ExtensionLifecycleResponse>, (axum::http::StatusCode, Json<Value>)> {
    let pool = state.company_db.ok_or_else(super::no_db)?;
    let executor_pool = state.company_db_executor.ok_or_else(super::no_db)?;
    super::verify_company(&pool, company_id).await?;
    let session_id = lifecycle_session_id(&headers)?;
    let host = CompanyOsLifecycleHost::with_cancellations(
        pool,
        Some(executor_pool),
        company_id,
        runtime.registry,
        runtime.cancellations,
    );
    let dispatcher = ExtensionLifecycleDispatcher::with_sessions(
        host,
        runtime.sessions,
        tenant_session_namespace(company_id, &session_id),
    );
    Ok(Json(dispatcher.handle(TransportKind::Http, request).await))
}

async fn company_os_websocket_upgrade(
    State(state): State<ConsoleState>,
    Extension(runtime): Extension<CompanyOsLifecycleRuntime>,
    Path(company_id): Path<Uuid>,
    headers: HeaderMap,
    upgrade: Option<WebSocketUpgrade>,
) -> axum::response::Response {
    let Some(pool) = state.company_db else {
        return super::no_db().into_response();
    };
    let Some(executor_pool) = state.company_db_executor else {
        return super::no_db().into_response();
    };
    if let Err(error) = super::verify_company(&pool, company_id).await {
        return error.into_response();
    }
    let session_id = match lifecycle_session_id(&headers) {
        Ok(session_id) => session_id,
        Err(error) => return error.into_response(),
    };
    let Some(upgrade) = upgrade else {
        return (
            axum::http::StatusCode::BAD_REQUEST,
            Json(json!({"error": "websocket upgrade is required"})),
        )
            .into_response();
    };
    let host = CompanyOsLifecycleHost::with_cancellations(
        pool,
        Some(executor_pool),
        company_id,
        runtime.registry,
        runtime.cancellations,
    );
    let dispatcher = ExtensionLifecycleDispatcher::with_sessions(
        host,
        runtime.sessions,
        tenant_session_namespace(company_id, &session_id),
    );
    bounded_websocket_upgrade(upgrade)
        .on_upgrade(move |socket| websocket_connection_with_dispatcher(socket, dispatcher))
        .into_response()
}

fn lifecycle_session_id(
    headers: &HeaderMap,
) -> Result<String, (axum::http::StatusCode, Json<Value>)> {
    headers
        .get("x-hsm-extension-session-id")
        .and_then(|value| value.to_str().ok())
        .filter(|value| Uuid::parse_str(value).is_ok())
        .map(str::to_owned)
        .ok_or_else(|| {
            (
                axum::http::StatusCode::BAD_REQUEST,
                Json(json!({
                    "error": "x-hsm-extension-session-id must contain a UUID"
                })),
            )
        })
}

fn tenant_session_namespace(company_id: Uuid, session_id: &str) -> String {
    format!("{company_id}:{session_id}")
}

pub fn http_lifecycle_router<H>(host: H) -> Router
where
    H: LifecycleHost,
{
    Router::new()
        .route("/lifecycle", post(http_lifecycle))
        .layer(DefaultBodyLimit::max(MAX_LIFECYCLE_FRAME_BYTES))
        .with_state(ExtensionLifecycleDispatcher::new(host))
}

pub fn websocket_lifecycle_router<H>(host: H) -> Router
where
    H: LifecycleHost,
{
    Router::new()
        .route("/lifecycle/ws", get(websocket_upgrade))
        .with_state(ExtensionLifecycleDispatcher::new(host))
}

async fn websocket_upgrade<H>(
    State(dispatcher): State<ExtensionLifecycleDispatcher<H>>,
    headers: HeaderMap,
    upgrade: Option<WebSocketUpgrade>,
) -> axum::response::Response
where
    H: LifecycleHost,
{
    let Some(session_id) = headers
        .get("x-hsm-extension-session-id")
        .and_then(|value| value.to_str().ok())
        .filter(|value| Uuid::parse_str(value).is_ok())
        .map(str::to_owned)
    else {
        return (
            axum::http::StatusCode::BAD_REQUEST,
            Json(json!({"error": "x-hsm-extension-session-id must contain a UUID"})),
        )
            .into_response();
    };
    let Some(upgrade) = upgrade else {
        return (
            axum::http::StatusCode::BAD_REQUEST,
            Json(json!({"error": "websocket upgrade is required"})),
        )
            .into_response();
    };
    bounded_websocket_upgrade(upgrade)
        .on_upgrade(move |socket| websocket_connection(socket, dispatcher, session_id))
        .into_response()
}

fn bounded_websocket_upgrade(upgrade: WebSocketUpgrade) -> WebSocketUpgrade {
    upgrade
        .max_frame_size(MAX_LIFECYCLE_FRAME_BYTES)
        .max_message_size(MAX_LIFECYCLE_FRAME_BYTES)
}

async fn websocket_connection<H>(
    socket: WebSocket,
    dispatcher: ExtensionLifecycleDispatcher<H>,
    session_id: String,
) where
    H: LifecycleHost,
{
    let dispatcher = ExtensionLifecycleDispatcher::with_sessions(
        dispatcher.host.clone(),
        dispatcher.sessions.clone(),
        session_id,
    );
    websocket_connection_with_dispatcher(socket, dispatcher).await;
}

async fn websocket_connection_with_dispatcher<H>(
    mut socket: WebSocket,
    dispatcher: ExtensionLifecycleDispatcher<H>,
) where
    H: LifecycleHost,
{
    while let Some(message) = socket.next().await {
        let response = match message {
            Ok(Message::Text(text)) if text.len() <= MAX_LIFECYCLE_FRAME_BYTES => {
                match serde_json::from_str::<ExtensionLifecycleRequest>(&text) {
                    Ok(request) => dispatcher.handle(TransportKind::WebSocket, request).await,
                    Err(error) => {
                        malformed_transport_response("websocket.invalid_json", error.to_string())
                    }
                }
            }
            Ok(Message::Close(_)) | Err(_) => break,
            Ok(_) => malformed_transport_response(
                "websocket.text_required",
                "websocket lifecycle frames must be bounded UTF-8 JSON text".into(),
            ),
        };
        let Ok(encoded) = serde_json::to_string(&response) else {
            break;
        };
        if socket.send(Message::Text(encoded)).await.is_err() {
            break;
        }
    }
    dispatcher
        .sessions
        .remove_namespace_transport(&dispatcher.namespace, TransportKind::WebSocket);
}

async fn http_lifecycle<H>(
    State(dispatcher): State<ExtensionLifecycleDispatcher<H>>,
    headers: HeaderMap,
    Json(request): Json<ExtensionLifecycleRequest>,
) -> Result<Json<ExtensionLifecycleResponse>, (axum::http::StatusCode, Json<Value>)>
where
    H: LifecycleHost,
{
    let session_id = headers
        .get("x-hsm-extension-session-id")
        .and_then(|value| value.to_str().ok())
        .filter(|value| Uuid::parse_str(value).is_ok())
        .ok_or_else(|| {
            (
                axum::http::StatusCode::BAD_REQUEST,
                Json(json!({
                    "error": "x-hsm-extension-session-id must contain a UUID"
                })),
            )
        })?;
    let dispatcher = ExtensionLifecycleDispatcher::with_sessions(
        dispatcher.host.clone(),
        dispatcher.sessions.clone(),
        session_id,
    );
    Ok(Json(dispatcher.handle(TransportKind::Http, request).await))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TransportKind {
    Http,
    WebSocket,
    Stdio,
}

#[derive(Clone, Debug)]
pub struct LifecycleHostError {
    pub code: &'static str,
    pub message: String,
    pub details: Value,
}

impl LifecycleHostError {
    fn refused(message: impl Into<String>) -> Self {
        Self {
            code: "invocation.refused",
            message: message.into(),
            details: Value::Null,
        }
    }
}

impl From<String> for LifecycleHostError {
    fn from(message: String) -> Self {
        Self::refused(message)
    }
}

impl From<(&'static str, String)> for LifecycleHostError {
    fn from((code, message): (&'static str, String)) -> Self {
        Self {
            code,
            message,
            details: Value::Null,
        }
    }
}

impl From<super::extension_host_dispatch::ExtensionDispatchError> for LifecycleHostError {
    fn from(error: super::extension_host_dispatch::ExtensionDispatchError) -> Self {
        match error {
            super::extension_host_dispatch::ExtensionDispatchError::Policy(
                super::extension_policy::ExtensionPolicyProjectionError::ApprovalRequired(required),
            ) => Self {
                code: "approval_required",
                message: "exact human approval is required before final authorization".into(),
                details: serde_json::to_value(required).unwrap_or(Value::Null),
            },
            other => Self::refused(other.to_string()),
        }
    }
}

impl TransportKind {
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Http => "http",
            Self::WebSocket => "websocket",
            Self::Stdio => "stdio",
        }
    }
}

#[async_trait]
pub trait LifecycleHost: Clone + Send + Sync + 'static {
    async fn negotiate(
        &self,
        request: ExtensionNegotiationRequest,
        extension_id: &str,
        extension_version: &str,
    ) -> Result<ExtensionNegotiationResponse, String>;

    async fn invoke(
        &self,
        payload: Value,
        expected_extension_id: &str,
        expected_extension_version: &str,
    ) -> Result<Value, LifecycleHostError>;

    async fn event(&self, payload: Value) -> Result<Value, String> {
        Ok(payload)
    }

    async fn cancel(
        &self,
        invocation_id: Uuid,
        payload: Value,
        expected_extension_id: &str,
        expected_extension_version: &str,
    ) -> Result<Value, String>;

    async fn finalize(&self, _invocation_id: Uuid, payload: Value) -> Result<Value, String> {
        Ok(payload)
    }

    async fn health(&self) -> Result<Value, String>;
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum InvocationState {
    Active,
    Suspended,
    Uncertain,
}

#[derive(Clone, Debug)]
struct NegotiatedSession {
    features: ExtensionFeatureSet,
    invocations: HashMap<Uuid, InvocationState>,
    last_activity: Instant,
}

impl NegotiatedSession {
    /// Invocations that can still run. An `Uncertain` id has ended; it stays in
    /// the map only so that it cannot be used again in this session.
    fn live_invocations(&self) -> usize {
        self.invocations
            .values()
            .filter(|state| !matches!(state, InvocationState::Uncertain))
            .count()
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
struct SessionKey {
    namespace: String,
    transport: TransportKind,
    extension_id: String,
    extension_version: String,
}

#[derive(Clone, Default)]
pub struct ExtensionLifecycleSessions {
    inner: Arc<Mutex<HashMap<SessionKey, NegotiatedSession>>>,
}

impl ExtensionLifecycleSessions {
    pub fn prune_expired_at(&self, now: Instant) {
        lock_sessions(self).retain(|_, session| {
            session.live_invocations() > 0
                || now.saturating_duration_since(session.last_activity) < LIFECYCLE_SESSION_TTL
        });
    }

    #[must_use]
    pub fn invocation_count(&self) -> usize {
        lock_sessions(self)
            .values()
            .map(NegotiatedSession::live_invocations)
            .sum()
    }

    #[must_use]
    pub fn session_count(&self) -> usize {
        lock_sessions(self).len()
    }

    fn touch(&self, key: &SessionKey, now: Instant) {
        if let Some(session) = lock_sessions(self).get_mut(key) {
            session.last_activity = now;
        }
    }

    fn remove_namespace_transport(&self, namespace: &str, transport: TransportKind) {
        lock_sessions(self)
            .retain(|key, _| key.namespace != namespace || key.transport != transport);
    }
}

#[derive(Clone)]
pub struct ExtensionLifecycleDispatcher<H> {
    host: H,
    sessions: ExtensionLifecycleSessions,
    namespace: String,
}

impl<H> ExtensionLifecycleDispatcher<H>
where
    H: LifecycleHost,
{
    #[must_use]
    pub fn new(host: H) -> Self {
        Self {
            host,
            sessions: ExtensionLifecycleSessions::default(),
            namespace: "default".into(),
        }
    }

    #[must_use]
    pub fn with_sessions(
        host: H,
        sessions: ExtensionLifecycleSessions,
        namespace: impl Into<String>,
    ) -> Self {
        Self {
            host,
            sessions,
            namespace: namespace.into(),
        }
    }

    pub async fn handle(
        &self,
        transport: TransportKind,
        request: ExtensionLifecycleRequest,
    ) -> ExtensionLifecycleResponse {
        if let Err(error) = request.validate() {
            return rejected(&request, "lifecycle.invalid", error.to_string());
        }
        if encoded_len(&request).is_none_or(|size| size > MAX_LIFECYCLE_FRAME_BYTES) {
            return rejected(
                &request,
                "lifecycle.frame_too_large",
                format!("lifecycle frame exceeds {MAX_LIFECYCLE_FRAME_BYTES} bytes"),
            );
        }

        let key = SessionKey {
            namespace: self.namespace.clone(),
            transport,
            extension_id: request.extension_id.clone(),
            extension_version: request.extension_version.clone(),
        };
        let now = Instant::now();
        self.sessions.prune_expired_at(now);
        self.sessions.touch(&key, now);
        if request.method == ExtensionLifecycleMethod::Invoke {
            return match self.invoke(&key, &request).await {
                Ok((payload, terminal)) => accepted(&request, payload, terminal),
                Err(error) => {
                    rejected_with_details(&request, error.code, error.message, error.details)
                }
            };
        }
        let outcome = match request.method {
            ExtensionLifecycleMethod::Initialize => Ok((json!({"initialized": true}), false)),
            ExtensionLifecycleMethod::Negotiate => self
                .negotiate(transport, &key, &request)
                .await
                .map(|payload| (payload, false)),
            ExtensionLifecycleMethod::Invoke => unreachable!("invoke returned above"),
            ExtensionLifecycleMethod::Event => self.event(&key, &request).await,
            ExtensionLifecycleMethod::Cancel => self.cancel(&key, &request).await,
            ExtensionLifecycleMethod::Suspend => self.suspend(&key, &request),
            ExtensionLifecycleMethod::Resume => self.resume(&key, &request),
            ExtensionLifecycleMethod::Health => self
                .host
                .health()
                .await
                .map(|payload| (payload, false))
                .map_err(|error| ("health.unavailable", error)),
            ExtensionLifecycleMethod::Finalize => self.finalize(&key, &request).await,
            ExtensionLifecycleMethod::Shutdown => {
                lock_sessions(&self.sessions).remove(&key);
                Ok((json!({"shutdown": true}), true))
            }
        };
        match outcome {
            Ok((payload, terminal)) => accepted(&request, payload, terminal),
            Err((code, message)) => rejected(&request, code, message),
        }
    }

    async fn negotiate(
        &self,
        transport: TransportKind,
        key: &SessionKey,
        lifecycle: &ExtensionLifecycleRequest,
    ) -> Result<Value, (&'static str, String)> {
        let request: ExtensionNegotiationRequest =
            serde_json::from_value(lifecycle.payload.clone())
                .map_err(|error| ("negotiation.invalid", error.to_string()))?;
        if request.transport != transport.as_str() {
            return Err((
                "negotiation.transport_mismatch",
                format!(
                    "negotiation requested transport `{}` but arrived over `{}`",
                    request.transport,
                    transport.as_str()
                ),
            ));
        }
        let response = self
            .host
            .negotiate(
                request,
                &lifecycle.extension_id,
                &lifecycle.extension_version,
            )
            .await
            .map_err(|error| ("negotiation.host_rejected", error))?;
        response
            .validate()
            .map_err(|error| ("negotiation.invalid_response", error.to_string()))?;
        if response.accepted {
            let mut sessions = lock_sessions(&self.sessions);
            if !sessions.contains_key(key) && sessions.len() >= MAX_LIFECYCLE_SESSIONS {
                return Err((
                    "negotiation.session_capacity",
                    "lifecycle session capacity is exhausted; shut down an existing session".into(),
                ));
            }
            sessions.insert(
                key.clone(),
                NegotiatedSession {
                    features: response.features.clone(),
                    invocations: HashMap::new(),
                    last_activity: Instant::now(),
                },
            );
        }
        serde_json::to_value(response)
            .map_err(|error| ("negotiation.serialization_failed", error.to_string()))
    }

    async fn invoke(
        &self,
        key: &SessionKey,
        request: &ExtensionLifecycleRequest,
    ) -> Result<(Value, bool), LifecycleHostError> {
        let invocation_id = invocation_id(request)?;
        if let Some(payload_invocation_id) = request.payload.get("invocationId") {
            let payload_invocation_id = payload_invocation_id
                .as_str()
                .and_then(|value| Uuid::parse_str(value).ok())
                .ok_or((
                    "invocation.invalid_id",
                    "invocation payload invocationId must contain a UUID".into(),
                ))?;
            if payload_invocation_id != invocation_id {
                return Err((
                    "invocation.id_mismatch",
                    "lifecycle invocation id does not match invocation payload".into(),
                )
                    .into());
            }
        }
        {
            let mut sessions = lock_sessions(&self.sessions);
            let session = sessions
                .get_mut(key)
                .ok_or_else(|| negotiation_required())?;
            if session.invocations.contains_key(&invocation_id) {
                return Err((
                    "invocation.duplicate",
                    "invocation id has already been used in this negotiated session".into(),
                )
                    .into());
            }
            if session.invocations.len() >= MAX_SESSION_INVOCATIONS {
                return Err((
                    "invocation.session_capacity",
                    "negotiated session invocation capacity is exhausted; finalize or shut down"
                        .into(),
                )
                    .into());
            }
            session
                .invocations
                .insert(invocation_id, InvocationState::Active);
        }
        let result = self
            .host
            .invoke(
                request.payload.clone(),
                &key.extension_id,
                &key.extension_version,
            )
            .await;
        // An error or cancellation does not prove that a dispatch's mutation
        // failed before commit. Keep the id reserved in the dedup map so a
        // retry cannot replay a possibly-applied effect under the same id.
        if result.is_err() {
            let mut sessions = lock_sessions(&self.sessions);
            if let Some(session) = sessions.get_mut(key) {
                if session.invocations.get(&invocation_id) == Some(&InvocationState::Active) {
                    session
                        .invocations
                        .insert(invocation_id, InvocationState::Uncertain);
                }
            }
        }
        result.map(|payload| (payload, false))
    }

    async fn event(
        &self,
        key: &SessionKey,
        request: &ExtensionLifecycleRequest,
    ) -> Result<(Value, bool), (&'static str, String)> {
        let invocation_id = invocation_id(request)?;
        {
            let sessions = lock_sessions(&self.sessions);
            let session = sessions.get(key).ok_or_else(|| negotiation_required())?;
            if !session.features.streaming {
                return Err((
                    "feature.streaming_not_negotiated",
                    "streaming was not negotiated".into(),
                ));
            }
            require_invocation_state(session, invocation_id, InvocationState::Active)?;
        }
        self.host
            .event(request.payload.clone())
            .await
            .map(|payload| (payload, false))
            .map_err(|error| ("event.refused", error))
    }

    async fn cancel(
        &self,
        key: &SessionKey,
        request: &ExtensionLifecycleRequest,
    ) -> Result<(Value, bool), (&'static str, String)> {
        let invocation_id = invocation_id(request)?;
        {
            let sessions = lock_sessions(&self.sessions);
            let session = sessions.get(key).ok_or_else(|| negotiation_required())?;
            if !session.features.cancellation {
                return Err((
                    "feature.cancellation_not_negotiated",
                    "cancellation was not negotiated".into(),
                ));
            }
            let state = session.invocations.get(&invocation_id).copied();
            if !matches!(
                state,
                Some(InvocationState::Active | InvocationState::Suspended)
            ) {
                return Err((
                    "invocation.not_cancellable",
                    "invocation is not active or suspended".into(),
                ));
            }
        }
        let payload = self
            .host
            .cancel(
                invocation_id,
                request.payload.clone(),
                &key.extension_id,
                &key.extension_version,
            )
            .await
            .map_err(|error| ("cancellation.refused", error))?;
        let mut sessions = lock_sessions(&self.sessions);
        let session = sessions
            .get_mut(key)
            .ok_or_else(|| negotiation_required())?;
        // A successful cancellation can race with a dispatch that has
        // already committed. Keep a terminal tombstone so the id cannot be
        // reused to replay a possibly-applied effect in this session.
        session
            .invocations
            .insert(invocation_id, InvocationState::Uncertain);
        Ok((payload, true))
    }

    fn suspend(
        &self,
        key: &SessionKey,
        request: &ExtensionLifecycleRequest,
    ) -> Result<(Value, bool), (&'static str, String)> {
        let invocation_id = invocation_id(request)?;
        let mut sessions = lock_sessions(&self.sessions);
        let session = sessions
            .get_mut(key)
            .ok_or_else(|| negotiation_required())?;
        if !session.features.resumability {
            return Err((
                "feature.resumability_not_negotiated",
                "resumability was not negotiated".into(),
            ));
        }
        require_invocation_state(session, invocation_id, InvocationState::Active)?;
        session
            .invocations
            .insert(invocation_id, InvocationState::Suspended);
        Ok((json!({"suspended": true}), false))
    }

    fn resume(
        &self,
        key: &SessionKey,
        request: &ExtensionLifecycleRequest,
    ) -> Result<(Value, bool), (&'static str, String)> {
        let invocation_id = invocation_id(request)?;
        let mut sessions = lock_sessions(&self.sessions);
        let session = sessions
            .get_mut(key)
            .ok_or_else(|| negotiation_required())?;
        if !session.features.resumability {
            return Err((
                "feature.resumability_not_negotiated",
                "resumability was not negotiated".into(),
            ));
        }
        require_invocation_state(session, invocation_id, InvocationState::Suspended)?;
        session
            .invocations
            .insert(invocation_id, InvocationState::Active);
        Ok((json!({"resumed": true}), false))
    }

    async fn finalize(
        &self,
        key: &SessionKey,
        request: &ExtensionLifecycleRequest,
    ) -> Result<(Value, bool), (&'static str, String)> {
        let invocation_id = invocation_id(request)?;
        {
            let sessions = lock_sessions(&self.sessions);
            let session = sessions.get(key).ok_or_else(|| negotiation_required())?;
            let state = session.invocations.get(&invocation_id).copied();
            if !matches!(
                state,
                Some(InvocationState::Active | InvocationState::Suspended)
            ) {
                return Err((
                    "invocation.not_finalizable",
                    "invocation is not active or suspended".into(),
                ));
            }
        }
        let payload = self
            .host
            .finalize(invocation_id, request.payload.clone())
            .await
            .map_err(|error| ("finalize.refused", error))?;
        let mut sessions = lock_sessions(&self.sessions);
        let session = sessions
            .get_mut(key)
            .ok_or_else(|| negotiation_required())?;
        session.invocations.remove(&invocation_id);
        Ok((payload, true))
    }
}

fn lock_sessions(
    sessions: &ExtensionLifecycleSessions,
) -> std::sync::MutexGuard<'_, HashMap<SessionKey, NegotiatedSession>> {
    sessions
        .inner
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

fn encoded_len<T: Serialize>(value: &T) -> Option<usize> {
    serde_json::to_vec(value).ok().map(|bytes| bytes.len())
}

fn invocation_id(request: &ExtensionLifecycleRequest) -> Result<Uuid, (&'static str, String)> {
    request
        .invocation_id
        .ok_or(("invocation.required", "invocation id is required".into()))
}

fn negotiation_required() -> (&'static str, String) {
    (
        "negotiation.required",
        "successful negotiation is required for this transport and extension version".into(),
    )
}

fn require_invocation_state(
    session: &NegotiatedSession,
    invocation_id: Uuid,
    expected: InvocationState,
) -> Result<(), (&'static str, String)> {
    if session.invocations.get(&invocation_id) == Some(&expected) {
        Ok(())
    } else {
        Err((
            "invocation.invalid_state",
            format!("invocation is not in required state {expected:?}"),
        ))
    }
}

fn accepted(
    request: &ExtensionLifecycleRequest,
    payload: Value,
    terminal: bool,
) -> ExtensionLifecycleResponse {
    ExtensionLifecycleResponse {
        schema: EXTENSION_LIFECYCLE_SCHEMA.into(),
        request_id: request.request_id,
        method: request.method,
        accepted: true,
        terminal,
        invocation_id: request.invocation_id,
        payload,
        error: None,
    }
}

fn rejected(
    request: &ExtensionLifecycleRequest,
    code: &str,
    message: String,
) -> ExtensionLifecycleResponse {
    rejected_with_details(request, code, message, Value::Null)
}

fn rejected_with_details(
    request: &ExtensionLifecycleRequest,
    code: &str,
    message: String,
    details: Value,
) -> ExtensionLifecycleResponse {
    let error = if details.is_null() {
        json!({"code": code, "message": message})
    } else {
        json!({"code": code, "message": message, "details": details})
    };
    ExtensionLifecycleResponse {
        schema: EXTENSION_LIFECYCLE_SCHEMA.into(),
        request_id: request.request_id,
        method: request.method,
        accepted: false,
        terminal: false,
        invocation_id: request.invocation_id,
        payload: Value::Null,
        error: Some(error),
    }
}

pub fn encode_stdio_frame(response: &ExtensionLifecycleResponse) -> Result<String, String> {
    response.validate().map_err(|error| error.to_string())?;
    let mut encoded = serde_json::to_string(response).map_err(|error| error.to_string())?;
    if encoded.len() > MAX_LIFECYCLE_FRAME_BYTES {
        return Err(format!(
            "stdio frame exceeds {MAX_LIFECYCLE_FRAME_BYTES} bytes"
        ));
    }
    encoded.push('\n');
    Ok(encoded)
}

pub fn decode_stdio_frame(frame: &str) -> Result<ExtensionLifecycleResponse, String> {
    if frame.len() > MAX_LIFECYCLE_FRAME_BYTES + 1 {
        return Err(format!(
            "stdio frame exceeds {MAX_LIFECYCLE_FRAME_BYTES} bytes"
        ));
    }
    if !frame.ends_with('\n') || frame[..frame.len() - 1].contains('\n') {
        return Err("stdio requires exactly one JSON lifecycle envelope per line".into());
    }
    let response: ExtensionLifecycleResponse =
        serde_json::from_str(frame.trim_end_matches('\n')).map_err(|error| error.to_string())?;
    response.validate().map_err(|error| error.to_string())?;
    Ok(response)
}

pub async fn run_stdio_transport<S, H>(stream: S, host: H) -> Result<(), String>
where
    S: tokio::io::AsyncRead + tokio::io::AsyncWrite + Unpin,
    H: LifecycleHost,
{
    let (reader, writer) = tokio::io::split(stream);
    run_stdio_transport_io(reader, writer, host).await
}

pub async fn run_stdio_transport_io<R, W, H>(
    reader: R,
    mut writer: W,
    host: H,
) -> Result<(), String>
where
    R: tokio::io::AsyncRead + Unpin,
    W: tokio::io::AsyncWrite + Unpin,
    H: LifecycleHost,
{
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    let session_id = Uuid::new_v4().to_string();
    let dispatcher = ExtensionLifecycleDispatcher::with_sessions(
        host,
        ExtensionLifecycleSessions::default(),
        session_id,
    );
    let mut reader = tokio::io::BufReader::new(reader);
    let mut frame = Vec::with_capacity(4096);
    loop {
        frame.clear();
        let mut too_large = false;
        loop {
            let byte = reader.read_u8().await;
            match byte {
                Ok(b'\n') => break,
                Ok(byte) if frame.len() < MAX_LIFECYCLE_FRAME_BYTES => frame.push(byte),
                Ok(_) => too_large = true,
                Err(error) if error.kind() == std::io::ErrorKind::UnexpectedEof => {
                    if frame.is_empty() && !too_large {
                        return Ok(());
                    }
                    return Err("stdio lifecycle frame ended before newline".into());
                }
                Err(error) => return Err(error.to_string()),
            }
        }
        let response = if too_large {
            malformed_transport_response(
                "stdio.frame_too_large",
                format!("stdio frame exceeds {MAX_LIFECYCLE_FRAME_BYTES} bytes"),
            )
        } else {
            match serde_json::from_slice::<ExtensionLifecycleRequest>(&frame) {
                Ok(request) => dispatcher.handle(TransportKind::Stdio, request).await,
                Err(error) => malformed_transport_response("stdio.invalid_json", error.to_string()),
            }
        };
        writer
            .write_all(encode_stdio_frame(&response)?.as_bytes())
            .await
            .map_err(|error| error.to_string())?;
        writer.flush().await.map_err(|error| error.to_string())?;
    }
}

fn malformed_transport_response(code: &str, message: String) -> ExtensionLifecycleResponse {
    ExtensionLifecycleResponse {
        schema: EXTENSION_LIFECYCLE_SCHEMA.into(),
        request_id: Uuid::nil(),
        // A malformed frame has no trustworthy method or invocation id to
        // echo. Use a method that does not require an invocation id so the
        // rejection itself remains a valid lifecycle envelope on every codec.
        method: ExtensionLifecycleMethod::Initialize,
        accepted: false,
        terminal: false,
        invocation_id: None,
        payload: Value::Null,
        error: Some(json!({"code": code, "message": message})),
    }
}

#[derive(Clone)]
pub struct CompanyOsLifecycleHost {
    pool: sqlx::PgPool,
    executor_pool: Option<sqlx::PgPool>,
    company_id: Uuid,
    registry: Arc<tokio::sync::Mutex<ToolRegistry>>,
    cancellations: Arc<Mutex<HashMap<CancellationKey, tokio::sync::watch::Sender<bool>>>>,
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
struct CancellationKey {
    company_id: Uuid,
    principal_id: Uuid,
    run_id: Option<Uuid>,
    extension_id: String,
    extension_version: String,
    generation_epoch: i64,
    token_id: String,
    invocation_id: Uuid,
}

fn cancellation_key(token: &CapabilityToken, invocation_id: Uuid) -> CancellationKey {
    CancellationKey {
        company_id: token.company_id,
        principal_id: token.principal_id,
        run_id: token.run_id,
        extension_id: token.extension_id.clone(),
        extension_version: token.extension_version.clone(),
        generation_epoch: token.generation_epoch,
        token_id: token.token_id.clone(),
        invocation_id,
    }
}

impl CompanyOsLifecycleHost {
    #[must_use]
    pub fn new(
        pool: sqlx::PgPool,
        company_id: Uuid,
        registry: Arc<tokio::sync::Mutex<ToolRegistry>>,
    ) -> Self {
        Self::with_cancellations(
            pool,
            None,
            company_id,
            registry,
            Arc::new(Mutex::new(HashMap::new())),
        )
    }

    #[must_use]
    fn with_cancellations(
        pool: sqlx::PgPool,
        executor_pool: Option<sqlx::PgPool>,
        company_id: Uuid,
        registry: Arc<tokio::sync::Mutex<ToolRegistry>>,
        cancellations: Arc<Mutex<HashMap<CancellationKey, tokio::sync::watch::Sender<bool>>>>,
    ) -> Self {
        Self {
            pool,
            executor_pool,
            company_id,
            registry,
            cancellations,
        }
    }

    async fn extension_row_id(&self, token: &CapabilityToken) -> Result<Uuid, String> {
        if token.company_id != self.company_id {
            return Err("capability token company does not match transport company".into());
        }
        sqlx::query_scalar(
            r#"SELECT id FROM company_extensions
                WHERE company_id=$1 AND extension_id=$2 AND version=$3"#,
        )
        .bind(self.company_id)
        .bind(&token.extension_id)
        .bind(&token.extension_version)
        .fetch_optional(&self.pool)
        .await
        .map_err(|error| error.to_string())?
        .ok_or_else(|| "capability token extension version is not registered".into())
    }

    fn token_context(&self, token: &CapabilityToken) -> Result<CapabilityTokenContext, String> {
        if token.company_id != self.company_id {
            return Err("capability token company does not match transport company".into());
        }
        Ok(CapabilityTokenContext {
            company_id: token.company_id,
            principal_id: token.principal_id,
            task_id: token.task_id,
            run_id: token.run_id,
        })
    }

    async fn dispatch_invocation(
        &self,
        invocation: &ExtensionInvocation,
    ) -> Result<Value, LifecycleHostError> {
        let context = self
            .token_context(&invocation.token)
            .map_err(LifecycleHostError::from)?;
        let extension_row_id = self
            .extension_row_id(&invocation.token)
            .await
            .map_err(LifecycleHostError::from)?;
        let run_id = invocation.token.run_id.ok_or_else(|| {
            LifecycleHostError::refused("transport host operations require a run-bound token")
        })?;
        let operation: TransportHostOperation = serde_json::from_value(invocation.input.clone())
            .map_err(|error| {
                LifecycleHostError::refused(format!("invalid transport host operation: {error}"))
            })?;
        let token = &invocation.token;
        let generation_epoch = token.generation_epoch;
        match operation {
            TransportHostOperation::Application {
                namespace,
                application_id,
                expected_version,
                action,
            } => super::application_kernel::dispatch(
                &self.pool,
                context,
                extension_row_id,
                token,
                &namespace,
                &application_id,
                expected_version,
                action,
            )
            .await
            .map_err(super::extension_host_dispatch::ExtensionDispatchError::Refused),
            TransportHostOperation::Host {
                request,
                host_session_id,
            } => match request {
                request @ CapabilityRequest::Tool { .. } => {
                    let mut registry = self.registry.lock().await;
                    super::extension_host_dispatch::dispatch_tool_request_with_token(
                        &self.pool,
                        &mut registry,
                        context,
                        extension_row_id,
                        generation_epoch,
                        run_id,
                        token,
                        request,
                    )
                    .await
                    .and_then(to_json)
                }
                request @ CapabilityRequest::Exec { .. } => {
                    let mut registry = self.registry.lock().await;
                    super::extension_host_dispatch::dispatch_exec_request_with_token(
                        &self.pool,
                        &mut registry,
                        context,
                        extension_row_id,
                        generation_epoch,
                        run_id,
                        token,
                        request,
                    )
                    .await
                    .and_then(to_json)
                }
                request @ CapabilityRequest::Http { .. } => {
                    super::extension_host_dispatch::dispatch_http_request_with_token(
                        &self.pool,
                        context,
                        extension_row_id,
                        generation_epoch,
                        run_id,
                        token,
                        request,
                    )
                    .await
                    .and_then(to_json)
                }
                request @ CapabilityRequest::Session { .. } => {
                    let host_session_id = host_session_id.ok_or_else(|| {
                        super::extension_host_dispatch::ExtensionDispatchError::Refused(
                            "session host operation requires hostSessionId".into(),
                        )
                    })?;
                    super::extension_host_dispatch::dispatch_session_request_with_token(
                        &self.pool,
                        context,
                        extension_row_id,
                        generation_epoch,
                        run_id,
                        &host_session_id,
                        token,
                        request,
                    )
                    .await
                    .and_then(to_json)
                }
                request @ (CapabilityRequest::Ui { .. }
                | CapabilityRequest::SurfacePublish { .. }
                | CapabilityRequest::Event { .. }) => {
                    super::extension_host_dispatch::dispatch_governance_request_with_token(
                        &self.pool,
                        context,
                        extension_row_id,
                        generation_epoch,
                        run_id,
                        token,
                        request,
                    )
                    .await
                    .and_then(to_json)
                }
            },
            TransportHostOperation::StateGet {
                namespace,
                state_key,
            } => super::extension_host_dispatch::dispatch_state_get_with_token(
                &self.pool,
                context,
                extension_row_id,
                token,
                &namespace,
                &state_key,
            )
            .await
            .and_then(to_json),
            TransportHostOperation::StateList { namespace, limit } => {
                super::extension_host_dispatch::dispatch_state_list_with_token(
                    &self.pool,
                    context,
                    extension_row_id,
                    token,
                    &namespace,
                    limit,
                )
                .await
                .and_then(to_json)
            }
            TransportHostOperation::StatePutCas {
                namespace,
                state_key,
                expected_version,
                value,
            } => super::extension_host_dispatch::dispatch_state_put_cas_with_token(
                &self.pool,
                context,
                extension_row_id,
                token,
                &namespace,
                &state_key,
                expected_version,
                value,
            )
            .await
            .and_then(to_json),
            TransportHostOperation::StateDeleteCas {
                namespace,
                state_key,
                expected_version,
            } => super::extension_host_dispatch::dispatch_state_delete_cas_with_token(
                &self.pool,
                context,
                extension_row_id,
                token,
                &namespace,
                &state_key,
                expected_version,
            )
            .await
            .and_then(to_json),
            TransportHostOperation::ArtifactRegister {
                namespace,
                artifact_name,
                blob_artifact_id,
                media_type,
                content_digest,
                size_bytes,
                metadata,
            } => super::extension_host_dispatch::dispatch_artifact_register_with_token(
                &self.pool,
                context,
                extension_row_id,
                token,
                &namespace,
                &artifact_name,
                blob_artifact_id,
                &media_type,
                &content_digest,
                size_bytes,
                metadata,
            )
            .await
            .and_then(to_json),
            TransportHostOperation::ArtifactList { namespace, limit } => {
                super::extension_host_dispatch::dispatch_artifact_list_with_token(
                    &self.pool,
                    context,
                    extension_row_id,
                    token,
                    &namespace,
                    limit,
                )
                .await
                .and_then(to_json)
            }
            TransportHostOperation::ArtifactDelete { artifact_id } => {
                super::extension_host_dispatch::dispatch_artifact_delete_with_token(
                    &self.pool,
                    context,
                    extension_row_id,
                    token,
                    artifact_id,
                )
                .await
                .and_then(to_json)
            }
            TransportHostOperation::EffectPrepare {
                effect,
                policy_authorization_id,
            } => super::extension_host_dispatch::dispatch_effect_prepare_with_token(
                &self.pool,
                context,
                extension_row_id,
                token,
                policy_authorization_id,
                effect,
            )
            .await
            .and_then(to_json),
            TransportHostOperation::EffectPolicyPreview { effect } => {
                let executor_pool = self.executor_pool.as_ref().ok_or_else(|| {
                    super::extension_host_dispatch::ExtensionDispatchError::Refused(
                        "policy preview requires the role-separated executor lane".into(),
                    )
                })?;
                super::extension_policy::create_effect_policy_challenge(
                    executor_pool,
                    context,
                    extension_row_id,
                    token,
                    &effect,
                )
                .await
                .map_err(super::extension_host_dispatch::ExtensionDispatchError::from)
                .and_then(to_json)
            }
            TransportHostOperation::EffectPolicyAuthorize {
                challenge_id,
                policy_advice,
            } => {
                let executor_pool = self.executor_pool.as_ref().ok_or_else(|| {
                    super::extension_host_dispatch::ExtensionDispatchError::Refused(
                        "policy authorization requires the role-separated executor lane".into(),
                    )
                })?;
                super::extension_policy::bind_effect_policy_advice(
                    executor_pool,
                    context,
                    extension_row_id,
                    token,
                    challenge_id,
                    &policy_advice,
                )
                .await
                .map_err(super::extension_host_dispatch::ExtensionDispatchError::from)?;
                super::extension_policy::authorize_effect_policy(
                    executor_pool,
                    context,
                    extension_row_id,
                    token,
                    challenge_id,
                    &policy_advice,
                    None,
                )
                .await
                .map_err(super::extension_host_dispatch::ExtensionDispatchError::from)
                .and_then(to_json)
            }
            TransportHostOperation::EffectTransition {
                expected_state_version,
                effect,
            } => super::extension_host_dispatch::dispatch_effect_transition_with_token(
                &self.pool,
                context,
                extension_row_id,
                token,
                expected_state_version,
                effect,
            )
            .await
            .and_then(to_json),
            TransportHostOperation::EffectGet { operation_id } => {
                super::extension_host_dispatch::dispatch_effect_get_with_token(
                    &self.pool,
                    context,
                    extension_row_id,
                    token,
                    operation_id,
                )
                .await
                .and_then(to_json)
            }
            TransportHostOperation::EffectReconciliationList { limit } => {
                super::extension_host_dispatch::dispatch_effect_reconciliation_list_with_token(
                    &self.pool,
                    context,
                    extension_row_id,
                    token,
                    limit,
                )
                .await
                .and_then(to_json)
            }
        }
        .map_err(LifecycleHostError::from)
    }
}

#[async_trait]
impl LifecycleHost for CompanyOsLifecycleHost {
    async fn negotiate(
        &self,
        request: ExtensionNegotiationRequest,
        extension_id: &str,
        extension_version: &str,
    ) -> Result<ExtensionNegotiationResponse, String> {
        let extension = super::extension_trust::get_registry_entry(
            &self.pool,
            self.company_id,
            extension_id,
            Some(extension_version),
        )
        .await
        .map_err(|error| error.to_string())?
        .ok_or_else(|| "extension version is not registered in this company".to_string())?;
        let manifest = serde_json::from_value(extension.manifest)
            .map_err(|error| format!("stored extension manifest is invalid: {error}"))?;
        Ok(hsm_api_contract::extension::ExtensionManifest::negotiate(
            &manifest, &request,
        ))
    }

    async fn invoke(
        &self,
        payload: Value,
        expected_extension_id: &str,
        expected_extension_version: &str,
    ) -> Result<Value, LifecycleHostError> {
        let invocation: ExtensionInvocation = serde_json::from_value(payload).map_err(|error| {
            LifecycleHostError::refused(format!("invalid extension invocation: {error}"))
        })?;
        invocation
            .validate(chrono::Utc::now())
            .map_err(|error| LifecycleHostError::refused(error.to_string()))?;
        if invocation.token.company_id != self.company_id {
            return Err(LifecycleHostError::refused(
                "invocation token company does not match transport company",
            ));
        }
        if invocation.token.extension_id != expected_extension_id
            || invocation.token.extension_version != expected_extension_version
        {
            return Err(LifecycleHostError::refused(
                "invocation token extension identity does not match the negotiated session",
            ));
        }
        let (cancel_tx, mut cancel_rx) = tokio::sync::watch::channel(false);
        let cancellation_key = cancellation_key(&invocation.token, invocation.invocation_id);
        register_cancellation(&self.cancellations, cancellation_key.clone(), cancel_tx)
            .map_err(LifecycleHostError::from)?;
        let result = tokio::select! {
            result = self.dispatch_invocation(&invocation) => result,
            changed = cancel_rx.changed() => {
                match changed {
                    Ok(()) if *cancel_rx.borrow() => Err(LifecycleHostError {
                        code: "invocation.cancelled",
                        message: "invocation cancelled".into(),
                        details: Value::Null,
                    }),
                    Ok(()) => Err(LifecycleHostError::refused("invocation cancellation channel changed unexpectedly")),
                    Err(_) => Err(LifecycleHostError::refused("invocation cancellation channel closed")),
                }
            }
        };
        lock_cancellations(&self.cancellations).remove(&cancellation_key);
        result
    }

    async fn cancel(
        &self,
        invocation_id: Uuid,
        payload: Value,
        expected_extension_id: &str,
        expected_extension_version: &str,
    ) -> Result<Value, String> {
        let cancellation: TransportCancellation = serde_json::from_value(payload)
            .map_err(|error| format!("invalid cancellation payload: {error}"))?;
        if cancellation.token.extension_id != expected_extension_id
            || cancellation.token.extension_version != expected_extension_version
        {
            return Err(
                "cancellation token extension identity does not match the negotiated session"
                    .into(),
            );
        }
        let context = self.token_context(&cancellation.token)?;
        super::extension_trust::verify_capability_token(
            &self.pool,
            context,
            &cancellation.token,
            chrono::Utc::now(),
        )
        .await
        .map_err(|error| error.to_string())?;
        let key = cancellation_key(&cancellation.token, invocation_id);
        let sender = lock_cancellations(&self.cancellations)
            .get(&key)
            .cloned()
            .ok_or_else(|| "invocation is not active in this host".to_string())?;
        sender
            .send(true)
            .map_err(|_| "invocation already completed".to_string())?;
        Ok(json!({"cancelled": true}))
    }

    async fn health(&self) -> Result<Value, String> {
        sqlx::query_scalar::<_, i32>("SELECT 1")
            .fetch_one(&self.pool)
            .await
            .map_err(|error| error.to_string())?;
        Ok(json!({"status": "healthy"}))
    }
}

fn lock_cancellations(
    cancellations: &Arc<Mutex<HashMap<CancellationKey, tokio::sync::watch::Sender<bool>>>>,
) -> std::sync::MutexGuard<'_, HashMap<CancellationKey, tokio::sync::watch::Sender<bool>>> {
    cancellations
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

fn register_cancellation(
    cancellations: &Arc<Mutex<HashMap<CancellationKey, tokio::sync::watch::Sender<bool>>>>,
    key: CancellationKey,
    sender: tokio::sync::watch::Sender<bool>,
) -> Result<(), String> {
    use std::collections::hash_map::Entry;

    match lock_cancellations(cancellations).entry(key) {
        Entry::Vacant(entry) => {
            entry.insert(sender);
            Ok(())
        }
        Entry::Occupied(_) => Err(
            "invocation identity is already active; duplicate cancellation scope refused".into(),
        ),
    }
}

fn to_json<T: Serialize>(
    value: T,
) -> Result<Value, super::extension_host_dispatch::ExtensionDispatchError> {
    serde_json::to_value(value).map_err(|error| {
        super::extension_host_dispatch::ExtensionDispatchError::Refused(format!(
            "host response is not serializable: {error}"
        ))
    })
}

#[cfg(test)]
mod cancellation_scope_tests {
    use super::*;
    use chrono::Utc;
    use hsm_api_contract::extension::{
        CapabilityGrant, EffectClass, ExtensionResourceScope, EXTENSION_TOKEN_SCHEMA,
    };

    fn token(company_id: Uuid, extension_id: &str, token_id: &str) -> CapabilityToken {
        CapabilityToken {
            schema: EXTENSION_TOKEN_SCHEMA.into(),
            token_id: token_id.into(),
            company_id,
            principal_id: Uuid::new_v4(),
            task_id: None,
            run_id: Some(Uuid::new_v4()),
            extension_id: extension_id.into(),
            extension_version: "1.0.0".into(),
            grants: vec![CapabilityGrant {
                capability: "crm.customer.read".into(),
                effect: EffectClass::ReadOnly,
                resources: vec![ExtensionResourceScope::Invocation],
            }],
            audience: extension_id.into(),
            issued_at: Utc::now(),
            expires_at: Utc::now() + chrono::Duration::minutes(5),
            generation_epoch: 1,
            delegable: false,
        }
    }

    #[test]
    fn cancellation_identity_binds_tenant_extension_run_principal_and_token() {
        let company = Uuid::new_v4();
        let invocation = Uuid::new_v4();
        let first = token(company, "acme.crm", "token-a");
        let same = cancellation_key(&first, invocation);
        assert_eq!(same, cancellation_key(&first, invocation));
        assert_ne!(
            same,
            cancellation_key(&token(Uuid::new_v4(), "acme.crm", "token-a"), invocation)
        );
        assert_ne!(
            same,
            cancellation_key(&token(company, "acme.billing", "token-a"), invocation)
        );
        assert_ne!(
            same,
            cancellation_key(&token(company, "acme.crm", "token-b"), invocation)
        );
        let mut other_run = first.clone();
        other_run.run_id = Some(Uuid::new_v4());
        assert_ne!(same, cancellation_key(&other_run, invocation));
        let mut other_principal = first.clone();
        other_principal.principal_id = Uuid::new_v4();
        assert_ne!(same, cancellation_key(&other_principal, invocation));
    }

    #[test]
    fn duplicate_active_cancellation_identity_is_refused_instead_of_overwritten() {
        let key = cancellation_key(
            &token(Uuid::new_v4(), "acme.crm", "token-a"),
            Uuid::new_v4(),
        );
        let cancellations = Arc::new(Mutex::new(HashMap::new()));
        let (first, _) = tokio::sync::watch::channel(false);
        let (second, _) = tokio::sync::watch::channel(false);
        register_cancellation(&cancellations, key.clone(), first.clone()).unwrap();
        assert!(register_cancellation(&cancellations, key.clone(), second.clone()).is_err());
        assert!(!lock_cancellations(&cancellations)[&key].same_channel(&second));
        assert!(lock_cancellations(&cancellations)[&key].same_channel(&first));
    }
}

#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct TransportCancellation {
    token: CapabilityToken,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(
    tag = "operation",
    rename_all = "snake_case",
    rename_all_fields = "camelCase"
)]
enum TransportHostOperation {
    Application {
        namespace: String,
        application_id: String,
        expected_version: Option<i64>,
        action: super::application_kernel::ApplicationAction,
    },
    Host {
        request: CapabilityRequest,
        #[serde(default)]
        host_session_id: Option<String>,
    },
    StateGet {
        namespace: String,
        state_key: String,
    },
    StateList {
        namespace: String,
        limit: i64,
    },
    StatePutCas {
        namespace: String,
        state_key: String,
        expected_version: Option<i64>,
        value: Value,
    },
    StateDeleteCas {
        namespace: String,
        state_key: String,
        expected_version: i64,
    },
    ArtifactRegister {
        namespace: String,
        artifact_name: String,
        blob_artifact_id: Uuid,
        media_type: String,
        content_digest: String,
        size_bytes: i64,
        #[serde(default)]
        metadata: Value,
    },
    ArtifactList {
        namespace: String,
        limit: i64,
    },
    ArtifactDelete {
        artifact_id: Uuid,
    },
    EffectPrepare {
        effect: ExtensionEffect,
        policy_authorization_id: Uuid,
    },
    EffectPolicyPreview {
        effect: ExtensionEffect,
    },
    EffectPolicyAuthorize {
        challenge_id: Uuid,
        #[serde(default)]
        policy_advice: Vec<ExtensionPolicyAdvice>,
    },
    EffectTransition {
        expected_state_version: i64,
        effect: ExtensionEffect,
    },
    EffectGet {
        operation_id: Uuid,
    },
    EffectReconciliationList {
        limit: i64,
    },
}
