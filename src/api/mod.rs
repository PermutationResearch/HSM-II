//! REST API module for HSM-II.
//!
//! Provides an axum-based JSON API over the hyper-stigmergic world state,
//! exposing beliefs, skills, context ranking, predictions, trust, council
//! decisions, world snapshots, governance text, and health checks.
//!
//! **Guardrails:** `POST /api/beliefs` is rate-limited (`HSM_API_BELIEFS_PER_SEC`, default 25/s).
//! High-confidence automated beliefs are capped unless evidence / `human_committed` is supplied
//! (see `world_guardrails` + `add_belief_with_extras`).
//!
//! **Architecture:** `GET /api/architecture` returns the embedded blueprint (`architecture/hsm-ii-blueprint.ron`)
//! plus optional runtime counts when a world is mounted.
//!
//! **Appliance:** `GET|POST /api/appliance/workspace/:thread_id`, uploads/artifacts listing, multipart upload,
//! and `POST /api/agent-skills/install` (`.skill` zip → `<appliance_home>/skills`).

mod appliance;
mod llm_stream;
pub(crate) mod openai_v1;

use axum::{
    extract::{Path, State},
    http::{header, Request, StatusCode},
    middleware::Next,
    response::Response,
    routing::{delete, get, post},
    Json, Router,
};
use serde::{Deserialize, Serialize};
use std::collections::VecDeque;
use std::path::Path as StdPath;
use std::sync::Arc;
use std::time::{Duration, Instant};
use tokio::io::AsyncReadExt;
use tokio::sync::RwLock;

use crate::architecture_blueprint::{
    embedded_blueprint, ArchitectureBlueprint, WorldArchitectureRuntime,
};
use crate::council::CouncilDecision;
use crate::council::Proposal;
use crate::council::{CouncilFactory, CouncilMember, Decision, ModeConfig};
use crate::federation::trust::TrustEdge;
use crate::harness::{ApprovalOutcome, ApprovalService, PendingApproval};
use crate::hyper_stigmergy::{AddBeliefExtras, Belief, BeliefSource, HyperStigmergicMorphogenesis};
use crate::meta_graph::MetaGraph;
use crate::real::WorldSnapshot;
use crate::scenario_simulator::{PredictionReport, ScenarioSimulator, ScenarioSimulatorConfig};
use crate::skill::Skill;

// ── Shared State ───────────────────────────────────────────────────────────

/// Inner shared state protected by RwLock.
#[derive(Default)]
pub struct SharedState {
    pub world: Option<HyperStigmergicMorphogenesis>,
    pub meta_graph: Option<MetaGraph>,
    pub council_decisions: Vec<CouncilDecision>,
    pub prediction_reports: Vec<PredictionReport>,
}

impl SharedState {
    pub fn new() -> Self {
        Self {
            world: None,
            meta_graph: None,
            council_decisions: Vec::new(),
            prediction_reports: Vec::new(),
        }
    }

    pub fn with_world(world: HyperStigmergicMorphogenesis) -> Self {
        Self {
            world: Some(world),
            meta_graph: None,
            council_decisions: Vec::new(),
            prediction_reports: Vec::new(),
        }
    }
}

#[derive(Default)]
struct BeliefPostLimiter {
    times: VecDeque<Instant>,
}

impl BeliefPostLimiter {
    fn check(&mut self, max_per_sec: u64) -> bool {
        let now = Instant::now();
        let window = Duration::from_secs(1);
        while self
            .times
            .front()
            .is_some_and(|t| now.duration_since(*t) > window)
        {
            self.times.pop_front();
        }
        if self.times.len() >= max_per_sec as usize {
            return false;
        }
        self.times.push_back(now);
        true
    }
}

/// Cheaply-cloneable handle passed to every handler via `axum::extract::State`.
#[derive(Clone)]
pub struct ApiState {
    pub inner: Arc<RwLock<SharedState>>,
    belief_post_limiter: Arc<tokio::sync::Mutex<BeliefPostLimiter>>,
    max_belief_posts_per_sec: u64,
    /// Optional Honcho state — populated when the personal agent is running.
    #[allow(dead_code)]
    pub honcho: Option<HonchoApiState>,
    /// Paperclip Intelligence Layer: **runtime** goals, DRIs, and capability tracking for every
    /// company/tenant served by this process. Populated by the unified `personal_agent` binary, **not**
    /// by importing a company pack (packs add agent/skill **content** elsewhere).
    /// Plugin state: present only when the `paperclip-experiments` feature is compiled in.
    #[cfg(feature = "paperclip-experiments")]
    pub intelligence: Option<Arc<tokio::sync::Mutex<crate::paperclip::IntelligenceLayer>>>,
    /// Data root for appliance routes (`HSM_APPLIANCE_HOME`, default `~/.hsmii`).
    pub appliance_home: std::path::PathBuf,
}

impl ApiState {
    pub fn new(shared: SharedState) -> Self {
        Self::from_shared(Arc::new(RwLock::new(shared)))
    }

    /// Build an `ApiState` from an already-wrapped `Arc<RwLock<SharedState>>`.
    ///
    /// Used by the unified runtime so the personal agent and API server share the
    /// exact same `SharedState` instance without an extra allocation.
    pub fn from_shared(inner: Arc<RwLock<SharedState>>) -> Self {
        let max_belief_posts_per_sec = std::env::var("HSM_API_BELIEFS_PER_SEC")
            .ok()
            .and_then(|s| s.parse().ok())
            .filter(|n: &u64| *n > 0)
            .unwrap_or(25);
        Self {
            inner,
            belief_post_limiter: Arc::new(tokio::sync::Mutex::new(BeliefPostLimiter::default())),
            max_belief_posts_per_sec,
            honcho: None,
            #[cfg(feature = "paperclip-experiments")]
            intelligence: None,
            appliance_home: crate::harness::appliance_home(),
        }
    }

    /// Attach Honcho state so the `/api/honcho/*` routes become active.
    pub fn with_honcho(mut self, honcho: HonchoApiState) -> Self {
        self.honcho = Some(honcho);
        self
    }

    /// Attach the shared Intelligence Layer so `/api/paperclip/*` routes reflect the live runtime
    /// (same `Arc` as the process that owns goals / DRIs / capabilities).
    #[cfg(feature = "paperclip-experiments")]
    pub fn with_intelligence(
        mut self,
        layer: Arc<tokio::sync::Mutex<crate::paperclip::IntelligenceLayer>>,
    ) -> Self {
        self.intelligence = Some(layer);
        self
    }
}

// ── Honcho shared state ────────────────────────────────────────────────────

/// Axum-extractable state for the `/api/honcho/*` routes.
#[derive(Clone)]
pub struct HonchoApiState {
    /// Path to `~/.hsmii/honcho/` directory.
    pub honcho_home: std::path::PathBuf,
    /// Shared HybridMemory (same instance as in the personal agent).
    pub hybrid_memory: Arc<RwLock<crate::memory::HybridMemory>>,
}

// ── Request / Response DTOs ────────────────────────────────────────────────

#[derive(Deserialize)]
pub struct CreateBeliefRequest {
    pub content: String,
    #[serde(default = "default_confidence")]
    pub confidence: f64,
    #[serde(default)]
    pub supporting_evidence: Vec<String>,
    #[serde(default)]
    pub owner_namespace: Option<String>,
    #[serde(default)]
    pub supersedes_belief_id: Option<usize>,
    #[serde(default)]
    pub evidence_belief_ids: Vec<usize>,
    /// Dual-control / procedural anchor for high-trust API ingests.
    #[serde(default)]
    pub human_committed: bool,
}

fn default_confidence() -> f64 {
    0.5
}

#[derive(Deserialize)]
pub struct RankRequest {
    pub query: String,
    #[serde(default = "default_top_k")]
    pub top_k: usize,
}

fn default_top_k() -> usize {
    5
}

#[derive(Serialize)]
pub struct RankedItem {
    pub id: usize,
    pub content: String,
    pub relevance: f64,
}

#[derive(Deserialize)]
pub struct SimulateRequest {
    pub topic: String,
    pub seeds: Vec<String>,
    #[serde(default)]
    pub variables: Vec<String>,
}

#[derive(Deserialize)]
pub struct UpsertTrustRequest {
    pub from_system: String,
    pub to_system: String,
    pub score: f64,
}

#[derive(Serialize)]
pub struct TrustEdgeResponse {
    pub from_system: String,
    pub to_system: String,
    pub score: f64,
    pub successful_imports: u64,
    pub failed_imports: u64,
    pub last_interaction: u64,
}

#[derive(Deserialize)]
pub struct ProposeRequest {
    pub title: String,
    pub description: String,
    #[serde(default)]
    pub proposer_id: u64,
    #[serde(default = "default_complexity")]
    pub complexity: f64,
    #[serde(default = "default_urgency")]
    pub urgency: f64,
}

fn default_complexity() -> f64 {
    0.5
}
fn default_urgency() -> f64 {
    0.5
}

/// `accepted` means the council deliberated the proposal and its decision was
/// recorded for `GET /api/council/decisions`; the outcome is in `decision`.
#[derive(Serialize)]
pub struct ProposeResponse {
    pub proposal_id: String,
    pub accepted: bool,
    pub message: String,
    pub decision: CouncilDecision,
}

#[derive(Serialize)]
pub struct CreateBeliefResponse {
    pub id: usize,
}

#[derive(Serialize)]
pub struct HealthResponse {
    pub status: String,
    pub version: String,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub checks: Vec<DependencyCheck>,
}

#[derive(Serialize)]
pub struct DependencyCheck {
    pub name: String,
    pub status: String,
}

#[derive(Serialize)]
pub struct GovernanceBundle {
    pub raci_summary: String,
    pub incident_playbook: String,
    pub federation_operations: String,
}

#[derive(Deserialize)]
pub struct ApprovalDecisionRequest {
    pub key: String,
    pub outcome: String,
    /// Ignored: the shared bearer authenticates the service, not an individual actor.
    #[serde(default)]
    pub actor: Option<String>,
}

#[derive(Serialize)]
pub struct ApprovalDecisionResponse {
    pub ok: bool,
    pub key: String,
    pub outcome: String,
}

#[derive(Serialize)]
pub struct SkillSummary {
    pub id: String,
    pub title: String,
    pub principle: String,
    pub confidence: f64,
    pub usage_count: u64,
}

// ── Typed API Errors ───────────────────────────────────────────────────

/// Typed error for API handlers. Replaces `(StatusCode, String)` with
/// structured errors that carry context and enable compile-time exhaustiveness.
#[derive(Debug)]
pub enum ApiError {
    /// World state not initialized (503)
    WorldNotReady,
    /// Request validation failed (400)
    BadRequest(String),
    /// Resource not found (404)
    NotFound(String),
    /// Unauthorized (401)
    Unauthorized,
    /// Rate limit exceeded (429)
    RateLimited,
    /// Internal server error (500)
    Internal(String),
    /// Payload too large (413)
    PayloadTooLarge,
}

impl ApiError {
    fn status_code(&self) -> StatusCode {
        match self {
            Self::WorldNotReady => StatusCode::SERVICE_UNAVAILABLE,
            Self::BadRequest(_) => StatusCode::BAD_REQUEST,
            Self::NotFound(_) => StatusCode::NOT_FOUND,
            Self::Unauthorized => StatusCode::UNAUTHORIZED,
            Self::RateLimited => StatusCode::TOO_MANY_REQUESTS,
            Self::Internal(_) => StatusCode::INTERNAL_SERVER_ERROR,
            Self::PayloadTooLarge => StatusCode::PAYLOAD_TOO_LARGE,
        }
    }

    fn message(&self) -> String {
        match self {
            Self::WorldNotReady => "World not initialized".into(),
            Self::BadRequest(msg) => msg.clone(),
            Self::NotFound(msg) => msg.clone(),
            Self::Unauthorized => "Unauthorized".into(),
            Self::RateLimited => "Rate limit exceeded".into(),
            Self::Internal(msg) => msg.clone(),
            Self::PayloadTooLarge => "Payload too large".into(),
        }
    }
}

impl std::fmt::Display for ApiError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}", self.message())
    }
}

impl std::error::Error for ApiError {}

impl axum::response::IntoResponse for ApiError {
    fn into_response(self) -> axum::response::Response {
        let status = self.status_code();
        let body = Json(serde_json::json!({
            "error": self.message(),
            "status": status.as_u16(),
        }));
        (status, body).into_response()
    }
}

impl From<anyhow::Error> for ApiError {
    fn from(e: anyhow::Error) -> Self {
        ApiError::Internal(e.to_string())
    }
}

impl From<(StatusCode, String)> for ApiError {
    fn from((status, msg): (StatusCode, String)) -> Self {
        match status.as_u16() {
            400 => ApiError::BadRequest(msg),
            401 => ApiError::Unauthorized,
            404 => ApiError::NotFound(msg),
            429 => ApiError::RateLimited,
            503 => ApiError::WorldNotReady,
            413 => ApiError::PayloadTooLarge,
            _ => ApiError::Internal(msg),
        }
    }
}

type ApiResult<T> = Result<Json<T>, ApiError>;

const MAX_HONCHO_PEER_JSON_BYTES: u64 = 512 * 1024;
const MAX_HONCHO_CONTEXT_BUDGET: usize = 32_000;

// ── Helpers ────────────────────────────────────────────────────────────────

fn require_world(
    world: &Option<HyperStigmergicMorphogenesis>,
) -> Result<&HyperStigmergicMorphogenesis, ApiError> {
    world.as_ref().ok_or(ApiError::WorldNotReady)
}

fn require_world_mut(
    world: &mut Option<HyperStigmergicMorphogenesis>,
) -> Result<&mut HyperStigmergicMorphogenesis, ApiError> {
    world.as_mut().ok_or(ApiError::WorldNotReady)
}

fn now_ts() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}

fn finite_unit_or(value: f64, fallback: f64) -> f64 {
    if value.is_finite() {
        value.clamp(0.0, 1.0)
    } else {
        fallback
    }
}

async fn read_json_file_capped(path: &StdPath, max_bytes: u64) -> Result<Vec<u8>, StatusCode> {
    let metadata = tokio::fs::symlink_metadata(path)
        .await
        .map_err(|_| StatusCode::NOT_FOUND)?;
    if metadata.file_type().is_symlink() || !metadata.is_file() {
        return Err(StatusCode::BAD_REQUEST);
    }
    if metadata.len() > max_bytes {
        return Err(StatusCode::PAYLOAD_TOO_LARGE);
    }
    let file = tokio::fs::File::open(path)
        .await
        .map_err(|_| StatusCode::NOT_FOUND)?;
    let mut out = Vec::with_capacity(metadata.len() as usize);
    file.take(max_bytes.saturating_add(1))
        .read_to_end(&mut out)
        .await
        .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;
    if out.len() as u64 > max_bytes {
        return Err(StatusCode::PAYLOAD_TOO_LARGE);
    }
    Ok(out)
}

fn constant_time_eq_bytes(a: &[u8], b: &[u8]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    let mut acc = 0u8;
    for (x, y) in a.iter().zip(b.iter()) {
        acc |= x ^ y;
    }
    acc == 0
}

async fn require_api_auth(
    request: Request<axum::body::Body>,
    next: Next,
) -> Result<Response, StatusCode> {
    // Auth is ON by default; set HSM_API_REQUIRE_AUTH=0 to disable (local dev only).
    let require_auth = std::env::var("HSM_API_REQUIRE_AUTH")
        .ok()
        .map(|v| {
            let s = v.trim().to_ascii_lowercase();
            !(s == "0" || s == "false" || s == "no" || s == "off")
        })
        .unwrap_or(true);
    if !require_auth || request.uri().path() == "/api/health" {
        return Ok(next.run(request).await);
    }
    let expected = std::env::var("HSM_API_BEARER_TOKEN")
        .ok()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .ok_or(StatusCode::UNAUTHORIZED)?;
    let token = request
        .headers()
        .get(header::AUTHORIZATION)
        .and_then(|h| h.to_str().ok())
        .and_then(|s| s.strip_prefix("Bearer "))
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .ok_or(StatusCode::UNAUTHORIZED)?;
    if !constant_time_eq_bytes(token.as_bytes(), expected.as_bytes()) {
        return Err(StatusCode::UNAUTHORIZED);
    }
    Ok(next.run(request).await)
}

// ── Router Factory ─────────────────────────────────────────────────────────

/// Build the complete API router with shared state.
pub fn api_router(state: ApiState) -> Router {
    // Honcho sub-router (active only when HonchoApiState is provided)
    let honcho_routes = if let Some(ref hs) = state.honcho {
        Router::new()
            .route("/api/honcho/peers", get(honcho_list_peers))
            .route("/api/honcho/peers/:id", get(honcho_get_peer))
            .route("/api/honcho/peers/:id/context", get(honcho_packed_context))
            .route("/api/honcho/memory", get(honcho_memory_stats))
            .route("/api/honcho/memory/entries", get(honcho_memory_entries))
            .route(
                "/api/honcho/memory/entry/:id",
                delete(honcho_memory_delete_entry),
            )
            .route(
                "/api/honcho/sessions/:id/visibility",
                get(honcho_get_visibility).post(honcho_set_visibility),
            )
            .with_state(hs.clone())
    } else {
        Router::new()
    };

    // Paperclip Intelligence Layer routes: plugin behind the `paperclip-experiments`
    // feature, and active only when intelligence is provided.
    #[cfg(not(feature = "paperclip-experiments"))]
    let paperclip_routes = Router::new();
    #[cfg(feature = "paperclip-experiments")]
    let paperclip_routes = if let Some(ref il) = state.intelligence {
        Router::new()
            .route("/api/paperclip/summary", get(paperclip_summary))
            .route(
                "/api/paperclip/goals",
                get(paperclip_list_goals).post(paperclip_create_goal),
            )
            .route("/api/paperclip/goals/:id", get(paperclip_get_goal))
            .route(
                "/api/paperclip/goals/:id/complete",
                post(paperclip_complete_goal),
            )
            .route(
                "/api/paperclip/capabilities",
                get(paperclip_list_capabilities),
            )
            .route(
                "/api/paperclip/dris",
                get(paperclip_list_dris).post(paperclip_register_dri),
            )
            .route("/api/paperclip/signals", post(paperclip_emit_signal))
            .route(
                "/api/paperclip/template",
                get(paperclip_export_template).post(paperclip_import_template),
            )
            .with_state(il.clone())
    } else {
        Router::new()
    };

    let appliance_routes = appliance::routes().with_state(state.clone());

    Router::new()
        // Health
        .route("/api/health", get(health))
        .route("/api/llm/chat/stream", post(llm_stream::llm_chat_stream))
        // OpenAI v1 passthrough — any OpenAI-compatible client can hit Company OS as a backend
        .merge(openai_v1::router())
        .route("/api/architecture", get(get_architecture))
        .route("/api/governance", get(get_governance))
        .route("/api/approvals/pending", get(list_pending_approvals))
        .route("/api/approvals/decide", post(decide_approval))
        // Beliefs
        .route("/api/beliefs", get(list_beliefs).post(create_belief))
        .route("/api/beliefs/:id", get(get_belief).delete(delete_belief))
        // Skills
        .route("/api/skills", get(list_skills).post(create_skill))
        .route("/api/skills/:id", get(get_skill))
        // Context
        .route("/api/context/rank", post(rank_context))
        // Predictions
        .route("/api/predictions", get(list_predictions))
        .route("/api/predictions/simulate", post(simulate_prediction))
        // Trust
        .route("/api/trust", get(list_trust).put(upsert_trust))
        // Council
        .route("/api/council/decisions", get(list_council_decisions))
        .route("/api/council/propose", post(council_propose))
        // World
        .route("/api/world", get(get_world))
        .route("/api/world/:tick", get(get_world_at_tick))
        .route("/api/world/tick", post(advance_tick))
        .with_state(state)
        .merge(honcho_routes)
        .merge(paperclip_routes)
        .merge(appliance_routes)
        .layer(axum::middleware::from_fn(require_api_auth))
}

// ── Health ─────────────────────────────────────────────────────────────────

/// Cached across calls: `/api/health` is exempt from bearer auth (see
/// `require_api_auth`), so an unauthenticated caller must not be able to
/// force a brand-new Postgres pool (and its connection churn) on every hit.
/// `get_or_try_init` retries on failure and only caches a successful pool, so
/// a DB that later recovers is reflected without a process restart.
static HEALTH_DB_POOL: tokio::sync::OnceCell<sqlx::PgPool> = tokio::sync::OnceCell::const_new();

/// Probe Postgres for `/api/health`. Only ever reports a coarse status to the
/// (unauthenticated) caller — never the raw driver error text, which could
/// leak internal connection details.
async fn health_db_status(db_url: &str) -> String {
    let pool = HEALTH_DB_POOL
        .get_or_try_init(|| async {
            sqlx::postgres::PgPoolOptions::new()
                .max_connections(1)
                .acquire_timeout(Duration::from_secs(3))
                .connect(db_url)
                .await
        })
        .await;
    match pool {
        Ok(pool) => match sqlx::query_scalar::<_, i32>("SELECT 1")
            .fetch_one(pool)
            .await
        {
            Ok(_) => "ok".to_string(),
            Err(_) => "query_failed".to_string(),
        },
        Err(_) => "connect_failed".to_string(),
    }
}

/// Probe an optionally configured Ollama host for `/api/health`. Bounded by
/// an explicit timeout (the bare `reqwest::get` this replaced built a client
/// with no timeout at all, so a blackholed host hung the whole, unauthenticated
/// `/api/health` route indefinitely) and, like `health_db_status`, never
/// surfaces the raw error text to the caller.
async fn ollama_status(ollama_host: &str) -> String {
    let client = match reqwest::Client::builder()
        .timeout(Duration::from_secs(3))
        .build()
    {
        Ok(c) => c,
        Err(_) => return "unreachable".to_string(),
    };
    match client.get(format!("{}/api/tags", ollama_host)).send().await {
        Ok(resp) => {
            if resp.status().is_success() {
                "ok".to_string()
            } else {
                format!("http_{}", resp.status().as_u16())
            }
        }
        Err(_) => "unreachable".to_string(),
    }
}

async fn health() -> Json<HealthResponse> {
    let mut checks = Vec::new();

    // Check Postgres (if Company OS database URL is set)
    if let Ok(db_url) = std::env::var("HSM_COMPANY_OS_DATABASE_URL") {
        let status = if db_url.is_empty() {
            "not_configured".to_string()
        } else {
            health_db_status(&db_url).await
        };
        checks.push(DependencyCheck {
            name: "postgres".to_string(),
            status,
        });
    }

    // Check Ollama — optional dependency, so only probe (and let it affect the
    // aggregate status below) when a deployment has actually configured it;
    // otherwise an install that never runs Ollama would always read "degraded".
    if let Ok(ollama_host) = std::env::var("OLLAMA_HOST") {
        checks.push(DependencyCheck {
            name: "ollama".to_string(),
            status: ollama_status(&ollama_host).await,
        });
    }

    let all_ok = checks.iter().all(|c| c.status == "ok");
    Json(HealthResponse {
        status: if all_ok { "ok" } else { "degraded" }.to_string(),
        version: env!("CARGO_PKG_VERSION").to_string(),
        checks,
    })
}

#[derive(Serialize)]
pub struct ArchitectureApiResponse {
    pub blueprint: ArchitectureBlueprint,
    pub runtime: Option<WorldArchitectureRuntime>,
}

async fn get_architecture(State(state): State<ApiState>) -> Json<ArchitectureApiResponse> {
    let guard = state.inner.read().await;
    let runtime = guard.world.as_ref().map(|w| w.architecture_stats());
    Json(ArchitectureApiResponse {
        blueprint: embedded_blueprint(),
        runtime,
    })
}

/// Short RACI summary for belief sources, supervision, federation, tools, and model changes.
///
/// Advisory reference text served by `/api/governance` — NOT the operative
/// Company OS governance path (see `EffectClass`/`ApprovalMode`,
/// `OperatorDisposition`, the HITL scheduler, and the worker kill switch).
const RACI_SUMMARY: &str = r#"HSM-II governance defaults (adapt per org):
- Belief sources: Researcher/owner (A) approves automated sources above org thresholds; Operator (R) runs ingestion; Audit (C) reviews quarterly.
- Supervision-loop weights / exploration: ML/Platform (A); Runtime (R); Security (C) on autonomy increases.
- Federation trust edges: Security (A) for peer onboarding; SRE (R) for partition behavior; Legal (C) for data scope.
- Tool deployment & allowlists: Security (A); Dev (R); SRE (C) for prod.
- Model upgrades: Model owner (A); Infra (R); Compliance (C).
"#;

/// Incident response outline when coherence optima diverge from task success or state forks.
const INCIDENT_PLAYBOOK: &str = r#"1. Freeze mutations: set HSM_FREEZE_MUTATIONS=1 (operator) or stop supervision ticks.
2. Snapshot world + decision_log for audit; note tick_count and schema format_version.
3. Resolve narrative conflicts via explicit supersedes_belief_id / owner_namespace rules — avoid silent merges.
4. Roll back to last known-good embedded snapshot if integrity checks fail.
5. Post-mortem: compare held-out task metrics vs internal coherence; adjust GuardrailWeights and exploration epsilon.
"#;

/// Federation operator expectations (conflict + partition).
const FEDERATION_OPERATIONS: &str = r#"Trust edges are scoped grants — not blanket write access. Under partition, prefer read-only degrade until quorum-based merge; document merge strategy per artifact type (beliefs vs edges)."#;

async fn get_governance() -> Json<GovernanceBundle> {
    Json(GovernanceBundle {
        raci_summary: RACI_SUMMARY.to_string(),
        incident_playbook: INCIDENT_PLAYBOOK.to_string(),
        federation_operations: FEDERATION_OPERATIONS.to_string(),
    })
}

async fn list_pending_approvals() -> ApiResult<Vec<PendingApproval>> {
    let svc = ApprovalService::from_env();
    let pending = svc
        .list_pending()
        .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;
    Ok(Json(pending))
}

async fn decide_approval(
    Json(req): Json<ApprovalDecisionRequest>,
) -> ApiResult<ApprovalDecisionResponse> {
    let outcome = match req.outcome.to_ascii_lowercase().as_str() {
        "allow" => ApprovalOutcome::Allow,
        "deny" => ApprovalOutcome::Deny,
        _ => {
            return Err(ApiError::BadRequest(
                "outcome must be `allow` or `deny`".into(),
            ))
        }
    };
    // The API currently has one shared bearer token, so a caller-supplied
    // actor is not authenticated identity and must not enter the audit record.
    let actor = "shared_api_bearer";
    let svc = ApprovalService::from_env();
    // `ApprovalService::decide` writes a permanent, global allow/deny rule for
    // `key` unconditionally — it does not check whether `key` was ever
    // actually pending. Gate that here so a caller can't pre-author a
    // standing rule for a key that never asked for approval.
    let is_pending = svc
        .list_pending()
        .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?
        .iter()
        .any(|p| p.key == req.key);
    if !is_pending {
        return Err(ApiError::NotFound(format!(
            "approval key `{}` is not pending",
            req.key
        )));
    }
    svc.decide(&req.key, outcome.clone(), &actor)
        .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;
    Ok(Json(ApprovalDecisionResponse {
        ok: true,
        key: req.key,
        outcome: match outcome {
            ApprovalOutcome::Allow => "allow".to_string(),
            ApprovalOutcome::Deny => "deny".to_string(),
        },
    }))
}

// ── Beliefs ────────────────────────────────────────────────────────────────

async fn list_beliefs(State(state): State<ApiState>) -> ApiResult<Vec<Belief>> {
    let guard = state.inner.read().await;
    let world = require_world(&guard.world)?;
    Ok(Json(world.beliefs.clone()))
}

async fn get_belief(State(state): State<ApiState>, Path(id): Path<usize>) -> ApiResult<Belief> {
    let guard = state.inner.read().await;
    let world = require_world(&guard.world)?;
    world
        .beliefs
        .iter()
        .find(|b| b.id == id)
        .cloned()
        .map(Json)
        .ok_or_else(|| ApiError::NotFound(format!("Belief {} not found", id)))
}

async fn create_belief(
    State(state): State<ApiState>,
    Json(req): Json<CreateBeliefRequest>,
) -> ApiResult<CreateBeliefResponse> {
    {
        let mut lim = state.belief_post_limiter.lock().await;
        if !lim.check(state.max_belief_posts_per_sec) {
            return Err(ApiError::RateLimited);
        }
    }

    let mut guard = state.inner.write().await;
    let world = require_world_mut(&mut guard.world)?;

    let id = world.add_belief_with_extras(
        &req.content,
        finite_unit_or(req.confidence, default_confidence()),
        BeliefSource::UserProvided,
        AddBeliefExtras {
            owner_namespace: req.owner_namespace,
            supersedes_belief_id: req.supersedes_belief_id,
            evidence_belief_ids: req.evidence_belief_ids,
            human_committed: req.human_committed,
            supporting_evidence: req.supporting_evidence,
        },
    );
    Ok(Json(CreateBeliefResponse { id }))
}

async fn delete_belief(
    State(state): State<ApiState>,
    Path(id): Path<usize>,
) -> Result<StatusCode, ApiError> {
    let mut guard = state.inner.write().await;
    let world = require_world_mut(&mut guard.world)?;

    let before = world.beliefs.len();
    world.beliefs.retain(|b| b.id != id);
    if world.beliefs.len() < before {
        Ok(StatusCode::NO_CONTENT)
    } else {
        Err(ApiError::NotFound(format!("Belief {} not found", id)))
    }
}

// ── Skills ─────────────────────────────────────────────────────────────────

async fn list_skills(State(state): State<ApiState>) -> ApiResult<Vec<SkillSummary>> {
    let guard = state.inner.read().await;
    let world = require_world(&guard.world)?;
    let summaries: Vec<SkillSummary> = world
        .skill_bank
        .general_skills
        .iter()
        .map(|s| SkillSummary {
            id: s.id.clone(),
            title: s.title.clone(),
            principle: s.principle.clone(),
            confidence: finite_unit_or(s.confidence, 0.5),
            usage_count: s.usage_count,
        })
        .collect();
    Ok(Json(summaries))
}

async fn get_skill(State(state): State<ApiState>, Path(id): Path<String>) -> ApiResult<Skill> {
    let guard = state.inner.read().await;
    let world = require_world(&guard.world)?;
    world
        .skill_bank
        .general_skills
        .iter()
        .find(|s| s.id == id)
        .cloned()
        .map(Json)
        .ok_or_else(|| ApiError::NotFound(format!("Skill {} not found", id)))
}

async fn create_skill(
    State(state): State<ApiState>,
    Json(mut skill): Json<Skill>,
) -> ApiResult<Skill> {
    let mut guard = state.inner.write().await;
    let world = require_world_mut(&mut guard.world)?;
    skill.confidence = finite_unit_or(skill.confidence, 0.5);
    let returned = skill.clone();
    world.skill_bank.general_skills.push(skill);
    Ok(Json(returned))
}

// ── Context Ranking ────────────────────────────────────────────────────────

async fn rank_context(
    State(state): State<ApiState>,
    Json(req): Json<RankRequest>,
) -> ApiResult<Vec<RankedItem>> {
    let guard = state.inner.read().await;
    let world = require_world(&guard.world)?;

    // Simple text-similarity ranking over beliefs using Jaccard keyword overlap.
    let query_lower = req.query.to_lowercase();
    let query_words: std::collections::HashSet<&str> = query_lower.split_whitespace().collect();

    let mut scored: Vec<RankedItem> = world
        .beliefs
        .iter()
        .map(|b| {
            let content_lower = b.content.to_lowercase();
            let content_words: std::collections::HashSet<_> =
                content_lower.split_whitespace().collect();
            let intersection = query_words
                .iter()
                .filter(|w| content_words.contains(*w))
                .count() as f64;
            let union = (query_words.len() + content_words.len()) as f64 - intersection;
            let relevance = if union > 0.0 {
                (intersection / union) * finite_unit_or(b.confidence, 0.0)
            } else {
                0.0
            };
            RankedItem {
                id: b.id,
                content: b.content.clone(),
                relevance,
            }
        })
        .collect();

    scored.sort_by(|a, b| {
        b.relevance
            .partial_cmp(&a.relevance)
            .unwrap_or(std::cmp::Ordering::Equal)
    });
    scored.truncate(req.top_k);
    Ok(Json(scored))
}

// ── Predictions ────────────────────────────────────────────────────────────

async fn list_predictions(State(state): State<ApiState>) -> ApiResult<Vec<PredictionReport>> {
    let guard = state.inner.read().await;
    Ok(Json(guard.prediction_reports.clone()))
}

async fn simulate_prediction(
    State(state): State<ApiState>,
    Json(req): Json<SimulateRequest>,
) -> ApiResult<PredictionReport> {
    // Verify the world is available before running the simulation.
    {
        let guard = state.inner.read().await;
        require_world(&guard.world)?;
    }

    let simulator = ScenarioSimulator::new(ScenarioSimulatorConfig::default());
    let variables = if req.variables.is_empty() {
        None
    } else {
        Some(req.variables.as_slice())
    };

    let report = simulator
        .simulate(&req.topic, &req.seeds, variables)
        .await
        .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e))?;

    // Persist the report in memory.
    {
        let mut guard = state.inner.write().await;
        guard.prediction_reports.push(report.clone());
    }

    Ok(Json(report))
}

// ── Trust ──────────────────────────────────────────────────────────────────

async fn list_trust(State(state): State<ApiState>) -> ApiResult<Vec<TrustEdgeResponse>> {
    let guard = state.inner.read().await;

    let edges: Vec<TrustEdgeResponse> = match &guard.meta_graph {
        Some(mg) => mg
            .trust_graph
            .edges
            .iter()
            .map(|((from, to), edge)| TrustEdgeResponse {
                from_system: from.clone(),
                to_system: to.clone(),
                score: edge.score,
                successful_imports: edge.successful_imports,
                failed_imports: edge.failed_imports,
                last_interaction: edge.last_interaction,
            })
            .collect(),
        None => Vec::new(),
    };

    Ok(Json(edges))
}

async fn upsert_trust(
    State(state): State<ApiState>,
    Json(req): Json<UpsertTrustRequest>,
) -> ApiResult<TrustEdgeResponse> {
    let mut guard = state.inner.write().await;

    let mg = guard.meta_graph.as_mut().ok_or((
        StatusCode::SERVICE_UNAVAILABLE,
        "Federation meta-graph not initialized".to_string(),
    ))?;

    let from = req.from_system.clone();
    let to = req.to_system.clone();
    let ts = now_ts();

    let edge = mg
        .trust_graph
        .edges
        .entry((from.clone(), to.clone()))
        .or_insert_with(|| TrustEdge {
            score: 0.0,
            successful_imports: 0,
            failed_imports: 0,
            last_interaction: ts,
        });

    edge.score = finite_unit_or(req.score, 0.0);
    edge.last_interaction = ts;

    let resp = TrustEdgeResponse {
        from_system: from,
        to_system: to,
        score: edge.score,
        successful_imports: edge.successful_imports,
        failed_imports: edge.failed_imports,
        last_interaction: edge.last_interaction,
    };

    Ok(Json(resp))
}

// ── Council ────────────────────────────────────────────────────────────────

async fn list_council_decisions(State(state): State<ApiState>) -> ApiResult<Vec<CouncilDecision>> {
    let guard = state.inner.read().await;
    Ok(Json(guard.council_decisions.clone()))
}

/// Council size used by the personal agent's council path
/// (`src/personal/enhanced_agent.rs`, `process_with_council`).
const COUNCIL_SEATS: usize = 5;

fn council_members_from_world(world: &HyperStigmergicMorphogenesis) -> Vec<CouncilMember> {
    let coherence = world.global_coherence();
    world
        .agents
        .iter()
        .take(COUNCIL_SEATS)
        .map(|agent| CouncilMember {
            agent_id: agent.id,
            role: agent.role,
            expertise_score: agent.calculate_jw(coherence, 3),
            participation_weight: 1.0,
        })
        .collect()
}

async fn council_propose(
    State(state): State<ApiState>,
    Json(req): Json<ProposeRequest>,
) -> ApiResult<ProposeResponse> {
    let proposal_id = uuid::Uuid::new_v4().to_string();
    let mut proposal = Proposal::new(&proposal_id, &req.title, &req.description, req.proposer_id);
    proposal.complexity = finite_unit_or(req.complexity, default_complexity());
    proposal.urgency = finite_unit_or(req.urgency, default_urgency());

    // Seat the council from the live world and attach its stigmergic context,
    // then release the lock before deliberating.
    let members = {
        let guard = state.inner.read().await;
        let world = require_world(&guard.world)?;
        world.enrich_council_proposal(&mut proposal);
        council_members_from_world(world)
    };
    if members.is_empty() {
        return Err((
            StatusCode::SERVICE_UNAVAILABLE,
            "World has no agents to seat a council".to_string(),
        )
            .into());
    }

    // Deliberate in-process. LLM deliberation is excluded: its Ollama calls
    // have no timeout by default, and this request waits for the decision.
    let factory = CouncilFactory::new(ModeConfig {
        llm_deliberation_enabled: false,
        ..ModeConfig::default()
    });
    let mut council = factory.create_council(&proposal, members)?;
    let decision = council.evaluate().await?;

    // Record the decision where `GET /api/council/decisions` serves it.
    {
        let mut guard = state.inner.write().await;
        guard.council_decisions.push(decision.clone());
    }

    let outcome = match &decision.decision {
        Decision::Approve => "approve".to_string(),
        Decision::Reject => "reject".to_string(),
        Decision::Amend { .. } => "amend".to_string(),
        Decision::Defer { reason } => format!("defer ({reason})"),
    };
    Ok(Json(ProposeResponse {
        proposal_id,
        accepted: true,
        message: format!("Council ({:?}) decided: {outcome}", decision.mode_used),
        decision,
    }))
}

// ── World ──────────────────────────────────────────────────────────────────

async fn get_world(State(state): State<ApiState>) -> ApiResult<WorldSnapshot> {
    let guard = state.inner.read().await;
    let world = require_world(&guard.world)?;
    Ok(Json(WorldSnapshot::from(world)))
}

async fn get_world_at_tick(
    State(state): State<ApiState>,
    Path(tick): Path<u64>,
) -> ApiResult<WorldSnapshot> {
    let guard = state.inner.read().await;
    let world = require_world(&guard.world)?;

    // Only the current snapshot is held in memory.
    if world.tick_count == tick {
        Ok(Json(WorldSnapshot::from(world)))
    } else {
        Err(ApiError::NotFound(format!(
            "Snapshot at tick {} not available (current tick: {})",
            tick, world.tick_count
        )))
    }
}

async fn advance_tick(State(state): State<ApiState>) -> ApiResult<WorldSnapshot> {
    let mut guard = state.inner.write().await;
    let world = require_world_mut(&mut guard.world)?;

    world.tick();

    Ok(Json(WorldSnapshot::from(&*world)))
}

// ── Honcho handlers ────────────────────────────────────────────────────────

use axum::extract::Query as AxumQuery;

#[derive(Serialize)]
struct PeerListResponse {
    peers: Vec<serde_json::Value>,
    total: usize,
}

/// `GET /api/honcho/peers` — list all peers for which a representation exists.
async fn honcho_list_peers(
    State(hs): State<HonchoApiState>,
) -> Result<Json<PeerListResponse>, StatusCode> {
    let peers_dir = hs.honcho_home.join("peers");
    let mut peers = Vec::new();

    if let Ok(mut dir) = tokio::fs::read_dir(&peers_dir).await {
        while let Ok(Some(entry)) = dir.next_entry().await {
            if entry.path().extension().and_then(|e| e.to_str()) == Some("json") {
                if let Ok(raw) =
                    read_json_file_capped(&entry.path(), MAX_HONCHO_PEER_JSON_BYTES).await
                {
                    if let Ok(v) = serde_json::from_slice::<serde_json::Value>(&raw) {
                        peers.push(v);
                    }
                }
            }
        }
    }

    let total = peers.len();
    Ok(Json(PeerListResponse { peers, total }))
}

/// `GET /api/honcho/peers/:id` — get the full `UserRepresentation` for a peer.
async fn honcho_get_peer(
    State(hs): State<HonchoApiState>,
    Path(peer_id): Path<String>,
) -> Result<Json<serde_json::Value>, StatusCode> {
    use crate::plugins::memory::honcho::user_representation::UserRepresentation;
    let path = UserRepresentation::file_path(&hs.honcho_home, &peer_id);
    let repr = match read_json_file_capped(&path, MAX_HONCHO_PEER_JSON_BYTES).await {
        Ok(raw) => serde_json::from_slice::<UserRepresentation>(&raw)
            .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?,
        Err(StatusCode::NOT_FOUND) => UserRepresentation::empty(peer_id),
        Err(status) => return Err(status),
    };
    Ok(Json(serde_json::to_value(repr).unwrap_or_default()))
}

#[derive(Deserialize)]
struct PackedContextQuery {
    #[serde(default = "default_context_budget")]
    budget: usize,
}

fn default_context_budget() -> usize {
    4096
}

/// `GET /api/honcho/peers/:id/context?budget=N` — token-budget-aware packed context.
async fn honcho_packed_context(
    State(hs): State<HonchoApiState>,
    Path(peer_id): Path<String>,
    AxumQuery(q): AxumQuery<PackedContextQuery>,
) -> Result<Json<serde_json::Value>, StatusCode> {
    use crate::plugins::memory::honcho::context_packer::{ContextBudget, PackedContextBuilder};
    use crate::plugins::memory::honcho::user_representation::UserRepresentation;

    let path = UserRepresentation::file_path(&hs.honcho_home, &peer_id);
    let repr = match read_json_file_capped(&path, MAX_HONCHO_PEER_JSON_BYTES).await {
        Ok(raw) => serde_json::from_slice::<UserRepresentation>(&raw)
            .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?,
        Err(StatusCode::NOT_FOUND) => UserRepresentation::empty(peer_id),
        Err(status) => return Err(status),
    };

    let packed = PackedContextBuilder::new(ContextBudget::from_total(
        q.budget.clamp(256, MAX_HONCHO_CONTEXT_BUDGET),
    ))
    .with_peer_representation(repr)
    .build();

    Ok(Json(serde_json::to_value(packed).unwrap_or_default()))
}

#[derive(Serialize)]
struct HonchoMemoryStatsResponse {
    entity_summaries: usize,
    total_entries: usize,
    beliefs: usize,
    experiences: usize,
}

/// `GET /api/honcho/memory` — stats on the Honcho HybridMemory store.
async fn honcho_memory_stats(State(hs): State<HonchoApiState>) -> Json<HonchoMemoryStatsResponse> {
    let mem = hs.hybrid_memory.read().await;
    let stats = &mem.stats;
    Json(HonchoMemoryStatsResponse {
        entity_summaries: stats.entity_summaries,
        total_entries: stats.total_entries,
        beliefs: stats.beliefs,
        experiences: stats.experiences,
    })
}

#[derive(Deserialize)]
struct HonchoMemoryEntriesQuery {
    #[serde(default = "default_honcho_memory_limit")]
    limit: usize,
}

fn default_honcho_memory_limit() -> usize {
    200
}

/// `GET /api/honcho/memory/entries?limit=N` — recent hybrid-memory rows (Honcho + agent), no embeddings.
async fn honcho_memory_entries(
    State(hs): State<HonchoApiState>,
    AxumQuery(q): AxumQuery<HonchoMemoryEntriesQuery>,
) -> Json<Vec<crate::memory::MemoryEntryPreview>> {
    let mem = hs.hybrid_memory.read().await;
    let lim = q.limit.clamp(1, 2000);
    Json(mem.list_entries_preview(lim))
}

/// `DELETE /api/honcho/memory/entry/:id` — remove one memory row by id.
async fn honcho_memory_delete_entry(
    State(hs): State<HonchoApiState>,
    Path(id): Path<usize>,
) -> StatusCode {
    let mut mem = hs.hybrid_memory.write().await;
    if mem.remove_entry_by_id(id) {
        StatusCode::NO_CONTENT
    } else {
        StatusCode::NOT_FOUND
    }
}

/// `GET /api/honcho/sessions/:id/visibility` — get the session visibility config.
async fn honcho_get_visibility(
    State(hs): State<HonchoApiState>,
    Path(session_id): Path<String>,
) -> Result<Json<serde_json::Value>, StatusCode> {
    use crate::plugins::memory::honcho::session_visibility::SessionVisibility;
    match SessionVisibility::load(&hs.honcho_home, &session_id).await {
        Ok(Some(vis)) => Ok(Json(serde_json::to_value(vis).unwrap_or_default())),
        Ok(None) => Err(StatusCode::NOT_FOUND),
        Err(_) => Err(StatusCode::INTERNAL_SERVER_ERROR),
    }
}

#[derive(Deserialize)]
struct SetVisibilityRequest {
    participants: Vec<String>,
    /// Map of observer_id → list of sender_ids they can see.
    #[serde(default)]
    restrictions: std::collections::HashMap<String, Vec<String>>,
}

/// `POST /api/honcho/sessions/:id/visibility` — create/update session visibility.
async fn honcho_set_visibility(
    State(hs): State<HonchoApiState>,
    Path(session_id): Path<String>,
    Json(req): Json<SetVisibilityRequest>,
) -> Result<Json<serde_json::Value>, StatusCode> {
    use crate::plugins::memory::honcho::session_visibility::SessionVisibility;

    let mut vis = SessionVisibility::new_open(session_id, req.participants);
    for (observer, senders) in req.restrictions {
        vis.matrix.restrict(observer, senders);
    }
    vis.save(&hs.honcho_home)
        .await
        .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;
    Ok(Json(serde_json::to_value(&vis).unwrap_or_default()))
}

// ── Paperclip Intelligence Layer handlers ─────────────────────────────────
// Plugin surface: every item below is compiled only with `paperclip-experiments`.

#[cfg(feature = "paperclip-experiments")]
type IntelligenceState = Arc<tokio::sync::Mutex<crate::paperclip::IntelligenceLayer>>;

/// `GET /api/paperclip/summary` — dashboard overview.
#[cfg(feature = "paperclip-experiments")]
async fn paperclip_summary(State(il): State<IntelligenceState>) -> Json<serde_json::Value> {
    let layer = il.lock().await;
    Json(layer.summary())
}

/// `GET /api/paperclip/goals` — list all goals.
#[cfg(feature = "paperclip-experiments")]
async fn paperclip_list_goals(State(il): State<IntelligenceState>) -> Json<serde_json::Value> {
    let layer = il.lock().await;
    let goals: Vec<_> = layer.list_goals();
    Json(serde_json::to_value(goals).unwrap_or_default())
}

#[cfg(feature = "paperclip-experiments")]
#[derive(Deserialize)]
struct CreateGoalRequest {
    title: String,
    #[serde(default)]
    description: String,
    #[serde(default)]
    priority: Option<String>,
    #[serde(default)]
    required_capabilities: Vec<String>,
    #[serde(default)]
    assignee_ref: Option<String>,
    #[serde(default)]
    assignee_type: Option<String>, // "ic", "dri", "player_coach"
    #[serde(default)]
    assignee_domain: Option<String>,
    #[serde(default)]
    tags: Vec<String>,
}

/// `POST /api/paperclip/goals` — create a new goal.
#[cfg(feature = "paperclip-experiments")]
async fn paperclip_create_goal(
    State(il): State<IntelligenceState>,
    Json(req): Json<CreateGoalRequest>,
) -> Result<Json<serde_json::Value>, StatusCode> {
    use crate::paperclip::goal::*;

    let priority = match req.priority.as_deref() {
        Some("low") => GoalPriority::Low,
        Some("high") => GoalPriority::High,
        Some("critical") => GoalPriority::Critical,
        _ => GoalPriority::Medium,
    };

    let assignee = match (req.assignee_ref.as_deref(), req.assignee_type.as_deref()) {
        (Some(r), Some("ic")) => GoalAssignee::Ic {
            agent_ref: r.to_string(),
            capability_id: req
                .required_capabilities
                .first()
                .cloned()
                .unwrap_or_default(),
        },
        (Some(r), Some("dri")) => GoalAssignee::Dri {
            agent_ref: r.to_string(),
            domain: req.assignee_domain.clone().unwrap_or_default(),
        },
        (Some(r), Some("player_coach")) => GoalAssignee::PlayerCoach {
            agent_ref: r.to_string(),
            mentee_refs: Vec::new(),
        },
        _ => GoalAssignee::Unassigned,
    };

    let mut goal = Goal::new(uuid::Uuid::new_v4().to_string(), req.title)
        .with_description(req.description)
        .with_priority(priority)
        .with_assignee(assignee)
        .with_capabilities(req.required_capabilities);
    goal.tags = req.tags;

    let mut layer = il.lock().await;
    let id = layer.add_goal(goal);

    Ok(Json(serde_json::json!({ "id": id })))
}

/// `GET /api/paperclip/goals/:id` — get a single goal.
#[cfg(feature = "paperclip-experiments")]
async fn paperclip_get_goal(
    State(il): State<IntelligenceState>,
    Path(id): Path<String>,
) -> Result<Json<serde_json::Value>, StatusCode> {
    let layer = il.lock().await;
    layer
        .get_goal(&id)
        .map(|g| Json(serde_json::to_value(g).unwrap_or_default()))
        .ok_or(StatusCode::NOT_FOUND)
}

/// `POST /api/paperclip/goals/:id/complete` — mark a goal as done.
#[cfg(feature = "paperclip-experiments")]
async fn paperclip_complete_goal(
    State(il): State<IntelligenceState>,
    Path(id): Path<String>,
) -> Result<StatusCode, StatusCode> {
    let mut layer = il.lock().await;
    if layer.get_goal(&id).is_some() {
        layer.complete_goal(&id);
        Ok(StatusCode::OK)
    } else {
        Err(StatusCode::NOT_FOUND)
    }
}

/// `GET /api/paperclip/capabilities` — list all capabilities with health.
#[cfg(feature = "paperclip-experiments")]
async fn paperclip_list_capabilities(
    State(il): State<IntelligenceState>,
) -> Json<serde_json::Value> {
    let layer = il.lock().await;
    let caps: Vec<_> = layer.capabilities.all().collect();
    Json(serde_json::json!({
        "capabilities": serde_json::to_value(caps).unwrap_or_default(),
        "overall_health": layer.capabilities.health(),
    }))
}

/// `GET /api/paperclip/dris` — list all DRIs.
#[cfg(feature = "paperclip-experiments")]
async fn paperclip_list_dris(State(il): State<IntelligenceState>) -> Json<serde_json::Value> {
    let layer = il.lock().await;
    let dris: Vec<_> = layer.dri_registry.all().collect();
    Json(serde_json::to_value(dris).unwrap_or_default())
}

#[cfg(feature = "paperclip-experiments")]
#[derive(Deserialize)]
struct RegisterDriRequest {
    id: String,
    name: String,
    agent_ref: String,
    domains: Vec<String>,
}

/// `POST /api/paperclip/dris` — register a new DRI.
#[cfg(feature = "paperclip-experiments")]
async fn paperclip_register_dri(
    State(il): State<IntelligenceState>,
    Json(req): Json<RegisterDriRequest>,
) -> Json<serde_json::Value> {
    use crate::paperclip::dri::DriEntry;

    let entry = DriEntry::new(req.id.clone(), req.name, req.agent_ref).with_domains(req.domains);

    let mut layer = il.lock().await;
    layer.dri_registry.register(entry);

    Json(serde_json::json!({ "id": req.id, "registered": true }))
}

#[cfg(feature = "paperclip-experiments")]
#[derive(Deserialize)]
struct EmitSignalRequest {
    kind: String,
    description: String,
    #[serde(default = "default_severity")]
    severity: f64,
    #[serde(default)]
    metadata: std::collections::HashMap<String, serde_json::Value>,
}

#[cfg(feature = "paperclip-experiments")]
fn default_severity() -> f64 {
    0.5
}

/// `POST /api/paperclip/signals` — emit a signal into the Intelligence Layer.
#[cfg(feature = "paperclip-experiments")]
async fn paperclip_emit_signal(
    State(il): State<IntelligenceState>,
    Json(req): Json<EmitSignalRequest>,
) -> Json<serde_json::Value> {
    use crate::paperclip::intelligence::{Signal, SignalKind};

    let kind = match req.kind.as_str() {
        "external" => SignalKind::ExternalSignal {
            category: req
                .metadata
                .get("category")
                .and_then(|v| v.as_str())
                .unwrap_or("unknown")
                .to_string(),
        },
        "custom" => SignalKind::Custom {
            label: req.description.clone(),
        },
        other => SignalKind::Custom {
            label: other.to_string(),
        },
    };

    let signal = Signal {
        id: uuid::Uuid::new_v4().to_string(),
        kind,
        source: "api".into(),
        description: req.description,
        severity: finite_unit_or(req.severity, default_severity()),
        timestamp: now_ts(),
        metadata: req.metadata,
    };

    let signal_id = signal.id.clone();
    let mut layer = il.lock().await;
    layer.emit_signal(signal);

    Json(serde_json::json!({ "signal_id": signal_id, "queued": true }))
}

/// `GET /api/paperclip/template` — export the live Intelligence Layer as a company template.
#[cfg(feature = "paperclip-experiments")]
async fn paperclip_export_template(State(il): State<IntelligenceState>) -> Json<serde_json::Value> {
    let layer = il.lock().await;
    let template = crate::paperclip::template::CompanyTemplate::from_intelligence_layer(&layer);
    Json(serde_json::to_value(template).unwrap_or_default())
}

/// `POST /api/paperclip/template` — import a company template.
#[cfg(feature = "paperclip-experiments")]
async fn paperclip_import_template(
    State(il): State<IntelligenceState>,
    Json(template): Json<crate::paperclip::template::CompanyTemplate>,
) -> Json<serde_json::Value> {
    let mut layer = il.lock().await;
    template.apply_to(&mut layer);
    Json(serde_json::json!({
        "imported": true,
        "capabilities": layer.capabilities.len(),
        "dris": layer.dri_registry.len(),
        "goals": layer.list_goals().len(),
    }))
}

// ── Tests ──────────────────────────────────────────────────────────────────

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_health_response_serialization() {
        let resp = HealthResponse {
            status: "ok".to_string(),
            version: "0.1.0".to_string(),
            checks: vec![],
        };
        let json = serde_json::to_string(&resp).unwrap();
        assert!(json.contains("\"status\":\"ok\""));
        assert!(json.contains("\"version\":\"0.1.0\""));
        // Empty checks should be omitted from JSON
        assert!(!json.contains("\"checks\""));
    }

    #[test]
    fn test_shared_state_default() {
        let state = SharedState::new();
        assert!(state.world.is_none());
        assert!(state.meta_graph.is_none());
        assert!(state.council_decisions.is_empty());
        assert!(state.prediction_reports.is_empty());
    }

    #[test]
    fn test_api_state_clone() {
        let state = ApiState::new(SharedState::new());
        let cloned = state.clone();
        assert!(Arc::ptr_eq(&state.inner, &cloned.inner));
    }

    #[test]
    fn test_belief_post_limiter_enforces_window() {
        let mut limiter = BeliefPostLimiter::default();
        assert!(limiter.check(2));
        assert!(limiter.check(2));
        assert!(!limiter.check(2));
    }

    fn propose_request() -> ProposeRequest {
        ProposeRequest {
            title: "Log format cleanup".to_string(),
            description: "routine update to the log format".to_string(),
            proposer_id: 0,
            complexity: 0.2,
            urgency: 0.3,
        }
    }

    #[tokio::test]
    async fn council_propose_records_the_decision_it_reports() {
        let world = HyperStigmergicMorphogenesis::new(4);
        let state = ApiState::new(SharedState::with_world(world));
        let Json(resp) = council_propose(State(state.clone()), Json(propose_request()))
            .await
            .expect("a mounted world must deliberate the proposal");
        assert!(resp.accepted);
        assert_eq!(
            resp.decision.proposal_id, resp.proposal_id,
            "the reported decision must be for this proposal"
        );
        assert!(
            !resp.decision.participating_agents.is_empty(),
            "the council must be seated from world agents"
        );
        let Json(decisions) = list_council_decisions(State(state))
            .await
            .expect("list council decisions");
        assert_eq!(
            decisions
                .iter()
                .map(|decision| decision.proposal_id.as_str())
                .collect::<Vec<_>>(),
            vec![resp.proposal_id.as_str()],
            "an accepted proposal must be recorded for GET /api/council/decisions"
        );
    }

    #[tokio::test]
    async fn council_propose_without_world_is_refused_and_records_nothing() {
        let state = ApiState::new(SharedState::new());
        let result = council_propose(State(state.clone()), Json(propose_request())).await;
        assert!(
            matches!(result, Err(ApiError::WorldNotReady)),
            "no world means no council to deliberate"
        );
        assert!(state.inner.read().await.council_decisions.is_empty());
    }

    #[test]
    fn test_governance_bundle_serialization() {
        let g = GovernanceBundle {
            raci_summary: "r".into(),
            incident_playbook: "i".into(),
            federation_operations: "f".into(),
        };
        let json = serde_json::to_string(&g).unwrap();
        assert!(json.contains("\"raci_summary\""));
        assert!(json.contains("\"incident_playbook\""));
        assert!(json.contains("\"federation_operations\""));
    }
}
