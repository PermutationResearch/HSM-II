//! Company console API for the Next.js dashboard (`web/company-console`).
//!
//! ```text
//! cargo run -p hyper-stigmergy --bin hsm_console -- --port 3847
//! # Optional: export HSM_COMPANY_OS_DATABASE_URL=postgres://user:pass@localhost:5432/db
//! cd web/company-console && npm run dev   # NEXT_PUBLIC_API_BASE=http://127.0.0.1:3847
//! ```
//!
//! Profile: env `HSMII_PROFILE`, or `--profile` / `-R` (`--hsm-profile` remains a compatibility
//! alias). The explicit `-R` short keeps `-p` available for the HTTP port.

use std::fs;
use std::net::SocketAddr;
use std::path::Path;
use std::sync::Arc;

use anyhow::Context;
use clap::Parser;
use hsm_api_contract::canonical_input_digest;
use tracing_subscriber::EnvFilter;

use hyper_stigmergy::console::{console_app, ConsoleState, PublicReason, PublicRoutes};
use hyper_stigmergy::personal::resolve_hsmii_home;

#[path = "hsm_console/hsm_console_cli.rs"]
mod hsm_console_cli;

use hsm_console_cli::Args;

#[cfg(unix)]
async fn shutdown_signal() -> &'static str {
    match tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate()) {
        Ok(mut terminate) => {
            tokio::select! {
                result = tokio::signal::ctrl_c() => {
                    if let Err(error) = result {
                        tracing::error!(%error, "failed to receive Company OS SIGINT");
                    }
                    "SIGINT"
                }
                _ = terminate.recv() => "SIGTERM"
            }
        }
        Err(error) => {
            tracing::error!(%error, "failed to install Company OS SIGTERM handler");
            if let Err(error) = tokio::signal::ctrl_c().await {
                tracing::error!(%error, "failed to receive Company OS SIGINT");
            }
            "SIGINT"
        }
    }
}

#[cfg(not(unix))]
async fn shutdown_signal() -> &'static str {
    if let Err(error) = tokio::signal::ctrl_c().await {
        tracing::error!(%error, "failed to receive Company OS shutdown signal");
    }
    "shutdown signal"
}

/// Worker-thread stack for the Company OS runtime.
///
/// The unattended dispatch future (`execute_worker_inner_for_surface_timed`)
/// is one large state machine — admission, host-model resolution, subagent
/// admission, prompt assembly and settlement in a single `async fn`. Tokio's
/// default worker stack is 2 MiB, which the unoptimized build of that path
/// exhausts outright; optimized frames are smaller but the margin was never
/// measured, and the failure mode is an abort of the whole process rather than
/// a refusal anyone can audit. State the stack explicitly instead of inheriting
/// a default nothing here was sized against.
const COMPANY_RUNTIME_WORKER_STACK_BYTES: usize = 8 * 1024 * 1024;

fn main() -> anyhow::Result<()> {
    tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .thread_stack_size(COMPANY_RUNTIME_WORKER_STACK_BYTES)
        .build()
        .context("build Company OS console runtime")?
        .block_on(run())
}

async fn run() -> anyhow::Result<()> {
    tracing_subscriber::fmt()
        .with_env_filter(
            EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new("info")),
        )
        .init();

    // Load EVERY env file in the shared contract, from the package root rather
    // than the shell cwd, so `HSM_COMPANY_OS_DATABASE_URL` is found even when
    // started from e.g. `web/company-console`.
    //
    // This used to load only `.env`, which meant the server never read
    // `.env.br-bv.local` however it was launched — it worked solely because a
    // wrapper script happened to export the extras. A server started any other
    // way came up without the Beads executor credential and answered 401 to
    // every governed evidence write. The file list now lives in one place
    // (`config/env-files.txt`) that the shell launchers read too.
    //
    // Iterated in REVERSE because `dotenvy::from_path` never overrides an
    // already-set variable: applying the last-listed file first makes it win
    // among files, while the ambient process environment still beats them all.
    // That is exactly the precedence `config_contract::resolve` reports.
    let repo_root = Path::new(env!("CARGO_MANIFEST_DIR"));
    // Private integration runs must never import credentials from checkout or cwd files.
    if std::env::var("HSM_COMPANY_OS_IGNORE_ENV_FILES")
        .ok()
        .as_deref()
        != Some("1")
    {
        for relative in hyper_stigmergy::company_os::config_contract::env_files(repo_root)
            .iter()
            .rev()
        {
            let path = repo_root.join(relative);
            if !path.is_file() {
                continue;
            }
            if let Err(e) = dotenvy::from_path(&path) {
                tracing::warn!(path = %path.display(), error = %e, "failed to parse env file");
            }
        }
        // Optional: `.env` in the current working directory (only fills vars still unset).
        // A missing file is expected and silent; a malformed one is not — warn the
        // same way the contract env-files loop above does, so it doesn't just
        // leave vars unset with no signal.
        if let Err(e) = dotenvy::dotenv() {
            if !e.not_found() {
                tracing::warn!(error = %e, "failed to parse .env in current working directory");
            }
        }
    }

    let args = Args::parse();

    // Diagnostic-only: report configuration resolution and exit before any
    // database, migration, HTTP, or credential-boundary work. This has to run
    // ahead of the credential-boundary validation below — it is the
    // diagnostic meant for exactly a misconfigured boundary, so it must stay
    // reachable even when the boundary itself would refuse to validate, and
    // clap's own --help handling needs `Args::parse()` to run before anything
    // that can abort the process.
    if args.config_check {
        use hyper_stigmergy::company_os::config_contract;
        let reports = config_contract::resolve(repo_root);
        print!(
            "{}",
            config_contract::render_report(&reports, &config_contract::env_files(repo_root))
        );
        let unsatisfied = reports.iter().filter(|r| r.is_unsatisfied()).count();
        // Non-zero exit so a launcher or CI step can gate on this.
        std::process::exit(if unsatisfied == 0 { 0 } else { 1 });
    }

    // Validate the credential boundary before policy, worker, router, or
    // provider setup can acquire any authority. The pure core config also
    // ensures an enabled boundary cannot silently degrade to the legacy lane.
    company_os_core::credential_boundary::CredentialBoundaryConfig::from_env()
        .map_err(anyhow::Error::msg)?;

    // Every model turn this server runs must name a workspace root; a tool call
    // without one is refused rather than resolved against the whole host.
    hyper_stigmergy::harness::require_tool_workspace_root();

    hyper_stigmergy::policy_config::ensure_loaded();
    hyper_stigmergy::telemetry::init_from_env();
    let _telemetry_session = hyper_stigmergy::telemetry::start_session_guard();

    if args.dump_composition {
        let snapshot = hyper_stigmergy::company_os::runtime_composition::current();
        println!(
            "{}",
            serde_json::to_string_pretty(&serde_json::json!({
                "composition": snapshot.manifest_json(),
                "digest": snapshot.digest,
            }))?
        );
        return Ok(());
    }

    if args.dump_profile {
        let profile = hyper_stigmergy::company_os::runtime_composition::layered_current();
        println!("{}", serde_json::to_string_pretty(&profile)?);
        return Ok(());
    }

    if let Some(path) = args.profile_diff {
        let bytes = fs::read(&path)
            .with_context(|| format!("read redacted composition baseline {}", path.display()))?;
        let baseline: serde_json::Value = serde_json::from_slice(&bytes)
            .with_context(|| format!("parse redacted composition baseline {}", path.display()))?;
        let (baseline_document, baseline_kind, before_digest) = if baseline
            .get("schema")
            .and_then(serde_json::Value::as_str)
            == Some(hyper_stigmergy::company_os::runtime_composition::PROFILE_SCHEMA)
        {
            hyper_stigmergy::company_os::runtime_composition::validate_redacted_profile(&baseline)
                .map_err(anyhow::Error::msg)?;
            let digest = baseline
                .get("digest")
                .and_then(serde_json::Value::as_str)
                .unwrap_or_default()
                .to_owned();
            (
                baseline
                    .get("effective")
                    .cloned()
                    .ok_or_else(|| anyhow::anyhow!("layered profile has no effective document"))?,
                "layered_profile",
                digest,
            )
        } else {
            hyper_stigmergy::company_os::runtime_composition::validate_redacted_composition(
                &baseline,
            )
            .map_err(anyhow::Error::msg)?;
            (
                baseline.clone(),
                "composition",
                canonical_input_digest(&baseline),
            )
        };
        let (after_document, after_kind, after_digest) = if baseline_kind == "layered_profile" {
            let profile = hyper_stigmergy::company_os::runtime_composition::layered_current();
            (profile.effective, "layered_profile", profile.digest)
        } else {
            let composition = hyper_stigmergy::company_os::runtime_composition::current();
            (composition.document, "composition", composition.digest)
        };
        println!(
            "{}",
            serde_json::to_string_pretty(&serde_json::json!({
                "schema": "company_os.runtime_composition_diff.v1",
                "before_kind": baseline_kind,
                "after_kind": after_kind,
                "before_digest": before_digest,
                "after_digest": after_digest,
                "changes": hyper_stigmergy::company_os::runtime_composition::composition_diff(&baseline_document, &after_document),
                "governance": {"diagnostic_only": true, "activation": "runtime_policy_activation"}
            }))?
        );
        return Ok(());
    }

    // The bearer requirement runs after the diagnostic-only exits above
    // (--config-check, --dump-composition, --dump-profile, --profile-diff
    // never serve HTTP or touch the database) so those diagnostics stay
    // usable without a configured transport bearer.
    if !args.migrate_only {
        let has_transport_bearer = std::env::var("HSM_COMPANY_API_BEARER_TOKEN")
            .ok()
            .map(|value| value.trim().to_string())
            .filter(|value| !value.is_empty())
            .or_else(|| {
                std::env::var("HSM_COMPANY_API_TOKEN")
                    .ok()
                    .map(|value| value.trim().to_string())
                    .filter(|value| !value.is_empty())
            })
            .is_some();
        let explicit_test_no_auth = [
            "HSM_COMPANY_API_ALLOW_NO_AUTH",
            "HSM_COMPANY_OS_TEST_ALLOW_NO_AUTH",
        ]
        .into_iter()
        .all(|name| {
            std::env::var(name).ok().is_some_and(|value| {
                matches!(
                    value.trim().to_ascii_lowercase().as_str(),
                    "1" | "true" | "yes" | "on"
                )
            })
        });
        anyhow::ensure!(
            has_transport_bearer || explicit_test_no_auth,
            "Company OS refuses to start without HSM_COMPANY_API_BEARER_TOKEN (use HSM_COMPANY_API_ALLOW_NO_AUTH=1 together with HSM_COMPANY_OS_TEST_ALLOW_NO_AUTH=1 only for explicit test mode)"
        );
    }

    let home = resolve_hsmii_home(args.config, args.hsm_profile.as_deref());

    if args.migrate_only {
        let company_db = hyper_stigmergy::company_os::connect_optional_for_migration().await?;
        anyhow::ensure!(
            company_db.is_some(),
            "--migrate-only requires HSM_COMPANY_OS_MIGRATION_DATABASE_URL"
        );
        tracing::info!("Company OS migrations applied successfully");
        return Ok(());
    }
    // Bind before the slow startup below (pools, migrations, workers). The
    // kernel queues connections that arrive meanwhile and the first accept
    // answers them, so a client racing a launch or a launcher restore waits
    // instead of failing with a bare "error sending request for url" refusal.
    // A held port also fails here, before any migration runs.
    let addr: SocketAddr = format!("{}:{}", args.bind_host, args.listen_port).parse()?;
    let listener = tokio::net::TcpListener::bind(addr)
        .await
        .with_context(|| {
            format!(
                "cannot bind {addr} (e.g. address already in use / os error 48); another hsm_console may hold port {} — try: lsof -nP -iTCP:{} -sTCP:LISTEN",
                args.listen_port, args.listen_port
            )
        })?;
    let company_pools = hyper_stigmergy::company_os::connect_optional_pools().await?;
    let company_db = company_pools.as_ref().map(|pools| pools.runtime.clone());
    let observability_db = company_pools.as_ref().map(|pools| pools.read_only.clone());
    if company_db.is_some() {
        tracing::info!("Company OS: PostgreSQL connected");
    } else {
        let env_files = hyper_stigmergy::company_os::config_contract::env_files(repo_root);
        let present: Vec<String> = env_files
            .iter()
            .map(|relative| {
                let exists = repo_root.join(relative).is_file();
                format!("{relative}{}", if exists { "" } else { " (absent)" })
            })
            .collect();
        tracing::info!(
            env_files = %present.join(", "),
            "Company OS: disabled — set non-empty HSM_COMPANY_OS_DATABASE_URL in one of the contract env files (see .env.example) or export it, then restart hsm_console. Run with --config-check to see how every declared variable resolves."
        );
    }

    // Product spine: the Postgres Company OS ledger is the only world model this
    // binary serves. The in-process Paperclip experiment is a plugin behind the
    // `paperclip-experiments` Cargo feature and is never composed here.
    let state = ConsoleState::with_database_pools(home.clone(), company_pools);
    // The managed desktop runtime owns this registration for its full lifetime.
    // The helper is opt-in and receives input only through governed desktop routes.
    // Plugin ring: the desktop family owns this hook (docs/company-os/PLUGIN_RING.md).
    #[cfg(feature = "desktop-control")]
    let _desktop_control_registration = hyper_stigmergy::company_os::desktop_control::local_adapter::register_local_desktop_adapter_from_environment()
        .map_err(anyhow::Error::msg)?;
    let runtime_shutdown = state.runtime_shutdown.clone();
    hyper_stigmergy::company_os::start_execution_controller_supervisor(state.clone());
    let mut unattended_workers =
        hyper_stigmergy::company_os::worker_supervisor::WorkerSupervisor::new();
    if let Some(pool) = state.company_db.clone() {
        // Started before its consumers so the subscription is live by the time
        // they take their first tick. Ordering is a courtesy rather than a
        // requirement — a wake published with no loop parked is held as a
        // permit — but it keeps the boot window free of avoidable backstop
        // waits.
        let work_wake_listener =
            hyper_stigmergy::company_os::work_wake::start_wake_listener(pool.clone());
        if work_wake_listener.is_some() {
            tracing::info!(
                "Company OS work-wake listener started (HSM_WORK_WAKE=0 disables; loops fall back to their backstop intervals)"
            );
        }
        unattended_workers.retain(work_wake_listener);
        // Ledger -> OpenTelemetry span projection (HSM_OTEL_LEDGER_PROJECTION=1).
        // Detached on purpose: it is a lossy view over the ledger and its
        // failure must never hold up or restart the governed runtime.
        if hyper_stigmergy::company_os::otel_projection::start_ledger_projection(pool.clone())
            .is_some()
        {
            tracing::info!("Company OS ledger span projection started (OTLP)");
        }
        // Continuous scoring of finished runs (HSM_LIVE_SCORING=1): three
        // deterministic signals recorded as quality verdicts bound to the
        // company's current eval-pack dataset. Evidence only; promotes nothing.
        if hyper_stigmergy::company_os::live_scoring::start_live_scoring(pool.clone()).is_some() {
            tracing::info!("Company OS live scoring started");
        }
        // Opt-in fleet heartbeat (HSM_TELEMETRY=1): health and counters to the
        // configured collector, nothing else. Off by default; see TELEMETRY.md.
        #[cfg(feature = "fleet-telemetry")]
        if hyper_stigmergy::company_os::fleet_telemetry::spawn_heartbeat(pool.clone()).is_some() {
            tracing::info!("Company OS fleet heartbeat started");
        }
        let automation_worker = hyper_stigmergy::company_os::start_automation_worker(state.clone());
        if automation_worker.is_some() {
            tracing::info!("Company OS automation worker started");
        }
        unattended_workers.retain(automation_worker);
        let agent_chat_completion_worker =
            hyper_stigmergy::company_os::agent_chat_completion::start(state.clone());
        if agent_chat_completion_worker.is_some() {
            tracing::info!("Company OS AgentChat completion delivery worker started");
        }
        unattended_workers.retain(agent_chat_completion_worker);
        let native_worker_reclaimer =
            hyper_stigmergy::company_os::start_native_worker_reclaimer(state.clone()).await;
        if native_worker_reclaimer.is_some() {
            tracing::info!("Company OS native worker reclaimer started");
        }
        unattended_workers.retain(native_worker_reclaimer);
        let worker_environment_lease_reconciler =
            hyper_stigmergy::company_os::start_worker_environment_lease_reconciler(state.clone())
                .await;
        if worker_environment_lease_reconciler.is_some() {
            tracing::info!("Company OS worker environment lease reconciler started");
        }
        unattended_workers.retain(worker_environment_lease_reconciler);
        unattended_workers.retain(hyper_stigmergy::company_os::start_ttsr_worker(
            state.clone(),
        ));
        tracing::info!("Company OS governed TTSR worker evaluated");
        unattended_workers.retain(hyper_stigmergy::company_os::start_oauth_refresh_worker(
            pool.clone(),
        ));
        tracing::info!(
            "Company OS OAuth token refresh worker evaluated (HSM_OAUTH_REFRESH_WORKER=0 disables)"
        );
        let reputation_outbox_dispatcher =
            hyper_stigmergy::company_os::reputation_outbox::start(pool.clone());
        if reputation_outbox_dispatcher.is_some() {
            tracing::info!("Company OS verified reputation-outcome dispatcher started");
        }
        unattended_workers.retain(reputation_outbox_dispatcher);
        let daemon_scheduler = hyper_stigmergy::company_os::start_daemon_scheduler(pool.clone());
        if daemon_scheduler.is_some() {
            tracing::info!(
                "Company OS daemon scheduler started (supervised; 60-s interval; HSM_DAEMON_SCHEDULER=0 disables)"
            );
        }
        unattended_workers.retain(daemon_scheduler);
        let replanner = hyper_stigmergy::company_os::replanner::start_replanner(pool.clone());
        if replanner.is_some() {
            tracing::info!(
                "Company OS replanner started (120-s interval; HSM_REPLANNER=0 disables)"
            );
        }
        unattended_workers.retain(replanner);
        let retention_collector =
            hyper_stigmergy::company_os::retention_collector::start_retention_collector(
                pool.clone(),
            );
        if retention_collector.is_some() {
            tracing::info!(
                "Company OS retention collector started (1-h interval; HSM_RETENTION_COLLECTOR=0 disables)"
            );
        }
        unattended_workers.retain(retention_collector);
        unattended_workers.retain(hyper_stigmergy::company_os::memory_source_watch::start(
            pool.clone(),
        ));
        tracing::info!(
            "Company OS memory source watcher evaluated (HSM_MEMORY_SOURCE_WATCHER=0 disables)"
        );
        unattended_workers.retain(hyper_stigmergy::company_os::memory_consolidation::start(
            pool.clone(),
        ));
        let governance_canary_daemon =
            hyper_stigmergy::company_os::control_liveness::start_canary_daemon(pool.clone());
        if governance_canary_daemon.is_some() {
            tracing::info!(
                "Company OS governance canary daemon started (6-h interval; HSM_GOVERNANCE_CANARY=0 disables)"
            );
        }
        unattended_workers.retain(governance_canary_daemon);
        let sensor_poller =
            hyper_stigmergy::company_os::wait_poller::start_wait_poller(pool.clone());
        if sensor_poller.is_some() {
            tracing::info!(
                "Company OS sensor poller started (wakes on park, else sleeps to the next due condition, 15-s backstop; HSM_WAIT_POLLER=0 disables)"
            );
        }
        unattended_workers.retain(sensor_poller);
        // Both reconcilers belong to plugin-ring families; the pool is only
        // read when at least one of them is compiled in.
        #[cfg_attr(
            not(any(feature = "external-adapters", feature = "beads-bridge")),
            allow(unused_variables)
        )]
        let reconciliation_pool = state
            .company_db_reconciliation
            .clone()
            .unwrap_or_else(|| pool.clone());
        #[cfg(feature = "external-adapters")]
        {
            let external_adapter_reconciler =
                hyper_stigmergy::company_os::external_adapter::start_external_adapter_reconciler(
                    reconciliation_pool.clone(),
                );
            if external_adapter_reconciler.is_some() {
                tracing::info!(
                    "External adapter reconciler started (30-s interval; HSM_EXTERNAL_ADAPTER_RECONCILE=0 disables)"
                );
            }
            unattended_workers.retain(external_adapter_reconciler);
        }
        #[cfg(feature = "beads-bridge")]
        {
            let bead_correlation_reconciler =
                hyper_stigmergy::company_os::bead_correlation::start_correlation_reconciler(
                    reconciliation_pool,
                );
            if bead_correlation_reconciler.is_some() {
                tracing::info!(
                    "Bead correlation reconciler started (120-s interval; HSM_BEAD_CORRELATION_RECONCILE=0 disables)"
                );
            }
            unattended_workers.retain(bead_correlation_reconciler);
        }
    }
    tracing::info!(
        retained_workers = unattended_workers.retained_workers(),
        "Company OS unattended worker supervisors retained for process lifetime"
    );
    let metrics = Arc::new(hyper_stigmergy::observability::MetricsRegistry::new()?);
    // Publish the control-loop handle before any request can be served, so the
    // admission middleware and broker daemon emit from their very first call
    // rather than silently no-opping through startup.
    if !hyper_stigmergy::control_loop_metrics::install(metrics.control_loop.clone()) {
        tracing::warn!("control-loop metrics were already installed; keeping the first handle");
    }
    // Same rule for alerts: publish the manager before any emitter can run, so
    // budget/reconciler/gateway-cap alerts reach ALERT_WEBHOOKS instead of only
    // the log.
    if !hyper_stigmergy::observability::install_alert_manager(Arc::new(
        hyper_stigmergy::observability::AlertManager::new(),
    )) {
        tracing::warn!("alert manager was already installed; keeping the first handle");
    }
    let mut health = hyper_stigmergy::observability::HealthChecker::new();
    health.add_check(Box::new(
        hyper_stigmergy::observability::DatabaseHealthCheck::new(observability_db),
    ));
    health.add_check(Box::new(
        hyper_stigmergy::observability::DiskHealthCheck::new(10.0),
    ));
    let health = Arc::new(health);
    tokio::spawn(hyper_stigmergy::observability::start_metrics_reporter(
        metrics.clone(),
    ));
    // The observability endpoints are public by design: a liveness/readiness
    // probe and a Prometheus scraper cannot present the Company API bearer.
    // They enter through `PublicRoutes` so the console's reviewed manifest is
    // the one place an unauthenticated route can come from; before this they
    // were merged onto the finished app, outside every layer, unlisted.
    let app = console_app(
        state,
        PublicRoutes::new()
            .foreign(
                hyper_stigmergy::observability::observability_router(metrics, health),
                &["/health", "/metrics", "/ready", "/live"],
                PublicReason(
                    "liveness/readiness probes and Prometheus scrape cannot carry the API bearer",
                ),
            )
            .foreign(
                hyper_stigmergy::company_os::session_gateway::router(),
                &["/api/session-gateway/:upstream/*path"],
                PublicReason(
                    "model sessions must not hold the API bearer; every request is checked against a run-scoped session token",
                ),
            ),
    );

    tracing::info!(%addr, home = %home.display(), "HSM company console API");

    let server_result = axum::serve(listener, app)
        .with_graceful_shutdown(async move {
            let signal = shutdown_signal().await;
            runtime_shutdown.request();
            tracing::info!(
                signal,
                effect_outcome = "reconciliation_required_if_started",
                "Company OS {signal} received; cancelling active HTTP, provider, and tool futures"
            );
        })
        .await;
    let stopped_workers = unattended_workers.shutdown().await;
    tracing::info!(
        stopped_workers,
        "Company OS unattended worker supervisors stopped cleanly"
    );
    server_result?;
    Ok(())
}
