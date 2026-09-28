//! DEPRECATED (hsm-a2a-adapter-decision-o8vq, 2026-08-27): retired in place.
//!
//! No production caller mounts this sidecar; its delegation and messaging
//! roles are owned by the governed substrate (`subagent_delegation`,
//! `agent_channel`). Do not bind new work to it. Deletion of the bin target
//! and schemas is operator-ratified after one quiet cycle — see
//! claudedocs/A2A_ADAPTER_DECISION.md. `hsm_transcript_indexer` reads only
//! this adapter's historical output files and is unaffected.

use std::fs;
use std::io::Write;
use std::net::SocketAddr;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use anyhow::Context;
use axum::extract::State;
use axum::routing::{get, post};
use axum::{Json, Router};
use clap::Parser;
use company_os_core::ack::AckLevel;
use hyper_stigmergy::harness::{
    Migration, MigrationRunner, ResumeSessionMap, RuntimeConfig, Scheduler,
};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use tokio::io::AsyncReadExt;
use tokio::process::Command;
use tokio::sync::Mutex;
use tracing_subscriber::EnvFilter;

const MAX_ID_SEGMENT_LEN: usize = 128;
const MAX_CAPABILITIES_BYTES: u64 = 512 * 1024;
const MAX_ARTIFACT_BYTES: usize = 1024 * 1024;
const MAX_STATUS_LINE_BYTES: usize = 64 * 1024;
const MAX_STATUS_LOG_BYTES: u64 = 2 * 1024 * 1024;
const MAX_HERMES_STREAM_BYTES: usize = 2 * 1024 * 1024;

#[derive(Parser, Debug, Clone)]
#[command(name = "hsm_a2a_adapter")]
#[command(about = "A2A JSON-RPC sidecar with Hermes CLI task execution")]
struct Cli {
    #[arg(
        long,
        default_value = "127.0.0.1:9797",
        help = "Loopback socket address; non-loopback binds are rejected"
    )]
    bind: String,
    #[arg(long, default_value = ".hsmii/a2a_adapter")]
    state_dir: PathBuf,
    #[arg(long, default_value = "hermes")]
    hermes_bin: String,
    #[arg(long, default_value_t = 180)]
    hermes_timeout_sec: u64,
    #[arg(long)]
    agent_id: Option<String>,
    #[arg(long)]
    capabilities_file: Option<PathBuf>,
    #[arg(long, default_value_t = false)]
    dry_run: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct AgentCapability {
    agent_id: String,
    capabilities: Vec<String>,
    domain: Option<String>,
    reputation: Option<f64>,
    load: Option<f64>,
    availability: Option<String>,
}

/// Operational status of the supervisor routing layer.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
enum SupervisorStatus {
    /// All systems nominal.
    Healthy,
    /// Elevated error rate — peer-direct fallback is recommended.
    Degraded,
    /// Supervisor is unable to route. Peers must communicate directly.
    Down,
}

/// Live health state tracked in-process.
#[derive(Clone, Debug, Serialize, Deserialize)]
struct SupervisorHealth {
    status: SupervisorStatus,
    last_successful_delegation_unix: u64,
    consecutive_failures: u32,
    degraded_since_unix: Option<u64>,
    total_delegations: u64,
    total_failures: u64,
}

impl Default for SupervisorHealth {
    fn default() -> Self {
        Self {
            status: SupervisorStatus::Healthy,
            last_successful_delegation_unix: now_unix(),
            consecutive_failures: 0,
            degraded_since_unix: None,
            total_delegations: 0,
            total_failures: 0,
        }
    }
}

impl SupervisorHealth {
    fn record_success(&mut self) {
        self.consecutive_failures = 0;
        self.last_successful_delegation_unix = now_unix();
        self.total_delegations += 1;
        if self.status != SupervisorStatus::Healthy {
            tracing::info!("supervisor recovered to healthy after success");
        }
        self.status = SupervisorStatus::Healthy;
        self.degraded_since_unix = None;
    }

    fn record_failure(&mut self) {
        self.consecutive_failures += 1;
        self.total_delegations += 1;
        self.total_failures += 1;
        let new_status = if self.consecutive_failures >= 5 {
            SupervisorStatus::Down
        } else if self.consecutive_failures >= 2 {
            SupervisorStatus::Degraded
        } else {
            SupervisorStatus::Healthy
        };
        if new_status != self.status {
            tracing::warn!(
                consecutive_failures = self.consecutive_failures,
                new_status = ?new_status,
                "supervisor health status changed"
            );
            if self.degraded_since_unix.is_none() && new_status != SupervisorStatus::Healthy {
                self.degraded_since_unix = Some(now_unix());
            }
            self.status = new_status;
        }
    }

    fn is_degraded(&self) -> bool {
        self.status != SupervisorStatus::Healthy
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct DelegationRecord {
    delegation_id: String,
    task_id: String,
    trace_id: String,
    from_agent: String,
    to_agent: String,
    objective: String,
    transcript_path: String,
    stdout_path: String,
    stderr_path: String,
    exit_code: Option<i32>,
    created_unix: u64,
}

#[derive(Clone)]
struct AppState {
    cli: Cli,
    capabilities: Arc<Vec<AgentCapability>>,
    sessions: Arc<Mutex<ResumeSessionMap>>,
    health: Arc<Mutex<SupervisorHealth>>,
}

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    tracing_subscriber::fmt()
        .with_env_filter(
            EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| EnvFilter::new("warn,hsm_a2a_adapter=info")),
        )
        .compact()
        .init();

    let cli = Cli::parse();
    let bind_addr: SocketAddr = cli
        .bind
        .parse()
        .context("--bind must be a valid socket address")?;
    anyhow::ensure!(
        bind_addr.ip().is_loopback(),
        "hsm_a2a_adapter is deprecated and only accepts loopback bind addresses"
    );
    let runtime_cfg = RuntimeConfig::from_env();
    let _ran = MigrationRunner::new(runtime_cfg.state_dir.clone())
        .register(Migration {
            id: "runtime_dirs_v1",
            run: |state_dir: &std::path::Path| {
                fs::create_dir_all(state_dir.join("plugins"))?;
                fs::create_dir_all(state_dir.join("checkpoints"))?;
                Ok(())
            },
        })
        .run_pending()?;
    fs::create_dir_all(cli.state_dir.join("transcripts"))?;
    fs::create_dir_all(cli.state_dir.join("delegations"))?;
    fs::create_dir_all(cli.state_dir.join("artifacts"))?;

    let capabilities = load_capabilities(&cli)?;
    let sessions = match ResumeSessionMap::load(&runtime_cfg.resume.session_map_path) {
        Ok(map) => map,
        Err(error) => {
            // load() only errors on a read/parse failure (a missing file already
            // returns Ok(default)), so this is a corrupt or unreadable map. Log it
            // loudly: the next `sessions.save()` overwrites the file with this
            // empty map, silently discarding every stored task-to-session mapping
            // otherwise.
            tracing::error!(
                path = %runtime_cfg.resume.session_map_path.display(),
                %error,
                "failed to load resume session map; continuing with an empty map \
                 (existing task-to-session mappings will be lost on next save)"
            );
            ResumeSessionMap::default()
        }
    };
    let state = AppState {
        cli: cli.clone(),
        capabilities: Arc::new(capabilities),
        sessions: Arc::new(Mutex::new(sessions)),
        health: Arc::new(Mutex::new(SupervisorHealth::default())),
    };
    let scheduler = Scheduler::new();
    let _heartbeat_job = scheduler.spawn_interval("a2a_heartbeat", Duration::from_secs(30), || {
        tracing::debug!("a2a scheduler heartbeat");
    });

    let app = Router::new()
        .route("/rpc", post(handle_rpc))
        .route("/health", get(health_endpoint))
        .route("/peer_direct", post(peer_direct))
        .with_state(state);

    let listener = tokio::net::TcpListener::bind(bind_addr).await?;
    println!("hsm_a2a_adapter listening on http://{bind_addr}/rpc");
    axum::serve(listener, app).await?;
    Ok(())
}

async fn handle_rpc(State(state): State<AppState>, Json(req): Json<Value>) -> Json<Value> {
    let id = req.get("id").cloned().unwrap_or(Value::Null);
    let method = req
        .get("method")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_string();
    let params = req.get("params").cloned().unwrap_or_else(|| json!({}));

    let result = match method.as_str() {
        "discover_capabilities" => discover_capabilities(&state, &params).await,
        "delegate_task" => delegate_task(&state, &params).await,
        "heartbeat_tick" => heartbeat_tick(&state, &params).await,
        "status_update" => status_update(&state, &params).await,
        "handoff_artifact" => handoff_artifact(&state, &params).await,
        "close_task" => close_task(&state, &params).await,
        _ => Err(anyhow::anyhow!("unknown method {}", method)),
    };

    match result {
        Ok(v) => Json(json!({"jsonrpc":"2.0","id":id,"result":v})),
        Err(e) => Json(json!({
            "jsonrpc":"2.0",
            "id":id,
            "error":{"code":1003,"message":e.to_string()}
        })),
    }
}

async fn discover_capabilities(state: &AppState, params: &Value) -> anyhow::Result<Value> {
    let caps_any = params
        .get("query")
        .and_then(|q| q.get("capabilities_any"))
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    let domain = params
        .get("query")
        .and_then(|q| q.get("domain"))
        .and_then(Value::as_str);
    let max_candidates = params
        .get("query")
        .and_then(|q| q.get("max_candidates"))
        .and_then(Value::as_u64)
        .unwrap_or(5) as usize;

    let wanted: Vec<String> = caps_any
        .into_iter()
        .filter_map(|v| v.as_str().map(|s| s.to_string()))
        .collect();

    let mut cands: Vec<&AgentCapability> = state
        .capabilities
        .iter()
        .filter(|c| {
            let cap_match = wanted.is_empty()
                || c.capabilities
                    .iter()
                    .any(|have| wanted.iter().any(|want| want == have));
            let dom_match = match (domain, c.domain.as_deref()) {
                (None, _) => true,
                (Some(d), Some(cd)) => d == cd,
                (Some(_), None) => false,
            };
            cap_match && dom_match
        })
        .collect();

    cands.sort_by(|a, b| finite_unit(b.reputation, 0.5).total_cmp(&finite_unit(a.reputation, 0.5)));
    cands.truncate(max_candidates);

    Ok(json!({
        "candidates": cands
    }))
}

async fn delegate_task(state: &AppState, params: &Value) -> anyhow::Result<Value> {
    let delegation_id = required_str(params, "delegation_id")?;
    let task_id = required_str(params, "task_id")?;
    let trace_id = required_str(params, "trace_id")?;
    let from_agent = required_str(params, "from_agent")?;
    let to_agent = required_str(params, "to_agent")?;
    let objective = required_str(params, "objective")?;
    let delegation_file_id = safe_id_segment(delegation_id, "delegation_id")?;
    let task_file_id = safe_id_segment(task_id, "task_id")?;

    if params.get("constraints").is_some() || params.get("acceptance_criteria").is_some() {
        tracing::warn!(
            delegation_id,
            task_id,
            "delegate_task received acceptance_criteria/constraints (deadline, token budget, \
             allowed_tools) but only forwards `objective` to Hermes; none of them are enforced"
        );
    }

    let resume_id = {
        let sessions = state.sessions.lock().await;
        sessions.task_to_resume.get(task_id).cloned()
    };

    let exec_result = run_hermes_single_query(
        &state.cli.hermes_bin,
        objective,
        resume_id.as_deref(),
        Duration::from_secs(state.cli.hermes_timeout_sec),
    )
    .await;

    // Track delegation health before unwrapping so failures are always recorded.
    {
        let mut h = state.health.lock().await;
        match &exec_result {
            Ok(e) if e.exit_code == Some(0) => h.record_success(),
            _ => h.record_failure(),
        }
    }

    let exec = exec_result?;

    let transcript_md = to_markdown_transcript(task_id, objective, &exec.stdout, &exec.stderr);
    let ts = now_unix();
    let transcript_path = state
        .cli
        .state_dir
        .join("transcripts")
        .join(format!("{}_{}.md", task_file_id, ts));
    let stdout_path = state
        .cli
        .state_dir
        .join("delegations")
        .join(format!("{}_stdout.txt", delegation_file_id));
    let stderr_path = state
        .cli
        .state_dir
        .join("delegations")
        .join(format!("{}_stderr.txt", delegation_file_id));
    fs::write(&transcript_path, transcript_md)?;
    fs::write(&stdout_path, &exec.stdout)?;
    fs::write(&stderr_path, &exec.stderr)?;

    // `exec.resume_id` only ever echoes back the `resume_id` we already looked up
    // above (nothing here parses a real session id out of Hermes's output), so
    // treat it as authoritative only when it was genuinely `Some`. The previous
    // `.or_else(|| Some(task_id.to_string()))` fallback fabricated `task_id` as a
    // fake resume id, which this call would then pass back to Hermes on the next
    // delegation as `--resume <task_id>` — a session Hermes never issued.
    if let Some(next_resume) = exec.resume_id {
        let mut sessions = state.sessions.lock().await;
        sessions
            .task_to_resume
            .insert(task_id.to_string(), next_resume);
        let cfg = RuntimeConfig::from_env();
        sessions.save(&cfg.resume.session_map_path)?;
    }

    let record = DelegationRecord {
        delegation_id: delegation_id.to_string(),
        task_id: task_id.to_string(),
        trace_id: trace_id.to_string(),
        from_agent: from_agent.to_string(),
        to_agent: to_agent.to_string(),
        objective: objective.to_string(),
        transcript_path: transcript_path.display().to_string(),
        stdout_path: stdout_path.display().to_string(),
        stderr_path: stderr_path.display().to_string(),
        exit_code: exec.exit_code,
        created_unix: ts,
    };
    let record_path = state
        .cli
        .state_dir
        .join("delegations")
        .join(format!("{}.json", delegation_file_id));
    fs::write(record_path, serde_json::to_vec_pretty(&record)?)?;

    Ok(json!({
        "accepted": exec.exit_code == Some(0),
        "delegation_id": delegation_id,
        // Hermes already ran to completion (above) before this response is built,
        // so there is no remaining wait: report 0 rather than a fabricated ETA.
        "eta_seconds": 0,
        // heartbeat_tick forwards acceptance_criteria/constraints (deadline, token
        // budget, allowed_tools) into this call's params, but only `objective` is
        // read above and passed to Hermes: none of them are enforced. Say so
        // explicitly rather than implying the ticket's safety limits were honored.
        "constraints_enforced": false,
        "artifact": {
            "type":"transcript_markdown",
            "uri": format!("file://{}", transcript_path.display())
        }
    }))
}

async fn heartbeat_tick(state: &AppState, params: &Value) -> anyhow::Result<Value> {
    let ticket = params
        .get("ticket")
        .ok_or_else(|| anyhow::anyhow!("missing ticket object"))?;
    let trace_id = required_str(params, "trace_id")?;
    let from_agent = required_str(params, "from_agent")?;
    let task_id = ticket
        .get("task_id")
        .and_then(Value::as_str)
        .ok_or_else(|| anyhow::anyhow!("ticket.task_id missing"))?;
    let objective = ticket
        .get("objective")
        .and_then(Value::as_str)
        .ok_or_else(|| anyhow::anyhow!("ticket.objective missing"))?;

    let capabilities_any: Vec<String> = ticket
        .get("required_capabilities")
        .and_then(Value::as_array)
        .map(|arr| {
            arr.iter()
                .filter_map(|v| v.as_str().map(|s| s.to_string()))
                .collect()
        })
        .unwrap_or_default();
    let domain = ticket.get("domain").and_then(Value::as_str);

    let discover_params = json!({
        "trace_id": trace_id,
        "task_id": task_id,
        "from_agent": from_agent,
        "query": {
            "capabilities_any": capabilities_any,
            "domain": domain,
            "max_candidates": 3
        }
    });
    let candidates = discover_capabilities(state, &discover_params)
        .await?
        .get("candidates")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    let selected = candidates
        .first()
        .and_then(|v| v.get("agent_id"))
        .and_then(Value::as_str)
        .ok_or_else(|| anyhow::anyhow!("no eligible agent found for heartbeat ticket"))?;

    let delegation_id = format!("deleg_{}_{}", task_id, now_unix());
    let delegate_params = json!({
        "trace_id": trace_id,
        "task_id": task_id,
        "delegation_id": delegation_id,
        "from_agent": from_agent,
        "to_agent": selected,
        "objective": objective,
        "acceptance_criteria": ticket.get("acceptance_criteria").cloned().unwrap_or_else(|| json!(["produce useful result"])),
        "constraints": ticket.get("constraints").cloned().unwrap_or_else(|| json!({
            "deadline_unix": now_unix() + 3600,
            "max_tokens_budget": 8000,
            "allowed_tools": ["shell","edit","tests"]
        })),
        "inputs": ticket.get("inputs").cloned().unwrap_or_else(|| json!({"repo_ref":"main"}))
    });
    let request_dry_run = params
        .get("dry_run")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let dry_run = state.cli.dry_run || request_dry_run;
    let delegation_result = if dry_run {
        json!({
            "accepted": true,
            "delegation_id": delegation_id,
            "dry_run": true,
            "note": "Routing preview only; Hermes not invoked.",
            "planned_delegate_task_params": delegate_params
        })
    } else {
        delegate_task(state, &delegate_params).await?
    };

    Ok(json!({
        "ticket_processed": true,
        "dry_run": dry_run,
        "selected_agent": selected,
        "delegation_id": delegation_id,
        "delegation_result": delegation_result
    }))
}

async fn status_update(state: &AppState, params: &Value) -> anyhow::Result<Value> {
    let delegation_id = required_str(params, "delegation_id")?;
    let delegation_file_id = safe_id_segment(delegation_id, "delegation_id")?;
    let path = state
        .cli
        .state_dir
        .join("delegations")
        .join(format!("{}_status.jsonl", delegation_file_id));
    let line = serde_json::to_string(params)?;
    if line.len() > MAX_STATUS_LINE_BYTES {
        anyhow::bail!("status update exceeds {MAX_STATUS_LINE_BYTES} bytes");
    }
    if let Ok(meta) = fs::symlink_metadata(&path) {
        if meta.file_type().is_symlink() || !meta.file_type().is_file() {
            anyhow::bail!("status path is not a regular file");
        }
        if meta.len() > MAX_STATUS_LOG_BYTES {
            anyhow::bail!("status log exceeds {MAX_STATUS_LOG_BYTES} bytes");
        }
    }
    // The symlink_metadata check above and this open are two syscalls with a race
    // window between them; close it the way sibling code does (e.g.
    // src/company_os/vcs_broker.rs, src/tools/file_revision.rs) by making the open
    // itself refuse to follow a symlink swapped in after the check.
    let mut file = {
        use std::os::unix::fs::OpenOptionsExt;
        fs::OpenOptions::new()
            .create(true)
            .append(true)
            .custom_flags(libc::O_NOFOLLOW | libc::O_CLOEXEC)
            .open(&path)?
    };
    writeln!(file, "{line}")?;
    Ok(json!({
        "received": true,
        // Frozen A2A protocol key above; the typed rung travels alongside it
        // (bead hsm-doctrine-ack-ladder-1aam).
        "ack": AckLevel::Received.slug(),
        "delegation_id": delegation_id,
    }))
}

async fn handoff_artifact(state: &AppState, params: &Value) -> anyhow::Result<Value> {
    let artifact = params
        .get("artifact")
        .cloned()
        .ok_or_else(|| anyhow::anyhow!("artifact missing"))?;
    let artifact_id = artifact
        .get("artifact_id")
        .and_then(Value::as_str)
        .ok_or_else(|| anyhow::anyhow!("artifact.artifact_id missing"))?;
    let artifact_file_id = safe_id_segment(artifact_id, "artifact.artifact_id")?;
    let artifact_bytes = serde_json::to_vec_pretty(&artifact)?;
    if artifact_bytes.len() > MAX_ARTIFACT_BYTES {
        anyhow::bail!("artifact exceeds {MAX_ARTIFACT_BYTES} bytes");
    }

    let p = state
        .cli
        .state_dir
        .join("artifacts")
        .join(format!("{}.json", artifact_file_id));
    fs::write(p, artifact_bytes)?;

    Ok(json!({
        "received": true,
        "ack": AckLevel::Received.slug(),
        "artifact_id": artifact_id,
    }))
}

async fn close_task(state: &AppState, params: &Value) -> anyhow::Result<Value> {
    let task_id = required_str(params, "task_id")?;
    let delegation_id = required_str(params, "delegation_id")?;
    let outcome = required_str(params, "outcome")?;
    let delegation_file_id = safe_id_segment(delegation_id, "delegation_id")?;
    let p = state
        .cli
        .state_dir
        .join("delegations")
        .join(format!("{}_close.json", delegation_file_id));
    let close_bytes = serde_json::to_vec_pretty(params)?;
    if close_bytes.len() > MAX_ARTIFACT_BYTES {
        anyhow::bail!("close payload exceeds {MAX_ARTIFACT_BYTES} bytes");
    }
    fs::write(&p, close_bytes)?;

    if matches!(outcome, "accepted" | "rejected" | "cancelled") {
        let mut sessions = state.sessions.lock().await;
        sessions.task_to_resume.remove(task_id);
        let cfg = RuntimeConfig::from_env();
        sessions.save(&cfg.resume.session_map_path)?;
    }

    Ok(json!({
        "closed": true,
        "task_id": task_id,
        "delegation_id": delegation_id,
        "outcome": outcome
    }))
}

struct HermesExec {
    stdout: String,
    stderr: String,
    exit_code: Option<i32>,
    resume_id: Option<String>,
}

async fn run_hermes_single_query(
    hermes_bin: &str,
    objective: &str,
    resume_id: Option<&str>,
    timeout: Duration,
) -> anyhow::Result<HermesExec> {
    // Default invocation contract for Hermes CLI:
    //   hermes --single-query "<objective>" [--resume "<session_id>"]
    let mut cmd = Command::new(hermes_bin);
    cmd.arg("--single-query").arg(objective);
    if let Some(r) = resume_id {
        cmd.arg("--resume").arg(r);
    }
    cmd.stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped());
    let mut child = cmd.spawn().context("spawn hermes")?;
    let stdout = child
        .stdout
        .take()
        .ok_or_else(|| anyhow::anyhow!("hermes stdout unavailable"))?;
    let stderr = child
        .stderr
        .take()
        .ok_or_else(|| anyhow::anyhow!("hermes stderr unavailable"))?;
    let stdout_task = tokio::spawn(read_stream_limited(stdout, MAX_HERMES_STREAM_BYTES));
    let stderr_task = tokio::spawn(read_stream_limited(stderr, MAX_HERMES_STREAM_BYTES));
    let status = match tokio::time::timeout(timeout, child.wait()).await {
        Ok(waited) => waited.context("wait hermes")?,
        Err(err) => {
            let _ = child.kill().await;
            return Err(err).context("hermes execution timeout");
        }
    };
    let stdout = stdout_task.await.context("join hermes stdout reader")??;
    let stderr = stderr_task.await.context("join hermes stderr reader")??;
    Ok(HermesExec {
        stdout,
        stderr,
        exit_code: status.code(),
        resume_id: resume_id.map(|s| s.to_string()),
    })
}

fn to_markdown_transcript(task_id: &str, objective: &str, stdout: &str, stderr: &str) -> String {
    format!(
        "# Hermes Delegation Transcript\n\n- task_id: `{}`\n- generated_unix: `{}`\n\n## Objective\n\n{}\n\n## Hermes stdout\n\n```\n{}\n```\n\n## Hermes stderr\n\n```\n{}\n```\n",
        task_id,
        now_unix(),
        objective,
        stdout.trim(),
        stderr.trim()
    )
}

/// GET /health — returns supervisor health and degraded-mode guidance.
///
/// Agents should poll this before routing through the supervisor. When
/// `degraded = true`, they should use `/peer_direct` to obtain peer addresses
/// and route calls without going through the supervisor.
async fn health_endpoint(State(state): State<AppState>) -> Json<Value> {
    let h = state.health.lock().await.clone();
    let degraded = h.is_degraded();
    Json(json!({
        "status": h.status,
        "degraded": degraded,
        "consecutive_failures": h.consecutive_failures,
        "last_successful_delegation_unix": h.last_successful_delegation_unix,
        "degraded_since_unix": h.degraded_since_unix,
        "total_delegations": h.total_delegations,
        "total_failures": h.total_failures,
        "guidance": if degraded {
            "Supervisor is degraded. Use /peer_direct to route agent calls without supervisor mediation."
        } else {
            "Supervisor healthy. Route through /rpc as normal."
        }
    }))
}

/// POST /peer_direct — returns contact info for agents that match a capability query.
///
/// This endpoint is the **degraded-mode fallback**: when the supervisor's `/rpc`
/// delegation pipeline is unhealthy, callers can use this to discover peer addresses
/// and invoke agents directly, bypassing orchestration. The caller is then responsible
/// for tracking the delegation (no ledger write happens here — that is the caller's
/// responsibility when operating in degraded mode).
///
/// Request body:
/// ```json
/// {
///   "requesting_agent": "agent-a",
///   "capabilities_any": ["sql.query"],
///   "domain": "finance",
///   "max_results": 3
/// }
/// ```
async fn peer_direct(State(state): State<AppState>, Json(req): Json<Value>) -> Json<Value> {
    let caps_any: Vec<String> = req
        .get("capabilities_any")
        .and_then(Value::as_array)
        .map(|arr| {
            arr.iter()
                .filter_map(|v| v.as_str().map(String::from))
                .collect()
        })
        .unwrap_or_default();
    let domain = req.get("domain").and_then(Value::as_str);
    let max_results = req.get("max_results").and_then(Value::as_u64).unwrap_or(3) as usize;

    let health = state.health.lock().await.clone();
    let mut peers: Vec<&AgentCapability> = state
        .capabilities
        .iter()
        .filter(|c| {
            let cap_match = caps_any.is_empty()
                || c.capabilities
                    .iter()
                    .any(|h| caps_any.iter().any(|w| w == h));
            let dom_match = match (domain, c.domain.as_deref()) {
                (None, _) => true,
                (Some(d), Some(cd)) => d == cd,
                (Some(_), None) => false,
            };
            cap_match && dom_match
        })
        .collect();

    // Sort by reputation descending, then load ascending (prefer less-loaded peers).
    peers.sort_by(|a, b| {
        finite_unit(b.reputation, 0.5)
            .total_cmp(&finite_unit(a.reputation, 0.5))
            .then_with(|| finite_unit(a.load, 0.5).total_cmp(&finite_unit(b.load, 0.5)))
    });
    peers.truncate(max_results);

    Json(json!({
        "supervisor_degraded": health.is_degraded(),
        "supervisor_status": health.status,
        "peers": peers,
        "note": "Caller must track delegations independently when operating in peer-direct mode."
    }))
}

fn load_capabilities(cli: &Cli) -> anyhow::Result<Vec<AgentCapability>> {
    if let Some(ref p) = cli.capabilities_file {
        let txt = read_text_file_limited(p, MAX_CAPABILITIES_BYTES)
            .with_context(|| format!("read capabilities file {}", p.display()))?;
        let caps = serde_json::from_str::<Vec<AgentCapability>>(&txt)
            .context("parse capabilities JSON")?;
        return Ok(caps);
    }
    let me = cli
        .agent_id
        .clone()
        .unwrap_or_else(|| "eng.local.1".to_string());
    Ok(vec![AgentCapability {
        agent_id: me,
        capabilities: vec![
            "code.api.rest".to_string(),
            "test.integration".to_string(),
            "docs.spec".to_string(),
        ],
        domain: Some("software_engineering".to_string()),
        reputation: Some(0.5),
        load: Some(0.2),
        availability: Some("online".to_string()),
    }])
}

fn required_str<'a>(v: &'a Value, key: &str) -> anyhow::Result<&'a str> {
    v.get(key)
        .and_then(Value::as_str)
        .ok_or_else(|| anyhow::anyhow!("missing required param {}", key))
}

fn now_unix() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}

fn safe_id_segment(value: &str, field: &str) -> anyhow::Result<String> {
    let trimmed = value.trim();
    if trimmed.is_empty() || trimmed.len() > MAX_ID_SEGMENT_LEN {
        anyhow::bail!("{field} must be 1..={MAX_ID_SEGMENT_LEN} bytes");
    }
    if !trimmed
        .bytes()
        .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'))
    {
        anyhow::bail!("{field} contains unsafe filename characters");
    }
    Ok(trimmed.to_string())
}

fn finite_unit(value: Option<f64>, fallback: f64) -> f64 {
    match value {
        Some(v) if v.is_finite() => v.clamp(0.0, 1.0),
        _ => fallback.clamp(0.0, 1.0),
    }
}

fn read_text_file_limited(path: &std::path::Path, max_bytes: u64) -> anyhow::Result<String> {
    let meta = fs::symlink_metadata(path)?;
    if meta.file_type().is_symlink() || !meta.file_type().is_file() {
        anyhow::bail!("{} is not a regular file", path.display());
    }
    if meta.len() > max_bytes {
        anyhow::bail!("{} exceeds {max_bytes} bytes", path.display());
    }
    Ok(fs::read_to_string(path)?)
}

async fn read_stream_limited<R>(mut reader: R, max_bytes: usize) -> anyhow::Result<String>
where
    R: tokio::io::AsyncRead + Unpin,
{
    let mut buf = Vec::new();
    let mut chunk = [0_u8; 8192];
    loop {
        let n = reader.read(&mut chunk).await?;
        if n == 0 {
            break;
        }
        if buf.len().saturating_add(n) > max_bytes {
            anyhow::bail!("process output exceeds {max_bytes} bytes");
        }
        buf.extend_from_slice(&chunk[..n]);
    }
    Ok(String::from_utf8_lossy(&buf).to_string())
}
