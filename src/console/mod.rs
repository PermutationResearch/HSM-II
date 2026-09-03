//! Lightweight HTTP API for the company console dashboard (trail, memory listing, graph, search, autoDream, email paste).

use axum::{
    body::Body,
    extract::{DefaultBodyLimit, Query, State},
    http::{Method, Request, StatusCode},
    middleware::{from_fn_with_state, Next},
    response::{Html, IntoResponse, Response},
    routing::{get, post},
    Json, Router,
};
use serde::Deserialize;
use serde_json::{json, Map, Value};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{
    atomic::{AtomicBool, Ordering},
    Arc,
};
use tokio::sync::{Notify, Semaphore};
#[cfg(feature = "paperclip-experiments")]
use tokio::sync::Mutex;
use tower_http::cors::CorsLayer;

use crate::architecture_blueprint::embedded_blueprint;
use crate::harness::{
    run_anti_sycophancy_loop, run_council_socratic_with_anti_sycophancy, AntiSycophancyConfig,
};
use crate::llm::client::LlmClient;
use crate::personal::agent_memory_pipeline::list_memory_markdown_files;
use crate::personal::autodream;
use sqlx::PgPool;

const EMAIL_DRAFT_MAX_BYTES: usize = 256 * 1024;
const ANTI_SYC_MAX_BYTES: usize = 512 * 1024;
const COUNCIL_SOCRATIC_MAX_BYTES: usize = 256 * 1024;

#[derive(Clone, Default)]
pub struct RuntimeShutdown {
    requested: Arc<AtomicBool>,
    notify: Arc<Notify>,
}

impl RuntimeShutdown {
    pub fn request(&self) -> bool {
        let first = !self.requested.swap(true, Ordering::AcqRel);
        if first {
            self.notify.notify_waiters();
        }
        first
    }

    pub fn is_requested(&self) -> bool {
        self.requested.load(Ordering::Acquire)
    }

    pub async fn cancelled(&self) {
        let notified = self.notify.notified();
        if self.is_requested() {
            return;
        }
        notified.await;
    }
}

#[cfg(test)]
mod runtime_shutdown_tests {
    use super::*;
    use axum::routing::get;
    use tower::ServiceExt;

    #[tokio::test]
    async fn harness_constitution_shutdown_interrupts_an_active_request_future() {
        let state = ConsoleState::new(std::path::PathBuf::from("/tmp/hsm-shutdown-test"), None);
        let shutdown = state.runtime_shutdown.clone();
        let app = Router::new()
            .route(
                "/slow",
                get(|| async {
                    tokio::time::sleep(std::time::Duration::from_secs(30)).await;
                    "too late"
                }),
            )
            .layer(from_fn_with_state(
                state.clone(),
                interrupt_on_runtime_shutdown,
            ))
            .with_state(state);
        let request = tokio::spawn(async move {
            app.oneshot(Request::builder().uri("/slow").body(Body::empty()).unwrap())
                .await
                .unwrap()
        });
        tokio::task::yield_now().await;

        assert!(shutdown.request());
        let response = tokio::time::timeout(std::time::Duration::from_secs(1), request)
            .await
            .expect("active request interrupted promptly")
            .unwrap();
        assert_eq!(response.status(), StatusCode::SERVICE_UNAVAILABLE);
    }
}

#[derive(Clone)]
pub struct ConsoleState {
    pub home: PathBuf,
    /// When set (`HSM_COMPANY_OS_DATABASE_URL`), Company OS CRUD is available under `/api/company/*`.
    pub company_db: Option<PgPool>,
    /// Trusted external-executor lane. In local single-user development this
    /// is a clone of `company_db`; production startup requires distinct
    /// credentials.
    pub company_db_executor: Option<PgPool>,
    /// Reconciliation and recovery lane.
    pub company_db_reconciliation: Option<PgPool>,
    /// Operator/read-model lane with no mutation authority in production.
    pub company_db_read_only: Option<PgPool>,
    /// When set, `POST …/sync/paperclip-goals` and `…/sync/paperclip-dris` can read from this layer without a JSON body.
    /// Plugin state: present only when the `paperclip-experiments` feature is compiled in.
    #[cfg(feature = "paperclip-experiments")]
    pub paperclip: Option<Arc<Mutex<crate::paperclip::IntelligenceLayer>>>,
    /// Limits concurrent `EnhancedPersonalAgent::initialize` calls in the execute-worker path
    /// so many simultaneous task dispatches don't all hit disk at once.
    pub worker_init_sem: Arc<tokio::sync::Semaphore>,
    /// Limits concurrent Company OS LLM-driving requests (agent-chat + execute-worker paths).
    pub llm_gateway_run_sem: Arc<Semaphore>,
    /// Process-wide SIGINT cancellation propagated through every active HTTP
    /// handler. Dropping the handler future drops an in-flight provider/tool
    /// future; ambiguous external effects remain reconciliation-required.
    pub runtime_shutdown: RuntimeShutdown,
}

impl ConsoleState {
    fn llm_gateway_permits() -> usize {
        std::env::var("HSM_COMPANY_LLM_MAX_CONCURRENT")
            .ok()
            .and_then(|s| s.parse::<usize>().ok())
            .filter(|n| *n > 0)
            .unwrap_or(4)
    }

    pub fn new(home: PathBuf, company_db: Option<PgPool>) -> Self {
        let company_db_executor = company_db.clone();
        let company_db_reconciliation = company_db.clone();
        let company_db_read_only = company_db.clone();
        Self {
            home,
            company_db,
            company_db_executor,
            company_db_reconciliation,
            company_db_read_only,
            #[cfg(feature = "paperclip-experiments")]
            paperclip: None,
            worker_init_sem: Arc::new(tokio::sync::Semaphore::new(1)),
            llm_gateway_run_sem: Arc::new(Semaphore::new(Self::llm_gateway_permits())),
            runtime_shutdown: RuntimeShutdown::default(),
        }
    }

    /// Same as [`Self::new`] but attaches the in-process Paperclip [`IntelligenceLayer`](crate::paperclip::IntelligenceLayer) for goal/DRI sync into Postgres.
    #[cfg(feature = "paperclip-experiments")]
    pub fn with_paperclip_layer(
        home: PathBuf,
        company_db: Option<PgPool>,
        layer: Arc<Mutex<crate::paperclip::IntelligenceLayer>>,
    ) -> Self {
        let company_db_executor = company_db.clone();
        let company_db_reconciliation = company_db.clone();
        let company_db_read_only = company_db.clone();
        Self {
            home,
            company_db,
            company_db_executor,
            company_db_reconciliation,
            company_db_read_only,
            paperclip: Some(layer),
            worker_init_sem: Arc::new(tokio::sync::Semaphore::new(1)),
            llm_gateway_run_sem: Arc::new(Semaphore::new(Self::llm_gateway_permits())),
            runtime_shutdown: RuntimeShutdown::default(),
        }
    }

    /// Construct the live server with independently authenticated database
    /// lanes. Test and embedded callers can keep using [`Self::new`].
    ///
    /// This is the canonical `hsm_console` composition: the Postgres Company OS
    /// ledger is the only world model. Optional experiments attach through
    /// feature-gated constructors and never change this path.
    pub fn with_database_pools(
        home: PathBuf,
        pools: Option<crate::company_os::CompanyDatabasePools>,
    ) -> Self {
        let (company_db, company_db_executor, company_db_reconciliation, company_db_read_only) =
            match pools {
                Some(pools) => (
                    Some(pools.runtime),
                    Some(pools.executor),
                    Some(pools.reconciliation),
                    Some(pools.read_only),
                ),
                None => (None, None, None, None),
            };
        Self {
            home,
            company_db,
            company_db_executor,
            company_db_reconciliation,
            company_db_read_only,
            #[cfg(feature = "paperclip-experiments")]
            paperclip: None,
            worker_init_sem: Arc::new(tokio::sync::Semaphore::new(1)),
            llm_gateway_run_sem: Arc::new(Semaphore::new(Self::llm_gateway_permits())),
            runtime_shutdown: RuntimeShutdown::default(),
        }
    }

    /// [`Self::with_database_pools`] plus the in-process Paperclip experiment
    /// layer. Plugin-only: compiled with the `paperclip-experiments` feature.
    #[cfg(feature = "paperclip-experiments")]
    pub fn with_database_pools_and_paperclip(
        home: PathBuf,
        pools: Option<crate::company_os::CompanyDatabasePools>,
        layer: Arc<Mutex<crate::paperclip::IntelligenceLayer>>,
    ) -> Self {
        let mut state = Self::with_database_pools(home, pools);
        state.paperclip = Some(layer);
        state
    }
}

async fn interrupt_on_runtime_shutdown(
    State(state): State<ConsoleState>,
    request: Request<Body>,
    next: Next,
) -> Response {
    tokio::select! {
        biased;
        () = state.runtime_shutdown.cancelled() => (
            StatusCode::SERVICE_UNAVAILABLE,
            Json(json!({
                "error":"Company OS interrupted by SIGINT",
                "code":"runtime_interrupted",
                "effect_outcome":"reconciliation_required_if_started"
            })),
        ).into_response(),
        response = next.run(request) => response,
    }
}

#[derive(Deserialize)]
pub struct TrailQuery {
    #[serde(default = "default_trail_limit")]
    pub limit: usize,
}

#[derive(Deserialize)]
pub struct GraphQuery {
    #[serde(default)]
    pub company_id: Option<uuid::Uuid>,
    /// work (default) | eval_scaffold | all. De-contamination: the default
    /// view excludes meta-harness eval dispatch tasks so eval scaffolding
    /// does not drown the real work graph (workspace analog of the scorer
    /// de-contamination).
    #[serde(default)]
    pub segment: Option<String>,
    #[serde(default)]
    pub goal: Option<uuid::Uuid>,
    #[serde(default)]
    pub agent: Option<uuid::Uuid>,
    /// ISO-8601; keep only tasks updated at/after this.
    #[serde(default)]
    pub since: Option<String>,
    #[serde(default)]
    pub limit: Option<i64>,
}

#[derive(Clone, Default)]
struct GraphFilter {
    segment: String, // "work" | "eval_scaffold" | "all"
    goal: Option<uuid::Uuid>,
    agent: Option<uuid::Uuid>,
    since: Option<String>,
    limit: Option<i64>,
}

/// Classify a task as eval scaffolding vs real work. Title prefix is the
/// directly-observed dispatch signal ("meta-harness eval · <persona>");
/// source is a defensive secondary signal. Mirrors score_task_state binding
/// to the agent's real work, not harness scaffolding.
fn task_segment(title: &str, source: &str) -> &'static str {
    let t = title.trim().to_ascii_lowercase();
    let s = source.trim().to_ascii_lowercase();
    if t.contains("meta-harness eval")
        || t.starts_with("meta-harness")
        || s.contains("meta-harness")
        || s == "harness"
        || s == "eval"
    {
        "eval_scaffold"
    } else {
        "work"
    }
}

#[derive(Deserialize)]
pub struct SearchQuery {
    pub q: String,
    #[serde(default = "default_search_limit")]
    pub limit: usize,
}

fn default_trail_limit() -> usize {
    100
}

fn default_search_limit() -> usize {
    40
}

#[derive(Deserialize)]
struct EmailDraftBody {
    /// Raw email or thread pasted from the client (headers + body).
    text: String,
    /// One LLM call (default). Set `false` to allow read_eml / read_file / Maildir tools (slower).
    #[serde(default = "default_email_simple")]
    simple: bool,
}

fn default_email_simple() -> bool {
    true
}

#[derive(Deserialize)]
struct CouncilSocraticBody {
    proposition: String,
    #[serde(default)]
    context: Option<String>,
    /// Role ids (e.g. socratic_questioner, epistemic_critic, integrator). Empty = defaults.
    #[serde(default)]
    roles: Vec<String>,
    #[serde(default = "default_council_rounds")]
    council_rounds: u32,
    #[serde(default)]
    seed_directives: Vec<String>,
    #[serde(default)]
    anti_sycophancy_max_rounds: Option<u32>,
}

fn default_council_rounds() -> u32 {
    1
}

#[derive(Deserialize)]
struct AntiSycophancyBody {
    user_message: String,
    draft_response: String,
    #[serde(default)]
    context: Option<String>,
    #[serde(default)]
    seed_directives: Vec<String>,
    #[serde(default)]
    max_rounds: Option<u32>,
}

async fn get_architecture() -> Json<Value> {
    // Same JSON shape as `GET /api/architecture` on the world API; `runtime` is null here (no mounted world).
    Json(json!({
        "blueprint": embedded_blueprint(),
        "runtime": null
    }))
}

pub fn console_router(state: ConsoleState) -> Router {
    Router::new()
        .route("/", get(root_landing))
        .route("/api/health", get(health))
        .route("/api/architecture", get(get_architecture))
        .route("/api/console/trail", get(get_trail))
        .route("/api/console/memory-files", get(get_memory_files))
        .route("/api/console/stats", get(get_stats))
        .route("/api/console/graph/trail", get(get_graph_trail))
        .route("/api/console/graph/hypergraph", get(get_graph_hypergraph))
        .route("/api/console/search", get(get_search))
        .route("/api/console/autodream", get(get_autodream))
        // hsm-cjq0: the console's own mutations, behind the transport bearer.
        //
        // These three were previously registered directly on this router, which
        // left them completely unauthenticated: `require_company_api_auth` is
        // layered INSIDE `company_os::router()`, so merging that router does not
        // extend the check backwards over routes registered here, and the
        // mutation-admission layer below returns early for any path that is not
        // `/api/company/*`. CORS does not constrain non-browser clients, so the
        // effective guard was none at all.
        //
        // They are grouped into their own sub-router so the bearer layer applies
        // to exactly these three and not to the intentionally public `/` landing
        // page or `/api/health`.
        .merge(
            Router::new()
                .route(
                    "/api/console/email-draft",
                    post(post_email_draft).layer(DefaultBodyLimit::max(EMAIL_DRAFT_MAX_BYTES)),
                )
                .route(
                    "/api/console/anti-sycophancy",
                    post(post_anti_sycophancy).layer(DefaultBodyLimit::max(ANTI_SYC_MAX_BYTES)),
                )
                .route(
                    "/api/console/council-socratic",
                    post(post_council_socratic)
                        .layer(DefaultBodyLimit::max(COUNCIL_SOCRATIC_MAX_BYTES)),
                )
                .layer(axum::middleware::from_fn(
                    crate::company_os::require_company_api_auth,
                )),
        )
        .merge(crate::company_os::router())
        .layer(from_fn_with_state(
            state.clone(),
            crate::company_os::require_company_mutation_admission,
        ))
        .layer(from_fn_with_state(
            state.clone(),
            interrupt_on_runtime_shutdown,
        ))
        .layer(console_cors_layer())
        .with_state(state)
}

fn console_cors_layer() -> CorsLayer {
    crate::server::cors::build_cors_layer(
        "HSM_CONSOLE_ALLOWED_ORIGINS",
        &[
            "http://127.0.0.1:3050",
            "http://localhost:3050",
            "http://127.0.0.1:3051",
            "http://localhost:3051",
            "http://127.0.0.1:3001",
            "http://localhost:3001",
        ],
        [
            Method::GET,
            Method::POST,
            Method::PUT,
            Method::PATCH,
            Method::DELETE,
            Method::OPTIONS,
        ],
    )
}

/// Browser-friendly hint: this process is an API; the Next.js UI runs on another port.
async fn root_landing() -> Html<&'static str> {
    Html(
        r#"<!DOCTYPE html>
<html lang="en">
<head>
  <meta charset="utf-8">
  <meta name="viewport" content="width=device-width, initial-scale=1">
  <title>HSM console API</title>
  <style>
    body { font-family: system-ui, sans-serif; max-width: 42rem; margin: 2rem; line-height: 1.5; color: #e8e8e8; background: #111; }
    a { color: #7dd3fc; }
    code { background: #222; padding: 0.1em 0.35em; border-radius: 4px; }
    .warn { border: 2px solid #f85149; background: #2d1b1b; padding: 1rem 1.25rem; border-radius: 8px; margin-bottom: 1.5rem; }
    .warn strong { color: #ffa198; }
  </style>
</head>
<body>
  <div class="warn" role="alert">
    <strong>Not the dashboard.</strong> This port (<code>hsm_console</code>) is the <strong>API only</strong> — no Tailwind UI.
    Open the Next.js app on <strong>http://127.0.0.1:3050</strong> (or the port Electron chose). The footer in the real UI may show this URL as “API base”; that is normal.
  </div>
  <h1>HSM company console API</h1>
  <p>JSON endpoints for the dashboard. Use the links below or open the Next.js UI.</p>
  <ul>
    <li><a href="/api/health"><code>GET /api/health</code></a> — quick check</li>
    <li><a href="/api/architecture"><code>GET /api/architecture</code></a> — embedded HSM-II blueprint (same as world API; <code>runtime</code> null here)</li>
    <li><a href="/api/company/health"><code>GET /api/company/health</code></a> — Company OS / Postgres (requires <code>HSM_COMPANY_OS_DATABASE_URL</code>)</li>
    <li><a href="/api/console/stats"><code>GET /api/console/stats</code></a> — sample JSON</li>
  </ul>
  <p>Full UI: from the repo run <code>cd web/company-console && npm run dev</code> → open <a href="http://localhost:3050">http://localhost:3050</a> (set <code>NEXT_PUBLIC_API_BASE</code> to this host if needed).</p>
</body>
</html>"#,
    )
}

async fn health() -> Json<Value> {
    Json(json!({ "status": "ok", "service": "hsm-console" }))
}

async fn read_trail_rows(home: &Path, limit: usize) -> Result<Vec<Value>, std::io::Error> {
    let path = home.join("memory/task_trail.jsonl");
    if !path.is_file() {
        return Ok(Vec::new());
    }
    let raw = tokio::fs::read_to_string(&path).await?;
    let mut rows: Vec<Value> = Vec::new();
    for line in raw.lines().filter(|l| !l.trim().is_empty()) {
        if let Ok(v) = serde_json::from_str::<Value>(line) {
            rows.push(v);
        }
    }
    let lim = limit.clamp(1, 2000);
    if rows.len() > lim {
        rows = rows[rows.len() - lim..].to_vec();
    }
    Ok(rows)
}

async fn get_trail(
    State(st): State<ConsoleState>,
    Query(q): Query<TrailQuery>,
) -> Result<Json<Value>, StatusCode> {
    let path = st.home.join("memory/task_trail.jsonl");
    let rows = read_trail_rows(&st.home, q.limit)
        .await
        .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;
    Ok(Json(json!({
        "path": path.display().to_string(),
        "lines": rows,
    })))
}

/// Project `hyperedge` trail events into `{ nodes: [{id,label,kind}], links: [{source,target,rel}] }`.
fn trail_lines_to_graph(lines: &[Value]) -> Value {
    let mut nodes: HashMap<String, Value> = HashMap::new();
    let mut links: Vec<Value> = Vec::new();

    let ensure_node = |nodes: &mut HashMap<String, Value>, id: &str, kind: &str| {
        let id = id.to_string();
        nodes.entry(id.clone()).or_insert_with(|| {
            json!({
                "id": id,
                "label": id,
                "kind": kind,
            })
        });
    };

    for line in lines {
        let kind = line.get("kind").and_then(|k| k.as_str()).unwrap_or("");
        if kind != "hyperedge" {
            continue;
        }
        let rel = line
            .get("rel")
            .and_then(|r| r.as_str())
            .unwrap_or("related")
            .to_string();
        let hub_id = format!("rel:{rel}");
        ensure_node(&mut nodes, &hub_id, "relation");
        if let Some(obj) = nodes.get_mut(&hub_id) {
            if let Some(o) = obj.as_object_mut() {
                o.insert("label".to_string(), json!(rel.clone()));
            }
        }
        if let Some(arr) = line.get("participants").and_then(|p| p.as_array()) {
            for p in arr {
                let Some(pid) = p.as_str() else { continue };
                if pid.is_empty() {
                    continue;
                }
                ensure_node(&mut nodes, pid, "participant");
                links.push(json!({
                    "source": hub_id,
                    "target": pid,
                    "rel": rel,
                }));
            }
        }
    }

    let node_list: Vec<Value> = nodes.into_values().collect();
    json!({
        "nodes": node_list,
        "links": links,
    })
}

fn graph_has_content(graph: &Value) -> bool {
    let nodes = graph
        .get("nodes")
        .and_then(|v| v.as_array())
        .map(|v| !v.is_empty())
        .unwrap_or(false);
    let links = graph
        .get("links")
        .and_then(|v| v.as_array())
        .map(|v| !v.is_empty())
        .unwrap_or(false);
    nodes || links
}

async fn get_graph_trail(
    State(st): State<ConsoleState>,
    Query(q): Query<TrailQuery>,
) -> Result<Json<Value>, StatusCode> {
    let rows = read_trail_rows(&st.home, q.limit.clamp(1, 2000))
        .await
        .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;
    Ok(Json(json!({
        "source": "trail",
        "graph": trail_lines_to_graph(&rows),
    })))
}

fn hypergraph_candidate_paths(home: &Path) -> [PathBuf; 4] {
    [
        home.join("viz/hyper_graph.json"),
        home.join("hyper_graph.json"),
        home.join("memory/hyper_graph.json"),
        home.join("memory/viz/hyper_graph.json"),
    ]
}

async fn build_company_graph_fallback(
    pool: &PgPool,
    company_id: Option<uuid::Uuid>,
    filter: &GraphFilter,
) -> Option<Value> {
    let companies = if let Some(company_id) = company_id {
        sqlx::query_as::<_, (uuid::Uuid, String)>(
            r#"SELECT id, COALESCE(display_name, slug, 'company') AS name
               FROM companies
               WHERE id = $1
               LIMIT 1"#,
        )
        .bind(company_id)
        .fetch_all(pool)
        .await
        .ok()?
    } else {
        sqlx::query_as::<_, (uuid::Uuid, String)>(
            r#"SELECT id, COALESCE(display_name, slug, 'company') AS name
               FROM companies
               ORDER BY created_at DESC
               LIMIT 30"#,
        )
        .fetch_all(pool)
        .await
        .ok()?
    };
    let goals = if let Some(company_id) = company_id {
        sqlx::query_as::<_, (uuid::Uuid, uuid::Uuid, String, String)>(
            r#"SELECT id, company_id, COALESCE(title, 'goal') AS title, COALESCE(status, 'active') AS status
               FROM goals
               WHERE company_id = $1
               ORDER BY updated_at DESC, created_at DESC
               LIMIT 80"#,
        )
        .bind(company_id)
        .fetch_all(pool)
        .await
        .ok()?
    } else {
        sqlx::query_as::<_, (uuid::Uuid, uuid::Uuid, String, String)>(
            r#"SELECT id, company_id, COALESCE(title, 'goal') AS title, COALESCE(status, 'active') AS status
               FROM goals
               ORDER BY updated_at DESC, created_at DESC
               LIMIT 120"#,
        )
        .fetch_all(pool)
        .await
        .ok()?
    };
    let agents = if let Some(company_id) = company_id {
        sqlx::query_as::<_, (uuid::Uuid, uuid::Uuid, String, String, String)>(
            r#"SELECT id, company_id, COALESCE(name, 'agent') AS name,
                      COALESCE(role, 'worker') AS role, COALESCE(status, 'active') AS status
               FROM company_agents
               WHERE company_id = $1
               ORDER BY sort_order, lower(name)
               LIMIT 80"#,
        )
        .bind(company_id)
        .fetch_all(pool)
        .await
        .ok()?
    } else {
        sqlx::query_as::<_, (uuid::Uuid, uuid::Uuid, String, String, String)>(
            r#"SELECT id, company_id, COALESCE(name, 'agent') AS name,
                      COALESCE(role, 'worker') AS role, COALESCE(status, 'active') AS status
               FROM company_agents
               ORDER BY updated_at DESC, lower(name)
               LIMIT 120"#,
        )
        .fetch_all(pool)
        .await
        .ok()?
    };
    let tasks = if let Some(company_id) = company_id {
        sqlx::query_as::<_, (uuid::Uuid, uuid::Uuid, String, String, Option<uuid::Uuid>, Option<uuid::Uuid>, String, String)>(
            r#"SELECT id, company_id, COALESCE(title, 'task') AS title, COALESCE(state, 'unknown') AS state,
                      primary_goal_id, blocked_by_task_id,
                      COALESCE(NULLIF(checked_out_by, ''), NULLIF(owner_persona, ''), '') AS assigned_name,
                      COALESCE(updated_at::text, '') AS updated_at
               FROM tasks
               WHERE company_id = $1
               ORDER BY priority DESC, updated_at DESC, created_at DESC
               LIMIT 400"#,
        )
        .bind(company_id)
        .fetch_all(pool)
        .await
        .ok()?
    } else {
        sqlx::query_as::<_, (uuid::Uuid, uuid::Uuid, String, String, Option<uuid::Uuid>, Option<uuid::Uuid>, String, String)>(
            r#"SELECT id, company_id, COALESCE(title, 'task') AS title, COALESCE(state, 'unknown') AS state,
                      primary_goal_id, blocked_by_task_id,
                      COALESCE(NULLIF(checked_out_by, ''), NULLIF(owner_persona, ''), '') AS assigned_name,
                      COALESCE(updated_at::text, '') AS updated_at
               FROM tasks
               ORDER BY priority DESC, updated_at DESC, created_at DESC
               LIMIT 400"#,
        )
        .fetch_all(pool)
        .await
        .ok()?
    };

    let mut nodes: Vec<Value> = Vec::new();
    let mut links: Vec<Value> = Vec::new();
    let mut agent_lookup: HashMap<(uuid::Uuid, String), String> = HashMap::new();

    for (company_id, name) in companies {
        nodes.push(json!({
            "id": format!("company:{company_id}"),
            "kind": "company",
            "label": name,
        }));
    }
    for (goal_id, company_id, title, status) in goals {
        nodes.push(json!({
            "id": format!("goal:{goal_id}"),
            "kind": "goal",
            "label": title,
            "state": status,
        }));
        links.push(json!({
            "source": format!("company:{company_id}"),
            "target": format!("goal:{goal_id}"),
            "rel": "goal",
        }));
    }
    for (agent_id, company_id, name, role, status) in agents {
        agent_lookup.insert(
            (company_id, name.to_ascii_lowercase()),
            format!("agent:{agent_id}"),
        );
        nodes.push(json!({
            "id": format!("agent:{agent_id}"),
            "kind": "agent",
            "label": name,
            "role": role,
            "state": status,
        }));
        links.push(json!({
            "source": format!("company:{company_id}"),
            "target": format!("agent:{agent_id}"),
            "rel": "agent",
        }));
    }
    let want_seg = filter.segment.as_str();
    let agent_filter_node = filter.agent.map(|a| format!("agent:{a}"));
    let mut hidden_eval = 0usize;
    let mut emitted = 0usize;
    let cap = filter.limit.filter(|n| *n > 0).unwrap_or(i64::MAX);

    for (
        task_id,
        company_id,
        title,
        state,
        primary_goal_id,
        blocked_by_task_id,
        assigned_name,
        updated_at,
    ) in tasks
    {
        // `tasks` has no source column; title prefix is the directly-observed
        // dispatch signal anyway ("meta-harness eval · …").
        let seg = task_segment(&title, "");

        // #2 de-contamination: default view ("work") drops eval scaffolding.
        if want_seg != "all" && seg != want_seg {
            if seg == "eval_scaffold" {
                hidden_eval += 1;
            }
            continue;
        }
        // #3 filters: goal / agent / time-window / cap.
        if let Some(g) = filter.goal {
            if primary_goal_id != Some(g) {
                continue;
            }
        }
        let assigned_lc = assigned_name.trim().to_ascii_lowercase();
        let owner_node = if assigned_lc.is_empty() {
            None
        } else {
            agent_lookup
                .get(&(company_id, assigned_lc.clone()))
                .cloned()
        };
        if let Some(ref want_agent) = agent_filter_node {
            if owner_node.as_deref() != Some(want_agent.as_str()) {
                continue;
            }
        }
        if let Some(ref since) = filter.since {
            if !updated_at.is_empty() && updated_at.as_str() < since.as_str() {
                continue;
            }
        }
        if (emitted as i64) >= cap {
            break;
        }
        emitted += 1;

        nodes.push(json!({
            "id": format!("task:{task_id}"),
            "kind": "task",
            "label": title,
            "state": state,
            "segment": seg,
        }));
        if let Some(goal_id) = primary_goal_id {
            links.push(json!({
                "source": format!("goal:{goal_id}"),
                "target": format!("task:{task_id}"),
                "rel": "task",
            }));
        } else {
            links.push(json!({
                "source": format!("company:{company_id}"),
                "target": format!("task:{task_id}"),
                "rel": "task",
            }));
        }
        if let Some(blocked_by_task_id) = blocked_by_task_id {
            links.push(json!({
                "source": format!("task:{task_id}"),
                "target": format!("task:{blocked_by_task_id}"),
                "rel": "blocked_by",
            }));
        }
        if let Some(agent_node_id) = owner_node {
            links.push(json!({
                "source": agent_node_id,
                "target": format!("task:{task_id}"),
                "rel": "owns",
            }));
        }
    }

    // Prune dangling links so a filtered graph stays consistent (no edge to a
    // node that was filtered out).
    let node_ids: std::collections::HashSet<String> = nodes
        .iter()
        .filter_map(|n| n.get("id").and_then(|v| v.as_str()).map(String::from))
        .collect();
    links.retain(|l| {
        let s = l.get("source").and_then(|v| v.as_str()).unwrap_or("");
        let t = l.get("target").and_then(|v| v.as_str()).unwrap_or("");
        node_ids.contains(s) && node_ids.contains(t)
    });

    Some(json!({
        "nodes": nodes,
        "links": links,
        "hidden_eval_scaffold": hidden_eval,
        "segment": want_seg,
    }))
}

async fn get_graph_hypergraph(
    State(st): State<ConsoleState>,
    Query(q): Query<GraphQuery>,
) -> Json<Value> {
    for p in hypergraph_candidate_paths(&st.home) {
        if p.is_file() {
            if let Ok(raw) = tokio::fs::read_to_string(&p).await {
                if let Ok(v) = serde_json::from_str::<Value>(&raw) {
                    return Json(json!({
                        "path": p.display().to_string(),
                        "graph": normalize_hypergraph_export(&v),
                    }));
                }
            }
        }
    }
    if let Ok(rows) = read_trail_rows(&st.home, 400).await {
        if !rows.is_empty() {
            let graph = trail_lines_to_graph(&rows);
            if graph_has_content(&graph) {
                return Json(json!({
                    "path": null,
                    "source": "task_trail_fallback",
                    "graph": graph,
                    "hint": "Showing synthesized graph from memory/task_trail.jsonl because no hyper_graph.json export was found.",
                }));
            }
        }
    }
    if let Some(ref pool) = st.company_db {
        let seg = match q.segment.as_deref().map(str::trim) {
            Some("all") => "all",
            Some("eval_scaffold") => "eval_scaffold",
            _ => "work", // de-contaminated default
        }
        .to_string();
        let filter = GraphFilter {
            segment: seg.clone(),
            goal: q.goal,
            agent: q.agent,
            since: q
                .since
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(String::from),
            limit: q.limit,
        };
        if let Some(graph) = build_company_graph_fallback(pool, q.company_id, &filter).await {
            let hidden = graph
                .get("hidden_eval_scaffold")
                .and_then(|v| v.as_u64())
                .unwrap_or(0);
            let hint = if seg == "work" && hidden > 0 {
                format!(
                    "Synthesized from companies/tasks (no hyper_graph.json, trail had no relation edges). \
                     De-contaminated view: {hidden} meta-harness eval scaffolding task(s) hidden — \
                     add ?segment=all to include them, ?segment=eval_scaffold to see only them."
                )
            } else {
                format!(
                    "Synthesized from companies/tasks (no hyper_graph.json, trail had no relation edges). \
                     segment={seg}."
                )
            };
            return Json(json!({
                "path": null,
                "source": "company_os_db_fallback",
                "graph": graph,
                "hint": hint,
            }));
        }
    }
    Json(json!({
        "path": null,
        "graph": Value::Object(Map::new()),
        "hint": "Export hypergraph JSON to viz/hyper_graph.json or memory/hyper_graph.json",
    }))
}

/// Normalize known hypergraph export shapes into canonical `{ nodes, links }`.
///
/// Handles:
/// - `{ nodes, links }` — canonical, pass through
/// - `{ nodes, edges }` — rename edges → links
/// - `{ vertices, edges }` — rename both keys
/// - `{ graph: { nodes, links|edges } }` — unwrap nested graph key
/// - `{ elements: { nodes, edges } }` — Cytoscape.js format
fn normalize_hypergraph_export(v: &Value) -> Value {
    // Canonical shape — pass through
    if v.get("nodes").is_some() || v.get("links").is_some() {
        return v.clone();
    }
    // Nested { graph: { nodes, links|edges } }
    if let Some(inner) = v.get("graph").and_then(|g| g.as_object()) {
        let nodes = inner.get("nodes").cloned().unwrap_or(Value::Array(vec![]));
        let links = inner
            .get("links")
            .or_else(|| inner.get("edges"))
            .cloned()
            .unwrap_or(Value::Array(vec![]));
        return json!({ "nodes": nodes, "links": links });
    }
    // { vertices, edges }
    if v.get("vertices").is_some() || v.get("edges").is_some() {
        let nodes = v.get("vertices").cloned().unwrap_or(Value::Array(vec![]));
        let links = v.get("edges").cloned().unwrap_or(Value::Array(vec![]));
        return json!({ "nodes": nodes, "links": links });
    }
    // Cytoscape.js { elements: { nodes: [{data}], edges: [{data}] } }
    if let Some(elements) = v.get("elements").and_then(|e| e.as_object()) {
        let nodes = elements
            .get("nodes")
            .cloned()
            .unwrap_or(Value::Array(vec![]));
        let links = elements
            .get("edges")
            .cloned()
            .unwrap_or(Value::Array(vec![]));
        return json!({ "nodes": nodes, "links": links });
    }
    // Unknown shape — pass through as-is so callers can inspect the raw data
    v.clone()
}

async fn get_memory_files(State(st): State<ConsoleState>) -> Json<Value> {
    let entries = list_memory_markdown_files(&st.home);
    Json(json!({
        "count": entries.len(),
        "files": entries.iter().map(|e| json!({
            "path": e.rel_path,
            "snippet": e.snippet,
        })).collect::<Vec<_>>(),
    }))
}

async fn get_stats(State(st): State<ConsoleState>) -> Json<Value> {
    let trail_path = st.home.join("memory/task_trail.jsonl");
    let trail_lines = if trail_path.is_file() {
        tokio::fs::read_to_string(&trail_path)
            .await
            .map(|s| s.lines().filter(|l| !l.is_empty()).count())
            .unwrap_or(0)
    } else {
        0
    };
    let mem_count = list_memory_markdown_files(&st.home).len();
    let mut tasks_in_progress = 0i64;
    if let Some(ref pool) = st.company_db {
        if let Ok(n) = sqlx::query_scalar::<_, i64>(
            "SELECT COUNT(*)::bigint FROM tasks WHERE state = 'in_progress'",
        )
        .fetch_one(pool)
        .await
        {
            tasks_in_progress = n;
        }
    }
    Json(json!({
        "home": st.home.display().to_string(),
        "trail_lines": trail_lines,
        "memory_markdown_files": mem_count,
        "agents_enabled": 1,
        "tasks_in_progress": tasks_in_progress,
        "company_os": st.company_db.is_some(),
    }))
}

async fn get_search(
    State(st): State<ConsoleState>,
    Query(q): Query<SearchQuery>,
) -> Result<Json<Value>, StatusCode> {
    let needle = q.q.trim().to_lowercase();
    if needle.is_empty() {
        return Ok(Json(json!({
            "q": q.q,
            "trail_hits": [],
            "memory_hits": [],
        })));
    }
    let lim = q.limit.clamp(1, 200);

    let trail_rows = read_trail_rows(&st.home, 1500)
        .await
        .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;
    let mut trail_hits = Vec::new();
    for (i, row) in trail_rows.iter().enumerate() {
        let s = serde_json::to_string(row)
            .unwrap_or_default()
            .to_lowercase();
        if s.contains(&needle) {
            trail_hits.push(json!({
                "index": i,
                "kind": row.get("kind"),
                "preview":serde_json::to_string(row).ok().map(|x| x.chars().take(240).collect::<String>()),
            }));
            if trail_hits.len() >= lim {
                break;
            }
        }
    }

    let mut memory_hits = Vec::new();
    for e in list_memory_markdown_files(&st.home) {
        let hay = format!("{} {}", e.rel_path, e.snippet).to_lowercase();
        if hay.contains(&needle) {
            memory_hits.push(json!({
                "path": e.rel_path,
                "snippet": e.snippet.chars().take(200).collect::<String>(),
            }));
            if memory_hits.len() >= lim {
                break;
            }
        }
    }

    Ok(Json(json!({
        "q": q.q,
        "trail_hits": trail_hits,
        "memory_hits": memory_hits,
    })))
}

async fn get_autodream(State(st): State<ConsoleState>) -> Json<Value> {
    Json(autodream::staleness_snapshot(&st.home))
}

async fn post_email_draft(
    State(st): State<ConsoleState>,
    Json(body): Json<EmailDraftBody>,
) -> Result<Json<Value>, StatusCode> {
    let text = body.text.trim();
    if text.is_empty() {
        return Ok(Json(json!({
            "ok": false,
            "error": "empty text",
        })));
    }
    if text.len() > EMAIL_DRAFT_MAX_BYTES {
        return Err(StatusCode::PAYLOAD_TOO_LARGE);
    }

    let home = st.home.clone();
    let prompt = text.to_owned();
    let runtime_prompt = prompt.clone();
    let simple = body.simple;
    let session_id = format!("console-email-draft-{}", uuid::Uuid::new_v4());
    match crate::company_os::native_runtime_adapter::run_managed_model_turn(
        hsm_agent_runtime::RuntimeSurface::Console,
        &session_id,
        &runtime_prompt,
        async move {
            let mut agent = crate::personal::EnhancedPersonalAgent::initialize(&home).await?;
            agent.draft_email_reply_with_options(&prompt, simple).await
        },
    )
    .await
    {
        Ok(draft) => Ok(Json(json!({
            "ok": true,
            "draft": draft,
        }))),
        Err(e) => Ok(Json(json!({
            "ok": false,
            "error": e.to_string(),
        }))),
    }
}

async fn post_anti_sycophancy(
    Json(body): Json<AntiSycophancyBody>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let um = body.user_message.trim();
    let dr = body.draft_response.trim();
    if um.is_empty() || dr.is_empty() {
        return Err((
            StatusCode::BAD_REQUEST,
            Json(json!({
                "ok": false,
                "error": "user_message and draft_response are required",
            })),
        ));
    }
    if body.draft_response.len() > ANTI_SYC_MAX_BYTES {
        return Err((
            StatusCode::PAYLOAD_TOO_LARGE,
            Json(json!({ "ok": false, "error": "draft_response too large" })),
        ));
    }

    let mut cfg = AntiSycophancyConfig::default();
    if let Some(m) = body.max_rounds {
        cfg.max_rounds = m.clamp(1, 6);
    }

    let prompt = um.to_owned();
    let runtime_prompt = prompt.clone();
    let draft = dr.to_owned();
    let context = body.context.clone();
    let directives = body.seed_directives.clone();
    let session_id = format!("console-anti-sycophancy-{}", uuid::Uuid::new_v4());
    let serialized = crate::company_os::native_runtime_adapter::run_managed_model_turn(
        hsm_agent_runtime::RuntimeSurface::Console,
        &session_id,
        &runtime_prompt,
        async move {
            let llm = LlmClient::new()?;
            let run = run_anti_sycophancy_loop(
                Arc::new(llm),
                cfg,
                &prompt,
                context.as_deref(),
                &draft,
                &directives,
            )
            .await?;
            Ok(serde_json::to_string(&run)?)
        },
    )
    .await
    .map_err(|e| {
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "ok": false, "error": e.to_string() })),
        )
    })?;
    let run: Value = serde_json::from_str(&serialized).map_err(|e| {
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "ok": false, "error": e.to_string() })),
        )
    })?;

    Ok(Json(json!({
        "ok": true,
        "result": run,
    })))
}

async fn post_council_socratic(
    Json(body): Json<CouncilSocraticBody>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    use crate::control_loop_metrics::{Phase, PhaseOutcome, PhaseTimer};
    let timer = PhaseTimer::start(Phase::Frame);
    let result = post_council_socratic_inner(body).await;
    timer.finish(if result.is_ok() {
        PhaseOutcome::Ok
    } else {
        PhaseOutcome::Failed
    });
    result
}

async fn post_council_socratic_inner(
    body: CouncilSocraticBody,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let prop = body.proposition.trim();
    if prop.is_empty() {
        return Err((
            StatusCode::BAD_REQUEST,
            Json(json!({
                "ok": false,
                "error": "proposition is required",
            })),
        ));
    }
    if body.proposition.len() > COUNCIL_SOCRATIC_MAX_BYTES {
        return Err((
            StatusCode::PAYLOAD_TOO_LARGE,
            Json(json!({ "ok": false, "error": "proposition too large" })),
        ));
    }

    let mut anti_cfg = AntiSycophancyConfig::default();
    if let Some(m) = body.anti_sycophancy_max_rounds {
        anti_cfg.max_rounds = m.clamp(1, 6);
    }

    let roles: Vec<String> = body
        .roles
        .iter()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .collect();

    let prompt = prop.to_owned();
    let runtime_prompt = prompt.clone();
    let context = body.context.clone();
    let directives = body.seed_directives.clone();
    let council_rounds = body.council_rounds;
    let session_id = format!("console-council-socratic-{}", uuid::Uuid::new_v4());
    let serialized = crate::company_os::native_runtime_adapter::run_managed_model_turn(
        hsm_agent_runtime::RuntimeSurface::Console,
        &session_id,
        &runtime_prompt,
        async move {
            let llm = LlmClient::new()?;
            let run = run_council_socratic_with_anti_sycophancy(
                Arc::new(llm),
                anti_cfg,
                &prompt,
                context.as_deref(),
                &roles,
                council_rounds,
                &directives,
            )
            .await?;
            Ok(serde_json::to_string(&run)?)
        },
    )
    .await
    .map_err(|e| {
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "ok": false, "error": e.to_string() })),
        )
    })?;
    let run: Value = serde_json::from_str(&serialized).map_err(|e| {
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "ok": false, "error": e.to_string() })),
        )
    })?;

    Ok(Json(json!({
        "ok": true,
        "result": run,
    })))
}
