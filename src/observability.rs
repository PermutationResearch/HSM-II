//! Production Observability for HSM-II
//!
//! Provides metrics, health checks, distributed tracing, and alerting hooks.

use axum::{extract::State, http::StatusCode, response::Json, Router};
use prometheus::{Encoder, Registry, TextEncoder};

use crate::control_loop_metrics::ControlLoopMetrics;
use reqwest::redirect::Policy as RedirectPolicy;
use serde::{Deserialize, Serialize};
use serde_json::json;
use sqlx::PgPool;
use std::collections::HashMap;
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};
use tokio::time::interval;
use tracing::{debug, error, info, warn};

/// Global metrics registry.
///
/// Holds only collectors that something increments. `MetricsRegistry` used to
/// also export ten scalar collectors (`hsm_http_requests_total`,
/// `hsm_http_request_duration_seconds`, `hsm_active_connections`,
/// `hsm_legacy_llm_requests_total`, `hsm_llm_latency_milliseconds`,
/// `hsm_tool_executions_total`, `hsm_failures_total`,
/// `hsm_council_decisions_total`, `hsm_promises_kept_total`,
/// `hsm_promises_broken_total`). No code path ever incremented any of them, so
/// `/metrics` reported a permanent zero that looked like "no traffic". They were
/// removed rather than left as inert series; a new collector belongs here only
/// together with its emitter. LLM traffic is measured by the control-loop
/// series (`hsm_llm_requests_total{outcome}`, `hsm_llm_request_seconds`).
pub struct MetricsRegistry {
    registry: Registry,
    /// Signal → Frame → Execute → Gate → Compound → Repair instrumentation.
    ///
    /// Shares this registry, so `/metrics` exports it with everything else, and
    /// is held behind an `Arc` so boot can install the SAME instance as the
    /// process handle. Registering a second one would fail on duplicate
    /// collectors — and if it somehow did not, half the emitters would write to
    /// a registry nothing scrapes.
    pub control_loop: std::sync::Arc<ControlLoopMetrics>,
}

impl MetricsRegistry {
    pub fn new() -> anyhow::Result<Self> {
        let registry = Registry::new();
        let control_loop = std::sync::Arc::new(ControlLoopMetrics::register(&registry)?);

        Ok(Self {
            control_loop,
            registry,
        })
    }

    /// The registry the `/metrics` endpoint exports.
    ///
    /// Exposed so cross-cutting collectors can register into the same registry
    /// instead of a second one nothing scrapes.
    pub fn registry(&self) -> &Registry {
        &self.registry
    }

    /// Export metrics in Prometheus format
    pub fn export_prometheus(&self) -> anyhow::Result<String> {
        let encoder = TextEncoder::new();
        let metric_families = self.registry.gather();
        let mut buffer = Vec::new();
        encoder.encode(&metric_families, &mut buffer)?;
        Ok(String::from_utf8(buffer)?)
    }
}

impl Default for MetricsRegistry {
    fn default() -> Self {
        Self::new().expect("Failed to create metrics registry")
    }
}

/// Health check status
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct HealthStatus {
    pub status: String,
    pub version: String,
    pub uptime_seconds: u64,
    pub checks: Vec<ComponentHealth>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ComponentHealth {
    pub name: String,
    pub status: String,
    pub message: Option<String>,
    pub latency_ms: u64,
}

/// Health checker
pub struct HealthChecker {
    start_time: Instant,
    checks: Vec<Box<dyn HealthCheck + Send + Sync>>,
}

impl Default for HealthChecker {
    fn default() -> Self {
        Self::new()
    }
}

impl HealthChecker {
    pub fn new() -> Self {
        Self {
            start_time: Instant::now(),
            checks: Vec::new(),
        }
    }

    pub fn add_check(&mut self, check: Box<dyn HealthCheck + Send + Sync>) {
        self.checks.push(check);
    }

    pub async fn check_all(&self) -> HealthStatus {
        let mut component_health = Vec::new();

        for check in &self.checks {
            let start = Instant::now();
            let result = check.check().await;
            let latency_ms = start.elapsed().as_millis() as u64;

            component_health.push(ComponentHealth {
                name: check.name().to_string(),
                status: if result.is_ok() {
                    "healthy".to_string()
                } else {
                    "unhealthy".to_string()
                },
                message: result.err().map(|e| e.to_string()),
                latency_ms,
            });
        }

        let all_healthy = component_health.iter().all(|h| h.status == "healthy");

        HealthStatus {
            status: if all_healthy {
                "healthy".to_string()
            } else {
                "degraded".to_string()
            },
            version: env!("CARGO_PKG_VERSION").to_string(),
            uptime_seconds: self.start_time.elapsed().as_secs(),
            checks: component_health,
        }
    }
}

/// Health check trait
#[async_trait::async_trait]
pub trait HealthCheck {
    fn name(&self) -> &str;
    async fn check(&self) -> anyhow::Result<()>;
}

/// LLM provider health check
pub struct LlmHealthCheck {
    client: Arc<crate::llm::LlmClient>,
}

impl LlmHealthCheck {
    pub fn new(client: Arc<crate::llm::LlmClient>) -> Self {
        Self { client }
    }
}

#[async_trait::async_trait]
impl HealthCheck for LlmHealthCheck {
    fn name(&self) -> &str {
        "llm"
    }

    async fn check(&self) -> anyhow::Result<()> {
        let results = self.client.health_check().await;
        let any_healthy = results.iter().any(|(_, healthy, _)| *healthy);

        if any_healthy {
            Ok(())
        } else {
            Err(anyhow::anyhow!("All LLM providers unhealthy"))
        }
    }
}

/// Database health check
pub struct DatabaseHealthCheck {
    pool: Option<PgPool>,
}

impl DatabaseHealthCheck {
    pub fn new(pool: Option<PgPool>) -> Self {
        Self { pool }
    }
}

#[async_trait::async_trait]
impl HealthCheck for DatabaseHealthCheck {
    fn name(&self) -> &str {
        "database"
    }

    async fn check(&self) -> anyhow::Result<()> {
        let pool = self
            .pool
            .as_ref()
            .ok_or_else(|| anyhow::anyhow!("Company OS database is not configured"))?;
        sqlx::query_scalar::<_, i32>("SELECT 1")
            .fetch_one(pool)
            .await
            .map(|_| ())
            .map_err(|e| anyhow::anyhow!("Company OS database check failed: {e}"))
    }
}

/// Disk space health check
pub struct DiskHealthCheck {
    min_free_percent: f64,
}

impl DiskHealthCheck {
    pub fn new(min_free_percent: f64) -> Self {
        Self { min_free_percent }
    }
}

#[async_trait::async_trait]
impl HealthCheck for DiskHealthCheck {
    fn name(&self) -> &str {
        "disk"
    }

    async fn check(&self) -> anyhow::Result<()> {
        let output = tokio::process::Command::new("df")
            .args(["-Pk", "."])
            .output()
            .await?;

        anyhow::ensure!(output.status.success(), "disk check command failed");
        let stdout = String::from_utf8(output.stdout)?;
        let available_percent = parse_df_available_percent(&stdout)?;
        if available_percent < self.min_free_percent {
            anyhow::bail!(
                "disk free space is {:.1}%, below required {:.1}%",
                available_percent,
                self.min_free_percent
            );
        }
        Ok(())
    }
}

fn parse_df_available_percent(output: &str) -> anyhow::Result<f64> {
    let row = output
        .lines()
        .rfind(|line| !line.trim().is_empty())
        .ok_or_else(|| anyhow::anyhow!("disk check returned no rows"))?;
    let capacity = row
        .split_whitespace()
        .find(|field| field.ends_with('%'))
        .ok_or_else(|| anyhow::anyhow!("disk check row has no capacity field"))?;
    let used_percent = capacity.trim_end_matches('%').parse::<f64>()?;
    Ok(100.0 - used_percent)
}

/// Alert manager for critical events
pub struct AlertManager {
    webhooks: Vec<String>,
}

impl Default for AlertManager {
    fn default() -> Self {
        Self::new()
    }
}

impl AlertManager {
    pub fn new() -> Self {
        let webhooks: Vec<String> = std::env::var("ALERT_WEBHOOKS")
            .unwrap_or_default()
            .split(',')
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
            .collect();

        Self { webhooks }
    }

    pub async fn send_alert(&self, alert: Alert) {
        if self.webhooks.is_empty() {
            warn!("No alert webhooks configured, logging locally");
            log_alert_locally(&alert);
            return;
        }

        for webhook in &self.webhooks {
            if let Err(e) = self.send_to_webhook(webhook, &alert).await {
                error!(error = %e, "Failed to send alert webhook");
            }
        }
    }

    async fn send_to_webhook(&self, webhook: &str, alert: &Alert) -> anyhow::Result<()> {
        let webhook = validate_alert_webhook_url(webhook)?;
        let client = reqwest::Client::builder()
            .redirect(RedirectPolicy::none())
            .timeout(Duration::from_secs(10))
            .build()?;
        let payload = json!({
            "severity": format!("{:?}", alert.severity),
            "title": alert.title,
            "message": alert.message,
            "timestamp": chrono::Utc::now().to_rfc3339(),
            "source": "hsm-ii",
        });

        client.post(webhook).json(&payload).send().await?;
        Ok(())
    }
}

fn validate_alert_webhook_url(raw: &str) -> anyhow::Result<reqwest::Url> {
    crate::tools::security::validate_outbound_url(raw).map_err(anyhow::Error::msg)
}

#[derive(Clone, Debug)]
pub struct Alert {
    pub severity: AlertSeverity,
    pub title: String,
    pub message: String,
}

#[derive(Clone, Debug)]
pub enum AlertSeverity {
    Info,
    Warning,
    Critical,
}

/// Suppress repeats of the same alert title for this long, so a hot loop that
/// keeps hitting the same refusal cannot flood the webhooks.
pub const ALERT_DEDUPE_WINDOW: Duration = Duration::from_secs(5 * 60);
/// Upper bound on remembered titles. Titles are meant to be static strings; if
/// a caller ever embeds variable text, memory stays bounded and the surplus
/// alerts are delivered undeduplicated rather than dropped.
const ALERT_DEDUPE_MAX_TITLES: usize = 256;

static ALERT_MANAGER: OnceLock<Arc<AlertManager>> = OnceLock::new();
static ALERT_LAST_SENT: OnceLock<Mutex<HashMap<String, Instant>>> = OnceLock::new();

/// Install the process-wide alert manager, mirroring
/// `control_loop_metrics::install`. The first install wins; `false` means one
/// was already installed and this one was ignored. Uninstalled is a valid state
/// (unit tests, binaries that never boot observability): `emit_alert` then only
/// logs.
pub fn install_alert_manager(manager: Arc<AlertManager>) -> bool {
    ALERT_MANAGER.set(manager).is_ok()
}

/// Pure dedupe decision: `true` when an alert with `title` should be delivered
/// at `now`, recording it; `false` when the same title was already admitted
/// within `window`. Expired entries are pruned on every call.
fn alert_dedupe_admit(
    last_sent: &mut HashMap<String, Instant>,
    title: &str,
    now: Instant,
    window: Duration,
) -> bool {
    last_sent.retain(|_, sent_at| now.saturating_duration_since(*sent_at) < window);
    if last_sent.contains_key(title) {
        return false;
    }
    if last_sent.len() < ALERT_DEDUPE_MAX_TITLES {
        last_sent.insert(title.to_string(), now);
    }
    true
}

fn log_alert_locally(alert: &Alert) {
    error!(
        severity = ?alert.severity,
        title = %alert.title,
        message = %alert.message,
        "ALERT"
    );
}

/// Fire-and-forget alert from synchronous or asynchronous code.
///
/// Delivered through the installed [`AlertManager`] on the current tokio
/// runtime. With no manager installed, or no runtime current, the alert is
/// logged at `error!` instead so it is never silently lost. The same title is
/// suppressed for [`ALERT_DEDUPE_WINDOW`].
pub fn emit_alert(alert: Alert) {
    let admitted = {
        let mut last_sent = ALERT_LAST_SENT
            .get_or_init(|| Mutex::new(HashMap::new()))
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        alert_dedupe_admit(
            &mut last_sent,
            &alert.title,
            Instant::now(),
            ALERT_DEDUPE_WINDOW,
        )
    };
    if !admitted {
        debug!(title = %alert.title, "alert suppressed by dedupe window");
        return;
    }
    match (ALERT_MANAGER.get(), tokio::runtime::Handle::try_current()) {
        (Some(manager), Ok(handle)) => {
            let manager = Arc::clone(manager);
            handle.spawn(async move {
                manager.send_alert(alert).await;
            });
        }
        _ => log_alert_locally(&alert),
    }
}

/// Initialize tracing with structured logging
pub fn init_tracing() {
    use tracing_subscriber::{layer::SubscriberExt, util::SubscriberInitExt, EnvFilter};

    // Check if OTEL endpoint is configured
    let otel_endpoint = std::env::var("OTEL_EXPORTER_OTLP_ENDPOINT").ok();

    let subscriber = tracing_subscriber::registry()
        .with(EnvFilter::from_default_env())
        .with(tracing_subscriber::fmt::layer().json());

    if otel_endpoint.is_some() {
        // Initialize OpenTelemetry if configured
        // This would require the opentelemetry crate setup
        // For now, just use structured logging
        info!("OpenTelemetry endpoint configured but OTLP support requires additional setup");
    }

    subscriber.init();
}

/// Create observability router
pub fn observability_router(metrics: Arc<MetricsRegistry>, health: Arc<HealthChecker>) -> Router {
    Router::new()
        .route("/health", axum::routing::get(health_handler))
        .route("/metrics", axum::routing::get(metrics_handler))
        .route("/ready", axum::routing::get(ready_handler))
        .route("/live", axum::routing::get(live_handler))
        .with_state(ObservabilityState { metrics, health })
}

#[derive(Clone)]
struct ObservabilityState {
    metrics: Arc<MetricsRegistry>,
    health: Arc<HealthChecker>,
}

async fn health_handler(State(state): State<ObservabilityState>) -> Json<HealthStatus> {
    let status = state.health.check_all().await;
    Json(status)
}

async fn metrics_handler(State(state): State<ObservabilityState>) -> Result<String, StatusCode> {
    state
        .metrics
        .export_prometheus()
        .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)
}

async fn ready_handler(State(state): State<ObservabilityState>) -> StatusCode {
    let status = state.health.check_all().await;
    if status.status == "healthy" {
        StatusCode::OK
    } else {
        StatusCode::SERVICE_UNAVAILABLE
    }
}

async fn live_handler() -> StatusCode {
    StatusCode::OK
}

/// Background metrics reporter
pub async fn start_metrics_reporter(metrics: Arc<MetricsRegistry>) {
    let mut interval = interval(Duration::from_secs(60));

    loop {
        interval.tick().await;

        // Log the counters that are actually emitted: provider model calls
        // completed by the LLM client and the agent transport adapter.
        let (llm_ok, llm_error) = metrics.control_loop.llm_request_counts();
        info!(
            llm_requests_ok = llm_ok,
            llm_requests_error = llm_error,
            "Metrics snapshot"
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn metrics_export_has_no_never_incremented_series() {
        let metrics = MetricsRegistry::new().unwrap();
        metrics.control_loop.observe_llm_request(true, 3, 5, 0.5);

        let output = metrics.export_prometheus().unwrap();
        assert!(
            output.contains("hsm_llm_requests_total{outcome=\"ok\"} 1"),
            "the emitted LLM series must be exported: {output}"
        );
        for dead in [
            "hsm_http_requests_total",
            "hsm_http_request_duration_seconds",
            "hsm_active_connections",
            "hsm_legacy_llm_requests_total",
            "hsm_llm_latency_milliseconds",
            "hsm_tool_executions_total",
            "hsm_failures_total",
            "hsm_council_decisions_total",
            "hsm_promises_kept_total",
            "hsm_promises_broken_total",
        ] {
            assert!(
                !output.contains(dead),
                "{dead} has no emitter and must not be exported"
            );
        }
    }

    #[test]
    fn test_health_status() {
        let status = HealthStatus {
            status: "healthy".to_string(),
            version: "1.0.0".to_string(),
            uptime_seconds: 3600,
            checks: vec![ComponentHealth {
                name: "database".to_string(),
                status: "healthy".to_string(),
                message: None,
                latency_ms: 5,
            }],
        };

        let json = serde_json::to_string(&status).unwrap();
        assert!(json.contains("healthy"));
    }

    #[test]
    fn parses_portable_df_available_percent() {
        let output = "Filesystem 1024-blocks Used Available Capacity Mounted on\n/dev/disk1 100 91 9 91% /\n";
        assert_eq!(parse_df_available_percent(output).unwrap(), 9.0);
    }

    #[test]
    fn alert_dedupe_suppresses_repeats_inside_the_window_only() {
        let mut seen = HashMap::new();
        let window = Duration::from_secs(300);
        let t0 = Instant::now();

        assert!(alert_dedupe_admit(&mut seen, "budget", t0, window));
        assert!(
            !alert_dedupe_admit(&mut seen, "budget", t0 + Duration::from_secs(299), window),
            "the same title inside the window is suppressed"
        );
        assert!(
            alert_dedupe_admit(&mut seen, "other", t0 + Duration::from_secs(1), window),
            "a different title is independent"
        );
        assert!(
            alert_dedupe_admit(&mut seen, "budget", t0 + Duration::from_secs(301), window),
            "the title is admitted again once the window has elapsed"
        );
    }

    #[test]
    fn alert_dedupe_memory_is_bounded_and_fails_open() {
        let mut seen = HashMap::new();
        let window = Duration::from_secs(300);
        let t0 = Instant::now();
        for index in 0..(ALERT_DEDUPE_MAX_TITLES + 10) {
            assert!(alert_dedupe_admit(
                &mut seen,
                &format!("title-{index}"),
                t0,
                window
            ));
        }
        assert_eq!(seen.len(), ALERT_DEDUPE_MAX_TITLES);
    }

    #[test]
    fn alert_webhook_rejects_non_http_urls() {
        let err = validate_alert_webhook_url("file:///tmp/alert").unwrap_err();
        assert!(err.to_string().contains("only http/https URLs"));
    }
}
