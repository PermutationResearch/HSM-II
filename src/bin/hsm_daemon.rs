//! hsm-daemon — Local agent execution daemon for Company OS.
//!
//! Polls Company OS for tasks assigned to this daemon's agent ref, checks them out,
//! dispatches to a local AI CLI (claude, codex, etc.), and posts results back.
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
//! | `HSM_DAEMON_AGENT_REF`     | (required)       | The `owner_persona` to claim tasks for   |
//! | `HSM_DAEMON_CLI`           | `claude`         | CLI binary: `claude`, `codex`, etc.      |
//! | `HSM_DAEMON_POLL_INTERVAL` | `5`              | Seconds between polls                    |
//! | `HSM_DAEMON_MAX_TASKS`     | `1`              | Max concurrent tasks (1 = sequential)    |
//! | `HSM_DAEMON_DRY_RUN`       | `false`          | Poll + log but don't execute             |
//!
//! # Usage
//!
//! ```bash
//! HSM_API_BASE=http://localhost:3847 \
//! HSM_COMPANY_ID=<uuid> \
//! HSM_DAEMON_AGENT_REF=eng-lead \
//!   cargo run --bin hsm_daemon
//! ```

use std::process::Stdio;
use std::time::Duration;

use anyhow::{anyhow, bail, Context, Result};
use futures_util::StreamExt;
use hyper_stigmergy::company_os::daemon_auth::DAEMON_CREDENTIAL_HEADER;

use hsm_api_contract::{
    CheckoutTaskRequest, DeregisterDaemonRequest, HeartbeatDaemonRequest, PatchTaskStateRequest,
    RegisterDaemonRequest, ReleaseTaskRequest, StigmergicNoteRequest,
};
use reqwest::Client;
use serde::de::DeserializeOwned;
use serde::Deserialize;
use serde_json::{json, Value};
use tokio::io::{AsyncBufReadExt, BufReader};
use tokio::process::Command;
use tracing::{debug, error, info, warn};

const DAEMON_VERSION: &str = env!("CARGO_PKG_VERSION");
const MAX_API_RESPONSE_BYTES: usize = 1024 * 1024;
const MAX_CLI_OUTPUT_BYTES: usize = 2 * 1024 * 1024;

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
    /// Transport bearer for the governed Company OS task lanes (checkout / state
    /// / release / health). NOT accepted for daemon registry lifecycle.
    api_bearer: Option<String>,
    /// Company-bound daemon service credential, minted by `hsm_daemon_credential`.
    /// Required: the daemon cannot register without an identity to register as.
    daemon_credential: String,
    company_id: String,
    agent_ref: String,
    cli: String,
    poll_interval: Duration,
    heartbeat_interval: Duration,
    max_concurrent: usize,
    dry_run: bool,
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
    // Stable per-machine ID — combines hostname + a hash of the home dir so a single
    // machine with multiple daemons (different agent_ref) still registers distinctly.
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
        let agent_ref = std::env::var("HSM_DAEMON_AGENT_REF")
            .context("HSM_DAEMON_AGENT_REF is required (owner_persona to claim)")?;
        let cli = std::env::var("HSM_DAEMON_CLI").unwrap_or_else(|_| "claude".into());
        let poll_secs: u64 = std::env::var("HSM_DAEMON_POLL_INTERVAL")
            .ok()
            .and_then(|s| s.parse().ok())
            .unwrap_or(5);
        let heartbeat_secs: u64 = std::env::var("HSM_DAEMON_HEARTBEAT_INTERVAL")
            .ok()
            .and_then(|s| s.parse().ok())
            .unwrap_or(15);
        let max_concurrent: usize = std::env::var("HSM_DAEMON_MAX_TASKS")
            .ok()
            .and_then(|s| s.parse().ok())
            .filter(|n: &usize| *n > 0)
            .unwrap_or(1);
        let dry_run = std::env::var("HSM_DAEMON_DRY_RUN")
            .map(|v| v == "true" || v == "1")
            .unwrap_or(false);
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
            cli,
            poll_interval: Duration::from_secs(poll_secs),
            heartbeat_interval: Duration::from_secs(heartbeat_secs),
            max_concurrent,
            dry_run,
            device_id,
            host,
            platform: current_platform(),
            detected_clis,
        })
    }
}

// ── API types ─────────────────────────────────────────────────────────────────

#[derive(Deserialize, Debug, Clone)]
struct TaskRow {
    id: String,
    title: String,
    state: String,
    specification: Option<String>,
    owner_persona: Option<String>,
    checked_out_by: Option<String>,
    display_number: Option<i64>,
}

// ── API client helpers ────────────────────────────────────────────────────────

async fn list_open_tasks(client: &Client, cfg: &Config) -> Result<Vec<TaskRow>> {
    let url = format!(
        "{}/api/company/companies/{}/tasks",
        cfg.api_base, cfg.company_id
    );
    let resp = with_api_auth(cfg, client.get(&url))
        .send()
        .await
        .context("list_open_tasks: request failed")?;
    if !resp.status().is_success() {
        let status = resp.status();
        let body = response_text_limited(resp, MAX_API_RESPONSE_BYTES)
            .await
            .unwrap_or_default();
        bail!("list_open_tasks: {} — {}", status, body);
    }
    let body: Value = response_json_limited(resp, MAX_API_RESPONSE_BYTES)
        .await
        .context("list_open_tasks: parse")?;
    let rows: Vec<TaskRow> = serde_json::from_value(body["tasks"].clone())
        .context("list_open_tasks: deserialize tasks")?;
    Ok(rows)
}

async fn checkout_task(client: &Client, cfg: &Config, task_id: &str) -> Result<()> {
    let url = format!("{}/api/company/tasks/{}/checkout", cfg.api_base, task_id);
    let body = CheckoutTaskRequest {
        agent_ref: cfg.agent_ref.clone(),
        ttl_sec: 3600,
    };
    let resp = with_api_auth(cfg, client.post(&url).json(&body))
        .send()
        .await
        .context("checkout_task: request")?;
    if !resp.status().is_success() {
        let status = resp.status();
        let body = response_text_limited(resp, MAX_API_RESPONSE_BYTES)
            .await
            .unwrap_or_default();
        bail!("checkout_task {task_id}: {} — {body}", status);
    }
    Ok(())
}

async fn move_task_state(client: &Client, cfg: &Config, task_id: &str, state: &str) -> Result<()> {
    let url = format!("{}/api/company/tasks/{}/state", cfg.api_base, task_id);
    let body = PatchTaskStateRequest {
        state: state.to_string(),
        actor: cfg.agent_ref.clone(),
        expected_version: None,
    };
    let resp = with_api_auth(cfg, client.patch(&url).json(&body))
        .send()
        .await
        .context("move_task_state: request")?;
    if !resp.status().is_success() {
        let body = response_text_limited(resp, MAX_API_RESPONSE_BYTES)
            .await
            .unwrap_or_default();
        warn!("move_task_state {task_id} → {state}: {body}");
    }
    Ok(())
}

async fn post_stigmergic_note(
    client: &Client,
    cfg: &Config,
    task_id: &str,
    note: &str,
) -> Result<()> {
    let url = format!(
        "{}/api/company/tasks/{}/stigmergic-note",
        cfg.api_base, task_id
    );
    let body = StigmergicNoteRequest {
        text: note.to_string(),
        actor: cfg.agent_ref.clone(),
        meta: None,
    };
    let _ = with_api_auth(cfg, client.post(&url).json(&body))
        .send()
        .await;
    Ok(())
}

async fn release_task(client: &Client, cfg: &Config, task_id: &str) -> Result<()> {
    let url = format!("{}/api/company/tasks/{}/release", cfg.api_base, task_id);
    let body = ReleaseTaskRequest {
        actor: cfg.agent_ref.clone(),
    };
    let _ = with_api_auth(cfg, client.post(&url).json(&body))
        .send()
        .await;
    Ok(())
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
        poll_interval_secs: cfg.poll_interval.as_secs() as i64,
        daemon_version: Some(DAEMON_VERSION.to_string()),
        metadata: json!({
            "cli": cfg.cli,
            "max_concurrent": cfg.max_concurrent,
            "mesh_role": mesh_role,
            "capabilities": { "gpu": gpu },
        }),
        execution_backend: std::env::var("HSM_DAEMON_EXECUTION_BACKEND")
            .ok()
            .filter(|s| !s.is_empty()),
        execution_endpoint: std::env::var("HSM_DAEMON_EXECUTION_ENDPOINT")
            .ok()
            .filter(|s| !s.is_empty()),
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

async fn send_heartbeat(client: &Client, cfg: &Config, in_flight: usize) -> Result<()> {
    let url = format!(
        "{}/api/company/companies/{}/runtime/daemons/{}/heartbeat",
        cfg.api_base,
        cfg.company_id,
        urlencoding::encode(&cfg.device_id),
    );
    let status = if in_flight > 0 { "online" } else { "idle" };
    let body = HeartbeatDaemonRequest {
        agent_ref: cfg.agent_ref.clone(),
        status: Some(status.to_string()),
        metadata: json!({ "in_flight": in_flight }),
    };
    // A rejected heartbeat used to be discarded, so a revoked or expired daemon
    // credential looked identical to a healthy daemon while the registry quietly
    // aged the row out. Surface it.
    match with_daemon_auth(cfg, client.post(&url).json(&body))
        .send()
        .await
    {
        Ok(resp) if resp.status().is_success() => {}
        Ok(resp) => {
            let status = resp.status();
            let text = response_text_limited(resp, MAX_API_RESPONSE_BYTES)
                .await
                .unwrap_or_default();
            warn!(%status, "daemon heartbeat rejected: {text}");
        }
        Err(error) => warn!("daemon heartbeat failed to send: {error}"),
    }
    Ok(())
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

// ── Task execution ────────────────────────────────────────────────────────────

/// Build the prompt fed to the CLI agent.
fn build_prompt(task: &TaskRow, agent_ref: &str) -> String {
    let num = task
        .display_number
        .map(|n| format!("#{n} "))
        .unwrap_or_default();
    let spec = task
        .specification
        .as_deref()
        .unwrap_or("(no specification)");
    format!(
        "You are acting as `{agent_ref}` in the Company OS.\n\
         \n\
         ## Task {num}— {title}\n\
         \n\
         {spec}\n\
         \n\
         Complete this task. When finished, summarise what you did in 2-3 sentences.",
        agent_ref = agent_ref,
        num = num,
        title = task.title,
        spec = spec,
    )
}

/// CLI dispatch — sends the prompt to the configured CLI and streams output.
/// Returns the final stdout as a string.
async fn run_cli(cli: &str, prompt: &str) -> Result<String> {
    // Build the command — different CLIs have different invocation patterns
    let mut cmd = match cli {
        "claude" => {
            let mut c = Command::new("claude");
            c.args(["--print", "--no-color", "-p", prompt]);
            c
        }
        "codex" => {
            let mut c = Command::new("codex");
            c.args(["exec", "--prompt", prompt]);
            c
        }
        other => {
            // Generic: pass the prompt as the first argument
            let mut c = Command::new(other);
            c.arg(prompt);
            c
        }
    };

    cmd.stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);

    let mut child = cmd.spawn().with_context(|| format!("spawn {cli}"))?;

    let stdout = child.stdout.take().ok_or_else(|| anyhow!("no stdout"))?;
    let stderr = child.stderr.take().ok_or_else(|| anyhow!("no stderr"))?;

    let mut out_lines = BufReader::new(stdout).lines();
    let mut err_lines = BufReader::new(stderr).lines();

    let mut output = String::new();
    let mut output_bytes = 0usize;

    // Drain both streams concurrently
    loop {
        tokio::select! {
            line = out_lines.next_line() => {
                match line {
                    Ok(Some(l)) => {
                        println!("  [cli] {l}");
                        output_bytes = output_bytes.saturating_add(l.len()).saturating_add(1);
                        if output_bytes > MAX_CLI_OUTPUT_BYTES {
                            let _ = child.kill().await;
                            bail!("cli output exceeds {MAX_CLI_OUTPUT_BYTES} bytes");
                        }
                        output.push_str(&l);
                        output.push('\n');
                    }
                    Ok(None) => break,
                    Err(e) => { warn!("stdout read error: {e}"); break; }
                }
            }
            line = err_lines.next_line() => {
                if let Ok(Some(l)) = line {
                    eprintln!("  [cli/err] {l}");
                    output_bytes = output_bytes.saturating_add(l.len()).saturating_add(1);
                    if output_bytes > MAX_CLI_OUTPUT_BYTES {
                        let _ = child.kill().await;
                        bail!("cli output exceeds {MAX_CLI_OUTPUT_BYTES} bytes");
                    }
                }
            }
        }
    }

    let status = child.wait().await.context("wait for cli")?;
    if !status.success() {
        bail!("cli exited with {:?}", status.code());
    }

    Ok(output.trim().to_string())
}

/// Execute a single task end-to-end:
///   checkout → move to in_progress → run CLI → post result → move to done
async fn execute_task(client: &Client, cfg: &Config, task: &TaskRow) -> Result<()> {
    let num = task
        .display_number
        .map(|n| format!("#{n} "))
        .unwrap_or_default();
    info!("→ Executing task {num}{}", task.title);

    // 1. Checkout
    checkout_task(client, cfg, &task.id)
        .await
        .context("checkout")?;

    // 2. Mark in_progress
    move_task_state(client, cfg, &task.id, "in_progress").await?;

    // 3. Build prompt and run CLI
    let prompt = build_prompt(task, &cfg.agent_ref);

    if cfg.dry_run {
        info!(
            "[dry_run] would run: {} -p \"{}...\"",
            cfg.cli,
            &prompt[..prompt.len().min(80)]
        );
        post_stigmergic_note(client, cfg, &task.id, "[dry_run] daemon picked up task").await?;
        move_task_state(client, cfg, &task.id, "open").await?;
        return Ok(());
    }

    let result = run_cli(&cfg.cli, &prompt).await;

    match result {
        Ok(output) => {
            // 4a. Post result as stigmergic note
            let note = format!(
                "**Agent `{}` completed task via `{}`**\n\n{}",
                cfg.agent_ref,
                cfg.cli,
                if output.is_empty() {
                    "(no output)"
                } else {
                    &output
                }
            );
            post_stigmergic_note(client, cfg, &task.id, &note).await?;

            // 5a. Mark done
            move_task_state(client, cfg, &task.id, "done").await?;
            info!("✓ Task {num}{} done", task.title);
        }
        Err(e) => {
            // 4b. Post error note
            let note = format!(
                "**Agent `{}` failed to complete task (CLI: `{}`)**\n\nError: {e}",
                cfg.agent_ref, cfg.cli
            );
            post_stigmergic_note(client, cfg, &task.id, &note).await?;

            // 5b. Release checkout, leave task open so it can be retried
            release_task(client, cfg, &task.id).await?;
            move_task_state(client, cfg, &task.id, "open").await?;
            error!("✗ Task {num}{} failed: {e}", task.title);
        }
    }

    Ok(())
}

// ── Poll loop ─────────────────────────────────────────────────────────────────

async fn poll_once(
    client: &Client,
    cfg: &Config,
    in_flight: &mut std::collections::HashSet<String>,
    shared: std::sync::Arc<tokio::sync::Mutex<std::collections::HashSet<String>>>,
) {
    let tasks = match list_open_tasks(client, cfg).await {
        Ok(t) => t,
        Err(e) => {
            warn!("poll: {e}");
            return;
        }
    };

    // Find tasks assigned to our agent_ref that are not yet being executed
    let claimable: Vec<TaskRow> = tasks
        .into_iter()
        .filter(|t| {
            t.state == "open"
                && t.owner_persona.as_deref() == Some(cfg.agent_ref.as_str())
                && t.checked_out_by.is_none()
                && !in_flight.contains(&t.id)
        })
        .take(cfg.max_concurrent.saturating_sub(in_flight.len()))
        .collect();

    for task in claimable {
        let tid = task.id.clone();
        in_flight.insert(tid.clone());

        let client2 = client.clone();
        let cfg2 = cfg.clone();
        let shared2 = shared.clone();

        // Spawn a task per item so the poll loop isn't blocked. When the work
        // finishes (success or failure) we remove the id from the shared set so
        // future polls can claim new work without growing the set unboundedly.
        tokio::spawn(async move {
            if let Err(e) = execute_task(&client2, &cfg2, &task).await {
                error!("execute_task {tid}: {e}");
            }
            shared2.lock().await.remove(&tid);
        });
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
        "hsm-daemon v{} starting — agent_ref={} company={} cli={} poll={}s dry_run={}",
        DAEMON_VERSION,
        cfg.agent_ref,
        cfg.company_id,
        cfg.cli,
        cfg.poll_interval.as_secs(),
        cfg.dry_run,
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
        Err(e) => warn!("health check failed: {e} — will retry during poll"),
    }

    // Register with Company OS so the Runtime Dashboard sees us
    if let Err(e) = register_with_company_os(&client, &cfg).await {
        warn!("daemon registration failed: {e} — will retry on next heartbeat");
    } else {
        info!("✓ Registered with Runtime Dashboard as {}", cfg.device_id);
    }

    // Graceful shutdown — deregister on SIGINT / SIGTERM
    let shutdown_cfg = cfg.clone();
    let shutdown_client = client.clone();
    tokio::spawn(async move {
        let _ = tokio::signal::ctrl_c().await;
        info!("shutdown signal received — deregistering");
        deregister(&shutdown_client, &shutdown_cfg).await;
        std::process::exit(0);
    });

    let in_flight: std::sync::Arc<tokio::sync::Mutex<std::collections::HashSet<String>>> =
        std::sync::Arc::new(tokio::sync::Mutex::new(Default::default()));

    let mut poll_int = tokio::time::interval(cfg.poll_interval);
    let mut heart_int = tokio::time::interval(cfg.heartbeat_interval);

    loop {
        tokio::select! {
            _ = poll_int.tick() => {
                let mut guard = in_flight.lock().await;
                poll_once(&client, &cfg, &mut guard, in_flight.clone()).await;
                debug!("poll tick — {} in-flight", guard.len());
            }
            _ = heart_int.tick() => {
                let n = in_flight.lock().await.len();
                if let Err(e) = send_heartbeat(&client, &cfg, n).await {
                    warn!("heartbeat failed: {e}");
                }
            }
        }
    }
}

async fn response_json_limited<T: DeserializeOwned>(
    resp: reqwest::Response,
    max_bytes: usize,
) -> Result<T> {
    let bytes = response_bytes_limited(resp, max_bytes).await?;
    Ok(serde_json::from_slice(&bytes)?)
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
