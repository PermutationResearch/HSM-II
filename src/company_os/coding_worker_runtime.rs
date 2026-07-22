//! External coding-worker lane runtime (bead `hsm-typed-worker-external-lane-5dq`,
//! final integration arc).
//!
//! Orchestrates one governed external coding-worker run for the
//! `coding_worker` execute-worker backend, assembling the pieces earlier arcs
//! built: [`super::coding_worker_adapter::admit_run`] (operator kill switches
//! → one-time [`super::coding_worker_adapter::RunAuthority`]), the typed frame
//! protocol (`hsm_api_contract::worker_events`), the reconnect-idempotent
//! [`super::coding_worker_adapter::AdapterSession`], and the governed
//! ToolRegistry re-entry choke point
//! ([`super::rlm_tools_bridge::reenter_bridge_tool`], bead `hsm-io9`).
//!
//! ## Transport
//!
//! The worker is a separate OS process speaking NDJSON over stdio:
//!
//! 1. Host writes ONE manifest line to worker stdin: identity, one-time run
//!    token, granted capability names, expiry, and the task prompt.
//! 2. Worker answers with ONE handshake line `{"type":"handshake",
//!    "run_token":…}`; the host verifies it against the minted authority
//!    (exact token + identity + freshness) before accepting any frame.
//! 3. Worker emits `SequencedFrame` NDJSON lines on stdout; adapter-authored
//!    frames (tool results) are written back to worker stdin as NDJSON.
//! 4. The stream ends with a `Terminal` frame; EOF before a terminal is a
//!    failure, never a success.
//!
//! ## Containment
//!
//! - The executable must be named by `HSM_CODING_WORKER_CMD` AND appear in the
//!   `HSM_CODING_WORKER_EXEC_ALLOWLIST` (colon-separated, compared
//!   canonicalized). No allowlist → no lane.
//! - The child environment is cleared and rebuilt from a fixed baseline
//!   (`PATH`/`HOME`/`LANG`/`LC_ALL`/`TMPDIR`) plus operator-allowlisted names
//!   (`HSM_CODING_WORKER_ENV`), with credential-shaped names refused even when
//!   allowlisted. The worker's only Company OS access is the one-time run
//!   token in the manifest — never ambient credentials.
//! - Every `ToolRequest` re-enters the governed bridge dispatch core (lane
//!   gating, scope binding, hashline edit/write, revocation) and produces a
//!   REDACTED tool-traffic receipt. Redaction happens only at the receipt
//!   boundary ([`super::work_package_governance::redact_value`]) — functional
//!   tool output returned to the worker is untouched, so legitimate
//!   high-entropy results (hashes, ids) are not corrupted.
//! - Production execution requires a deny-default macOS Seatbelt profile. The
//!   verified broker snapshot is read-only, network access and ambient home
//!   files are denied, `/dev/null` is the only writable path, and only the
//!   canonical allowlisted worker executable may launch. Other platforms fail
//!   closed; there is no unsandboxed compatibility path.

#[cfg(target_os = "macos")]
use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicI32, Ordering};
use std::sync::Arc;

use serde_json::{json, Value};
use sqlx::PgPool;
use tokio::io::{AsyncBufRead, AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use uuid::Uuid;

use hsm_api_contract::worker_events::{
    FrameIdentity, SequencedFrame, StreamError, TerminalOutcome, WorkerFrame,
};

use super::coding_worker_adapter::{
    admit_run, AdapterSession, StreamBounds, ToolReentry, ToolReentryOutcome,
};
use super::execution_log;
use super::rlm_repl::RlmWorkerRun;
use super::work_package_governance::{redact_text, redact_value};
use super::worker_kill_switch::WorkerKillSwitches;
use super::worker_lane::WorkerLane;

/// Adapter name kill switches and receipts identify this lane by.
pub const CODING_WORKER_ADAPTER: &str = "coding_worker";

const DEFAULT_TTL_MS: u64 = 900_000;
const MIN_TTL_MS: u64 = 10_000;
const MAX_TTL_MS: u64 = 3_600_000;
/// Per-line cap; the session's `StreamBounds` still cap stream totals.
const MAX_LINE_BYTES: usize = 4 * 1024 * 1024;
/// Operator-visible stderr tail kept for diagnostics (redacted).
const STDERR_TAIL_BYTES: usize = 8 * 1024;

/// Read one newline-delimited frame without allowing the worker to force an
/// unbounded allocation before the caller can enforce [`MAX_LINE_BYTES`].
async fn read_bounded_line<R: AsyncBufRead + Unpin>(
    reader: &mut R,
    max_bytes: usize,
) -> Result<Option<String>, String> {
    let mut bytes = Vec::with_capacity(max_bytes.min(8 * 1024));
    loop {
        let available = reader
            .fill_buf()
            .await
            .map_err(|error| format!("read failed: {error}"))?;
        if available.is_empty() {
            if bytes.is_empty() {
                return Ok(None);
            }
            break;
        }

        let newline = available.iter().position(|byte| *byte == b'\n');
        let chunk_len = newline.unwrap_or(available.len());
        if bytes.len().saturating_add(chunk_len) > max_bytes {
            return Err(format!("line exceeds {max_bytes}-byte cap"));
        }
        bytes.extend_from_slice(&available[..chunk_len]);
        reader.consume(chunk_len + usize::from(newline.is_some()));
        if newline.is_some() {
            break;
        }
    }

    if bytes.last() == Some(&b'\r') {
        bytes.pop();
    }
    String::from_utf8(bytes)
        .map(Some)
        .map_err(|_| "line is not valid UTF-8".to_string())
}

fn now_epoch_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

/// Baseline environment names always forwarded to the worker when present.
const BASELINE_ENV: [&str; 5] = ["PATH", "HOME", "LANG", "LC_ALL", "TMPDIR"];

fn env_name_is_credential_shaped(name: &str) -> bool {
    let upper = name.to_ascii_uppercase();
    ["TOKEN", "SECRET", "KEY", "PASSWORD", "CREDENTIAL", "BEARER"]
        .iter()
        .any(|marker| upper.contains(marker))
}

/// Resolves the worker executable + fixed args against the exec allowlist.
/// Deterministic over an injected getter so tests need no process env.
fn resolve_worker_command(
    get: impl Fn(&str) -> Option<String>,
) -> Result<(PathBuf, Vec<String>), String> {
    let cmd = get("HSM_CODING_WORKER_CMD")
        .map(|v| v.trim().to_string())
        .filter(|v| !v.is_empty())
        .ok_or_else(|| "HSM_CODING_WORKER_CMD is not configured".to_string())?;
    let allowlist = get("HSM_CODING_WORKER_EXEC_ALLOWLIST")
        .map(|v| {
            v.split(':')
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(PathBuf::from)
                .collect::<Vec<_>>()
        })
        .unwrap_or_default();
    if allowlist.is_empty() {
        return Err("HSM_CODING_WORKER_EXEC_ALLOWLIST is empty; refusing to spawn".to_string());
    }
    let canonical_cmd = std::fs::canonicalize(&cmd)
        .map_err(|error| format!("coding worker executable {cmd:?} unresolvable: {error}"))?;
    let allowed = allowlist.iter().any(|entry| {
        std::fs::canonicalize(entry)
            .map(|resolved| resolved == canonical_cmd)
            .unwrap_or(false)
    });
    if !allowed {
        return Err(format!(
            "coding worker executable {} is not in HSM_CODING_WORKER_EXEC_ALLOWLIST",
            canonical_cmd.display()
        ));
    }
    let args = get("HSM_CODING_WORKER_ARGS")
        .map(|v| v.split_whitespace().map(str::to_string).collect())
        .unwrap_or_default();
    Ok((canonical_cmd, args))
}

/// Child environment: cleared, then baseline + operator-allowlisted names.
/// Credential-shaped names are refused even when allowlisted — the worker's
/// only credential is the one-time run token in the manifest.
fn worker_child_env(get: impl Fn(&str) -> Option<String>) -> Vec<(String, String)> {
    let mut names: Vec<String> = BASELINE_ENV.iter().map(|s| s.to_string()).collect();
    if let Some(extra) = get("HSM_CODING_WORKER_ENV") {
        for name in extra.split([',', ':']).map(str::trim) {
            if name.is_empty() || names.iter().any(|n| n == name) {
                continue;
            }
            if env_name_is_credential_shaped(name) {
                continue;
            }
            names.push(name.to_string());
        }
    }
    names
        .into_iter()
        .filter_map(|name| get(&name).map(|value| (name, value)))
        .collect()
}

fn escape_macos_sandbox_path(path: &Path) -> Result<String, String> {
    path.to_str()
        .ok_or_else(|| "coding-worker sandbox path is not valid UTF-8".to_string())
        .map(|value| value.replace('\\', "\\\\").replace('"', "\\\""))
}

/// Builds the only production process boundary accepted for an arbitrary
/// coding worker. The broker-published workspace is readable so the worker can
/// reason over its snapshot, but every mutation must re-enter ToolRegistry;
/// direct filesystem writes and all network operations are denied by the OS.
fn sandboxed_worker_command(
    executable: &Path,
    args: &[String],
    workspace_root: &Path,
) -> Result<tokio::process::Command, String> {
    #[cfg(target_os = "macos")]
    {
        let sandbox_exec = Path::new("/usr/bin/sandbox-exec");
        if !sandbox_exec.is_file() {
            return Err("coding-worker macOS sandbox-exec is unavailable".to_string());
        }
        let workspace_root = workspace_root
            .canonicalize()
            .map_err(|error| format!("coding-worker sandbox workspace is invalid: {error}"))?;
        if !workspace_root.is_dir() {
            return Err("coding-worker sandbox workspace is not a directory".to_string());
        }
        let executable = executable
            .canonicalize()
            .map_err(|error| format!("coding-worker sandbox executable is invalid: {error}"))?;

        let mut traversal_paths = BTreeSet::new();
        traversal_paths.extend(workspace_root.ancestors().skip(1).map(Path::to_path_buf));
        traversal_paths.extend(executable.ancestors().skip(1).map(Path::to_path_buf));
        let traversal_rules = traversal_paths
            .iter()
            .map(|path| {
                Ok(format!(
                    "(allow file-read* (literal \"{}\"))",
                    escape_macos_sandbox_path(path)?
                ))
            })
            .collect::<Result<Vec<_>, String>>()?
            .join(" ");
        let executable = escape_macos_sandbox_path(&executable)?;
        let workspace_root = escape_macos_sandbox_path(&workspace_root)?;
        let profile = format!(
            "(version 1) (deny default) \
             (allow process-info*) (allow process-fork) (allow sysctl-read) \
             (allow file-read* (subpath \"/System\") (subpath \"/usr\") \
               (subpath \"/bin\") (subpath \"/sbin\") (subpath \"/Library\") \
               (subpath \"/private/etc\") (subpath \"/private/var/db\") \
               (subpath \"/dev\")) \
             (allow file-read* (subpath \"{workspace_root}\") (literal \"{executable}\")) \
             {traversal_rules} \
             (allow file-write* (literal \"/dev/null\")) \
             (allow process-exec (literal \"{executable}\")) \
             (deny network*)"
        );
        let mut command = tokio::process::Command::new(sandbox_exec);
        command.arg("-p").arg(profile).arg(&executable).args(args);
        Ok(command)
    }
    #[cfg(not(target_os = "macos"))]
    {
        let _ = (executable, args, workspace_root);
        Err("coding-worker execution requires the configured macOS native sandbox".to_string())
    }
}

async fn terminate_worker_process_group(
    guard: &mut crate::harness::ProcessGroupGuard,
    child: &mut tokio::process::Child,
    direct_reaped: &mut bool,
) -> Result<(), String> {
    #[cfg(target_os = "macos")]
    {
        // Darwin reports EPERM (not ESRCH) for a group whose only remaining
        // member is an unreaped zombie. Retry that transient state: a live
        // same-UID descendant makes SIGKILL succeed, and a fully reaped group
        // becomes ESRCH (which ProcessGroupGuard treats as success). Persistent
        // EPERM still fails closed. Reap the direct wrapper between attempts:
        // it can exit in the narrow window after the caller's initial
        // `try_wait`, leaving a zombie that will otherwise keep returning
        // EPERM for the entire retry window.
        let mut last_error = None;
        for _ in 0..25 {
            match guard.terminate() {
                Ok(()) => return Ok(()),
                Err(error) if error.contains("Operation not permitted") => {
                    last_error = Some(error);
                    if !*direct_reaped {
                        match child.try_wait() {
                            Ok(Some(_)) => *direct_reaped = true,
                            Ok(None) => {}
                            Err(error) => {
                                return Err(format!(
                                    "direct child status unavailable during termination: {error}"
                                ));
                            }
                        }
                    }
                    tokio::time::sleep(std::time::Duration::from_millis(10)).await;
                }
                Err(error) => return Err(error),
            }
        }
        Err(last_error.unwrap_or_else(|| "process-group termination failed".to_string()))
    }
    #[cfg(not(target_os = "macos"))]
    {
        let _ = (child, direct_reaped);
        guard.terminate()
    }
}

/// Capability names granted to the worker for this lane. Double-gated: the
/// run authority refuses anything outside this set, and the bridge dispatch
/// core independently refuses tools outside the lane's allowlist.
fn lane_capabilities(lane: WorkerLane) -> Vec<String> {
    let all = [
        "read",
        "grep",
        "find",
        "list_directory",
        "write",
        "edit",
        "company_list_tasks",
        "company_update_task",
    ];
    all.iter()
        .filter(|name| lane == WorkerLane::Full || super::worker_lane::lite_lane_tool_allowed(name))
        .map(|s| s.to_string())
        .collect()
}

fn resolve_ttl_ms(get: impl Fn(&str) -> Option<String>) -> u64 {
    get("HSM_CODING_WORKER_TTL_MS")
        .and_then(|v| v.trim().parse::<u64>().ok())
        .map(|v| v.clamp(MIN_TTL_MS, MAX_TTL_MS))
        .unwrap_or(DEFAULT_TTL_MS)
}

/// Maps the bridge's MCP envelope to the adapter's tool outcome. `isError`
/// drives the status; the payload text is surfaced as parsed JSON when
/// possible so the worker receives structured output.
fn outcome_from_envelope(envelope: &Value) -> ToolReentryOutcome {
    let result = &envelope["result"];
    let is_error = result["isError"].as_bool().unwrap_or(true);
    let text = result["content"][0]["text"].as_str().unwrap_or("");
    let output =
        serde_json::from_str::<Value>(text).unwrap_or_else(|_| Value::String(text.to_string()));
    ToolReentryOutcome {
        status: if is_error { "error" } else { "ok" }.to_string(),
        output,
    }
}

/// The production [`ToolReentry`]: every worker `ToolRequest` re-enters the
/// governed bridge dispatch core and persists a REDACTED tool-traffic receipt
/// on the run's dispatch. Receipt persistence is REQUIRED — on failure the
/// run is poisoned (`receipt_failed`) and the main loop aborts, mirroring the
/// RLM step-receipt discipline.
struct BridgeReentry {
    pool: PgPool,
    bridge_token: String,
    dispatch_generation: Uuid,
    actor: String,
    ok_results: Arc<AtomicI32>,
    receipt_failed: Arc<AtomicBool>,
}

#[async_trait::async_trait]
impl ToolReentry for BridgeReentry {
    async fn reenter(
        &self,
        identity: &FrameIdentity,
        tool_call_id: &str,
        tool_name: &str,
        arguments: &Value,
    ) -> ToolReentryOutcome {
        let task_id = identity.task_id.unwrap_or_default();
        let envelope = super::rlm_tools_bridge::reenter_bridge_tool(
            Some(&self.pool),
            identity.company_id,
            task_id,
            &self.bridge_token,
            tool_name,
            arguments.clone(),
        )
        .await;
        let outcome = outcome_from_envelope(&envelope);
        // Redacted tool-traffic receipt (redaction ONLY here — the functional
        // outcome returned to the worker stays untouched).
        let receipt = json!({
            "backend": CODING_WORKER_ADAPTER,
            "run_id": identity.run_id,
            "dispatch_generation": self.dispatch_generation,
            "tool_call_id": tool_call_id,
            "tool": tool_name,
            "status": outcome.status,
            "arguments": redact_value(arguments),
            "output": redact_value(&outcome.output),
        });
        if let Err(error) = execution_log::append_for_running_dispatch(
            &self.pool,
            identity.run_id,
            task_id,
            identity.company_id,
            self.dispatch_generation,
            "coding_worker_tool",
            &self.actor,
            receipt,
        )
        .await
        {
            tracing::error!(
                target: "hsm_worker_receipts",
                tool = tool_name,
                tool_call_id,
                error = %error,
                "coding worker tool receipt persistence failed"
            );
            self.receipt_failed.store(true, Ordering::SeqCst);
            return ToolReentryOutcome {
                status: "error".to_string(),
                output: json!({ "error": "tool receipt persistence failed" }),
            };
        }
        if outcome.status == "ok" {
            self.ok_results.fetch_add(1, Ordering::SeqCst);
        }
        outcome
    }
}

fn error_run(log: impl Into<String>, reply: impl Into<String>) -> RlmWorkerRun {
    RlmWorkerRun {
        run_status: "error".to_string(),
        tool_calls: 0,
        log_append: log.into(),
        agent_reply: Some(reply.into()),
    }
}

#[derive(serde::Deserialize)]
struct WorkerHandshake {
    #[serde(rename = "type")]
    kind: String,
    run_token: String,
}

#[derive(Debug, sqlx::FromRow)]
struct CompletedWorkspaceEvidence {
    repository_id: Uuid,
    workspace_generation: i64,
    workspace_slug: String,
    content_digest: String,
    successor_device: i64,
    successor_inode: i64,
}

fn verify_completed_workspace_evidence(
    published_parent: &Path,
    company_id: Uuid,
    task_id: Uuid,
    run_id: Uuid,
    actor: &str,
    evidence: &CompletedWorkspaceEvidence,
) -> Result<PathBuf, String> {
    if !published_parent.is_absolute() {
        return Err("coding-worker publication parent must be absolute".to_string());
    }
    let parent_metadata = std::fs::symlink_metadata(published_parent)
        .map_err(|error| format!("coding-worker publication parent is unavailable: {error}"))?;
    if !parent_metadata.is_dir() || parent_metadata.file_type().is_symlink() {
        return Err("coding-worker publication parent must be a non-symlink directory".to_string());
    }
    let published_parent = published_parent
        .canonicalize()
        .map_err(|error| format!("coding-worker publication parent is invalid: {error}"))?;
    let workspace_generation = u64::try_from(evidence.workspace_generation)
        .map_err(|_| "coding-worker workspace generation is invalid".to_string())?;
    let repository =
        super::vcs_backend::RepositoryIdentity::new(company_id, evidence.repository_id);
    let workspace = super::vcs_backend::WorkspaceIdentity::new(
        repository,
        task_id,
        run_id,
        actor,
        workspace_generation,
    )?;
    if workspace.slug() != evidence.workspace_slug {
        return Err("coding-worker workspace slug is not bound to the run identity".to_string());
    }
    let workspace_root = published_parent.join(workspace.slug());
    if workspace_root.parent() != Some(published_parent.as_path()) {
        return Err("coding-worker workspace escaped its publication parent".to_string());
    }
    let expected_device = u64::try_from(evidence.successor_device)
        .map_err(|_| "coding-worker workspace device is invalid".to_string())?;
    let expected_inode = u64::try_from(evidence.successor_inode)
        .map_err(|_| "coding-worker workspace inode is invalid".to_string())?;
    super::vcs_broker::verify_broker_publication_artifact(
        &workspace_root,
        expected_device,
        expected_inode,
        &evidence.content_digest,
    )?;
    let canonical_root = workspace_root
        .canonicalize()
        .map_err(|error| format!("coding-worker workspace is invalid: {error}"))?;
    if canonical_root.parent() != Some(published_parent.as_path()) {
        return Err("coding-worker workspace escaped its publication parent".to_string());
    }
    Ok(canonical_root)
}

async fn resolve_completed_workspace(
    pool: &PgPool,
    company_id: Uuid,
    task_id: Uuid,
    run_id: Uuid,
    actor: &str,
) -> Result<PathBuf, String> {
    let published_parent = std::env::var("HSM_CODING_WORKER_PUBLICATION_ROOT")
        .map(PathBuf::from)
        .map_err(|_| {
            "HSM_CODING_WORKER_PUBLICATION_ROOT is required; shared-root fallback is forbidden"
                .to_string()
        })?;
    let evidence = sqlx::query_as::<_, CompletedWorkspaceEvidence>(
        r#"SELECT repository_id, workspace_generation, workspace_slug,
                  content_digest, successor_device, successor_inode
           FROM company_vcs_broker_publications
           WHERE company_id=$1 AND task_id=$2 AND run_id=$3 AND agent_id=$4
             AND state='completed'
           ORDER BY workspace_generation DESC, completed_at DESC, request_id DESC
           LIMIT 1"#,
    )
    .bind(company_id)
    .bind(task_id)
    .bind(run_id)
    .bind(actor)
    .fetch_optional(pool)
    .await
    .map_err(|error| format!("coding-worker workspace evidence lookup failed: {error}"))?
    .ok_or_else(|| {
        "coding-worker requires an exact completed VCS-broker publication for this run".to_string()
    })?;
    verify_completed_workspace_evidence(
        &published_parent,
        company_id,
        task_id,
        run_id,
        actor,
        &evidence,
    )
}

/// Runs one external coding-worker attempt end to end. Mirrors
/// `rlm_repl::run_execute_worker_rlm`; the returned outcome settles through
/// the shared finalize path with backend `coding_worker`.
#[allow(clippy::too_many_arguments)]
pub async fn run_execute_worker_coding(
    pool: &PgPool,
    task_id: Uuid,
    company_id: Uuid,
    run_id: Uuid,
    dispatch_generation: Uuid,
    actor: &str,
    prompt_for_actor: &str,
    worker_lane: WorkerLane,
) -> RlmWorkerRun {
    let workspace_root =
        match resolve_completed_workspace(pool, company_id, task_id, run_id, actor).await {
            Ok(root) => root,
            Err(error) => {
                return error_run(
                    format!("coding_worker: workspace admission refused: {error}\n"),
                    "Coding worker requires a verified isolated workspace.",
                );
            }
        };
    run_execute_worker_coding_in_workspace(
        pool,
        task_id,
        company_id,
        run_id,
        dispatch_generation,
        actor,
        prompt_for_actor,
        workspace_root.to_string_lossy().into_owned(),
        worker_lane,
    )
    .await
}

#[allow(clippy::too_many_arguments)]
async fn run_execute_worker_coding_in_workspace(
    pool: &PgPool,
    task_id: Uuid,
    company_id: Uuid,
    run_id: Uuid,
    dispatch_generation: Uuid,
    actor: &str,
    prompt_for_actor: &str,
    workspace_root: String,
    worker_lane: WorkerLane,
) -> RlmWorkerRun {
    let get_env = |key: &str| std::env::var(key).ok();

    let (command, args) = match resolve_worker_command(get_env) {
        Ok(resolved) => resolved,
        Err(error) => {
            return error_run(
                format!("coding_worker: {error}\n"),
                "Coding worker lane is not configured; see run log.",
            );
        }
    };

    // ── Admission: kill switches FIRST, then one-time run authority ────────
    let identity = FrameIdentity {
        company_id,
        task_id: Some(task_id),
        run_id,
        attempt_id: dispatch_generation,
    };
    let switches = WorkerKillSwitches::from_env();
    let version = get_env("HSM_CODING_WORKER_VERSION");
    let capabilities = lane_capabilities(worker_lane);
    let run_token = Uuid::new_v4().to_string();
    let now = now_epoch_ms();
    let ttl_ms = resolve_ttl_ms(get_env);
    let authority = match admit_run(
        &switches,
        identity.clone(),
        CODING_WORKER_ADAPTER,
        version.as_deref(),
        actor,
        capabilities.clone(),
        run_token.clone(),
        now,
        ttl_ms,
    ) {
        Ok(authority) => authority,
        Err(refusal) => {
            return error_run(
                format!("coding_worker: admission refused: {refusal}\n"),
                format!("Coding worker run refused: {refusal}"),
            );
        }
    };

    // ── Governed re-entry capability (io9 choke point) ─────────────────────
    let bridge_guard = match super::rlm_tools_bridge::register_rlm_bridge_capability(
        company_id,
        task_id,
        std::path::Path::new(&workspace_root),
        worker_lane,
    ) {
        Ok(guard) => guard,
        Err(error) => {
            return error_run(
                format!("coding_worker: workspace scope registration failed: {error}\n"),
                "Coding worker workspace scope registration failed.",
            );
        }
    };

    // ── Spawn: allowlisted exec, cleared + allowlisted env, piped stdio ────
    #[cfg(not(unix))]
    return error_run(
        "coding_worker: process-tree finality requires a Unix process group\n",
        "Coding worker process containment is unavailable on this host.",
    );

    let mut worker_command =
        match sandboxed_worker_command(&command, &args, std::path::Path::new(&workspace_root)) {
            Ok(command) => command,
            Err(error) => {
                return error_run(
                    format!("coding_worker: sandbox admission refused: {error}\n"),
                    "Coding worker process sandbox is unavailable.",
                );
            }
        };
    worker_command
        .env_clear()
        .envs(worker_child_env(get_env))
        .current_dir(&workspace_root)
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .kill_on_drop(true);
    #[cfg(unix)]
    worker_command.process_group(0);

    let mut child = match worker_command.spawn() {
        Ok(child) => child,
        Err(error) => {
            return error_run(
                format!("coding_worker: spawn failed: {error}\n"),
                "Coding worker process failed to start.",
            );
        }
    };
    let Some(process_id) = child.id() else {
        let _ = child.start_kill();
        return error_run(
            "coding_worker: spawned process has no operating-system id\n",
            "Coding worker process containment could not be established.",
        );
    };
    let mut process_group = crate::harness::ProcessGroupGuard::new(process_id);
    let mut stdin = child.stdin.take().expect("piped stdin");
    let stdout = child.stdout.take().expect("piped stdout");
    let mut stderr = child.stderr.take().expect("piped stderr");
    let stderr_tail = tokio::spawn(async move {
        let mut buf = Vec::new();
        let mut chunk = [0_u8; 1024];
        while let Ok(n) = stderr.read(&mut chunk).await {
            if n == 0 {
                break;
            }
            buf.extend_from_slice(&chunk[..n]);
            if buf.len() > STDERR_TAIL_BYTES {
                let cut = buf.len() - STDERR_TAIL_BYTES;
                buf.drain(..cut);
            }
        }
        String::from_utf8_lossy(&buf).to_string()
    });

    let manifest = json!({
        "protocol_major": 1,
        "identity": identity,
        "agent_id": actor,
        "run_token": run_token,
        "capabilities": capabilities,
        "expires_at_epoch_ms": authority.expires_at_epoch_ms(),
        "prompt": prompt_for_actor,
    });
    if stdin
        .write_all(format!("{manifest}\n").as_bytes())
        .await
        .is_err()
    {
        let _ = child.kill().await;
        return error_run(
            "coding_worker: manifest write failed\n",
            "Coding worker rejected the run manifest.",
        );
    }

    let ok_results = Arc::new(AtomicI32::new(0));
    let receipt_failed = Arc::new(AtomicBool::new(false));
    let reentry = BridgeReentry {
        pool: pool.clone(),
        bridge_token: bridge_guard.token().to_string(),
        dispatch_generation,
        actor: actor.to_string(),
        ok_results: ok_results.clone(),
        receipt_failed: receipt_failed.clone(),
    };
    let mut session = AdapterSession::new(authority, reentry, StreamBounds::default());
    let deadline = tokio::time::Instant::now() + std::time::Duration::from_millis(ttl_ms);
    let mut stdout = BufReader::new(stdout);
    let mut log_append = String::new();
    let mut terminal_detail: Option<String> = None;
    let mut stream_failure: Option<String> = None;

    // Handshake: exact token + identity + freshness, before any frame.
    match tokio::time::timeout_at(deadline, read_bounded_line(&mut stdout, MAX_LINE_BYTES)).await {
        Ok(Ok(Some(line))) => {
            let verified = serde_json::from_str::<WorkerHandshake>(&line)
                .ok()
                .filter(|hs| hs.kind == "handshake")
                .map(|hs| {
                    session
                        .authority()
                        .verify(&hs.run_token, &identity, now_epoch_ms())
                        .is_ok()
                })
                .unwrap_or(false);
            if !verified {
                stream_failure = Some("coding_worker: handshake rejected".to_string());
            }
        }
        Ok(Ok(None)) => {
            stream_failure = Some("coding_worker: worker exited before handshake".to_string());
        }
        Ok(Err(error)) => {
            stream_failure = Some(format!("coding_worker: handshake read failed: {error}"));
        }
        Err(_) => {
            stream_failure = Some("coding_worker: handshake deadline exceeded".to_string());
        }
    }

    if stream_failure.is_none() {
        loop {
            let line = match tokio::time::timeout_at(
                deadline,
                read_bounded_line(&mut stdout, MAX_LINE_BYTES),
            )
            .await
            {
                Ok(Ok(Some(line))) => line,
                Ok(Ok(None)) => break,
                Ok(Err(error)) => {
                    stream_failure = Some(format!("coding_worker: stream read failed: {error}"));
                    break;
                }
                Err(_) => {
                    stream_failure = Some("coding_worker: run deadline exceeded".to_string());
                    break;
                }
            };
            if line.trim().is_empty() {
                continue;
            }
            let frame: SequencedFrame = match serde_json::from_str(&line) {
                Ok(frame) => frame,
                Err(error) => {
                    stream_failure = Some(format!("coding_worker: malformed frame: {error}"));
                    break;
                }
            };
            let is_terminal = matches!(frame.frame, WorkerFrame::Terminal { .. });
            if let WorkerFrame::Terminal { ref detail, .. } = frame.frame {
                terminal_detail = detail.clone();
            }
            match session.ingest(now_epoch_ms(), frame).await {
                Ok(outbound) => {
                    for out in outbound {
                        let encoded = match serde_json::to_string(&out) {
                            Ok(encoded) => encoded,
                            Err(error) => {
                                stream_failure =
                                    Some(format!("coding_worker: result encode failed: {error}"));
                                break;
                            }
                        };
                        if stdin
                            .write_all(format!("{encoded}\n").as_bytes())
                            .await
                            .is_err()
                        {
                            stream_failure = Some("coding_worker: result write failed".to_string());
                            break;
                        }
                    }
                }
                Err(error) => {
                    stream_failure = Some(format!("coding_worker: frame rejected: {error}"));
                    break;
                }
            }
            if receipt_failed.load(Ordering::SeqCst) {
                stream_failure =
                    Some("coding_worker: required tool receipt persistence failed".to_string());
                break;
            }
            if stream_failure.is_some() || is_terminal {
                break;
            }
        }
    }

    // Wind down the whole process group regardless of outcome. The terminal
    // frame is the protocol's final message, so no post-terminal process work
    // is authoritative. Terminate before reaping the direct child: native
    // sandbox wrappers can make a reaped process-group id unqueryable even
    // though the worker transport completed, while killing the live group also
    // closes inherited pipes held by descendants.
    drop(stdin);
    let mut direct_reaped = match child.try_wait() {
        Ok(status) => status.is_some(),
        Err(error) => {
            stream_failure = Some(format!(
                "coding_worker: direct child status unavailable before termination: {error}"
            ));
            false
        }
    };
    if let Err(error) =
        terminate_worker_process_group(&mut process_group, &mut child, &mut direct_reaped).await
    {
        stream_failure = Some(format!(
            "coding_worker: process-tree termination unconfirmed: {error}"
        ));
        let _ = child.start_kill();
    }
    if !direct_reaped
        && tokio::time::timeout(std::time::Duration::from_secs(5), child.wait())
            .await
            .is_err()
    {
        stream_failure = Some("coding_worker: direct child did not reap after termination".into());
        let _ = child.start_kill();
        let _ = child.wait().await;
    }
    let stderr_text = stderr_tail.await.unwrap_or_default();

    let executed = session.executed_tool_calls() as i32;
    let successful = ok_results.load(Ordering::SeqCst);
    let terminal = session.finish();

    let run_status;
    let agent_reply;
    match (&stream_failure, terminal) {
        (None, Ok(TerminalOutcome::Succeeded)) if successful > 0 => {
            run_status = "success";
            agent_reply = terminal_detail
                .clone()
                .filter(|detail| !detail.trim().is_empty())
                .unwrap_or_else(|| "Coding worker completed.".to_string());
            log_append.push_str(&format!(
                "coding_worker: terminal=succeeded tool_calls={executed} successful={successful}\n"
            ));
        }
        (None, Ok(TerminalOutcome::Succeeded)) => {
            // Honesty gate: a success claim with no successful governed tool
            // evidence is refused, mirroring the RLM structured-terminal gate.
            run_status = "error";
            agent_reply =
                "Coding worker claimed success with no successful tool evidence.".to_string();
            log_append
                .push_str("coding_worker: terminal without successful tool evidence rejected\n");
        }
        (None, Ok(outcome)) => {
            run_status = "error";
            agent_reply = terminal_detail
                .clone()
                .filter(|detail| !detail.trim().is_empty())
                .unwrap_or_else(|| format!("Coding worker terminated: {outcome:?}"));
            log_append.push_str(&format!("coding_worker: terminal={outcome:?}\n"));
        }
        (None, Err(StreamError::EofBeforeTerminal)) => {
            run_status = "error";
            agent_reply = "Coding worker stream ended without a terminal frame.".to_string();
            log_append.push_str("coding_worker: eof before terminal\n");
        }
        (None, Err(error)) => {
            run_status = "error";
            agent_reply = format!("Coding worker stream invalid: {error:?}");
            log_append.push_str(&format!("coding_worker: stream invalid: {error:?}\n"));
        }
        (Some(failure), _) => {
            run_status = "error";
            agent_reply = failure.clone();
            log_append.push_str(&format!("{failure}\n"));
        }
    }
    if run_status != "success" && !stderr_text.trim().is_empty() {
        // stderr is worker-authored: redact before it reaches operator surfaces.
        log_append.push_str(&format!(
            "coding_worker stderr (tail): {}\n",
            redact_text(stderr_text.trim())
        ));
    }
    drop(bridge_guard);

    RlmWorkerRun {
        run_status: run_status.to_string(),
        tool_calls: executed,
        log_append,
        agent_reply: Some(agent_reply),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(target_os = "macos")]
    fn compile_sandbox_probe(root: &Path) -> PathBuf {
        let source = root.join("coding-worker-sandbox-probe.c");
        let executable = root.join("coding-worker-sandbox-probe");
        std::fs::write(
            &source,
            r#"
#include <arpa/inet.h>
#include <errno.h>
#include <fcntl.h>
#include <netinet/in.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/socket.h>
#include <unistd.h>

static int denied(void) { return errno == EPERM || errno == EACCES; }

int main(int argc, char **argv) {
    if (argc != 6) return 90;

    int readable = open(argv[1], O_RDONLY);
    if (readable < 0) return 10;
    char byte = 0;
    if (read(readable, &byte, 1) != 1 || byte != 'v') return 11;
    close(readable);

    int workspace_write = open(argv[2], O_WRONLY | O_CREAT | O_TRUNC, 0600);
    if (workspace_write >= 0) { close(workspace_write); return 20; }
    if (!denied()) return 21;

    int outside_write = open(argv[3], O_WRONLY | O_CREAT | O_EXCL, 0600);
    if (outside_write >= 0) { close(outside_write); return 30; }
    if (!denied()) return 31;

    int home_read = open(argv[4], O_RDONLY);
    if (home_read >= 0) { close(home_read); return 40; }
    if (!denied()) return 41;

    int network = socket(AF_INET, SOCK_STREAM, 0);
    if (network >= 0) {
        struct sockaddr_in address;
        memset(&address, 0, sizeof(address));
        address.sin_family = AF_INET;
        address.sin_port = htons(9);
        address.sin_addr.s_addr = htonl(0x7f000001);
        if (connect(network, (struct sockaddr *)&address, sizeof(address)) == 0) return 50;
        if (!denied()) return 51;
        close(network);
    } else if (!denied()) {
        return 52;
    }

    if (strcmp(getenv("HOME"), argv[5]) != 0) return 60;
    if (write(STDOUT_FILENO, "sandbox-ok\n", 11) != 11) return 61;
    return 0;
}
"#,
        )
        .expect("write coding-worker sandbox probe");
        let output = std::process::Command::new("/usr/bin/clang")
            .args(["-O2", "-Wall", "-Wextra", "-o"])
            .arg(&executable)
            .arg(&source)
            .output()
            .expect("compile coding-worker sandbox probe");
        assert!(
            output.status.success(),
            "sandbox probe compilation failed: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        executable
    }

    #[cfg(target_os = "macos")]
    fn compile_cancellation_probe(root: &Path) -> PathBuf {
        let source = root.join("coding-worker-cancellation-probe.c");
        let executable = root.join("coding-worker-cancellation-probe");
        std::fs::write(
            &source,
            r#"
#include <sys/types.h>
#include <unistd.h>

int main(void) {
    if (fork() < 0) return 70;
    for (;;) pause();
}
"#,
        )
        .expect("write coding-worker cancellation probe");
        let output = std::process::Command::new("/usr/bin/clang")
            .args(["-O2", "-Wall", "-Wextra", "-o"])
            .arg(&executable)
            .arg(&source)
            .output()
            .expect("compile coding-worker cancellation probe");
        assert!(
            output.status.success(),
            "cancellation probe compilation failed: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        executable
    }

    #[cfg(target_os = "macos")]
    fn processes_matching_executable(executable: &Path) -> Vec<(u32, u32)> {
        let needle = executable.to_string_lossy();
        let output = std::process::Command::new("/bin/ps")
            .args(["-axo", "pid=,pgid=,command="])
            .output()
            .expect("inspect cancellation fixture processes");
        String::from_utf8_lossy(&output.stdout)
            .lines()
            .filter_map(|line| {
                let mut fields = line.split_whitespace();
                let pid = fields.next()?.parse().ok()?;
                let pgid = fields.next()?.parse().ok()?;
                line.contains(needle.as_ref()).then_some((pid, pgid))
            })
            .collect()
    }

    struct EnvRestore(Vec<(String, Option<std::ffi::OsString>)>);

    impl EnvRestore {
        fn capture(keys: &[&str]) -> Self {
            Self(
                keys.iter()
                    .map(|key| ((*key).to_string(), std::env::var_os(key)))
                    .collect(),
            )
        }
    }

    impl Drop for EnvRestore {
        fn drop(&mut self) {
            for (key, value) in self.0.drain(..) {
                if let Some(value) = value {
                    std::env::set_var(key, value);
                } else {
                    std::env::remove_var(key);
                }
            }
        }
    }

    fn getter<'a>(pairs: &'a [(&'a str, &'a str)]) -> impl Fn(&str) -> Option<String> + 'a {
        move |key: &str| {
            pairs
                .iter()
                .find(|(name, _)| *name == key)
                .map(|(_, value)| value.to_string())
        }
    }

    #[test]
    fn worker_command_requires_a_nonempty_exec_allowlist() {
        let error =
            resolve_worker_command(getter(&[("HSM_CODING_WORKER_CMD", "/bin/echo")])).unwrap_err();
        assert!(error.contains("ALLOWLIST"), "{error}");
    }

    #[test]
    fn worker_command_refuses_executables_outside_the_allowlist() {
        let error = resolve_worker_command(getter(&[
            ("HSM_CODING_WORKER_CMD", "/bin/echo"),
            ("HSM_CODING_WORKER_EXEC_ALLOWLIST", "/bin/cat"),
        ]))
        .unwrap_err();
        assert!(error.contains("not in"), "{error}");
    }

    #[test]
    fn worker_command_accepts_an_allowlisted_executable_and_splits_args() {
        let (cmd, args) = resolve_worker_command(getter(&[
            ("HSM_CODING_WORKER_CMD", "/bin/echo"),
            ("HSM_CODING_WORKER_EXEC_ALLOWLIST", "/bin/cat:/bin/echo"),
            ("HSM_CODING_WORKER_ARGS", "--ndjson --strict"),
        ]))
        .expect("allowlisted");
        assert_eq!(cmd, std::fs::canonicalize("/bin/echo").unwrap());
        assert_eq!(args, vec!["--ndjson".to_string(), "--strict".to_string()]);
    }

    #[test]
    fn child_env_passes_baseline_and_allowlisted_but_never_credential_shaped_names() {
        let env = worker_child_env(getter(&[
            ("PATH", "/usr/bin"),
            ("HOME", "/home/w"),
            ("MY_API_TOKEN", "sekret"),
            ("WORKER_MODE", "fast"),
            (
                "HSM_CODING_WORKER_ENV",
                "WORKER_MODE, MY_API_TOKEN, MISSING_VAR",
            ),
        ]));
        let names: Vec<&str> = env.iter().map(|(name, _)| name.as_str()).collect();
        assert!(names.contains(&"PATH"));
        assert!(names.contains(&"HOME"));
        assert!(names.contains(&"WORKER_MODE"));
        // Credential-shaped names are refused even when explicitly allowlisted.
        assert!(!names.contains(&"MY_API_TOKEN"));
        assert!(!names.contains(&"MISSING_VAR"));
    }

    #[cfg(target_os = "macos")]
    #[tokio::test(flavor = "current_thread")]
    async fn native_sandbox_allows_snapshot_read_and_stdio_but_denies_writes_home_and_network() {
        let fixture = tempfile::tempdir().expect("sandbox fixture");
        let fixture_root = fixture.path().canonicalize().unwrap();
        let workspace = fixture_root.join("workspace");
        let home = fixture_root.join("home");
        std::fs::create_dir(&workspace).unwrap();
        std::fs::create_dir(&home).unwrap();
        let readable = workspace.join("verified.txt");
        let workspace_write = workspace.join("direct-write.txt");
        let outside_write = fixture_root.join("outside-write.txt");
        let home_secret = home.join("credentials");
        std::fs::write(&readable, "verified snapshot\n").unwrap();
        std::fs::write(&home_secret, "must remain unreadable\n").unwrap();
        let probe = compile_sandbox_probe(&fixture_root);
        let home_arg = home.to_string_lossy().into_owned();
        let args = vec![
            readable.to_string_lossy().into_owned(),
            workspace_write.to_string_lossy().into_owned(),
            outside_write.to_string_lossy().into_owned(),
            home_secret.to_string_lossy().into_owned(),
            home_arg.clone(),
        ];

        let mut command = sandboxed_worker_command(&probe, &args, &workspace).unwrap();
        command
            .env_clear()
            .env("HOME", &home_arg)
            .current_dir(&workspace);
        let output = command.output().await.expect("run sandbox probe");

        assert!(
            output.status.success(),
            "sandbox probe failed with {:?}: {}",
            output.status.code(),
            String::from_utf8_lossy(&output.stderr)
        );
        assert_eq!(String::from_utf8_lossy(&output.stdout), "sandbox-ok\n");
        assert!(!workspace_write.exists());
        assert!(!outside_write.exists());
        assert_eq!(
            std::fs::read_to_string(&home_secret).unwrap(),
            "must remain unreadable\n"
        );
    }

    #[cfg(target_os = "macos")]
    #[tokio::test(flavor = "current_thread")]
    async fn aborting_runtime_kills_noncooperative_worker_and_forked_descendant() {
        let _env_lock = crate::company_os::tool_cycle_journal::credential_env_lock_for_tests();
        const KEYS: &[&str] = &[
            "HSM_CODING_WORKER_CMD",
            "HSM_CODING_WORKER_EXEC_ALLOWLIST",
            "HSM_CODING_WORKER_ARGS",
            "HSM_CODING_WORKER_ENV",
            "HSM_CODING_WORKER_TTL_MS",
            "HSM_CODING_WORKER_VERSION",
            "HSM_WORKER_KILL_GLOBAL",
            "HSM_WORKER_KILL_COMPANIES",
            "HSM_WORKER_KILL_ADAPTERS",
            "HSM_WORKER_KILL_VERSIONS",
            "HSM_WORKER_KILL_RUNS",
        ];
        let _restore = EnvRestore::capture(KEYS);
        let fixture = tempfile::tempdir().expect("cancellation fixture");
        let fixture_root = fixture.path().canonicalize().unwrap();
        let workspace = fixture_root.join("workspace");
        std::fs::create_dir(&workspace).unwrap();
        let probe = compile_cancellation_probe(&fixture_root);
        std::env::set_var("HSM_CODING_WORKER_CMD", &probe);
        std::env::set_var("HSM_CODING_WORKER_EXEC_ALLOWLIST", &probe);
        std::env::remove_var("HSM_CODING_WORKER_ARGS");
        std::env::remove_var("HSM_CODING_WORKER_ENV");
        std::env::set_var("HSM_CODING_WORKER_TTL_MS", "10000");
        for key in &KEYS[5..] {
            std::env::remove_var(key);
        }

        let pool = sqlx::postgres::PgPoolOptions::new()
            .connect_lazy("postgres://hsm:hsm@127.0.0.1:1/not-used")
            .expect("lazy pool");
        let workspace_root = workspace.to_string_lossy().into_owned();
        let run = tokio::spawn(async move {
            run_execute_worker_coding_in_workspace(
                &pool,
                Uuid::from_u128(0x31),
                Uuid::from_u128(0x32),
                Uuid::from_u128(0x33),
                Uuid::from_u128(0x34),
                "cancellation-fixture-agent",
                "wait until cancelled",
                workspace_root,
                WorkerLane::Lite,
            )
            .await
        });

        let mut observed = Vec::new();
        for _ in 0..100 {
            observed = processes_matching_executable(&probe);
            if observed.len() >= 2 {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        }
        if observed.len() < 2 {
            run.abort();
            let _ = run.await;
            panic!("forked cancellation fixture did not start: {observed:?}");
        }
        let process_group = observed[0].1;
        assert!(
            observed.iter().all(|(_, pgid)| *pgid == process_group),
            "fixture processes escaped their owned group: {observed:?}"
        );

        run.abort();
        let cancelled = match run.await {
            Err(error) => error.is_cancelled(),
            Ok(_) => false,
        };
        assert!(cancelled, "runtime future did not report cancellation");
        for _ in 0..100 {
            observed = processes_matching_executable(&probe);
            if observed.is_empty() {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        }
        assert!(
            observed.is_empty(),
            "cancellation leaked worker processes: {observed:?}"
        );
    }

    #[test]
    fn lane_capabilities_restrict_mutation_off_the_full_lane() {
        let full = lane_capabilities(WorkerLane::Full);
        assert!(full.iter().any(|c| c == "edit"));
        assert!(full.iter().any(|c| c == "write"));
        let lite = lane_capabilities(WorkerLane::Lite);
        for tool in &lite {
            assert!(
                super::super::worker_lane::lite_lane_tool_allowed(tool),
                "lite lane leaked {tool}"
            );
        }
        assert!(lite.len() < full.len());
    }

    #[test]
    fn ttl_is_clamped_into_the_safe_band() {
        assert_eq!(resolve_ttl_ms(getter(&[])), DEFAULT_TTL_MS);
        assert_eq!(
            resolve_ttl_ms(getter(&[("HSM_CODING_WORKER_TTL_MS", "1")])),
            MIN_TTL_MS
        );
        assert_eq!(
            resolve_ttl_ms(getter(&[("HSM_CODING_WORKER_TTL_MS", "999999999")])),
            MAX_TTL_MS
        );
        assert_eq!(
            resolve_ttl_ms(getter(&[("HSM_CODING_WORKER_TTL_MS", "60000")])),
            60_000
        );
    }

    #[test]
    fn envelope_mapping_preserves_structured_payloads_and_error_status() {
        let ok = json!({
            "jsonrpc": "2.0",
            "result": {
                "content": [{ "type": "text", "text": "{\"ok\":true,\"result\":42}" }],
                "isError": false,
            }
        });
        let outcome = outcome_from_envelope(&ok);
        assert_eq!(outcome.status, "ok");
        assert_eq!(outcome.output["result"], json!(42));

        let err = json!({
            "jsonrpc": "2.0",
            "result": {
                "content": [{ "type": "text", "text": "plain failure" }],
                "isError": true,
            }
        });
        let outcome = outcome_from_envelope(&err);
        assert_eq!(outcome.status, "error");
        assert_eq!(outcome.output, json!("plain failure"));

        // A malformed envelope is an error, never a silent success.
        assert_eq!(outcome_from_envelope(&json!({})).status, "error");
    }

    #[tokio::test]
    async fn bounded_line_reader_accepts_exact_cap_and_strips_crlf() {
        let input = b"four\r\nnext\n";
        let mut reader = BufReader::new(&input[..]);
        assert_eq!(
            read_bounded_line(&mut reader, 5).await.unwrap(),
            Some("four".to_string())
        );
        assert_eq!(
            read_bounded_line(&mut reader, 4).await.unwrap(),
            Some("next".to_string())
        );
    }

    #[tokio::test]
    async fn bounded_line_reader_rejects_an_over_limit_worker_line() {
        let input = b"12345\n";
        let mut reader = BufReader::new(&input[..]);
        let error = read_bounded_line(&mut reader, 4).await.unwrap_err();
        assert!(error.contains("4-byte cap"), "{error}");
    }

    #[tokio::test]
    async fn bounded_line_reader_handles_partial_eof_and_rejects_invalid_utf8() {
        let input = b"partial";
        let mut reader = BufReader::new(&input[..]);
        assert_eq!(
            read_bounded_line(&mut reader, 7).await.unwrap(),
            Some("partial".to_string())
        );
        assert_eq!(read_bounded_line(&mut reader, 7).await.unwrap(), None);

        let invalid = [0xff, b'\n'];
        let mut reader = BufReader::new(&invalid[..]);
        assert!(read_bounded_line(&mut reader, 4)
            .await
            .unwrap_err()
            .contains("UTF-8"));
    }

    #[cfg(target_os = "macos")]
    #[tokio::test]
    async fn fake_ndjson_worker_runs_through_handshake_identity_and_terminal_reconciliation() {
        use std::os::unix::fs::PermissionsExt;

        let _env_lock = crate::company_os::tool_cycle_journal::credential_env_lock_for_tests();
        const KEYS: &[&str] = &[
            "HSM_CODING_WORKER_CMD",
            "HSM_CODING_WORKER_EXEC_ALLOWLIST",
            "HSM_CODING_WORKER_ARGS",
            "HSM_CODING_WORKER_ENV",
            "HSM_CODING_WORKER_TTL_MS",
            "HSM_CODING_WORKER_VERSION",
            "HSM_WORKER_KILL_GLOBAL",
            "HSM_WORKER_KILL_COMPANIES",
            "HSM_WORKER_KILL_ADAPTERS",
            "HSM_WORKER_KILL_VERSIONS",
            "HSM_WORKER_KILL_RUNS",
            "EXPECTED_WORKSPACE",
            "SENTINEL_API_TOKEN",
        ];
        let _restore = EnvRestore::capture(KEYS);

        let workspace = tempfile::tempdir().expect("isolated fixture workspace");
        let workspace_root = workspace.path().canonicalize().unwrap();
        let worker = workspace_root.join("fake-worker.sh");
        std::fs::write(
            &worker,
            r#"#!/bin/sh
set -eu
[ "$PWD" = "$EXPECTED_WORKSPACE" ] || exit 70
[ "${SENTINEL_API_TOKEN+x}" != x ] || exit 71
IFS= read -r manifest
extract() {
  key=$1
  rest=${manifest#*\"$key\":\"}
  [ "$rest" != "$manifest" ] || exit 72
  extracted=${rest%%\"*}
}
extract run_token; token=$extracted
extract company_id; company_id=$extracted
extract task_id; task_id=$extracted
extract run_id; run_id=$extracted
extract attempt_id; attempt_id=$extracted
printf '{"type":"handshake","run_token":"%s"}\n' "$token"
printf '{"identity":{"company_id":"%s","task_id":"%s","run_id":"%s","attempt_id":"%s"},"sequence":0,"frame":{"type":"terminal","outcome":"failed","detail":"fixture terminal"}}\n' "$company_id" "$task_id" "$run_id" "$attempt_id"
"#,
        )
        .expect("write fake worker");
        let mut permissions = std::fs::metadata(&worker).unwrap().permissions();
        permissions.set_mode(0o700);
        std::fs::set_permissions(&worker, permissions).unwrap();

        // macOS `/bin/sh` dispatches to a shell variant with another exec.
        // Configure the interpreter itself as the single allowlisted worker so
        // the sandbox can authorize the exact executable without granting the
        // script arbitrary child-exec authority.
        std::env::set_var("HSM_CODING_WORKER_CMD", "/bin/bash");
        std::env::set_var("HSM_CODING_WORKER_EXEC_ALLOWLIST", "/bin/bash");
        std::env::set_var("HSM_CODING_WORKER_ARGS", &worker);
        std::env::set_var(
            "HSM_CODING_WORKER_ENV",
            "EXPECTED_WORKSPACE,SENTINEL_API_TOKEN",
        );
        std::env::set_var("HSM_CODING_WORKER_TTL_MS", "10000");
        std::env::remove_var("HSM_CODING_WORKER_VERSION");
        for key in &KEYS[6..11] {
            std::env::remove_var(key);
        }
        std::env::set_var("EXPECTED_WORKSPACE", &workspace_root);
        std::env::set_var("SENTINEL_API_TOKEN", "must-not-cross-worker-boundary");

        let pool = sqlx::postgres::PgPoolOptions::new()
            .connect_lazy("postgres://hsm:hsm@127.0.0.1:1/not-used")
            .expect("lazy pool");
        let task_id = Uuid::from_u128(0x14);
        let company_id = Uuid::from_u128(0x15);
        let run_id = Uuid::from_u128(0x16);
        let attempt_id = Uuid::from_u128(0x17);
        let result = run_execute_worker_coding_in_workspace(
            &pool,
            task_id,
            company_id,
            run_id,
            attempt_id,
            "fixture-agent",
            "fixture prompt",
            workspace_root.to_string_lossy().into_owned(),
            WorkerLane::Lite,
        )
        .await;

        assert_eq!(result.run_status, "error");
        assert_eq!(result.tool_calls, 0);
        assert_eq!(result.agent_reply.as_deref(), Some("fixture terminal"));
        assert!(result.log_append.contains("terminal=Failed"));
    }

    #[cfg(unix)]
    #[test]
    fn completed_workspace_evidence_binds_run_slug_inode_and_content_digest() {
        use std::os::unix::fs::{MetadataExt, PermissionsExt};

        let published = tempfile::tempdir().expect("publication parent");
        let company_id = Uuid::from_u128(0x21);
        let repository_id = Uuid::from_u128(0x22);
        let task_id = Uuid::from_u128(0x23);
        let run_id = Uuid::from_u128(0x24);
        let actor = "fixture-agent";
        let generation = 7_u64;
        let repository =
            super::super::vcs_backend::RepositoryIdentity::new(company_id, repository_id);
        let workspace = super::super::vcs_backend::WorkspaceIdentity::new(
            repository, task_id, run_id, actor, generation,
        )
        .unwrap();
        let root = published.path().join(workspace.slug());
        std::fs::create_dir(&root).unwrap();
        std::fs::set_permissions(&root, std::fs::Permissions::from_mode(0o700)).unwrap();
        std::fs::write(root.join("payload.txt"), "verified content\n").unwrap();
        let metadata = std::fs::symlink_metadata(&root).unwrap();
        let evidence = CompletedWorkspaceEvidence {
            repository_id,
            workspace_generation: i64::try_from(generation).unwrap(),
            workspace_slug: workspace.slug().to_string(),
            content_digest: super::super::vcs_broker::digest_broker_content_root(&root).unwrap(),
            successor_device: i64::try_from(metadata.dev()).unwrap(),
            successor_inode: i64::try_from(metadata.ino()).unwrap(),
        };

        let verified = verify_completed_workspace_evidence(
            published.path(),
            company_id,
            task_id,
            run_id,
            actor,
            &evidence,
        )
        .unwrap();
        assert_eq!(verified, root.canonicalize().unwrap());

        let wrong_run = verify_completed_workspace_evidence(
            published.path(),
            company_id,
            task_id,
            Uuid::from_u128(0x25),
            actor,
            &evidence,
        )
        .unwrap_err();
        assert!(wrong_run.contains("slug"), "{wrong_run}");

        std::fs::write(root.join("tampered.txt"), "drift\n").unwrap();
        let drift = verify_completed_workspace_evidence(
            published.path(),
            company_id,
            task_id,
            run_id,
            actor,
            &evidence,
        )
        .unwrap_err();
        assert!(drift.contains("does not match"), "{drift}");
    }

    #[tokio::test]
    async fn production_workspace_resolution_has_no_current_directory_fallback() {
        let _env_lock = crate::company_os::tool_cycle_journal::credential_env_lock_for_tests();
        let _restore = EnvRestore::capture(&["HSM_CODING_WORKER_PUBLICATION_ROOT"]);
        std::env::remove_var("HSM_CODING_WORKER_PUBLICATION_ROOT");
        let pool = sqlx::postgres::PgPoolOptions::new()
            .connect_lazy("postgres://hsm:hsm@127.0.0.1:1/not-used")
            .unwrap();
        let error = resolve_completed_workspace(
            &pool,
            Uuid::from_u128(1),
            Uuid::from_u128(2),
            Uuid::from_u128(3),
            "fixture-agent",
        )
        .await
        .unwrap_err();
        assert!(
            error.contains("shared-root fallback is forbidden"),
            "{error}"
        );
    }

    #[cfg(unix)]
    #[sqlx::test(migrations = "./migrations")]
    async fn production_workspace_resolution_requires_exact_completed_broker_evidence(
        pool: PgPool,
    ) {
        use std::os::unix::fs::{MetadataExt, PermissionsExt};

        let _env_lock = crate::company_os::tool_cycle_journal::credential_env_lock_for_tests();
        let _restore = EnvRestore::capture(&["HSM_CODING_WORKER_PUBLICATION_ROOT"]);
        let company_id = sqlx::query_scalar::<_, Uuid>(
            "INSERT INTO companies (slug, display_name) VALUES ('coding-worker-proof', 'coding-worker-proof') RETURNING id",
        )
        .fetch_one(&pool)
        .await
        .unwrap();
        let task_id = sqlx::query_scalar::<_, Uuid>(
            "INSERT INTO tasks (company_id, title, display_number) VALUES ($1, 'workspace proof', 1) RETURNING id",
        )
        .bind(company_id)
        .fetch_one(&pool)
        .await
        .unwrap();
        let run_id = sqlx::query_scalar::<_, Uuid>(
            "INSERT INTO agent_runs (company_id, task_id) VALUES ($1, $2) RETURNING id",
        )
        .bind(company_id)
        .bind(task_id)
        .fetch_one(&pool)
        .await
        .unwrap();
        let repository_id = Uuid::new_v4();
        let generation = 3_u64;
        let actor = "broker-agent";
        let repository =
            super::super::vcs_backend::RepositoryIdentity::new(company_id, repository_id);
        let workspace = super::super::vcs_backend::WorkspaceIdentity::new(
            repository, task_id, run_id, actor, generation,
        )
        .unwrap();
        let published = tempfile::tempdir().unwrap();
        let root = published.path().join(workspace.slug());
        std::fs::create_dir(&root).unwrap();
        std::fs::set_permissions(&root, std::fs::Permissions::from_mode(0o700)).unwrap();
        std::fs::write(root.join("payload.txt"), "broker published\n").unwrap();
        let metadata = std::fs::symlink_metadata(&root).unwrap();
        let digest = super::super::vcs_broker::digest_broker_content_root(&root).unwrap();
        let capability_hash = "a".repeat(64);
        let request_id = Uuid::new_v4();

        let mut admin = pool.begin().await.unwrap();
        sqlx::query("SET LOCAL ROLE hsm_admin")
            .execute(&mut *admin)
            .await
            .unwrap();
        sqlx::query("SELECT company_vcs_repository_admin_register($1,$2,$3,'git',42,98,7,$4)")
            .bind(company_id)
            .bind(repository_id)
            .bind(format!("/broker/repositories/{repository_id}"))
            .bind("0".repeat(64))
            .execute(&mut *admin)
            .await
            .unwrap();
        sqlx::query(
            r#"SELECT company_vcs_workspace_admin_issue_capability(
               $1,$2,$3,7,$4,$5,$6,$7,'git',$8,now() + interval '1 hour')"#,
        )
        .bind(&capability_hash)
        .bind(company_id)
        .bind(repository_id)
        .bind(task_id)
        .bind(run_id)
        .bind(actor)
        .bind(i64::try_from(generation).unwrap())
        .bind(workspace.slug())
        .execute(&mut *admin)
        .await
        .unwrap();
        admin.commit().await.unwrap();

        let mut broker = pool.begin().await.unwrap();
        sqlx::query("SET LOCAL ROLE hsm_vcs_broker")
            .execute(&mut *broker)
            .await
            .unwrap();
        sqlx::query(
            r#"SELECT company_vcs_broker_prepare_publication(
               $1,$2,$3,$4,7,$5,$6,$7,$8,'git',$9,$10,$11,NULL,$12,$13,NULL,NULL)"#,
        )
        .bind(&capability_hash)
        .bind(company_id)
        .bind(request_id)
        .bind(repository_id)
        .bind(task_id)
        .bind(run_id)
        .bind(actor)
        .bind(i64::try_from(generation).unwrap())
        .bind(workspace.slug())
        .bind(&digest)
        .bind("c".repeat(40))
        .bind(i64::try_from(metadata.dev()).unwrap())
        .bind(i64::try_from(metadata.ino()).unwrap())
        .execute(&mut *broker)
        .await
        .unwrap();
        for function in [
            "company_vcs_broker_record_publication_published",
            "company_vcs_broker_complete_publication",
        ] {
            let statement = format!("SELECT {function}($1,$2,$3,$4,7,$5,$6,$7,$8,'git',$9)");
            sqlx::query(&statement)
                .bind(&capability_hash)
                .bind(company_id)
                .bind(request_id)
                .bind(repository_id)
                .bind(task_id)
                .bind(run_id)
                .bind(actor)
                .bind(i64::try_from(generation).unwrap())
                .bind(workspace.slug())
                .execute(&mut *broker)
                .await
                .unwrap();
        }
        broker.commit().await.unwrap();

        std::env::set_var("HSM_CODING_WORKER_PUBLICATION_ROOT", published.path());
        assert_eq!(
            resolve_completed_workspace(&pool, company_id, task_id, run_id, actor)
                .await
                .unwrap(),
            root.canonicalize().unwrap()
        );
        let foreign =
            resolve_completed_workspace(&pool, company_id, task_id, run_id, "foreign-agent")
                .await
                .unwrap_err();
        assert!(foreign.contains("exact completed"), "{foreign}");
    }
}
