//! teamd — Multi-Tenant Autonomous Business Team Server
//!
//! Serves the HSM-II Team API on port 8788, providing multi-tenant
//! management of autonomous business agent teams.
//!
//! Usage:
//!     cargo run --bin teamd -- --bind 127.0.0.1:8788
//!
//! Environment:
//!     HSM_DATA_DIR  — Base directory for file storage (default: ~/.hsmii)
//!
//! Tenant and auth state are stored as JSON files under HSM_DATA_DIR only.
//! HSM_ROODB_URL is not read on this path — TenantRegistry has no RooDB
//! backend — unlike main.rs/hypergraphd.rs, which do use that variable.

use std::net::SocketAddr;
use std::path::PathBuf;
use std::sync::Arc;

use axum::{
    middleware,
    routing::{get, post, put},
    Router,
};
use clap::Parser;
use tracing::info;

use hyper_stigmergy::auth::{PersistentAuthManager, TenantAuthState};
use hyper_stigmergy::outcome_inference::OutcomeInferenceEngine;
use hyper_stigmergy::server::cors::build_cors_layer;
use hyper_stigmergy::team_api::{self, TeamAppState};
use hyper_stigmergy::tenant::TenantRegistry;
use hyper_stigmergy::usage_tracker::UsageTracker;

// ═══════════════════════════════════════════════════════════════════
// CLI Arguments
// ═══════════════════════════════════════════════════════════════════

#[derive(Parser, Debug)]
#[command(
    name = "teamd",
    about = "HSM-II Multi-Tenant Autonomous Business Team Server"
)]
struct Args {
    /// Address to bind the server to.
    #[arg(long, default_value = "127.0.0.1:8788")]
    bind: String,

    /// Base directory for tenant data and auth persistence.
    /// Defaults to ~/.hsmii if not specified.
    #[arg(long)]
    data_dir: Option<String>,

    /// Usage flush interval in seconds. Must be greater than 0: tokio's
    /// interval timer panics on a zero duration, and that panic would
    /// otherwise surface only as a silently-dead flush loop.
    #[arg(long, default_value_t = 300, value_parser = parse_nonzero_seconds)]
    flush_interval: u64,
}

/// Clap value parser rejecting a zero flush interval before it can reach
/// `tokio::time::interval`, which panics on a zero `Duration`.
fn parse_nonzero_seconds(s: &str) -> Result<u64, String> {
    let value: u64 = s
        .parse()
        .map_err(|_| format!("`{s}` is not a valid number of seconds"))?;
    if value == 0 {
        return Err(
            "flush interval must be greater than 0 (tokio::time::interval panics on 0)"
                .to_string(),
        );
    }
    Ok(value)
}

// ═══════════════════════════════════════════════════════════════════
// Main
// ═══════════════════════════════════════════════════════════════════

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    // Initialise tracing
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| "teamd=info,hyper_stigmergy=info,tower_http=info".into()),
        )
        .init();

    let args = Args::parse();

    // ── Resolve data directory ──────────────────────────────────────
    let base_dir = match &args.data_dir {
        Some(d) => PathBuf::from(d),
        None => {
            let env_dir = std::env::var("HSM_DATA_DIR").ok();
            match env_dir {
                Some(d) => PathBuf::from(d),
                None => dirs::home_dir()
                    .map(|h| h.join(".hsmii"))
                    .unwrap_or_else(|| PathBuf::from(".hsmii")),
            }
        }
    };
    std::fs::create_dir_all(&base_dir)?;
    info!(data_dir = %base_dir.display(), "Data directory resolved");

    // ── Initialise services ─────────────────────────────────────────
    let auth_dir = base_dir.join("auth");
    std::fs::create_dir_all(&auth_dir)?;

    // Falling back to a fresh (empty) key store on a load error would let the
    // next persist() overwrite api_keys.json with only the newly created key,
    // permanently locking out every existing tenant. Refuse to start instead
    // so a corrupt or unreadable auth store gets fixed rather than silently
    // discarded.
    let auth = Arc::new(PersistentAuthManager::load(&auth_dir).map_err(|e| {
        anyhow::anyhow!("Failed to load auth state from {}: {e}", auth_dir.display())
    })?);
    info!("Auth manager initialised");

    let registry = Arc::new(TenantRegistry::new(&base_dir));
    info!(
        tenant_count = registry.tenant_count().await,
        "Tenant registry loaded"
    );

    let usage = Arc::new(UsageTracker::new(&base_dir));
    info!("Usage tracker initialised");

    // Start background flush loop for usage metrics
    usage.start_flush_loop(args.flush_interval);
    info!(
        interval_secs = args.flush_interval,
        "Usage flush loop started"
    );

    // ── Initialise outcome inference engine ────────────────────────
    let inference = Arc::new(OutcomeInferenceEngine::with_defaults(&base_dir));
    info!("Outcome inference engine initialised");

    // Start background sweep loop: infer outcomes from behavioral signals
    // every 5 minutes, feed results into each tenant's DreamAdvisor.
    let sweep_registry = registry.clone();
    inference.start_sweep_loop(300, move |outcomes| {
        let reg = sweep_registry.clone();
        tokio::spawn(async move {
            for outcome in outcomes {
                // Weight the outcome by inference confidence.
                let quality = outcome.outcome.quality * outcome.outcome.confidence;
                match reg.get_orchestrator(&outcome.tenant_id).await {
                    Ok(orch) => {
                        let mut orch = orch.write().await;
                        if let Some(member) = orch.member_mut(outcome.assigned_role) {
                            member.record_outcome(
                                &outcome.domain,
                                outcome.outcome.success,
                                quality,
                            );
                        }
                        orch.refresh_dream_advisor();
                        if let Err(e) = orch.save() {
                            tracing::warn!(
                                tenant_id = %outcome.tenant_id,
                                error = %e,
                                "Failed to persist orchestrator after inferred outcome"
                            );
                        }
                    }
                    Err(e) => {
                        tracing::warn!(
                            tenant_id = %outcome.tenant_id,
                            error = %e,
                            "Failed to load orchestrator for inferred outcome"
                        );
                    }
                }
            }
        });
    });
    info!("Outcome inference sweep loop started (300s interval)");

    // ── Build application state ─────────────────────────────────────
    let app_state = TeamAppState {
        registry: registry.clone(),
        auth: auth.clone(),
        usage: usage.clone(),
        inference: Some(inference),
    };

    let tenant_auth_state = TenantAuthState { auth: auth.clone() };

    // ── Build router ────────────────────────────────────────────────
    // Public routes (no auth required)
    let public_routes = Router::new()
        .route("/api/v1/auth/register", post(team_api::register_tenant))
        .route("/api/v1/auth/token", post(team_api::get_token))
        .route("/health", get(team_api::health))
        .with_state(app_state.clone());

    // Protected routes (require tenant auth)
    let protected_routes = Router::new()
        // Team management
        .route("/api/v1/team", get(team_api::list_team))
        .route("/api/v1/team/:role", get(team_api::get_member))
        .route(
            "/api/v1/team/:role/status",
            put(team_api::update_member_status),
        )
        // Brand context
        .route(
            "/api/v1/brand",
            get(team_api::get_brand).put(team_api::update_brand),
        )
        // Tasks
        .route("/api/v1/tasks", post(team_api::submit_task))
        // Campaigns
        .route(
            "/api/v1/campaigns",
            post(team_api::create_campaign).get(team_api::list_campaigns),
        )
        .route("/api/v1/campaigns/:id", get(team_api::get_campaign))
        .route(
            "/api/v1/campaigns/:id/patterns",
            get(team_api::get_dream_patterns),
        )
        // Task outcomes (dream feedback loop)
        .route(
            "/api/v1/tasks/:id/outcome",
            post(team_api::record_task_outcome),
        )
        // Usage / billing
        .route("/api/v1/usage", get(team_api::get_usage))
        .route("/api/v1/plan", put(team_api::update_tenant_plan))
        // Apply auth middleware to all protected routes
        .route_layer(middleware::from_fn_with_state(
            tenant_auth_state,
            hyper_stigmergy::auth::require_tenant_auth,
        ))
        .with_state(app_state);

    let cors = build_cors_layer(
        "HSM_TEAMD_ALLOWED_ORIGINS",
        &["http://127.0.0.1:8788", "http://localhost:8788"],
        [
            axum::http::Method::GET,
            axum::http::Method::POST,
            axum::http::Method::PUT,
            axum::http::Method::DELETE,
            axum::http::Method::OPTIONS,
        ],
    );

    let app = Router::new()
        .merge(public_routes)
        .merge(protected_routes)
        .layer(cors);

    // ── Start server ────────────────────────────────────────────────
    let addr: SocketAddr = args.bind.parse()?;
    info!(
        bind = %addr,
        "Starting teamd — Multi-Tenant Autonomous Business Team Server"
    );

    let listener = tokio::net::TcpListener::bind(addr).await?;
    axum::serve(listener, app.into_make_service())
        .with_graceful_shutdown(async move {
            let signal = shutdown_signal().await;
            info!(signal, "teamd shutdown signal received; draining active requests");
        })
        .await?;

    // Flush after Axum has drained active requests; flushing in the shutdown
    // callback would snapshot usage before in-flight handlers finish and let
    // their final increments disappear when the process exits.
    if let Err(e) = usage.flush().await {
        tracing::error!(error = %e, "Failed to flush usage data during shutdown");
    }

    Ok(())
}

/// Wait for Ctrl+C (SIGINT) or, on Unix, SIGTERM, and report which one fired.
#[cfg(unix)]
async fn shutdown_signal() -> &'static str {
    match tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate()) {
        Ok(mut terminate) => {
            tokio::select! {
                result = tokio::signal::ctrl_c() => {
                    if let Err(error) = result {
                        tracing::error!(%error, "failed to receive teamd SIGINT");
                    }
                    "SIGINT"
                }
                _ = terminate.recv() => "SIGTERM"
            }
        }
        Err(error) => {
            tracing::error!(%error, "failed to install teamd SIGTERM handler");
            if let Err(error) = tokio::signal::ctrl_c().await {
                tracing::error!(%error, "failed to receive teamd SIGINT");
            }
            "SIGINT"
        }
    }
}

#[cfg(not(unix))]
async fn shutdown_signal() -> &'static str {
    if let Err(error) = tokio::signal::ctrl_c().await {
        tracing::error!(%error, "failed to receive teamd shutdown signal");
    }
    "shutdown signal"
}
