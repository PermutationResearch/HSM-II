//! hsm-daemon — Presence-only compatibility daemon for Company OS.
//!
//! Registers a machine/agent identity and maintains its heartbeat for the Runtime
//! Dashboard. The former poll/checkout/local-process execution lane is retired:
//! Company work must enter the canonical governed worker or external-adapter
//! protocol so approval, sandbox, cancellation, and refusal receipts remain
//! authoritative.
//!
//! This is the Rust equivalent of Statica's local daemon — it replaces the separate
//! Go process with a native binary that integrates directly with the Company OS API.
//!
//! # Configuration (env vars)
//!
//! | Variable                   | Default          | Description                              |
//! |----------------------------|------------------|------------------------------------------|
//! | `HSM_API_BASE`             | (required)       | e.g. `http://localhost:3847`             |
//! | `HSM_COMPANY_ID`           | (required)       | UUID of the company to watch             |
//! | `HSM_DAEMON_AGENT_REF`     | (required)       | The `owner_persona` this daemon reports presence for |
//! | `HSM_DAEMON_CREDENTIAL`    | (required)       | Company-bound daemon service credential  |
//!
//! # Usage
//!
//! ```bash
//! HSM_API_BASE=http://localhost:3847 \
//! HSM_COMPANY_ID=<uuid> \
//! HSM_DAEMON_AGENT_REF=eng-lead \
//! HSM_DAEMON_CREDENTIAL=<token> \
//!   cargo run --bin hsm_daemon
//! ```

use std::time::Duration;

use anyhow::{bail, Context, Result};
use futures_util::StreamExt;
use hyper_stigmergy::company_os::daemon_auth::DAEMON_CREDENTIAL_HEADER;

use hsm_api_contract::{DeregisterDaemonRequest, HeartbeatDaemonRequest, RegisterDaemonRequest};
use reqwest::Client;
use serde_json::json;
use tracing::{info, warn};

const DAEMON_VERSION: &str = env!("CARGO_PKG_VERSION");
const MAX_API_RESPONSE_BYTES: usize = 1024 * 1024;

fn with_api_auth(cfg: &Config, req: reqwest::RequestBuilder) -> reqwest::RequestBuilder {
    if let Some(ref token) = cfg.api_bearer {
        req.bearer_auth(token)
    } else {
        req
    }
}

/// Daemon registry lifecycle (register / heartbeat / deregister) carries BOTH
/// credentials, because two independent gates apply and they are not the same
/// check.
///
/// `Authorization` still carries the Company API transport bearer: every
/// `/api/company/*` route is wrapped by `require_company_api_transport`, which
/// compares that header against the configured transport token. The daemon
/// service credential travels separately in `DAEMON_CREDENTIAL_HEADER`, and it
/// is what the server derives the authoritative (company_id, device_id,
/// agent_ref) from — refusing any request whose body claims a different
/// identity. Putting the credential in `Authorization` instead makes the lane
/// unreachable: the two gates then demand different values from one header.
fn with_daemon_auth(cfg: &Config, req: reqwest::RequestBuilder) -> reqwest::RequestBuilder {
    with_api_auth(cfg, req).header(DAEMON_CREDENTIAL_HEADER, &cfg.daemon_credential)
}

// ── Config ────────────────────────────────────────────────────────────────────

#[derive(Clone)]
struct Config {
    api_base: String,
    /// Transport bearer for the Company OS health and registry lanes. NOT
    /// accepted as daemon identity.
    api_bearer: Option<String>,
    /// Company-bound daemon service credential, minted by `hsm_daemon_credential`.
    /// Required: the daemon cannot register without an identity to register as.
    daemon_credential: String,
    company_id: String,
    agent_ref: String,
    heartbeat_interval: Duration,
    device_id: String,
    host: String,
    platform: String,
    detected_clis: Vec<String>,
}

/// Probe `PATH` for known agent CLIs so the Runtime Dashboard can show which
/// agents are actually executable on this machine.
fn detect_clis() -> Vec<String> {
    const CANDIDATES: &[&str] = &[
        "claude",
        "codex",
        "openclaw",
        "opencode",
        "hermes",
        "gemini",
        "pi",
        "cursor-agent",
        "kimi",
        "kiro",
    ];
    let mut found = Vec::new();
    for cli in CANDIDATES {
        if which::which(cli).is_ok() {
            found.push((*cli).to_string());
        }
    }
    found
}

fn machine_device_id() -> String {
    // Per-machine ID — the hostname, plus $HSM_DAEMON_DEVICE_SUFFIX when set.
    // Two daemons on the same host (different agent_ref) register under the
    // same device_id unless each is given a distinct HSM_DAEMON_DEVICE_SUFFIX
    // (or $HSM_DAEMON_DEVICE_ID is set explicitly).
    let host = hostname::get()
        .ok()
        .and_then(|h| h.into_string().ok())
        .unwrap_or_else(|| "unknown-host".into());
    let suffix = std::env::var("HSM_DAEMON_DEVICE_SUFFIX").unwrap_or_default();
    if suffix.is_empty() {
        host
    } else {
        format!("{host}/{suffix}")
    }
}

fn current_platform() -> String {
    format!("{}-{}", std::env::consts::OS, std::env::consts::ARCH)
}

impl Config {
    fn from_env() -> Result<Self> {
        let api_base = std::env::var("HSM_API_BASE")
            .context("HSM_API_BASE is required (e.g. http://localhost:3847)")?;
        // Transport bearer for the task lanes only. HSM_DAEMON_AUTH_TOKEN is no
        // longer read here: conflating it with the daemon credential is exactly
        // how a shared transport bearer came to authorize daemon lifecycle.
        let api_bearer = std::env::var("HSM_COMPANY_API_BEARER_TOKEN")
            .ok()
            .or_else(|| std::env::var("HSM_COMPANY_API_TOKEN").ok())
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty());
        // Daemon capability credential. Fail closed at startup with an actionable
        // message rather than letting every register/heartbeat/deregister 401 —
        // the server refuses anything that is not a real daemon credential, so a
        // daemon without one can never do useful work.
        let daemon_credential = std::env::var("HSM_DAEMON_CREDENTIAL")
            .ok()
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
            .context(
                "HSM_DAEMON_CREDENTIAL is required: daemon lifecycle authenticates on a \
                 company-bound daemon service credential, not the Company API bearer. \
                 Mint one with:\n  \
                 cargo run --bin hsm_daemon_credential -- mint <company-uuid> <device-id> \
                 <agent-ref>\n\
                 The token is printed once and only its digest is stored; put it in \
                 HSM_DAEMON_CREDENTIAL. It must name this daemon's own device_id and \
                 agent_ref, because the server derives identity from the credential and \
                 rejects a request that claims a different one.",
            )?;
        let company_id =
            std::env::var("HSM_COMPANY_ID").context("HSM_COMPANY_ID is required (UUID)")?;
        let agent_ref = std::env::var("HSM_DAEMON_AGENT_REF").context(
            "HSM_DAEMON_AGENT_REF is required (owner_persona this daemon reports presence for)",
        )?;
        let heartbeat_secs: u64 = std::env::var("HSM_DAEMON_HEARTBEAT_INTERVAL")
            .ok()
            .and_then(|s| s.parse().ok())
            .unwrap_or(15);
        if heartbeat_secs == 0 {
            bail!(
                "HSM_DAEMON_HEARTBEAT_INTERVAL must be a positive number of seconds — 0 makes \
                 tokio::time::interval panic at startup; unset it to use the default of 15s"
            );
        }
        let device_id =
            std::env::var("HSM_DAEMON_DEVICE_ID").unwrap_or_else(|_| machine_device_id());
        let host = std::env::var("HSM_DAEMON_HOST").unwrap_or_else(|_| {
            hostname::get()
                .ok()
                .and_then(|h| h.into_string().ok())
                .unwrap_or_else(|| "unknown".into())
        });
        let detected_clis = detect_clis();

        Ok(Self {
            api_base: api_base.trim_end_matches('/').to_string(),
            api_bearer,
            daemon_credential,
            company_id,
            agent_ref,
            heartbeat_interval: Duration::from_secs(heartbeat_secs),
            device_id,
            host,
            platform: current_platform(),
            detected_clis,
        })
    }
}

// ── Daemon registration / heartbeat ───────────────────────────────────────────

async fn register_with_company_os(client: &Client, cfg: &Config) -> Result<()> {
    let url = format!(
        "{}/api/company/companies/{}/runtime/daemons/register",
        cfg.api_base, cfg.company_id
    );
    let mesh_role = std::env::var("HSM_DAEMON_MESH_ROLE").unwrap_or_else(|_| "orchestrator".into());
    let gpu = std::env::var("HSM_DAEMON_GPU")
        .map(|v| {
            let s = v.trim().to_ascii_lowercase();
            s == "1" || s == "true" || s == "yes"
        })
        .unwrap_or(false);
    let body = RegisterDaemonRequest {
        device_id: cfg.device_id.clone(),
        agent_ref: cfg.agent_ref.clone(),
        host: Some(cfg.host.clone()),
        platform: Some(cfg.platform.clone()),
        detected_clis: cfg.detected_clis.clone(),
        poll_interval_secs: cfg.heartbeat_interval.as_secs() as i64,
        daemon_version: Some(DAEMON_VERSION.to_string()),
        metadata: json!({
            "mode": "presence_only",
            "execution_retired": true,
            "mesh_role": mesh_role,
            "capabilities": { "gpu": gpu },
        }),
        execution_backend: Some("retired".to_string()),
        execution_endpoint: None,
    };
    let resp = with_daemon_auth(cfg, client.post(&url).json(&body))
        .send()
        .await
        .context("register")?;
    if !resp.status().is_success() {
        let status = resp.status();
        let body = response_text_limited(resp, MAX_API_RESPONSE_BYTES)
            .await
            .unwrap_or_default();
        bail!("register {}: {body}", status);
    }
    Ok(())
}

/// Outcome of one heartbeat attempt, so the main loop can tell "delivered"
/// from "the registry no longer knows this daemon" and re-register instead of
/// heartbeating into the void.
#[derive(Clone, Copy, PartialEq, Eq)]
enum HeartbeatOutcome {
    Delivered,
    Rejected,
    RegistrationLost,
}

async fn send_heartbeat(client: &Client, cfg: &Config) -> Result<HeartbeatOutcome> {
    let url = format!(
        "{}/api/company/companies/{}/runtime/daemons/{}/heartbeat",
        cfg.api_base,
        cfg.company_id,
        urlencoding::encode(&cfg.device_id),
    );
    let body = HeartbeatDaemonRequest {
        agent_ref: cfg.agent_ref.clone(),
        status: Some("idle".to_string()),
        metadata: json!({
            "in_flight": 0,
            "mode": "presence_only",
            "execution_retired": true,
        }),
    };
    // A rejected heartbeat used to be discarded, so a revoked or expired daemon
    // credential looked identical to a healthy daemon while the registry quietly
    // aged the row out. Surface it.
    match with_daemon_auth(cfg, client.post(&url).json(&body))
        .send()
        .await
    {
        Ok(resp) if resp.status().is_success() => Ok(HeartbeatOutcome::Delivered),
        Ok(resp) => {
            let status = resp.status();
            let text = response_text_limited(resp, MAX_API_RESPONSE_BYTES)
                .await
                .unwrap_or_default();
            warn!(%status, "daemon heartbeat rejected: {text}");
            if status == reqwest::StatusCode::NOT_FOUND || status == reqwest::StatusCode::GONE {
                Ok(HeartbeatOutcome::RegistrationLost)
            } else {
                Ok(HeartbeatOutcome::Rejected)
            }
        }
        Err(error) => {
            warn!("daemon heartbeat failed to send: {error}");
            Ok(HeartbeatOutcome::Rejected)
        }
    }
}

async fn deregister(client: &Client, cfg: &Config) {
    let url = format!(
        "{}/api/company/companies/{}/runtime/daemons/{}/deregister",
        cfg.api_base,
        cfg.company_id,
        urlencoding::encode(&cfg.device_id),
    );
    let body = DeregisterDaemonRequest {
        agent_ref: cfg.agent_ref.clone(),
    };
    // Best-effort on shutdown, but a rejection still gets logged: a daemon that
    // cannot deregister leaves a stale row the reclaimer has to time out.
    match with_daemon_auth(cfg, client.post(&url).json(&body))
        .send()
        .await
    {
        Ok(resp) if resp.status().is_success() => {}
        Ok(resp) => warn!(status = %resp.status(), "daemon deregister rejected"),
        Err(error) => warn!("daemon deregister failed to send: {error}"),
    }
}

// ── Entry point ───────────────────────────────────────────────────────────────

#[tokio::main]
async fn main() -> Result<()> {
    tracing_subscriber::fmt()
        .with_target(false)
        .with_level(true)
        .init();

    let cfg = Config::from_env()?;

    info!(
        "hsm-daemon v{} starting in presence-only mode — agent_ref={} company={}",
        DAEMON_VERSION, cfg.agent_ref, cfg.company_id,
    );
    warn!(
        "remote task execution is retired; use Company OS execute-worker or a governed external adapter"
    );
    info!(
        "device_id={} platform={} detected_clis={:?}",
        cfg.device_id, cfg.platform, cfg.detected_clis
    );

    let client = Client::builder()
        .timeout(Duration::from_secs(30))
        .redirect(reqwest::redirect::Policy::none())
        .build()?;

    // Health check
    let health_url = format!("{}/api/company/health", cfg.api_base);
    match client.get(&health_url).send().await {
        Ok(r) if r.status().is_success() => info!("✓ Company OS reachable"),
        Ok(r) => warn!("health check returned {}", r.status()),
        Err(e) => warn!("health check failed: {e} — will retry during heartbeat"),
    }

    // Register with Company OS so the Runtime Dashboard sees us
    let mut registered = match register_with_company_os(&client, &cfg).await {
        Ok(()) => {
            info!("✓ Registered with Runtime Dashboard as {}", cfg.device_id);
            true
        }
        Err(e) => {
            warn!("daemon registration failed: {e} — will retry on next heartbeat");
            false
        }
    };

    // Graceful shutdown — deregister on SIGINT or SIGTERM. launchd, systemd,
    // and a plain `kill` all send SIGTERM; without a handler for it the
    // process dies without deregistering, leaving a stale registry row for
    // the reclaimer to age out.
    let shutdown_cfg = cfg.clone();
    let shutdown_client = client.clone();
    tokio::spawn(async move {
        match tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate()) {
            Ok(mut term) => {
                tokio::select! {
                    r = tokio::signal::ctrl_c() => {
                        if let Err(e) = r {
                            warn!("failed to install SIGINT handler: {e} — exiting without deregistering");
                            return;
                        }
                    }
                    _ = term.recv() => {}
                }
            }
            Err(e) => {
                warn!("cannot install SIGTERM handler: {e} — shutdown will only respond to SIGINT");
                if let Err(e) = tokio::signal::ctrl_c().await {
                    warn!("failed to install SIGINT handler: {e} — exiting without deregistering");
                    return;
                }
            }
        }
        info!("shutdown signal received — deregistering");
        deregister(&shutdown_client, &shutdown_cfg).await;
        std::process::exit(0);
    });

    let mut heart_int = tokio::time::interval(cfg.heartbeat_interval);

    loop {
        heart_int.tick().await;
        // Presence recovery: an unregistered daemon re-registers on the
        // heartbeat cadence instead of heartbeating a row the registry does
        // not hold (or has aged out).
        if !registered {
            match register_with_company_os(&client, &cfg).await {
                Ok(()) => {
                    info!("✓ Registered with Runtime Dashboard as {}", cfg.device_id);
                    registered = true;
                }
                Err(e) => {
                    warn!("daemon registration retry failed: {e}");
                    continue;
                }
            }
        }
        match send_heartbeat(&client, &cfg).await {
            Ok(HeartbeatOutcome::RegistrationLost) => {
                warn!("registry no longer knows this daemon — re-registering on next heartbeat");
                registered = false;
            }
            Ok(_) => {}
            // send_heartbeat currently maps every failure (including
            // transport errors) to Ok(HeartbeatOutcome::Rejected) and logs it
            // itself, so this arm is unreachable today. Kept for match
            // exhaustiveness and as a safety net if that mapping changes.
            Err(e) => warn!("heartbeat failed: {e}"),
        }
    }
}

async fn response_text_limited(resp: reqwest::Response, max_bytes: usize) -> Result<String> {
    let bytes = response_bytes_limited(resp, max_bytes).await?;
    Ok(String::from_utf8_lossy(&bytes).to_string())
}

async fn response_bytes_limited(resp: reqwest::Response, max_bytes: usize) -> Result<Vec<u8>> {
    if let Some(len) = resp.content_length() {
        if len > max_bytes as u64 {
            bail!("response body exceeds {max_bytes} bytes");
        }
    }
    let mut stream = resp.bytes_stream();
    let mut out = Vec::new();
    while let Some(chunk) = stream.next().await {
        let chunk = chunk?;
        let n = chunk.len();
        if out.len().saturating_add(n) > max_bytes {
            bail!("stream exceeds {max_bytes} bytes");
        }
        out.extend_from_slice(&chunk);
    }
    Ok(out)
}
