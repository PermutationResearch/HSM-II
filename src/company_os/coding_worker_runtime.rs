//! External coding-worker lane runtime (bead `hsm-typed-worker-external-lane-5dq`,
//! final integration arc).
//!
//! Orchestrates one governed external coding-worker run for the
//! `coding_worker` execute-worker backend, assembling the pieces earlier arcs
//! built: [`super::coding_worker_adapter::admit_run`] (operator kill switches
//! → one-time [`super::coding_worker_adapter::RunAuthority`]), the typed frame
//! protocol (`company_os_api::worker_events`), the reconnect-idempotent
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
use std::sync::{Arc, Mutex};

use hsm_agent_core::{
    AgentError, AgentEvent, AgentEventKind, EventSink, Prompt, TurnCancellation, TurnExecutor,
};
use hsm_agent_runtime::{RuntimeSession, RuntimeSurface, RuntimeTerminal};
use hsm_agent_tools::{CleanupStatus, ExecutionPhase, ExecutorExecutionEvidence, ToolOutcome};
use serde::Deserialize;
use serde_json::{json, Value};
use sqlx::PgPool;
use tokio::io::{AsyncBufRead, AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use uuid::Uuid;

use company_os_api::worker_events::{
    FrameIdentity, SequencedFrame, StreamError, TerminalOutcome, WorkerFrame,
    WorkerPromptDeliveryReceipt,
};

use super::coding_worker_adapter::{
    admit_run, AdapterSession, StreamBounds, ToolReentry, ToolReentryOutcome,
};
use super::execution_log;
use super::rlm_repl::RlmWorkerRun;
use super::vendor_cli_lane::VendorProvider;
use super::work_package_governance::{redact_text, redact_value};
use super::worker_kill_switch::WorkerKillSwitches;
use super::worker_lane::WorkerLane;
use crate::tools::agent_channel_tool::AttestedAgentPrincipal;

/// Adapter name kill switches and receipts identify this lane by.
pub const CODING_WORKER_ADAPTER: &str = "coding_worker";

const DEFAULT_TTL_MS: u64 = 900_000;
const MIN_TTL_MS: u64 = 10_000;
const MAX_TTL_MS: u64 = 3_600_000;
/// Per-line cap; the session's `StreamBounds` still cap stream totals.
const MAX_LINE_BYTES: usize = 4 * 1024 * 1024;
/// Operator-visible stderr tail kept for diagnostics (redacted).
const STDERR_TAIL_BYTES: usize = 8 * 1024;
const MAX_VENDOR_MCP_EVIDENCE_BYTES: u64 = 1024 * 1024;

/// Darwin's EPERM-retry budget in `terminate_worker_process_group`: the
/// worst case before a persistent EPERM (as opposed to the transient
/// unreaped-zombie EPERM) is treated as a real termination failure.
const PROCESS_GROUP_TERMINATE_RETRY_SECS: u64 = 5;
/// Bound on reaping the direct child once the process group has been asked
/// to terminate.
const DIRECT_CHILD_REAP_TIMEOUT_SECS: u64 = 5;
/// Bound on the fallback reap after `start_kill` is issued because the first
/// reap window elapsed. SIGKILL to an already-terminating process reaps
/// almost immediately; this only guards against a wedged descendant so
/// cancellation can never block on it indefinitely.
const DIRECT_CHILD_FORCE_KILL_REAP_SECS: u64 = 2;
/// Bound on draining the buffered stderr tail once the process group is
/// confirmed terminated. A descendant that detached from the group (the
/// sandbox permits `process-fork`, and nothing denies `setsid`/`setpgid`)
/// could otherwise keep its end of the pipe open and block this forever.
const STDERR_DRAIN_TIMEOUT_SECS: u64 = 2;
/// Headroom left after every bounded process-cleanup stage above for local
/// cancellation bookkeeping. It does not bound persistence latency: vendor
/// MCP evidence may require up to 512 independent database appends, each with
/// a longer pool/statement timeout. That persistence contract remains an
/// owner decision rather than a guarantee of this process-drain budget.
const CODING_WORKER_CANCELLATION_DRAIN_HEADROOM_SECS: u64 = 5;
/// Total cancellation-drain budget: the sum of every bounded process-cleanup
/// stage plus local bookkeeping headroom. Keep this in sync with the constants above —
/// it must never be less than their sum, or cancellation can drop the
/// executor's future mid-cleanup.
const CODING_WORKER_CANCELLATION_DRAIN_SECS: u64 = PROCESS_GROUP_TERMINATE_RETRY_SECS
    + DIRECT_CHILD_REAP_TIMEOUT_SECS
    + DIRECT_CHILD_FORCE_KILL_REAP_SECS
    + STDERR_DRAIN_TIMEOUT_SECS
    + CODING_WORKER_CANCELLATION_DRAIN_HEADROOM_SECS;

fn asupersync_runtime_requested() -> bool {
    std::env::var("HSM_ASUPERSYNC_RUNTIME")
        .map(|value| {
            matches!(
                value.trim().to_ascii_lowercase().as_str(),
                "1" | "true" | "yes" | "on"
            )
        })
        .unwrap_or(false)
}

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

/// Env var names a lane reads its process configuration from.
///
/// The tiers use **disjoint** names on purpose: a vendor CLI must never become
/// runnable as a side effect of the hardened lane's configuration, and an
/// operator who configures one tier has not implicitly configured the other.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct LaneVars {
    cmd: &'static str,
    exec_allowlist: &'static str,
    args: &'static str,
    env: &'static str,
    ttl_ms: &'static str,
    version: &'static str,
}

const HARDENED_VARS: LaneVars = LaneVars {
    cmd: "HSM_CODING_WORKER_CMD",
    exec_allowlist: "HSM_CODING_WORKER_EXEC_ALLOWLIST",
    args: "HSM_CODING_WORKER_ARGS",
    env: "HSM_CODING_WORKER_ENV",
    ttl_ms: "HSM_CODING_WORKER_TTL_MS",
    version: "HSM_CODING_WORKER_VERSION",
};

const VENDOR_VARS: LaneVars = LaneVars {
    cmd: "HSM_VENDOR_CLI_SHIM_CMD",
    exec_allowlist: "HSM_VENDOR_CLI_EXEC_ALLOWLIST",
    args: "HSM_VENDOR_CLI_ARGS",
    env: "HSM_VENDOR_CLI_ENV",
    ttl_ms: "HSM_VENDOR_CLI_TTL_MS",
    version: "HSM_VENDOR_CLI_VERSION",
};

/// The vendor tier's extra, resolved-once state.
#[derive(Clone)]
struct VendorLaneConfig {
    provider: VendorProvider,
    /// Immutable host-selected model binding copied into the shim manifest.
    host_model_binding: Option<Value>,
    /// Copy-on-write clone the run operates on. Read-only to the CLI.
    clone_root: PathBuf,
    /// The run's only writable tree (HOME, temp), outside the clone.
    scratch_root: PathBuf,
    /// Vendor binary and the executor MCP runner the shim may launch.
    exec_paths: Vec<PathBuf>,
    /// Extra read-only subpaths (the executor MCP source tree).
    read_paths: Vec<PathBuf>,
    /// Secrets injected by exact name: the governed provider credential and the
    /// executor control token. Both are credential-shaped, so neither can
    /// arrive through the generic operator env allowlist.
    injected_env: Vec<(String, String)>,
    /// Explicit local Codex subscription auth, staged into the disposable
    /// `HOME/.codex` only for this run. Never serialize the file contents.
    codex_auth_file: Option<PathBuf>,
}

// Hand-written so injected secrets can never reach a log line.
impl std::fmt::Debug for VendorLaneConfig {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let names: Vec<&str> = self
            .injected_env
            .iter()
            .map(|(name, _)| name.as_str())
            .collect();
        f.debug_struct("VendorLaneConfig")
            .field("provider", &self.provider)
            .field("host_model_binding", &self.host_model_binding)
            .field("clone_root", &self.clone_root)
            .field("scratch_root", &self.scratch_root)
            .field("exec_paths", &self.exec_paths)
            .field("read_paths", &self.read_paths)
            .field("injected_env_names", &names)
            .field("injected_env_values", &"<redacted>")
            .field("codex_auth_configured", &self.codex_auth_file.is_some())
            .finish()
    }
}

/// Everything that differs between the hardened lane and a vendor-CLI lane.
///
/// Resolved once at admission and threaded down unchanged, so both tiers share
/// one governed path: admission, run authority, frame protocol, tool re-entry,
/// receipts, and settlement are identical.
#[derive(Clone, Debug)]
pub(crate) struct LaneConfig {
    vars: LaneVars,
    /// Kill-switch adapter name this run registers under.
    adapter: String,
    /// Immutable host/company model authority copied into the worker manifest.
    /// This is present on both the hardened and vendor lanes; keeping it on the
    /// lane rather than deriving it from ambient process configuration makes
    /// the child-side admission contract identical for every backend.
    host_model_binding: Option<Value>,
    /// `Some` only on the vendor tier.
    vendor: Option<VendorLaneConfig>,
}

impl LaneConfig {
    /// The hardened `coding_worker` lane.
    pub(crate) fn hardened() -> Self {
        Self {
            vars: HARDENED_VARS,
            adapter: CODING_WORKER_ADAPTER.to_string(),
            host_model_binding: None,
            vendor: None,
        }
    }

    /// A vendor-CLI lane driving one provider.
    pub(crate) fn vendor(
        provider: VendorProvider,
        host_model_binding: Option<Value>,
        clone_root: PathBuf,
        scratch_root: PathBuf,
        exec_paths: Vec<PathBuf>,
        read_paths: Vec<PathBuf>,
        injected_env: Vec<(String, String)>,
        codex_auth_file: Option<PathBuf>,
    ) -> Self {
        Self {
            vars: VENDOR_VARS,
            adapter: provider.adapter_name(),
            host_model_binding: host_model_binding.clone(),
            vendor: Some(VendorLaneConfig {
                provider,
                host_model_binding,
                clone_root,
                scratch_root,
                exec_paths,
                read_paths,
                injected_env,
                codex_auth_file,
            }),
        }
    }

    /// Attach the already-admitted immutable authority to this lane.  The
    /// value is copied verbatim into the child manifest; no model is inferred
    /// from provider names or ambient environment variables here.
    pub(crate) fn with_host_model_binding(mut self, binding: Option<Value>) -> Self {
        self.host_model_binding = binding;
        self
    }

    fn effective_host_model_binding(&self) -> Option<Value> {
        self.host_model_binding.clone().or_else(|| {
            self.vendor
                .as_ref()
                .and_then(|vendor| vendor.host_model_binding.clone())
        })
    }

    /// Add lane metadata to the worker manifest.  This helper is deliberately
    /// shared by hardened and vendor lanes so a new lane cannot accidentally
    /// omit host authority from its child admission frame.
    fn attach_manifest_metadata(&self, manifest: &mut Value) -> Result<(), String> {
        if let Some(binding) = self.effective_host_model_binding() {
            let parsed: super::host_model_binding::HostModelBinding =
                serde_json::from_value(binding.clone())
                    .map_err(|error| format!("host model binding is malformed: {error}"))?;
            super::edit_format_selection::attach_edit_format_selection(manifest, &parsed, None)
                .map_err(|error| format!("edit format selection failed: {error:?}"))?;
            manifest["host_model_binding"] = binding;
        }
        if let Some(provider) = self.manifest_provider() {
            manifest["provider"] = provider;
        }
        Ok(())
    }

    /// Root the governed ToolRegistry scope binds to.
    ///
    /// The vendor tier binds to its clone, not the published snapshot, so
    /// governed writes land in the same tree the CLI is reading. Binding to the
    /// snapshot would have the agent studying one directory while its edits
    /// appeared in another.
    fn bridge_root<'a>(&'a self, workspace_root: &'a str) -> &'a Path {
        match &self.vendor {
            None => Path::new(workspace_root),
            Some(vendor) => vendor.clone_root.as_path(),
        }
    }

    /// Prefix used in run-log lines and refusal messages.
    fn label(&self) -> &str {
        &self.adapter
    }

    fn containment(&self) -> Containment<'_> {
        match &self.vendor {
            None => Containment::CodingWorker,
            Some(vendor) => Containment::VendorCli {
                clone_root: &vendor.clone_root,
                scratch_root: &vendor.scratch_root,
                exec_paths: &vendor.exec_paths,
                read_paths: &vendor.read_paths,
            },
        }
    }

    /// Directory the worker process runs in. The vendor tier runs inside its
    /// writable clone; the hardened tier runs in the read-only snapshot.
    fn working_dir<'a>(&'a self, workspace_root: &'a str) -> &'a Path {
        match &self.vendor {
            None => Path::new(workspace_root),
            Some(vendor) => vendor.clone_root.as_path(),
        }
    }

    /// Provider instructions the shim needs, appended to the handshake
    /// manifest. Empty on the hardened tier, whose worker is provider-agnostic.
    fn manifest_provider(&self) -> Option<Value> {
        let vendor = self.vendor.as_ref()?;
        Some(json!({
            "name": vendor.provider.as_str(),
            "clone_root": vendor.clone_root.to_string_lossy(),
            // The shim must refuse these on the vendor CLI so file mutations
            // cannot bypass governed ToolRegistry re-entry.
            "disallowed_native_tools": vendor.provider.disallowed_native_tools(),
            "binary": vendor
                .exec_paths
                .first()
                .map(|path| path.to_string_lossy().into_owned()),
        }))
    }
}

/// Resolves the worker executable + fixed args against the exec allowlist.
/// Deterministic over an injected getter so tests need no process env.
fn resolve_worker_command(
    get: impl Fn(&str) -> Option<String>,
    vars: LaneVars,
) -> Result<(PathBuf, Vec<String>), String> {
    let cmd = get(vars.cmd)
        .map(|v| v.trim().to_string())
        .filter(|v| !v.is_empty())
        .ok_or_else(|| format!("{} is not configured", vars.cmd))?;
    let allowlist = get(vars.exec_allowlist)
        .map(|v| {
            v.split(':')
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(PathBuf::from)
                .collect::<Vec<_>>()
        })
        .unwrap_or_default();
    if allowlist.is_empty() {
        return Err(format!(
            "{} is empty; refusing to spawn",
            vars.exec_allowlist
        ));
    }
    let canonical_cmd = std::fs::canonicalize(&cmd)
        .map_err(|error| format!("worker executable {cmd:?} unresolvable: {error}"))?;
    let allowed = allowlist.iter().any(|entry| {
        std::fs::canonicalize(entry)
            .map(|resolved| resolved == canonical_cmd)
            .unwrap_or(false)
    });
    if !allowed {
        return Err(format!(
            "worker executable {} is not in {}",
            canonical_cmd.display(),
            vars.exec_allowlist
        ));
    }
    let args = get(vars.args)
        .map(|v| v.split_whitespace().map(str::to_string).collect())
        .unwrap_or_default();
    Ok((canonical_cmd, args))
}

fn preflight_executable(path: &Path, label: &str) -> Result<(), String> {
    if !path.is_absolute() {
        return Err(format!("{label} path must be absolute"));
    }
    let resolved = path
        .canonicalize()
        .map_err(|_| format!("{label} is unavailable"))?;
    let metadata = resolved
        .metadata()
        .map_err(|_| format!("{label} could not be inspected"))?;
    if !metadata.is_file() {
        return Err(format!("{label} must resolve to a regular file"));
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        if metadata.permissions().mode() & 0o111 == 0 {
            return Err(format!("{label} is not executable"));
        }
    }
    Ok(())
}

fn preflight_regular_file(path: &Path, label: &str) -> Result<(), String> {
    if !path.is_absolute() {
        return Err(format!("{label} path must be absolute"));
    }
    let resolved = path
        .canonicalize()
        .map_err(|_| format!("{label} is unavailable"))?;
    if !resolved
        .metadata()
        .map_err(|_| format!("{label} could not be inspected"))?
        .is_file()
    {
        return Err(format!("{label} must resolve to a regular file"));
    }
    Ok(())
}

/// Validate the static host dependencies of a vendor CLI before the durable
/// task/run admission transaction. Runtime resolution repeats these checks at
/// launch so configuration changed between preflight and spawn still fails
/// closed; this early boundary prevents known-bad setup from creating a run
/// that appears admitted and only then settles as an execution error.
pub(crate) async fn preflight_vendor_cli_host(
    provider_name: &str,
    binding: &super::host_model_binding::HostModelBinding,
) -> Result<(), String> {
    let provider = VendorProvider::parse(provider_name)?;
    provider.validate_manifest()?;
    if !provider.is_enabled() {
        return Err(format!("Vendor CLI provider {provider} is not enabled"));
    }
    binding.validate_for_event()?;
    let expected_provider = match provider {
        VendorProvider::ClaudeCode => "claude",
        other => other.as_str(),
    };
    let zeron_provider = super::host_model_binding::is_admitted_zeron_provider(&binding.provider);
    if binding.provider != expected_provider
        && !(binding.source == super::host_model_binding::SOURCE_ZERON_SELECTED && zeron_provider)
    {
        return Err(format!(
            "host model provider {:?} contradicts vendor provider {:?}",
            binding.provider, expected_provider
        ));
    }

    let get_env = |name: &str| std::env::var(name).ok();
    let (shim, shim_args) = resolve_worker_command(get_env, VENDOR_VARS)?;
    preflight_executable(&shim, "Vendor CLI shim")?;
    if shim_args.len() != 1 {
        return Err(
            "HSM_VENDOR_CLI_ARGS must contain exactly one absolute vendor shim program path".into(),
        );
    }
    preflight_regular_file(Path::new(&shim_args[0]), "Vendor CLI shim program")?;

    let binary_var = provider
        .binary_env_var()
        .ok_or_else(|| format!("Vendor CLI provider {provider} has no binary setting"))?;
    let binary = std::env::var(binary_var)
        .ok()
        .map(|value| value.trim().to_string())
        .filter(|value| !value.is_empty())
        .ok_or_else(|| format!("{binary_var} is not configured"))?;
    preflight_executable(Path::new(&binary), &format!("{provider} binary"))?;

    if provider == VendorProvider::Codex
        && binding.source == super::host_model_binding::SOURCE_CODEX_HOST
        && super::vendor_cli_lane::resolve_codex_subscription_auth_file()?.is_none()
    {
        return Err("Codex subscription auth is not configured on this host".into());
    }

    let executor = super::vendor_cli_lane::resolve_executor_mcp()?;
    preflight_executable(&executor.command, "Executor MCP command")?;
    preflight_regular_file(&executor.script, "Executor MCP script")?;
    let executor_url = url::Url::parse(&executor.url)
        .map_err(|_| "HSM_EXECUTOR_URL is not an absolute URL".to_string())?;
    if !matches!(executor_url.scheme(), "http" | "https") {
        return Err("HSM_EXECUTOR_URL must use http or https".into());
    }
    if !super::rlm_repl::executor_reachable().await {
        return Err("Executor health endpoint is not reachable".into());
    }
    Ok(())
}

/// Child environment: cleared, then baseline + operator-allowlisted names.
/// Credential-shaped names are refused even when allowlisted — the worker's
/// only credential is the one-time run token in the manifest.
///
/// The vendor tier's provider API key is NOT granted here. It is injected
/// separately, by exact name, from the governed company vault — so this
/// refusal still holds for every operator-supplied name.
fn worker_child_env(get: impl Fn(&str) -> Option<String>, vars: LaneVars) -> Vec<(String, String)> {
    let mut names: Vec<String> = BASELINE_ENV.iter().map(|s| s.to_string()).collect();
    if let Some(extra) = get(vars.env) {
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

/// Which OS containment tier a worker process runs under.
///
/// These are two deliberately separate trust tiers, not one tier with a knob.
///
/// [`Containment::CodingWorker`] is the hardened tier and the only one an
/// arbitrary operator-supplied worker binary may run in: no network, no
/// filesystem writes outside `/dev/null`, and `process-exec` restricted to a
/// single literal path.
///
/// [`Containment::VendorCli`] exists because a vendor coding CLI (Claude Code,
/// Codex, Gemini) cannot run in the hardened tier at all — it must reach its
/// provider API and must launch itself. Its guarantees are strictly weaker; see
/// the per-variant notes. It never relaxes the hardened tier.
#[derive(Clone, Copy, Debug)]
// Off macOS every tier fails closed before reading the variant payload.
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
pub(super) enum Containment<'a> {
    /// Hardened tier: read-only snapshot, no network, single-literal exec.
    CodingWorker,
    /// Vendor-CLI tier.
    VendorCli {
        /// Copy-on-write clone the run operates on — **read-only to the CLI**.
        ///
        /// Governed writes still land here, because they are performed by the
        /// executor service in its own process, outside this sandbox. Denying
        /// the CLI write access is what makes governance non-cooperative: a
        /// native `Write`/`apply_patch`/`shell` redirect fails with `EPERM`
        /// whether or not the CLI honours its own tool-deny flags.
        clone_root: &'a Path,
        /// The only writable tree: the run's disposable HOME and scratch. Kept
        /// outside the clone so a CLI cannot use its own config directory as a
        /// foothold to modify the code under review.
        scratch_root: &'a Path,
        /// Executables the shim may launch beyond itself — the vendor CLI
        /// binary, and the runner for the executor's MCP server.
        ///
        /// This is defence in depth, NOT a hard boundary: the shim is a script
        /// interpreter and an interpreter can exec arbitrary code. The
        /// single-literal guarantee exists only in
        /// [`Containment::CodingWorker`].
        exec_paths: &'a [PathBuf],
        /// Extra read-only subpaths — the executor MCP server's source tree,
        /// which the vendor CLI spawns as its tool source.
        ///
        /// Everything outside these, the workspace, and the clone stays
        /// unreadable. That confinement is the main thing this tier buys: a
        /// vendor CLI cannot read `~/.ssh` or unrelated repositories.
        read_paths: &'a [PathBuf],
    },
    /// Attended tier: a vendor CLI driven interactively by a human on a real
    /// pseudoterminal.
    ///
    /// **This is the weakest tier and its guarantees differ in kind, not
    /// degree.** The other two govern at the *tool-call* boundary: the CLI's
    /// native mutators are refused, the clone is read-only, and every write
    /// re-enters ToolRegistry. That is impossible here. An interactive session
    /// is the operator using the CLI as the CLI, so its native edit and shell
    /// tools must work — which means the clone must be writable, and no
    /// per-tool governance survives.
    ///
    /// What replaces it is governance at the *diff* boundary. The session
    /// writes only inside a copy-on-write clone, nothing leaves that clone
    /// implicitly, and the resulting diff is reviewed through
    /// [`super::governed_diff_review`] before it can reach the workspace. The
    /// containment claim is therefore narrower and should be stated as such:
    /// **an attended session cannot affect anything outside its clone**, and it
    /// makes no claim at all about what it does inside it.
    AttendedPty {
        /// Copy-on-write clone the session operates on — **writable**, unlike
        /// every other tier. Its diff is the reviewable artifact.
        clone_root: &'a Path,
        /// Disposable HOME and scratch.
        ///
        /// Kept outside the clone for a governance reason here, not just a
        /// containment one: a CLI's own cache and config churn constantly, and
        /// inside the clone it would land in the diff an operator has to review
        /// — burying the actual change in vendor noise.
        scratch_root: &'a Path,
        /// Executables the session may launch beyond itself.
        exec_paths: &'a [PathBuf],
        /// Extra read-only subpaths.
        read_paths: &'a [PathBuf],
        /// The allocated pseudoterminal's slave device.
        ///
        /// Granted as a single writable literal rather than by opening `/dev`,
        /// which is already readable but must stay unwritable: a tier that
        /// could write anywhere under `/dev` could reach other sessions' ttys.
        /// The path is only knowable after the pty is allocated, which is why
        /// allocation must precede profile construction.
        tty_slave: &'a Path,
    },
}

impl Containment<'_> {
    /// Name used in refusal messages so an operator can tell the tiers apart.
    fn tier(&self) -> &'static str {
        match self {
            Self::CodingWorker => "coding-worker",
            Self::VendorCli { .. } => "vendor-cli",
            Self::AttendedPty { .. } => "attended-pty",
        }
    }

    /// Whether this tier governs individual tool calls.
    ///
    /// False for [`Containment::AttendedPty`], whose only boundary is the
    /// clone. Exposed so a caller records which guarantee a run actually had
    /// rather than inferring it from the tier name.
    #[cfg_attr(not(target_os = "macos"), allow(dead_code))]
    pub(super) fn governs_tool_calls(&self) -> bool {
        !matches!(self, Self::AttendedPty { .. })
    }
}

/// Builds the production process boundary for a worker.
///
/// For [`Containment::CodingWorker`] the broker-published workspace is readable
/// so the worker can reason over its snapshot, but every mutation must re-enter
/// ToolRegistry; direct filesystem writes and all network operations are denied
/// by the OS.
///
/// For [`Containment::VendorCli`] the copy-on-write clone is read-only; the
/// vendor CLI's only writable tree is a sibling scratch root, so a mutation
/// must travel the governed path through the out-of-process executor.
/// Network is permitted. Seatbelt cannot filter egress by hostname, so
/// `(allow network*)` is coarse — narrowing it requires pinning the CLI to a
/// local proxy, which this tier does not yet do.
pub(super) fn sandboxed_worker_command(
    executable: &Path,
    args: &[String],
    workspace_root: &Path,
    containment: Containment<'_>,
) -> Result<tokio::process::Command, String> {
    #[cfg(target_os = "macos")]
    {
        let tier = containment.tier();
        let sandbox_exec = Path::new("/usr/bin/sandbox-exec");
        if !sandbox_exec.is_file() {
            return Err(format!("{tier} macOS sandbox-exec is unavailable"));
        }
        let workspace_root = workspace_root
            .canonicalize()
            .map_err(|error| format!("{tier} sandbox workspace is invalid: {error}"))?;
        if !workspace_root.is_dir() {
            return Err(format!("{tier} sandbox workspace is not a directory"));
        }
        let executable = executable
            .canonicalize()
            .map_err(|error| format!("{tier} sandbox executable is invalid: {error}"))?;

        let mut traversal_paths = BTreeSet::new();
        traversal_paths.extend(workspace_root.ancestors().skip(1).map(Path::to_path_buf));
        traversal_paths.extend(executable.ancestors().skip(1).map(Path::to_path_buf));

        // Tier-specific rules. The hardened tier contributes none, so its
        // profile string stays byte-identical to the pre-split version.
        let (write_rules, extra_exec_rules, network_rule) = match containment {
            Containment::CodingWorker => (String::new(), String::new(), "(deny network*)"),
            Containment::VendorCli {
                clone_root,
                scratch_root,
                exec_paths,
                read_paths,
            } => {
                let clone_root = clone_root
                    .canonicalize()
                    .map_err(|error| format!("{tier} sandbox clone root is invalid: {error}"))?;
                if !clone_root.is_dir() {
                    return Err(format!("{tier} sandbox clone root is not a directory"));
                }
                let scratch_root = scratch_root
                    .canonicalize()
                    .map_err(|error| format!("{tier} sandbox scratch root is invalid: {error}"))?;
                if !scratch_root.is_dir() {
                    return Err(format!("{tier} sandbox scratch root is not a directory"));
                }
                if scratch_root.starts_with(&clone_root) || clone_root.starts_with(&scratch_root) {
                    // Nesting in either direction would let the scratch tree's
                    // file-write* grant union with the clone's rules and make
                    // the "read-only to the CLI" clone writable.
                    return Err(format!(
                        "{tier} sandbox scratch root must live outside the clone"
                    ));
                }
                traversal_paths.extend(clone_root.ancestors().skip(1).map(Path::to_path_buf));
                traversal_paths.extend(scratch_root.ancestors().skip(1).map(Path::to_path_buf));

                let mut canonical_execs = BTreeSet::new();
                for path in exec_paths {
                    let resolved = path.canonicalize().map_err(|error| {
                        format!(
                            "{tier} sandbox exec path {} is invalid: {error}",
                            path.display()
                        )
                    })?;
                    traversal_paths.extend(resolved.ancestors().skip(1).map(Path::to_path_buf));
                    canonical_execs.insert(resolved);
                }

                let mut read_rules = String::new();
                for path in read_paths {
                    let resolved = path.canonicalize().map_err(|error| {
                        format!(
                            "{tier} sandbox read path {} is invalid: {error}",
                            path.display()
                        )
                    })?;
                    traversal_paths.extend(resolved.ancestors().skip(1).map(Path::to_path_buf));
                    read_rules.push_str(&format!(
                        " (allow file-read* (subpath \"{}\"))",
                        escape_macos_sandbox_path(&resolved)?
                    ));
                }

                // The clone is READ-only; only the scratch tree is writable.
                // This is the tier's real containment: the CLI can study the
                // code but cannot modify it, so every mutation must travel the
                // governed path through the out-of-process executor.
                let write_rules = format!(
                    "{read_rules} (allow file-read* (subpath \"{}\")) \
                     (allow file-read* file-write* (subpath \"{}\"))",
                    escape_macos_sandbox_path(&clone_root)?,
                    escape_macos_sandbox_path(&scratch_root)?
                );
                let extra_exec_rules = canonical_execs
                    .iter()
                    .map(|path| {
                        Ok(format!(
                            " (literal \"{}\")",
                            escape_macos_sandbox_path(path)?
                        ))
                    })
                    .collect::<Result<Vec<_>, String>>()?
                    .join("");
                (write_rules, extra_exec_rules, "(allow network*)")
            }
            Containment::AttendedPty {
                clone_root,
                scratch_root,
                exec_paths,
                read_paths,
                tty_slave,
            } => {
                let clone_root = clone_root
                    .canonicalize()
                    .map_err(|error| format!("{tier} sandbox clone root is invalid: {error}"))?;
                if !clone_root.is_dir() {
                    return Err(format!("{tier} sandbox clone root is not a directory"));
                }
                let scratch_root = scratch_root
                    .canonicalize()
                    .map_err(|error| format!("{tier} sandbox scratch root is invalid: {error}"))?;
                if !scratch_root.is_dir() {
                    return Err(format!("{tier} sandbox scratch root is not a directory"));
                }
                if scratch_root.starts_with(&clone_root) || clone_root.starts_with(&scratch_root) {
                    return Err(format!(
                        "{tier} sandbox scratch root must live outside the clone"
                    ));
                }
                // The workspace itself must never be writable here. This tier's
                // entire claim is that an attended session cannot escape its
                // clone, and the clone is writable — so a workspace that also
                // landed in the write set would erase the boundary silently.
                // Nesting in either direction is rejected: a workspace inside
                // the clone (checked here) or a clone inside the workspace
                // (checked below) would both put the governed workspace under
                // the clone's write grant.
                if clone_root == workspace_root || clone_root.starts_with(&workspace_root) {
                    return Err(format!(
                        "{tier} sandbox clone root must not sit inside the governed workspace"
                    ));
                }
                if workspace_root.starts_with(&clone_root) {
                    return Err(format!(
                        "{tier} sandbox governed workspace must not sit inside the clone"
                    ));
                }
                // A pty slave outside /dev would mean the caller passed a
                // regular file, which would make the write grant arbitrary.
                let tty_slave = tty_slave
                    .canonicalize()
                    .map_err(|error| format!("{tier} sandbox tty is invalid: {error}"))?;
                if !tty_slave.starts_with("/dev/") {
                    return Err(format!(
                        "{tier} sandbox tty must be a /dev device, got {}",
                        tty_slave.display()
                    ));
                }

                traversal_paths.extend(clone_root.ancestors().skip(1).map(Path::to_path_buf));
                traversal_paths.extend(scratch_root.ancestors().skip(1).map(Path::to_path_buf));

                let mut canonical_execs = BTreeSet::new();
                for path in exec_paths {
                    let resolved = path.canonicalize().map_err(|error| {
                        format!(
                            "{tier} sandbox exec path {} is invalid: {error}",
                            path.display()
                        )
                    })?;
                    traversal_paths.extend(resolved.ancestors().skip(1).map(Path::to_path_buf));
                    canonical_execs.insert(resolved);
                }

                let mut read_rules = String::new();
                for path in read_paths {
                    let resolved = path.canonicalize().map_err(|error| {
                        format!(
                            "{tier} sandbox read path {} is invalid: {error}",
                            path.display()
                        )
                    })?;
                    traversal_paths.extend(resolved.ancestors().skip(1).map(Path::to_path_buf));
                    read_rules.push_str(&format!(
                        " (allow file-read* (subpath \"{}\"))",
                        escape_macos_sandbox_path(&resolved)?
                    ));
                }

                // Writable: the clone (the reviewable artifact), the scratch
                // tree, and exactly one tty device. Note the clone is granted
                // `file-write*` here where the vendor tier grants only
                // `file-read*` — that single difference is what makes this a
                // separate trust tier rather than a flag on the other one.
                let write_rules = format!(
                    "{read_rules} (allow file-read* file-write* (subpath \"{}\")) \
                     (allow file-read* file-write* (subpath \"{}\")) \
                     (allow file-write* (literal \"{}\"))",
                    escape_macos_sandbox_path(&clone_root)?,
                    escape_macos_sandbox_path(&scratch_root)?,
                    escape_macos_sandbox_path(&tty_slave)?
                );
                let extra_exec_rules = canonical_execs
                    .iter()
                    .map(|path| {
                        Ok(format!(
                            " (literal \"{}\")",
                            escape_macos_sandbox_path(path)?
                        ))
                    })
                    .collect::<Result<Vec<_>, String>>()?
                    .join("");
                (write_rules, extra_exec_rules, "(allow network*)")
            }
        };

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
             {traversal_rules}{write_rules} \
             (allow file-write* (literal \"/dev/null\")) \
             (allow process-exec (literal \"{executable}\"){extra_exec_rules}) \
             {network_rule}"
        );
        let mut command = tokio::process::Command::new(sandbox_exec);
        command.arg("-p").arg(profile).arg(&executable).args(args);
        Ok(command)
    }
    #[cfg(not(target_os = "macos"))]
    {
        let _ = (executable, args, workspace_root);
        Err(format!(
            "{} execution requires the configured macOS native sandbox",
            containment.tier()
        ))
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
        let deadline = tokio::time::Instant::now()
            + std::time::Duration::from_secs(PROCESS_GROUP_TERMINATE_RETRY_SECS);
        let last_error = loop {
            match guard.terminate() {
                Ok(()) => return Ok(()),
                Err(error) if error.contains("Operation not permitted") => {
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
                    if tokio::time::Instant::now() >= deadline {
                        break error;
                    }
                    tokio::time::sleep(std::time::Duration::from_millis(10)).await;
                }
                Err(error) => return Err(error),
            }
        };
        Err(last_error)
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
        "company_operating_context",
        "company_list_tasks",
        "company_update_task",
        "company_papercut",
        "agent_channel",
    ];
    all.iter()
        .filter(|name| {
            lane == WorkerLane::Full
                || (!name.eq_ignore_ascii_case("agent_channel")
                    && super::worker_lane::lite_lane_tool_allowed(name))
        })
        .map(|s| s.to_string())
        .collect()
}

fn resolve_ttl_ms(get: impl Fn(&str) -> Option<String>, vars: LaneVars) -> u64 {
    get(vars.ttl_ms)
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
    /// Lane this run executes in, so a tool receipt attributes the tier and
    /// provider that actually ran it — never a hardcoded backend name.
    adapter: String,
    ok_results: Arc<AtomicI32>,
    receipt_failed: Arc<AtomicBool>,
}

/// Projects the exact governed tool re-entry into the canonical runtime event
/// stream. Exact reconnect retransmits never reach this wrapper because
/// [`AdapterSession`] serves their cached result without re-executing.
struct RuntimeObservedReentry<R> {
    inner: R,
    events: EventSink,
    event_failed: Arc<Mutex<Option<String>>>,
    completed_tool_calls: Arc<AtomicI32>,
}

#[async_trait::async_trait]
impl<R: ToolReentry> ToolReentry for RuntimeObservedReentry<R> {
    async fn reenter(
        &self,
        identity: &FrameIdentity,
        tool_call_id: &str,
        tool_name: &str,
        arguments: &Value,
    ) -> ToolReentryOutcome {
        if let Err(error) = self.events.emit(
            AgentEventKind::ToolCall,
            json!({
                "call_id": tool_call_id,
                "tool_name": tool_name,
                "input": redact_value(arguments),
                "run_id": identity.run_id,
                "attempt_id": identity.attempt_id,
            }),
        ) {
            record_runtime_event_failure(&self.event_failed, error.to_string());
            return ToolReentryOutcome {
                status: "error".to_string(),
                output: json!({ "error": "runtime tool-call observation failed" }),
            };
        }

        let outcome = self
            .inner
            .reenter(identity, tool_call_id, tool_name, arguments)
            .await;
        self.completed_tool_calls.fetch_add(1, Ordering::SeqCst);
        if let Err(error) = self.events.emit(
            AgentEventKind::ToolResult,
            json!({
                "call_id": tool_call_id,
                "tool_name": tool_name,
                "status": &outcome.status,
                "output": redact_value(&outcome.output),
                "run_id": identity.run_id,
                "attempt_id": identity.attempt_id,
            }),
        ) {
            record_runtime_event_failure(&self.event_failed, error.to_string());
        }
        outcome
    }
}

fn record_runtime_event_failure(slot: &Mutex<Option<String>>, error: String) {
    let mut slot = slot
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    if slot.is_none() {
        *slot = Some(error);
    }
}

fn project_worker_frame(frame: &WorkerFrame, events: &EventSink) -> Result<(), AgentError> {
    let emitted = match frame {
        WorkerFrame::TextDelta { text } => {
            events.emit(AgentEventKind::AssistantDelta, json!({ "content": text }))
        }
        WorkerFrame::ThinkingDelta { text } => events.emit(
            AgentEventKind::ReasoningSummaryDelta,
            json!({ "content": text }),
        ),
        // ToolRequest/ToolResult evidence is projected only at the governed
        // re-entry wrapper. Worker-authored ToolResult frames are therefore
        // never mistaken for authoritative host evidence.
        _ => return Ok(()),
    };
    emitted.map_err(|error| AgentError::Turn(error.to_string()))
}

fn validate_provider_model_observation(
    binding: &super::host_model_binding::HostModelBinding,
    frame: &WorkerFrame,
) -> Result<(), String> {
    match frame {
        WorkerFrame::ModelObserved { model } => binding.validate_observed_model(model),
        _ => Ok(()),
    }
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
            "backend": self.adapter,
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

pub(crate) fn error_run(log: impl Into<String>, reply: impl Into<String>) -> RlmWorkerRun {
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

#[derive(Debug, Deserialize)]
struct VendorMcpToolEvidence {
    tool: String,
    source: String,
    outcome: ToolOutcome,
    cleanup: CleanupStatus,
    success: bool,
}

#[derive(Debug, Deserialize)]
struct VendorMcpEvidence {
    schema: String,
    company_id: Uuid,
    task_id: Uuid,
    run_id: Uuid,
    attempt_id: Uuid,
    mcp_tool: String,
    status: String,
    execution_id: String,
    execution_evidence: ExecutorExecutionEvidence,
    #[serde(default)]
    tool_results: Vec<VendorMcpToolEvidence>,
    #[serde(default)]
    sandbox: Value,
    #[serde(default)]
    terminal: Value,
}

fn vendor_mcp_evidence_requires_reconciliation(record: &VendorMcpEvidence) -> bool {
    record.execution_evidence.requires_reconciliation()
        || record
            .tool_results
            .iter()
            .any(|result| result.outcome.requires_reconciliation() || !result.cleanup.is_final())
}

#[allow(clippy::too_many_arguments)]
async fn ingest_vendor_mcp_evidence(
    pool: &PgPool,
    evidence_path: &Path,
    identity: &FrameIdentity,
    dispatch_generation: Uuid,
    actor: &str,
    adapter: &str,
    events: &EventSink,
) -> Result<(i32, i32), String> {
    let metadata = std::fs::symlink_metadata(evidence_path)
        .map_err(|error| format!("vendor MCP evidence is unavailable: {error}"))?;
    if !metadata.is_file() || metadata.file_type().is_symlink() {
        return Err("vendor MCP evidence must be a regular non-symlink file".to_string());
    }
    if metadata.len() > MAX_VENDOR_MCP_EVIDENCE_BYTES {
        return Err(format!(
            "vendor MCP evidence exceeds {MAX_VENDOR_MCP_EVIDENCE_BYTES} bytes"
        ));
    }
    let encoded = std::fs::read_to_string(evidence_path)
        .map_err(|error| format!("vendor MCP evidence read failed: {error}"))?;
    let mut seen = std::collections::HashSet::new();
    let mut executed = 0_i32;
    let mut successful = 0_i32;
    for (index, line) in encoded.lines().enumerate() {
        if index >= 512 {
            return Err("vendor MCP evidence contains more than 512 records".to_string());
        }
        if line.len() > 256 * 1024 {
            return Err("vendor MCP evidence record exceeds 256 KiB".to_string());
        }
        let record: VendorMcpEvidence = serde_json::from_str(line)
            .map_err(|error| format!("vendor MCP evidence record is invalid: {error}"))?;
        if record.schema != "hsm.vendor_mcp_evidence.v2"
            || record.company_id != identity.company_id
            || Some(record.task_id) != identity.task_id
            || record.run_id != identity.run_id
            || record.attempt_id != identity.attempt_id
        {
            return Err("vendor MCP evidence identity mismatch".to_string());
        }
        if !matches!(record.mcp_tool.as_str(), "execute" | "resume")
            || !matches!(
                record.status.as_str(),
                "success" | "error" | "waiting_for_interaction"
            )
        {
            return Err("vendor MCP evidence lifecycle value is unsupported".to_string());
        }
        let evidence_status = if record.execution_evidence.phase == ExecutionPhase::Waiting
            && record.execution_evidence.outcome == ToolOutcome::Unknown
            && record.execution_evidence.cleanup.is_final()
        {
            "waiting_for_interaction"
        } else if record.execution_evidence.success() {
            "success"
        } else {
            "error"
        };
        if record.status != evidence_status {
            return Err("vendor MCP status contradicts execution evidence".to_string());
        }
        if record.execution_id.is_empty()
            || record.execution_id.len() > 128
            || !record
                .execution_id
                .chars()
                .all(|character| character.is_ascii_alphanumeric() || ".:_-".contains(character))
            || !seen.insert((record.mcp_tool.clone(), record.execution_id.clone()))
            || record.tool_results.len() > 256
            || record.tool_results.iter().any(|result| {
                result.tool.trim().is_empty()
                    || result.tool.len() > 256
                    || result.source.trim().is_empty()
                    || result.source.len() > 256
                    || result.success != result.outcome.success()
            })
        {
            return Err(
                "vendor MCP evidence record failed bounds or uniqueness checks".to_string(),
            );
        }
        if vendor_mcp_evidence_requires_reconciliation(&record) {
            return Err("vendor MCP evidence requires reconciliation".to_string());
        }

        let call_id = format!("mcp:{}:{}", record.mcp_tool, record.execution_id);
        let tool_results = record
            .tool_results
            .iter()
            .map(|result| {
                json!({
                    "tool": result.tool,
                    "source": result.source,
                    "outcome": result.outcome,
                    "cleanup": result.cleanup,
                    "success": result.success,
                })
            })
            .collect::<Vec<_>>();
        let receipt = json!({
            "backend": adapter,
            "run_id": identity.run_id,
            "attempt_id": identity.attempt_id,
            "dispatch_generation": dispatch_generation,
            "tool_call_id": call_id,
            "tool": format!("executor_mcp:{}", record.mcp_tool),
            "status": record.status,
            "execution_id": record.execution_id,
            "execution_evidence": record.execution_evidence,
            "tool_results": tool_results,
            "sandbox": redact_value(&record.sandbox),
            "terminal": redact_value(&record.terminal),
        });
        execution_log::append_for_running_dispatch(
            pool,
            identity.run_id,
            record.task_id,
            identity.company_id,
            dispatch_generation,
            "vendor_mcp_tool",
            actor,
            receipt,
        )
        .await
        .map_err(|error| format!("vendor MCP receipt persistence failed: {error}"))?;
        events
            .emit(
                AgentEventKind::ToolCall,
                json!({
                    "call_id": call_id,
                    "tool_name": format!("executor_mcp:{}", record.mcp_tool),
                    "input": {"execution_id": record.execution_id},
                    "run_id": identity.run_id,
                    "attempt_id": identity.attempt_id,
                }),
            )
            .map_err(|error| format!("vendor MCP tool-call event failed: {error}"))?;
        events
            .emit(
                AgentEventKind::ToolResult,
                json!({
                    "call_id": call_id,
                    "tool_name": format!("executor_mcp:{}", record.mcp_tool),
                    "status": record.status,
                    "output": {"tool_results": tool_results},
                    "run_id": identity.run_id,
                    "attempt_id": identity.attempt_id,
                }),
            )
            .map_err(|error| format!("vendor MCP tool-result event failed: {error}"))?;
        executed += 1;
        successful += record
            .tool_results
            .iter()
            .filter(|result| result.outcome == ToolOutcome::Succeeded && result.cleanup.is_final())
            .count() as i32;
    }
    Ok((executed, successful))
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

#[derive(Debug, sqlx::FromRow)]
struct BranchWorkspaceEvidence {
    task_id: Uuid,
    run_id: Uuid,
    agent_id: String,
    state: String,
    content_digest: String,
    clone_device: i64,
    clone_inode: i64,
}

fn is_governed_branch_workspace_slug(slug: &str) -> bool {
    slug.strip_prefix("workspace-").is_some_and(|hex| {
        hex.len() == 32
            && hex
                .bytes()
                .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
    })
}

/// Resolve the exact governed CoW workspace declared by a fork branch. The
/// clone ledger is the authority: a path that merely happens to have the right
/// basename is not sufficient, and a clone in reconciliation/teardown state is
/// never handed to a worker.
pub(crate) async fn resolve_branch_workspace(
    pool: &PgPool,
    company_id: Uuid,
    task_id: Uuid,
    run_id: Uuid,
    actor: &str,
    workspace_slug: &str,
) -> Result<PathBuf, String> {
    if !is_governed_branch_workspace_slug(workspace_slug) {
        return Err("fork branch workspace slug is not a governed workspace slug".to_string());
    }
    // Clone evidence is tenant-scoped.  The worker may call this helper after
    // the admission transaction has committed, so install a fresh signed
    // tenant context instead of relying on a pooled connection's prior state.
    let mut tx = company_os_core::database::begin_tenant_transaction(pool, company_id)
        .await
        .map_err(|error| format!("fork branch workspace tenant transaction failed: {error}"))?;
    let evidence = sqlx::query_as::<_, BranchWorkspaceEvidence>(
        r#"SELECT task_id, run_id, agent_id, state, content_digest,
                  clone_device, clone_inode
             FROM company_vcs_broker_workspace_clones
            WHERE company_id=$1 AND clone_workspace_slug=$2"#,
    )
    .bind(company_id)
    .bind(workspace_slug)
    .fetch_optional(&mut *tx)
    .await
    .map_err(|error| format!("fork branch workspace evidence lookup failed: {error}"))?
    .ok_or_else(|| "fork branch workspace clone evidence is missing".to_string())?;
    tx.commit().await.map_err(|error| {
        format!("fork branch workspace tenant transaction commit failed: {error}")
    })?;
    if evidence.task_id != task_id
        || evidence.run_id != run_id
        || evidence.agent_id != actor
        || evidence.state != "created"
    {
        return Err("fork branch workspace clone identity is not bound to this run".to_string());
    }
    let published_parent = std::env::var("HSM_CODING_WORKER_PUBLICATION_ROOT")
        .map(PathBuf::from)
        .map_err(|_| {
            "HSM_CODING_WORKER_PUBLICATION_ROOT is required; shared-root fallback is forbidden"
                .to_string()
        })?;
    if !published_parent.is_absolute() {
        return Err("fork branch publication root must be absolute".to_string());
    }
    let published_parent = published_parent
        .canonicalize()
        .map_err(|error| format!("fork branch publication root is unavailable: {error}"))?;
    let workspace_root = published_parent.join(workspace_slug);
    if workspace_root.parent() != Some(published_parent.as_path()) {
        return Err("fork branch workspace escaped its publication parent".to_string());
    }
    let expected_device = u64::try_from(evidence.clone_device)
        .map_err(|_| "fork branch workspace device is invalid".to_string())?;
    let expected_inode = u64::try_from(evidence.clone_inode)
        .map_err(|_| "fork branch workspace inode is invalid".to_string())?;
    super::vcs_broker::verify_broker_publication_artifact(
        &workspace_root,
        expected_device,
        expected_inode,
        &evidence.content_digest,
    )?;
    let canonical_root = workspace_root
        .canonicalize()
        .map_err(|error| format!("fork branch workspace is invalid: {error}"))?;
    if canonical_root.parent() != Some(published_parent.as_path()) {
        return Err("fork branch workspace escaped its publication parent".to_string());
    }
    Ok(canonical_root)
}

/// Provisions the writable copy-on-write clone a vendor CLI run mutates.
///
/// Goes through the governed broker vault rather than copying by hand, so the
/// clone is digest-verified against its parent and lands under a governed slug
/// with the broker's usual exclusive-rename discipline
/// ([`super::vcs_broker::VcsBrokerVault::clone_published_workspace`]).
///
/// The clone slug is derived from the run id. Existing clones are refused
/// because this path has no durable lineage receipt with which to attest their
/// identity after a process restart; cleanup/reconciliation must happen before
/// the attempt is retried.
///
/// The vault is opened with the publication root's own owner. If that directory
/// is not broker-private, `open` refuses — a vendor run then fails closed
/// rather than degrading to an ungoverned hand-rolled copy.
/// Also used by [`super::attended_session`], whose clone needs the identical
/// discipline — the attended tier's only containment claim is that a session
/// cannot escape its clone, so a hand-rolled copy there would be strictly worse
/// than here.
#[cfg(unix)]
pub(super) fn clone_workspace_for_vendor_run(
    workspace_root: &Path,
    run_id: Uuid,
) -> Result<PathBuf, String> {
    use std::os::unix::fs::MetadataExt as _;

    let published_parent = workspace_root
        .parent()
        .ok_or_else(|| "workspace root has no publication parent".to_string())?;
    let vault_root = published_parent
        .parent()
        .ok_or_else(|| "publication root has no vault root".to_string())?;

    let owner = std::fs::metadata(vault_root)
        .map_err(|error| format!("vault root is unreadable: {error}"))?;
    let vault = super::vcs_broker::VcsBrokerVault::open(vault_root, owner.uid(), owner.gid())?;
    let canonical_workspace = workspace_root
        .canonicalize()
        .map_err(|error| format!("vendor CLI parent workspace is unavailable: {error}"))?;
    if canonical_workspace.parent() != Some(vault.published_root()) {
        return Err("vendor CLI parent workspace is outside the broker publication root".into());
    }

    // 32 lowercase hex — the governed workspace-slug shape the broker enforces.
    let clone_slug = format!("workspace-{}", run_id.simple());
    let clone_root = vault.published_root().join(&clone_slug);
    match std::fs::symlink_metadata(&clone_root) {
        Ok(_) => {
            // A slug plus owner/mode checks cannot prove the clone's broker
            // lineage or content digest. Fail closed instead of binding
            // governed writes to an unattested pre-existing tree.
            return Err(
                "existing vendor CLI clone cannot be attested; operator cleanup is required".into(),
            );
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
        Err(error) => {
            return Err(format!(
                "vendor CLI clone target cannot be inspected: {error}"
            ))
        }
    }

    let canonical_parent_slug = canonical_workspace
        .file_name()
        .and_then(|name| name.to_str())
        .ok_or_else(|| "workspace root has no valid slug component".to_string())?;
    vault.clone_published_workspace(canonical_parent_slug, &clone_slug, false)?;
    Ok(clone_root)
}

#[cfg(not(unix))]
fn clone_workspace_for_vendor_run(
    _workspace_root: &Path,
    _run_id: Uuid,
) -> Result<PathBuf, String> {
    Err("vendor CLI workspace cloning requires a Unix host".to_string())
}

/// Runs one external coding-worker attempt end to end. Mirrors
/// `rlm_repl::run_execute_worker_rlm`; the returned outcome settles through
/// the shared finalize path with backend `coding_worker`.
#[allow(clippy::too_many_arguments)]
pub(crate) async fn run_execute_worker_coding(
    pool: &PgPool,
    task_id: Uuid,
    company_id: Uuid,
    run_id: Uuid,
    dispatch_generation: Uuid,
    actor: &str,
    channel_principal: Option<&AttestedAgentPrincipal>,
    prompt_for_actor: &str,
    worker_lane: WorkerLane,
    host_model_binding: Option<Value>,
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
        channel_principal.cloned(),
        prompt_for_actor,
        workspace_root.to_string_lossy().into_owned(),
        worker_lane,
        LaneConfig::hardened().with_host_model_binding(host_model_binding),
    )
    .await
}

/// Same hardened coding-worker lane, but consuming a branch's already
/// materialized governed CoW workspace. The caller has verified the clone
/// ledger identity; this function never falls back to the process cwd.
#[allow(clippy::too_many_arguments)]
pub(crate) async fn run_execute_worker_coding_in_branch_workspace(
    pool: &PgPool,
    task_id: Uuid,
    company_id: Uuid,
    run_id: Uuid,
    dispatch_generation: Uuid,
    actor: &str,
    channel_principal: Option<&AttestedAgentPrincipal>,
    prompt_for_actor: &str,
    worker_lane: WorkerLane,
    host_model_binding: Option<Value>,
    workspace_root: PathBuf,
) -> RlmWorkerRun {
    run_execute_worker_coding_in_workspace(
        pool,
        task_id,
        company_id,
        run_id,
        dispatch_generation,
        actor,
        channel_principal.cloned(),
        prompt_for_actor,
        workspace_root.to_string_lossy().into_owned(),
        worker_lane,
        LaneConfig::hardened().with_host_model_binding(host_model_binding),
    )
    .await
}

/// Runs one vendor coding-CLI attempt end to end.
///
/// Shares every governed step with [`run_execute_worker_coding`] — admission,
/// one-time run authority, the typed frame protocol, ToolRegistry re-entry,
/// redacted receipts, settlement. It differs only in what the plan calls the
/// vendor tier: a weaker containment profile with a read-only copy-on-write
/// clone the CLI may only read (mutations go through the out-of-process
/// executor into a separate writable scratch tree), and one governed provider
/// credential.
///
/// Refuses (never degrades) when the provider is unknown, the company has no
/// connected credential for it, or the vendor binary is not configured.
#[allow(clippy::too_many_arguments)]
pub(crate) async fn run_execute_worker_vendor_cli(
    pool: &PgPool,
    task_id: Uuid,
    company_id: Uuid,
    run_id: Uuid,
    dispatch_generation: Uuid,
    actor: &str,
    channel_principal: Option<&AttestedAgentPrincipal>,
    prompt_for_actor: &str,
    worker_lane: WorkerLane,
    provider_name: &str,
    host_model_binding: Option<Value>,
) -> RlmWorkerRun {
    run_execute_worker_vendor_cli_with_workspace(
        pool,
        task_id,
        company_id,
        run_id,
        dispatch_generation,
        actor,
        channel_principal,
        prompt_for_actor,
        worker_lane,
        provider_name,
        host_model_binding,
        None,
    )
    .await
}

/// Vendor lane variant for a prepared fork branch. The branch workspace is
/// already a governed CoW clone; the vendor lane may create its own disposable
/// per-run clone from that exact root, but it never derives a workspace from the
/// run id or falls back to the repository cwd.
#[allow(clippy::too_many_arguments)]
pub(crate) async fn run_execute_worker_vendor_cli_in_branch_workspace(
    pool: &PgPool,
    task_id: Uuid,
    company_id: Uuid,
    run_id: Uuid,
    dispatch_generation: Uuid,
    actor: &str,
    channel_principal: Option<&AttestedAgentPrincipal>,
    prompt_for_actor: &str,
    worker_lane: WorkerLane,
    provider_name: &str,
    host_model_binding: Option<Value>,
    workspace_root: PathBuf,
) -> RlmWorkerRun {
    run_execute_worker_vendor_cli_with_workspace(
        pool,
        task_id,
        company_id,
        run_id,
        dispatch_generation,
        actor,
        channel_principal,
        prompt_for_actor,
        worker_lane,
        provider_name,
        host_model_binding,
        Some(workspace_root),
    )
    .await
}

#[allow(clippy::too_many_arguments)]
async fn run_execute_worker_vendor_cli_with_workspace(
    pool: &PgPool,
    task_id: Uuid,
    company_id: Uuid,
    run_id: Uuid,
    dispatch_generation: Uuid,
    actor: &str,
    channel_principal: Option<&AttestedAgentPrincipal>,
    prompt_for_actor: &str,
    worker_lane: WorkerLane,
    provider_name: &str,
    host_model_binding: Option<Value>,
    workspace_override: Option<PathBuf>,
) -> RlmWorkerRun {
    let provider = match VendorProvider::parse(provider_name) {
        Ok(provider) => provider,
        Err(error) => {
            return error_run(
                format!("vendor_cli: {error}\n"),
                "Vendor CLI provider is not recognized.",
            );
        }
    };
    let label = provider.adapter_name();
    let Some(binding_value) = host_model_binding.as_ref() else {
        return error_run(
            format!("{label}: host model binding is missing\n"),
            "Vendor CLI execution requires an authenticated host model binding.",
        );
    };
    let binding: super::host_model_binding::HostModelBinding =
        match serde_json::from_value(binding_value.clone()) {
            Ok(binding) => binding,
            Err(error) => {
                return error_run(
                    format!("{label}: host model binding is malformed: {error}\n"),
                    "Vendor CLI host model authority could not be verified.",
                );
            }
        };
    if let Err(error) = binding.validate_for_event() {
        return error_run(
            format!("{label}: host model binding refused: {error}\n"),
            "Vendor CLI host model authority could not be verified.",
        );
    }
    // Host bindings use the stable provider identity (`claude`), while the
    // vendor adapter keeps the more specific executable label (`claude_code`).
    let expected = match provider {
        VendorProvider::ClaudeCode => "claude",
        other => other.as_str(),
    };
    // Zeron's selected provider is an inference authority, whereas the
    // manifest provider is the executable adapter. Keep those identities
    // separate for selected `openrouter`/`ollama`/vendor routes.
    let zeron_provider = super::host_model_binding::is_admitted_zeron_provider(&binding.provider);
    if binding.provider != expected
        && !(binding.source == super::host_model_binding::SOURCE_ZERON_SELECTED && zeron_provider)
    {
        return error_run(
            format!(
                "{label}: host model provider {:?} contradicts vendor provider {:?}\n",
                binding.provider, expected
            ),
            "Vendor CLI host model binding does not match the selected provider.",
        );
    }

    if let Err(error) = provider.validate_manifest() {
        return error_run(
            format!("{label}: adapter manifest refused runtime admission: {error}\n"),
            format!("Vendor CLI provider {provider} has no valid Company OS adapter contract."),
        );
    }

    // A provider whose CLI flag surface has not been verified refuses here.
    // Launching it would produce a run that looks governed while its native
    // tools wrote straight to disk.
    if !provider.is_enabled() {
        return error_run(
            format!("{label}: provider {provider} is not enabled on this build\n"),
            format!("Vendor CLI provider {provider} is not available yet."),
        );
    }

    // The vendor binary must be configured explicitly; there is no PATH search,
    // so a run cannot silently bind to an unexpected executable.
    let exec_paths = match provider.binary_env_var() {
        None => Vec::new(),
        Some(var) => match std::env::var(var).ok().map(|v| v.trim().to_string()) {
            Some(path) if !path.is_empty() => vec![PathBuf::from(path)],
            _ => {
                return error_run(
                    format!("{label}: {var} is not configured\n"),
                    format!("Vendor CLI provider {provider} is not configured on this host."),
                );
            }
        },
    };

    // A Codex host binding is the explicit local-subscription route.  It must
    // never query the tenant API-key vault or silently switch auth modes when
    // a company credential happens to exist; the binding source is immutable
    // in the run envelope and recovery re-enters this same branch.
    let mut provider_credential_note: Option<String> = None;
    let (injected_credentials, codex_auth_file) = if provider == VendorProvider::Codex
        && binding.source == super::host_model_binding::SOURCE_CODEX_HOST
    {
        match super::vendor_cli_lane::resolve_codex_subscription_auth_file() {
            Ok(Some(path)) => (Vec::new(), Some(path)),
            Ok(None) => {
                return error_run(
                    format!("{label}: Codex subscription auth is not configured on this host\n"),
                    "Codex subscription login is not configured on this host.",
                );
            }
            Err(error) => {
                return error_run(
                    format!("{label}: Codex subscription auth refused: {error}\n"),
                    "Codex subscription login could not be secured for this run.",
                );
            }
        }
    } else {
        match super::vendor_cli_lane::resolve_provider_credential(pool, company_id, provider).await
        {
            Ok(Some(secret)) => {
                let (env, note) = vendor_provider_env(provider, company_id, run_id, secret);
                provider_credential_note = Some(note);
                (env, None)
            }
            Ok(None) if provider == VendorProvider::Codex => {
                match super::vendor_cli_lane::resolve_codex_subscription_auth_file() {
                    Ok(Some(path)) => (Vec::new(), Some(path)),
                    Ok(None) => {
                        return error_run(
                            format!(
                                "{label}: no connected company credential or configured Codex subscription auth file\n"
                            ),
                            "Company has no connected Codex credential or configured subscription login.",
                        );
                    }
                    Err(error) => {
                        return error_run(
                            format!("{label}: Codex subscription auth refused: {error}\n"),
                            "Codex subscription login could not be secured for this run.",
                        );
                    }
                }
            }
            Ok(None) => {
                return error_run(
                    format!("{label}: no connected company credential for {provider}\n"),
                    format!("Company has no connected {provider} credential."),
                );
            }
            Err(error) => {
                return error_run(
                    format!("{label}: credential resolution failed: {error}\n"),
                    "Vendor CLI credential resolution failed.",
                );
            }
        }
    };

    // The CLI's only tool source is the Company OS executor's MCP server, which
    // it spawns itself — so the sandbox must permit that runner to exec and its
    // source tree to be read. The host control token stays outside this lane.
    let executor = match super::vendor_cli_lane::resolve_executor_mcp() {
        Ok(executor) => executor,
        Err(error) => {
            return error_run(
                format!("{label}: executor MCP is not configured: {error}\n"),
                "Vendor CLI tool source is not configured on this host.",
            );
        }
    };

    let workspace_root = match workspace_override {
        Some(root) => root,
        None => match resolve_completed_workspace(pool, company_id, task_id, run_id, actor).await {
            Ok(root) => root,
            Err(error) => {
                return error_run(
                    format!("{label}: workspace admission refused: {error}\n"),
                    "Vendor CLI requires a verified isolated workspace.",
                );
            }
        },
    };

    // The run operates on a copy-on-write clone, never the broker-published
    // snapshot. Reconciliation back onto the parent is the caller's step.
    let clone_root = match clone_workspace_for_vendor_run(&workspace_root, run_id) {
        Ok(root) => root,
        Err(error) => {
            return error_run(
                format!("{label}: workspace clone failed: {error}\n"),
                "Vendor CLI could not obtain an isolated workspace.",
            );
        }
    };

    // The CLI's only writable tree, deliberately a sibling of the clone rather
    // than a child of it — see `Containment::VendorCli`.  It is fresh for every
    // attempt, including recovery, so a crashed run can never cause a later
    // attempt to reuse an unverified HOME/config/auth tree.
    let scratch_root =
        std::env::temp_dir().join(format!("hsm-vendor-scratch-{}", Uuid::new_v4().simple()));
    let mut scratch_builder = std::fs::DirBuilder::new();
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        scratch_builder.mode(0o700);
    }
    if let Err(error) = scratch_builder.create(&scratch_root) {
        return error_run(
            format!("{label}: scratch creation failed: {error}\n"),
            "Vendor CLI could not prepare a scratch directory.",
        );
    }

    let mut scratch_cleanup = VendorScratchCleanup::new(scratch_root.clone());
    // The run's own deadline plus a minute for the post-run revoke; within the
    // executor's 65-minute ceiling because the lane TTL is clamped to an hour.
    let run_capability_ttl_ms = resolve_ttl_ms(|key| std::env::var(key).ok(), VENDOR_VARS) + 60_000;
    let executor_run_token = match executor
        .register_run(company_id, run_id, &clone_root, run_capability_ttl_ms)
        .await
    {
        Ok(token) => token,
        Err(error) => {
            return error_run(
                format!("{label}: executor run scope refused: {error}\n"),
                "Vendor CLI executor scope could not be registered.",
            );
        }
    };
    let mut outcome = run_execute_worker_coding_in_workspace(
        pool,
        task_id,
        company_id,
        run_id,
        dispatch_generation,
        actor,
        channel_principal.cloned(),
        prompt_for_actor,
        workspace_root.to_string_lossy().into_owned(),
        worker_lane,
        LaneConfig::vendor(
            provider,
            host_model_binding,
            clone_root,
            scratch_root,
            [exec_paths, vec![executor.command.clone()]].concat(),
            vec![executor.script_root.clone()],
            [
                injected_credentials,
                executor.injected_env(&executor_run_token),
            ]
            .concat(),
            codex_auth_file,
        ),
    )
    .await;
    if let Some(note) = provider_credential_note {
        let revoked = super::session_gateway::issuer().revoke_run(run_id);
        outcome.log_append.push_str(&format!(
            "{label}: {note}; {revoked} session credential(s) revoked at settlement\n"
        ));
    }
    if let Err(error) = executor.revoke_run(&executor_run_token).await {
        outcome.run_status = "error".to_string();
        outcome.log_append.push_str(&format!(
            "{label}: executor run capability revocation failed: {error}\n"
        ));
        outcome.agent_reply = Some("Vendor CLI executor capability revocation failed.".to_string());
    }
    if let Err(error) = scratch_cleanup.cleanup() {
        outcome.run_status = "error".to_string();
        outcome.log_append.push_str(&format!(
            "{label}: disposable vendor scratch cleanup failed: {error}\n"
        ));
        outcome.agent_reply = Some("Vendor CLI disposable scratch cleanup failed.".to_string());
    }
    outcome
}

/// The provider credential env for one vendor run.
///
/// A CLI with a verified base-URL override gets a run-scoped session token and
/// the gateway URL; the company key stays in this process. Any other CLI still
/// gets the vault key directly, and the run log says so.
fn vendor_provider_env(
    provider: VendorProvider,
    company_id: Uuid,
    run_id: Uuid,
    secret: String,
) -> (Vec<(String, String)>, String) {
    let Some((upstream, base_url_env)) = provider.session_gateway() else {
        return (
            vec![(provider.api_key_env_var().to_string(), secret)],
            format!(
                "provider credential: company vault key passed directly ({provider} has no session gateway route)"
            ),
        );
    };
    // Same lifetime as the run's executor capability: the run deadline plus a
    // minute for settlement.
    let ttl = std::time::Duration::from_millis(
        resolve_ttl_ms(|key| std::env::var(key).ok(), VENDOR_VARS) + 60_000,
    );
    let credential = super::session_gateway::issuer().issue(
        company_id,
        run_id,
        upstream,
        secret,
        ttl,
        super::session_gateway::configured_token_budget(),
        &super::session_gateway::api_base_for_sessions(),
    );
    let note = format!(
        "provider credential: session token {} for {} (expires in {}s)",
        credential.credential_id,
        upstream.slug(),
        credential.expires_in.as_secs()
    );
    (
        vec![
            (provider.api_key_env_var().to_string(), credential.token),
            (base_url_env.to_string(), credential.base_url),
        ],
        note,
    )
}

/// Removes the per-run vendor HOME, generated provider configuration, MCP
/// evidence journal, and any staged subscription auth.  The clone is kept
/// separate because it is the reviewable workspace artifact.
struct VendorScratchCleanup {
    root: PathBuf,
    cleaned: bool,
}

impl VendorScratchCleanup {
    fn new(root: PathBuf) -> Self {
        Self {
            root,
            cleaned: false,
        }
    }

    fn cleanup(&mut self) -> Result<(), String> {
        let metadata = match std::fs::symlink_metadata(&self.root) {
            Ok(metadata) => metadata,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                self.cleaned = true;
                return Ok(());
            }
            Err(_) => return Err("vendor scratch root could not be inspected".into()),
        };
        if metadata.file_type().is_symlink() || !metadata.is_dir() {
            return Err("vendor scratch root is not a regular directory".into());
        }
        std::fs::remove_dir_all(&self.root)
            .map_err(|_| "vendor scratch root could not be removed".to_string())?;
        self.cleaned = true;
        Ok(())
    }
}

impl Drop for VendorScratchCleanup {
    fn drop(&mut self) {
        if !self.cleaned {
            if let Err(error) = self.cleanup() {
                tracing::error!(
                    target: "hsm_worker_receipts",
                    root = %self.root.display(),
                    %error,
                    "vendor scratch cleanup was not confirmed"
                );
            }
        }
    }
}

struct CodingWorkerTurnExecutor {
    pool: PgPool,
    gateway: Option<super::model_gateway::ActiveLlmGateway>,
    task_id: Uuid,
    company_id: Uuid,
    run_id: Uuid,
    dispatch_generation: Uuid,
    actor: String,
    channel_principal: Option<AttestedAgentPrincipal>,
    workspace_root: String,
    worker_lane: WorkerLane,
    lane: LaneConfig,
    outcome: Arc<Mutex<Option<RlmWorkerRun>>>,
    completed_tool_calls: Arc<AtomicI32>,
    process_cleanup_confirmed: Arc<AtomicBool>,
    persist_prompt_delivery: bool,
}

impl TurnExecutor for CodingWorkerTurnExecutor {
    fn cancellation_drain_timeout(&self) -> std::time::Duration {
        // The worker owns a native process group. Cancellation must allow the
        // executor to terminate descendants (up to
        // PROCESS_GROUP_TERMINATE_RETRY_SECS for the Darwin EPERM retry),
        // reap the direct child (DIRECT_CHILD_REAP_TIMEOUT_SECS, then
        // DIRECT_CHILD_FORCE_KILL_REAP_SECS after a forced kill), drain the
        // buffered stderr tail (STDERR_DRAIN_TIMEOUT_SECS), and still have
        // bounded local bookkeeping before its future is dropped. Database
        // persistence is not covered by this budget; see
        // CODING_WORKER_CANCELLATION_DRAIN_HEADROOM_SECS.
        std::time::Duration::from_secs(CODING_WORKER_CANCELLATION_DRAIN_SECS)
    }

    async fn execute(
        &mut self,
        prompt: Prompt,
        events: &EventSink,
        cancellation: TurnCancellation,
    ) -> Result<String, AgentError> {
        let accepted_assistant_message = Arc::new(Mutex::new(None));
        let execution = execute_coding_worker_in_workspace(
            &self.pool,
            self.task_id,
            self.company_id,
            self.run_id,
            self.dispatch_generation,
            &self.actor,
            self.channel_principal.as_ref(),
            &prompt.instruction,
            &self.workspace_root,
            self.worker_lane,
            &self.lane,
            events,
            cancellation,
            Arc::clone(&self.completed_tool_calls),
            Arc::clone(&accepted_assistant_message),
            Arc::clone(&self.process_cleanup_confirmed),
            self.persist_prompt_delivery,
        );
        // RuntimeSession may move the turn to a task. Restore the admitted
        // authority explicitly; Tokio task locals do not cross spawn boundaries.
        let mut outcome = if let Some(gateway) = self.gateway.clone() {
            super::model_gateway::with_company_llm_scope(gateway, execution).await
        } else {
            execution.await
        };
        let final_message = outcome
            .agent_reply
            .clone()
            .unwrap_or_else(|| "Coding worker returned no final reply.".to_string());
        let accepted_assistant_message = accepted_assistant_message
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .take();
        let runtime_result = runtime_result_from_worker_outcome(
            &outcome,
            &final_message,
            accepted_assistant_message.as_deref(),
            events,
        );
        if let Err(error) = &runtime_result {
            if outcome.run_status == "success" {
                outcome.run_status = "error".to_string();
                outcome.log_append.push_str(&format!(
                    "coding_worker: canonical runtime observation failed: {error}\n"
                ));
                outcome.agent_reply = Some(error.to_string());
            }
        }
        *self
            .outcome
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = Some(outcome);
        runtime_result
    }
}

fn runtime_result_from_worker_outcome(
    outcome: &RlmWorkerRun,
    final_message: &str,
    accepted_assistant_message: Option<&str>,
    events: &EventSink,
) -> Result<String, AgentError> {
    if outcome.run_status != "success" {
        return Err(AgentError::Turn(final_message.to_string()));
    }
    if let Some(message) = accepted_assistant_message {
        if message != final_message {
            return Err(AgentError::Turn(
                "accepted coding-worker message disagreed with final outcome".to_string(),
            ));
        }
        events
            .emit(
                AgentEventKind::AssistantMessage,
                json!({ "content": message }),
            )
            .map_err(|error| AgentError::Turn(error.to_string()))?;
    }
    Ok(final_message.to_string())
}

fn cancelled_runtime_outcome(error: &AgentError, completed_tool_calls: i32) -> RlmWorkerRun {
    let mut outcome = error_run(
        format!("coding_worker: canonical runtime failed: {error}\n"),
        format!("Coding worker runtime failed: {error}"),
    );
    outcome.tool_calls = completed_tool_calls;
    outcome
}

#[allow(clippy::too_many_arguments)]
async fn run_execute_worker_coding_in_workspace(
    pool: &PgPool,
    task_id: Uuid,
    company_id: Uuid,
    run_id: Uuid,
    dispatch_generation: Uuid,
    actor: &str,
    channel_principal: Option<AttestedAgentPrincipal>,
    prompt_for_actor: &str,
    workspace_root: String,
    worker_lane: WorkerLane,
    lane: LaneConfig,
) -> RlmWorkerRun {
    run_execute_worker_coding_in_workspace_with_runtime(
        pool,
        task_id,
        company_id,
        run_id,
        dispatch_generation,
        actor,
        channel_principal,
        prompt_for_actor,
        workspace_root,
        worker_lane,
        lane,
        |_| Ok(()),
        std::future::pending(),
        asupersync_runtime_requested(),
        true,
    )
    .await
}

#[allow(clippy::too_many_arguments)]
async fn run_execute_worker_coding_in_workspace_with_runtime<O, C>(
    pool: &PgPool,
    task_id: Uuid,
    company_id: Uuid,
    run_id: Uuid,
    dispatch_generation: Uuid,
    actor: &str,
    channel_principal: Option<AttestedAgentPrincipal>,
    prompt_for_actor: &str,
    workspace_root: String,
    worker_lane: WorkerLane,
    lane: LaneConfig,
    observe: O,
    cancel: C,
    use_asupersync_runtime: bool,
    persist_run_evidence: bool,
) -> RlmWorkerRun
where
    O: FnMut(&AgentEvent) -> anyhow::Result<()>,
    C: std::future::Future<Output = ()>,
{
    #[cfg(not(feature = "asupersync-runtime"))]
    if use_asupersync_runtime {
        return error_run(
            "coding_worker: HSM_ASUPERSYNC_RUNTIME requested but the asupersync-runtime feature is not compiled\n",
            "Coding worker asupersync candidate is unavailable in this build.",
        );
    }
    let outcome = Arc::new(Mutex::new(None));
    let completed_tool_calls = Arc::new(AtomicI32::new(0));
    let process_cleanup_confirmed = Arc::new(AtomicBool::new(false));
    // Captured before `lane` moves into the executor; the asupersync region
    // deadline below still needs this lane's TTL variable.
    #[cfg(feature = "asupersync-runtime")]
    let lane_vars = lane.vars;
    let executor = CodingWorkerTurnExecutor {
        pool: pool.clone(),
        gateway: super::model_gateway::peek_active(),
        task_id,
        company_id,
        run_id,
        dispatch_generation,
        actor: actor.to_string(),
        channel_principal,
        workspace_root,
        worker_lane,
        lane,
        outcome: Arc::clone(&outcome),
        completed_tool_calls: Arc::clone(&completed_tool_calls),
        process_cleanup_confirmed: Arc::clone(&process_cleanup_confirmed),
        // Production entry points always enable durable evidence. The
        // private transport-only fixtures explicitly opt out of database I/O.
        persist_prompt_delivery: persist_run_evidence,
    };
    let session_id = format!("coding-worker:{run_id}:{dispatch_generation}");
    let mut runtime =
        match RuntimeSession::new(RuntimeSurface::ExternalWorker, session_id, executor) {
            Ok(runtime) => runtime,
            Err(error) => {
                return error_run(
                    format!("coding_worker: runtime admission failed: {error}\n"),
                    "Coding worker runtime admission failed.",
                );
            }
        };
    #[cfg(feature = "asupersync-runtime")]
    let (terminal, asupersync_report) = if use_asupersync_runtime {
        use super::region_runtime::{
            persist_region_replay, AsupersyncRegionRuntime, RegionOutcome, RegionRuntime,
        };

        let execution_deadline = std::time::Duration::from_millis(resolve_ttl_ms(
            |key| std::env::var(key).ok(),
            lane_vars,
        ));
        let mut region =
            match AsupersyncRegionRuntime::new_with_deadline("coding-worker", execution_deadline) {
                Ok(region) => region,
                Err(error) => {
                    return error_run(
                        format!("coding_worker: asupersync region admission failed: {error}\n"),
                        "Coding worker asupersync region admission failed.",
                    );
                }
            };
        let region_id = region.durable_identity().region_id;
        if let Err(error) = region.record_step(
            "coding_worker_admitted",
            serde_json::json!({
                "run_id": run_id,
                "dispatch_generation": dispatch_generation,
            }),
        ) {
            return error_run(
                format!(
                    "coding_worker: record asupersync region {region_id} admission failed: {error}\n"
                ),
                "Coding worker asupersync admission evidence failed.",
            );
        }
        if persist_run_evidence {
            if let Err(error) =
                persist_region_replay(pool, company_id, Some(run_id), &region, "coding-worker")
                    .await
            {
                return error_run(
                    format!(
                        "coding_worker: persist asupersync region {region_id} admission replay failed: {error}\n"
                    ),
                    "Coding worker asupersync durable replay admission failed.",
                );
            }
        }
        let (cancellation, region_cancelled) = match region.take_cancellation_bridge() {
            Ok(bridge) => bridge,
            Err(error) => {
                return error_run(
                    format!("coding_worker: asupersync cancellation bridge failed: {error}\n"),
                    "Coding worker asupersync cancellation bridge failed.",
                );
            }
        };
        use super::asupersync_runtime_adapter::AsupersyncCancellationSource;
        let cancellation_source = Arc::new(Mutex::new(None));
        let cancellation_source_for_bridge = Arc::clone(&cancellation_source);
        let bridged_cancel = async move {
            let mut region_cancelled = region_cancelled;
            let observed = tokio::select! {
                () = cancel => {
                    cancellation.request_cancel();
                    (&mut region_cancelled).await.ok()
                }
                observed = &mut region_cancelled => observed.ok(),
            };
            *cancellation_source_for_bridge
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner) = observed;
        };
        let terminal = runtime
            .run_turn_with_cancel(prompt_for_actor, observe, bridged_cancel)
            .await;

        // The executor returns only after its process group is terminated and
        // the direct child is reaped. Only then may the owned region finalize.
        let observed_cancellation = *cancellation_source
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let candidate_outcome = if observed_cancellation.is_some() {
            RegionOutcome::Cancelled
        } else {
            match &terminal {
                Ok(RuntimeTerminal::Completed(_)) => RegionOutcome::Completed,
                Ok(RuntimeTerminal::Failed(_)) => RegionOutcome::Failed,
                Err(_) => RegionOutcome::Panicked,
            }
        };
        if let Some(source) = observed_cancellation {
            let source = match source {
                AsupersyncCancellationSource::External => "external",
                AsupersyncCancellationSource::Deadline => "deadline",
            };
            if let Err(error) = region.record_step(
                "cancellation_observed",
                serde_json::json!({ "source": source }),
            ) {
                return error_run(
                    format!(
                        "coding_worker: record asupersync region {region_id} cancellation failed: {error}\n"
                    ),
                    "Coding worker asupersync cancellation evidence failed.",
                );
            }
            if persist_run_evidence {
                if let Err(error) =
                    persist_region_replay(pool, company_id, Some(run_id), &region, "coding-worker")
                        .await
                {
                    return error_run(
                        format!(
                            "coding_worker: persist asupersync region {region_id} cancellation replay failed: {error}\n"
                        ),
                        "Coding worker asupersync cancellation replay failed.",
                    );
                }
            }
        }
        let report = if process_cleanup_confirmed.load(Ordering::SeqCst) {
            if let Err(error) = region.record_step(
                "external_cleanup_confirmed",
                serde_json::json!({
                    "process_group_terminated": true,
                    "direct_child_reaped": true,
                }),
            ) {
                return error_run(
                    format!(
                        "coding_worker: record asupersync region {region_id} cleanup failed: {error}\n"
                    ),
                    "Coding worker asupersync cleanup evidence failed.",
                );
            }
            region
                .finish_after_external_cleanup(candidate_outcome, std::time::Duration::from_secs(5))
                .cloned()
        } else {
            Err(
                "external process-group termination and direct-child reap were not both confirmed"
                    .to_string(),
            )
        };
        let report = match report {
            Ok(report) => {
                if persist_run_evidence {
                    if let Err(error) = persist_region_replay(
                        pool,
                        company_id,
                        Some(run_id),
                        &region,
                        "coding-worker",
                    )
                    .await
                    {
                        return error_run(
                            format!(
                                "coding_worker: persist drained asupersync region {region_id} replay failed: {error}\n"
                            ),
                            "Coding worker asupersync durable replay finalization failed.",
                        );
                    }
                }
                report
            }
            Err(error) => {
                return error_run(
                    format!(
                        "coding_worker: asupersync region {region_id} failed to drain after external cleanup: {error}\n"
                    ),
                    "Coding worker asupersync region failed to drain.",
                );
            }
        };
        (terminal, Some(report))
    } else {
        (
            runtime
                .run_turn_with_cancel(prompt_for_actor, observe, cancel)
                .await,
            None,
        )
    };
    #[cfg(not(feature = "asupersync-runtime"))]
    let (terminal, asupersync_report): (_, Option<()>) = (
        runtime
            .run_turn_with_cancel(prompt_for_actor, observe, cancel)
            .await,
        None,
    );
    let recorded = outcome
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .take();
    let settled = match (terminal, recorded) {
        (Ok(RuntimeTerminal::Completed(result)), Some(outcome))
            if outcome.run_status == "success"
                && outcome.agent_reply.as_deref() == Some(result.final_message.as_str()) =>
        {
            outcome
        }
        (Ok(RuntimeTerminal::Failed(_)), Some(outcome)) if outcome.run_status != "success" => {
            outcome
        }
        (Ok(RuntimeTerminal::Failed(error)), None) => {
            cancelled_runtime_outcome(&error, completed_tool_calls.load(Ordering::SeqCst))
        }
        (Ok(RuntimeTerminal::Completed(_)), recorded) => error_run(
            format!(
                "coding_worker: canonical runtime completed without an agreeing worker outcome: recorded={}\n",
                recorded.is_some()
            ),
            "Coding worker runtime completion disagreed with worker settlement.",
        ),
        (Ok(RuntimeTerminal::Failed(error)), Some(_)) => error_run(
            format!(
                "coding_worker: canonical runtime failure disagreed with successful worker settlement: {error}\n"
            ),
            "Coding worker runtime failure disagreed with worker settlement.",
        ),
        (Err(error), _) => error_run(
            format!("coding_worker: canonical runtime contract failed: {error}\n"),
            "Coding worker runtime contract failed.",
        ),
    };
    #[cfg(feature = "asupersync-runtime")]
    let settled = match asupersync_report {
        Some(report) => {
            let mut settled = settled;
            settled.log_append.push_str(&format!(
                "coding_worker: asupersync_region={} upstream_region={} outcome={:?} external_cleanup_confirmed={} runtime_quiescent={}\n",
                report.region_id,
                report.upstream_region_id,
                report.outcome,
                report.external_cleanup_confirmed,
                report.runtime_quiescent,
            ));
            settled
        }
        None => settled,
    };
    #[cfg(not(feature = "asupersync-runtime"))]
    let _ = asupersync_report;
    settled
}

#[allow(clippy::too_many_arguments)]
async fn execute_coding_worker_in_workspace(
    pool: &PgPool,
    task_id: Uuid,
    company_id: Uuid,
    run_id: Uuid,
    dispatch_generation: Uuid,
    actor: &str,
    channel_principal: Option<&AttestedAgentPrincipal>,
    prompt_for_actor: &str,
    workspace_root: &str,
    worker_lane: WorkerLane,
    lane: &LaneConfig,
    events: &EventSink,
    cancellation: TurnCancellation,
    completed_tool_calls: Arc<AtomicI32>,
    accepted_assistant_message: Arc<Mutex<Option<String>>>,
    process_cleanup_confirmed: Arc<AtomicBool>,
    persist_prompt_delivery: bool,
) -> RlmWorkerRun {
    let get_env = |key: &str| std::env::var(key).ok();
    let label = lane.label().to_string();

    // The run admission path supplies this immutable snapshot to the lane.
    // Reconstruct and validate it before resolving or spawning the child so a
    // hardened worker cannot reach the frame loop with an ambient model (or
    // compare provider observations against an unrelated binding).
    let Some(binding_value) = lane.effective_host_model_binding() else {
        return error_run(
            format!("{label}: host model binding is missing\n"),
            format!("{label} execution requires an authenticated host model binding."),
        );
    };
    let binding: super::host_model_binding::HostModelBinding =
        match serde_json::from_value(binding_value) {
            Ok(binding) => binding,
            Err(error) => {
                return error_run(
                    format!("{label}: host model binding is malformed: {error}\n"),
                    format!("{label} host model authority could not be verified."),
                );
            }
        };
    if let Err(error) = binding.validate_for_event() {
        return error_run(
            format!("{label}: host model binding refused: {error}\n"),
            format!("{label} host model authority could not be verified."),
        );
    }

    let (command, args) = match resolve_worker_command(get_env, lane.vars) {
        Ok(resolved) => resolved,
        Err(error) => {
            return error_run(
                format!("{label}: {error}\n"),
                format!("{label} lane is not configured; see run log."),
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
    let version = get_env(lane.vars.version);
    let capabilities = lane_capabilities(worker_lane);
    let run_token = Uuid::new_v4().to_string();
    let now = now_epoch_ms();
    let ttl_ms = resolve_ttl_ms(get_env, lane.vars);
    let authority = match admit_run(
        &switches,
        identity.clone(),
        &lane.adapter,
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
                format!("{label}: admission refused: {refusal}\n"),
                format!("{label} run refused: {refusal}"),
            );
        }
    };

    // ── Governed re-entry capability (io9 choke point) ─────────────────────
    let bridge_guard = match super::rlm_tools_bridge::register_rlm_bridge_capability(
        company_id,
        task_id,
        lane.bridge_root(workspace_root),
        worker_lane,
        channel_principal,
        Some(run_id),
        None,
        super::model_gateway::peek_active().as_ref(),
    ) {
        Ok(guard) => guard,
        Err(error) => {
            return error_run(
                format!("{label}: workspace scope registration failed: {error}\n"),
                format!("{label} workspace scope registration failed."),
            );
        }
    };

    // ── Spawn: allowlisted exec, cleared + allowlisted env, piped stdio ────
    #[cfg(not(unix))]
    return error_run(
        format!("{label}: process-tree finality requires a Unix process group\n"),
        format!("{label} process containment is unavailable on this host."),
    );

    let mut worker_command = match sandboxed_worker_command(
        &command,
        &args,
        std::path::Path::new(&workspace_root),
        lane.containment(),
    ) {
        Ok(command) => command,
        Err(error) => {
            return error_run(
                format!("{label}: sandbox admission refused: {error}\n"),
                format!("{label} process sandbox is unavailable."),
            );
        }
    };
    worker_command
        .env_clear()
        .envs(worker_child_env(get_env, lane.vars))
        .current_dir(lane.working_dir(workspace_root))
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .kill_on_drop(true);
    #[cfg(unix)]
    worker_command.process_group(0);

    // Vendor tier only. Two additions the hardened tier must never get:
    //   1. secrets injected by exact name — the governed provider credential
    //      (from the company vault, never ambient) and the executor control
    //      token the CLI's MCP tool source needs;
    //   2. a disposable HOME inside the writable scratch tree, because a
    //      vendor CLI writes its own config/cache and the real home is denied
    //      by the profile. Per-run and thrown away with the scratch tree —
    //      the clone itself is read-only, so HOME cannot live there.
    if let Some(vendor) = lane.vendor.as_ref() {
        for (name, value) in &vendor.injected_env {
            worker_command.env(name, value);
        }
        // HOME lives in the scratch tree, not the clone: the clone is read-only
        // to the CLI, and a writable config directory inside it would be a
        // foothold for modifying the code under review.
        let home = vendor.scratch_root.join("home");
        if let Err(error) = std::fs::create_dir_all(&home) {
            return error_run(
                format!("{label}: isolated home creation failed: {error}\n"),
                format!("{label} could not prepare an isolated home directory."),
            );
        }
        worker_command.env("HOME", &home);
        if vendor.provider == VendorProvider::Codex {
            let codex_home = home.join(".codex");
            if let Some(source) = vendor.codex_auth_file.as_deref() {
                let destination = codex_home.join("auth.json");
                if let Err(error) =
                    super::vendor_cli_lane::stage_codex_subscription_auth_file(source, &destination)
                {
                    return error_run(
                        format!("{label}: Codex subscription auth staging failed: {error}\n"),
                        "Codex subscription login could not be staged for this run.",
                    );
                }
            }
            // Codex honors CODEX_HOME independently of HOME. Pin it to the
            // same disposable tree so it cannot consult the operator's real
            // login/configuration after the shim launches it.
            worker_command.env("CODEX_HOME", &codex_home);
        }
        // The ambient TMPDIR is outside the one writable tree, so a CLI writing
        // a temp file would fail confusingly. Point it at scratch too.
        let tmp = vendor.scratch_root.join("tmp");
        if let Err(error) = std::fs::create_dir_all(&tmp) {
            return error_run(
                format!("{label}: scratch tmp creation failed: {error}\n"),
                format!("{label} could not prepare a scratch directory."),
            );
        }
        worker_command.env("TMPDIR", &tmp);
    }

    let vendor_mcp_evidence_path = lane.vendor.as_ref().map(|vendor| {
        vendor.scratch_root.join(format!(
            "executor-mcp-evidence-{}.jsonl",
            dispatch_generation.simple()
        ))
    });
    if let Some(evidence_path) = vendor_mcp_evidence_path.as_ref() {
        let created = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(evidence_path);
        if let Err(error) = created {
            return error_run(
                format!("{label}: MCP evidence journal creation failed: {error}\n"),
                format!("{label} could not prepare authoritative MCP evidence."),
            );
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            if let Err(error) =
                std::fs::set_permissions(evidence_path, std::fs::Permissions::from_mode(0o600))
            {
                return error_run(
                    format!("{label}: MCP evidence journal permission failed: {error}\n"),
                    format!("{label} could not secure authoritative MCP evidence."),
                );
            }
        }
        worker_command
            .env("HSM_VENDOR_MCP_EVIDENCE_FILE", evidence_path)
            .env("HSM_VENDOR_MCP_COMPANY_ID", company_id.to_string())
            .env("HSM_VENDOR_MCP_TASK_ID", task_id.to_string())
            .env("HSM_VENDOR_MCP_RUN_ID", run_id.to_string())
            .env("HSM_VENDOR_MCP_ATTEMPT_ID", dispatch_generation.to_string());
    }

    let mut child = match worker_command.spawn() {
        Ok(child) => child,
        Err(error) => {
            return error_run(
                format!("{label}: spawn failed: {error}\n"),
                format!("{label} process failed to start."),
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
    let mut stderr_tail = tokio::spawn(async move {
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

    let mut manifest = json!({
        "protocol_major": 1,
        "identity": identity,
        "agent_id": actor,
        "run_token": run_token,
        "capabilities": capabilities,
        "expires_at_epoch_ms": authority.expires_at_epoch_ms(),
        "prompt": prompt_for_actor,
    });
    // Both lanes carry the same immutable host authority. Vendor metadata is
    // additive (provider/CLI details); the hardened worker is equally bound
    // and must not be allowed to resolve an ambient model on its own.
    if let Err(error) = lane.attach_manifest_metadata(&mut manifest) {
        let _ = child.kill().await;
        return error_run(
            format!("{label}: manifest metadata rejected: {error}\n"),
            format!("{label} rejected the run manifest metadata."),
        );
    }
    if stdin
        .write_all(format!("{manifest}\n").as_bytes())
        .await
        .is_err()
    {
        let _ = child.kill().await;
        return error_run(
            format!("{label}: manifest write failed\n"),
            format!("{label} rejected the run manifest."),
        );
    }

    let ok_results = Arc::new(AtomicI32::new(0));
    let receipt_failed = Arc::new(AtomicBool::new(false));
    let runtime_event_failed = Arc::new(Mutex::new(None));
    let reentry = RuntimeObservedReentry {
        inner: BridgeReentry {
            pool: pool.clone(),
            bridge_token: bridge_guard.token().to_string(),
            dispatch_generation,
            actor: actor.to_string(),
            adapter: lane.adapter.clone(),
            ok_results: ok_results.clone(),
            receipt_failed: receipt_failed.clone(),
        },
        events: events.clone(),
        event_failed: Arc::clone(&runtime_event_failed),
        completed_tool_calls,
    };
    let mut session =
        AdapterSession::new_with_lane(authority, reentry, StreamBounds::default(), worker_lane);
    // Advertise this run for exactly as long as its loop can drain guidance.
    // The guard deregisters on every exit path — including panic and
    // cancellation — so a finished run is never reported as still live.
    //
    // The hardened lane's worker speaks the frame protocol, so it can take a
    // `Steer` by construction. A vendor CLI can only do so if its own process
    // model accepts a mid-run turn.
    let accepts_steer = lane
        .vendor
        .as_ref()
        .is_none_or(|vendor| vendor.provider.supports_steer());
    let cancellation_for_control = cancellation.clone();
    let (_steer_session, mut steer_rx) = super::run_steer::register_with_cancel(
        run_id,
        accepts_steer,
        Arc::new(move || cancellation_for_control.cancel()),
    );
    // Outbound twin of the steer registration: the loop below publishes what
    // the worker says so operators can attach live. RAII on the same exit
    // paths, so attached viewers see Closed the moment this loop ends.
    let live_output = super::run_steer::register_output(run_id);
    let deadline = tokio::time::Instant::now() + std::time::Duration::from_millis(ttl_ms);
    let mut stdout = BufReader::new(stdout);
    let mut log_append = String::new();
    let mut terminal_detail: Option<String> = None;
    let mut stream_failure: Option<String> = None;
    let mut observed_assistant_output = false;

    // Handshake: exact token + identity + freshness, before any frame.
    let handshake = tokio::select! {
        biased;
        () = cancellation.cancelled() => {
            stream_failure = Some("coding_worker: runtime cancellation requested".to_string());
            None
        }
        result = tokio::time::timeout_at(
            deadline,
            read_bounded_line(&mut stdout, MAX_LINE_BYTES),
        ) => Some(result),
    };
    match handshake {
        Some(Ok(Ok(Some(line)))) => {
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
        Some(Ok(Ok(None))) => {
            stream_failure = Some("coding_worker: worker exited before handshake".to_string());
        }
        Some(Ok(Err(error))) => {
            stream_failure = Some(format!("coding_worker: handshake read failed: {error}"));
        }
        Some(Err(_)) => {
            stream_failure = Some("coding_worker: handshake deadline exceeded".to_string());
        }
        None => {}
    }

    // Receipt the actual transport boundary, not the earlier admitted prompt.
    // A token handshake acknowledges the manifest, not model attention or a
    // worker-authored digest. Only the hardened coding-worker path is covered:
    // it cannot perform external actions before governed tool re-entry below.
    if stream_failure.is_none() && persist_prompt_delivery && lane.vendor.is_none() {
        let receipt = WorkerPromptDeliveryReceipt::after_verified_handshake(
            identity.clone(),
            prompt_for_actor,
        );
        let payload = json!({
            "backend": lane.adapter,
            "run_id": run_id,
            "dispatch_generation": dispatch_generation,
            "delivery": receipt,
        });
        let persisted = tokio::select! {
            biased;
            () = cancellation.cancelled() => Err("cancelled before prompt delivery receipt completed".to_string()),
            result = tokio::time::timeout_at(deadline, execution_log::append_for_running_dispatch(
                pool, run_id, task_id, company_id, dispatch_generation,
                "coding_worker_prompt_supplied", actor, payload,
            )) => match result {
                Ok(Ok(_)) => Ok(()),
                Ok(Err(error)) => Err(format!("prompt delivery receipt persistence failed: {error}")),
                Err(_) => Err("prompt delivery receipt deadline exceeded".to_string()),
            },
        };
        if let Err(error) = persisted {
            // Do not accept queued tool frames without the delivery evidence.
            // Fall through to the shared process-group cleanup and reaping path.
            stream_failure = Some(format!("coding_worker: {error}"));
        }
    }

    // Durable-nudge drain: first tick fires immediately, so guidance parked
    // while the task had no live run is injected at run start, then the seam
    // is re-checked on a slow cadence. Only persistence-enabled, steer-capable
    // workers drain. A nudge to a worker that cannot take a mid-run turn stays
    // pending for a future attempt instead of being claimed and discarded.
    let mut nudge_poll = tokio::time::interval(std::time::Duration::from_secs(
        super::run_steer::NUDGE_POLL_SECS,
    ));
    nudge_poll.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);

    let mut persisted_usage_ids = std::collections::HashSet::new();
    if stream_failure.is_none() {
        loop {
            // Cancellation first, then queued operator guidance, then the
            // worker's next frame. Steering ahead of the read means guidance
            // reaches a busy worker promptly instead of waiting for it to speak.
            let read = tokio::select! {
                biased;
                () = cancellation.cancelled() => {
                    stream_failure = Some("coding_worker: runtime cancellation requested".to_string());
                    None
                }
                Some(input) = steer_rx.recv() => {
                    let frame = session.emit_steer(input.text().to_owned());
                    match serde_json::to_string(&frame) {
                        Ok(encoded) => {
                            if stdin.write_all(format!("{encoded}\n").as_bytes()).await.is_err() {
                                input.acknowledge(Err(super::run_steer::RuleInterventionError::SessionClosed));
                                stream_failure =
                                    Some("coding_worker: steer write failed".to_string());
                                break;
                            }
                            input.acknowledge(Ok(()));
                            continue;
                        }
                        Err(error) => {
                            input.acknowledge(Err(super::run_steer::RuleInterventionError::SessionClosed));
                            stream_failure =
                                Some(format!("coding_worker: steer encode failed: {error}"));
                            break;
                        }
                    }
                }
                _ = nudge_poll.tick(), if accepts_steer && persist_prompt_delivery => {
                    let claim = tokio::select! {
                        biased;
                        () = cancellation.cancelled() => {
                            stream_failure = Some("coding_worker: runtime cancellation requested".to_string());
                            break;
                        }
                        result = tokio::time::timeout_at(
                            deadline,
                            super::run_steer::claim_pending_nudges(
                                pool, company_id, task_id, run_id,
                            ),
                        ) => match result {
                            Ok(claim) => claim,
                            Err(_) => {
                                stream_failure = Some("coding_worker: run deadline exceeded".to_string());
                                break;
                            }
                        },
                    };
                    match claim {
                        Ok(nudges) => {
                            let mut write_failed = false;
                            for nudge in nudges {
                                let frame = session.emit_steer(nudge.as_worker_text());
                                match serde_json::to_string(&frame) {
                                    Ok(encoded) => {
                                        if stdin.write_all(format!("{encoded}\n").as_bytes()).await.is_err() {
                                            stream_failure =
                                                Some("coding_worker: nudge write failed".to_string());
                                            write_failed = true;
                                            break;
                                        }
                                    }
                                    Err(error) => {
                                        stream_failure =
                                            Some(format!("coding_worker: nudge encode failed: {error}"));
                                        write_failed = true;
                                        break;
                                    }
                                }
                            }
                            if write_failed {
                                break;
                            }
                            continue;
                        }
                        Err(error) => {
                            // Claim failed before anything was stamped delivered:
                            // the nudges stay pending and the next tick retries.
                            tracing::warn!(target: "hsm_worker_receipts", %error, %run_id, "nudge drain failed; retrying next tick");
                            continue;
                        }
                    }
                }
                result = tokio::time::timeout_at(
                    deadline,
                    read_bounded_line(&mut stdout, MAX_LINE_BYTES),
                ) => Some(result),
            };
            let line = match read {
                Some(Ok(Ok(Some(line)))) => line,
                Some(Ok(Ok(None))) => break,
                Some(Ok(Err(error))) => {
                    stream_failure = Some(format!("coding_worker: stream read failed: {error}"));
                    break;
                }
                Some(Err(_)) => {
                    stream_failure = Some("coding_worker: run deadline exceeded".to_string());
                    break;
                }
                None => break,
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
            let is_new = session.is_next_new_frame(&frame);
            let projected_frame = frame.frame.clone();
            if let Err(error) = validate_provider_model_observation(&binding, &projected_frame) {
                stream_failure = Some(format!(
                    "{label}: provider model observation contradicted the immutable host binding: {error}"
                ));
                break;
            }
            if is_new
                && matches!(
                    &projected_frame,
                    WorkerFrame::TextDelta { text } if !text.trim().is_empty()
                )
            {
                observed_assistant_output = true;
            }
            if is_new {
                match &projected_frame {
                    WorkerFrame::TextDelta { text } => live_output.publish_text("assistant", text),
                    WorkerFrame::ThinkingDelta { text } => {
                        live_output.publish_text("thinking", text)
                    }
                    WorkerFrame::ToolRequest { tool_name, .. } => {
                        live_output.publish_line("tool", &format!("→ {tool_name}"));
                    }
                    WorkerFrame::ToolResult { status, .. } => {
                        live_output.publish_line("tool", &format!("← {status}"));
                    }
                    _ => {}
                }
            }
            let is_terminal = matches!(frame.frame, WorkerFrame::Terminal { .. });
            if let WorkerFrame::Terminal { ref detail, .. } = frame.frame {
                terminal_detail = detail.clone();
            }
            match session.ingest(now_epoch_ms(), frame).await {
                Ok(outbound) => {
                    if is_new && persist_prompt_delivery {
                        if let WorkerFrame::Usage { usage_id, .. } = &projected_frame {
                            if !persisted_usage_ids.contains(usage_id) {
                                let payload = json!({
                                    "schema": "hsm.company_os.worker_usage.v1",
                                    "backend": lane.adapter,
                                    "run_id": run_id,
                                    "dispatch_generation": dispatch_generation,
                                    "provider": binding.provider,
                                    "model": binding.effective_model,
                                    "usage": projected_frame,
                                });
                                let persisted = tokio::select! {
                                    biased;
                                    () = cancellation.cancelled() => Err("cancelled before usage receipt completed".to_string()),
                                    result = tokio::time::timeout_at(deadline, execution_log::append_for_running_dispatch(
                                        pool, run_id, task_id, company_id, dispatch_generation,
                                        "coding_worker_usage", actor, payload,
                                    )) => match result {
                                        Ok(Ok(_)) => Ok(()),
                                        Ok(Err(error)) => Err(format!("usage receipt persistence failed: {error}")),
                                        Err(_) => Err("usage receipt deadline exceeded".to_string()),
                                    },
                                };
                                if let Err(error) = persisted {
                                    stream_failure = Some(format!("coding_worker: {error}"));
                                    break;
                                }
                                persisted_usage_ids.insert(usage_id.clone());
                            }
                        }
                    }
                    if is_new {
                        if let WorkerFrame::Terminal {
                            detail: Some(detail),
                            ..
                        } = &projected_frame
                        {
                            if !detail.trim().is_empty() {
                                *accepted_assistant_message
                                    .lock()
                                    .unwrap_or_else(std::sync::PoisonError::into_inner) =
                                    Some(detail.clone());
                            }
                        }
                    }
                    if is_new {
                        if let Err(error) = project_worker_frame(&projected_frame, events) {
                            stream_failure = Some(format!(
                                "coding_worker: runtime frame observation failed: {error}"
                            ));
                        }
                    }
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
            if let Some(error) = runtime_event_failed
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .clone()
            {
                stream_failure = Some(format!(
                    "coding_worker: canonical tool observation failed: {error}"
                ));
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
    let process_group_terminated =
        match terminate_worker_process_group(&mut process_group, &mut child, &mut direct_reaped)
            .await
        {
            Ok(()) => true,
            Err(error) => {
                stream_failure = Some(format!(
                    "coding_worker: process-tree termination unconfirmed: {error}"
                ));
                let _ = child.start_kill();
                false
            }
        };
    if !direct_reaped {
        match tokio::time::timeout(
            std::time::Duration::from_secs(DIRECT_CHILD_REAP_TIMEOUT_SECS),
            child.wait(),
        )
        .await
        {
            Ok(Ok(_)) => direct_reaped = true,
            Ok(Err(error)) => {
                stream_failure = Some(format!(
                    "coding_worker: direct child reap failed after termination: {error}"
                ));
            }
            Err(_) => {
                stream_failure =
                    Some("coding_worker: direct child did not reap after termination".into());
                let _ = child.start_kill();
                // Bounded fallback reap: a live, wedged descendant must never
                // let this block cancellation indefinitely.
                match tokio::time::timeout(
                    std::time::Duration::from_secs(DIRECT_CHILD_FORCE_KILL_REAP_SECS),
                    child.wait(),
                )
                .await
                {
                    Ok(Ok(_)) => direct_reaped = true,
                    Ok(Err(_)) | Err(_) => {}
                }
            }
        }
    }
    process_cleanup_confirmed.store(process_group_terminated && direct_reaped, Ordering::SeqCst);
    // Bounded drain: a descendant that detached from the process group could
    // otherwise hold its end of the stderr pipe open and block this forever,
    // past the cancellation-drain deadline. This tail is best-effort operator
    // diagnostics, so a timed-out or failed join degrades to an empty tail
    // rather than failing the run.
    let stderr_text = match tokio::time::timeout(
        std::time::Duration::from_secs(STDERR_DRAIN_TIMEOUT_SECS),
        &mut stderr_tail,
    )
    .await
    {
        Ok(Ok(text)) => text,
        Ok(Err(error)) => {
            tracing::warn!(
                target: "hsm_worker_receipts",
                %error,
                "coding_worker: stderr tail task failed"
            );
            String::new()
        }
        Err(_) => {
            stderr_tail.abort();
            tracing::warn!(
                target: "hsm_worker_receipts",
                "coding_worker: stderr tail did not drain before the bound; abandoning it"
            );
            String::new()
        }
    };

    let (vendor_mcp_executed, vendor_mcp_successful) =
        if let Some(evidence_path) = vendor_mcp_evidence_path.as_ref() {
            match ingest_vendor_mcp_evidence(
                pool,
                evidence_path,
                &identity,
                dispatch_generation,
                actor,
                &lane.adapter,
                events,
            )
            .await
            {
                Ok(counts) => counts,
                Err(error) => {
                    if stream_failure.is_none() {
                        stream_failure = Some(format!(
                            "coding_worker: authoritative vendor MCP evidence failed: {error}"
                        ));
                    }
                    (0, 0)
                }
            }
        } else {
            (0, 0)
        };
    let executed = session.executed_tool_calls() as i32 + vendor_mcp_executed;
    let successful = ok_results.load(Ordering::SeqCst) + vendor_mcp_successful;
    let terminal = session.finish();

    let run_status;
    let agent_reply;
    match (&stream_failure, terminal) {
        (None, Ok(TerminalOutcome::Succeeded))
            if successful > 0 || (lane.vendor.is_some() && observed_assistant_output) =>
        {
            run_status = "success";
            agent_reply = terminal_detail
                .clone()
                .filter(|detail| !detail.trim().is_empty())
                .unwrap_or_else(|| "Coding worker completed.".to_string());
            log_append.push_str(&format!(
                "coding_worker: terminal=succeeded tool_calls={executed} successful={successful} assistant_output={observed_assistant_output}\n"
            ));
        }
        (None, Ok(TerminalOutcome::Succeeded)) => {
            // A hardened worker must prove a successful governed tool. A
            // vendor CLI may also complete a non-mutating analysis turn using
            // its host-observed assistant stream. An empty exit-0 process is
            // still refused for both lanes.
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
    mod prompt_delivery_tests;

    #[test]
    fn vendor_mcp_v2_reader_retains_typed_uncertainty() {
        let record: VendorMcpEvidence = serde_json::from_value(json!({
            "schema": "hsm.vendor_mcp_evidence.v2",
            "company_id": Uuid::new_v4(),
            "task_id": Uuid::new_v4(),
            "run_id": Uuid::new_v4(),
            "attempt_id": Uuid::new_v4(),
            "mcp_tool": "execute",
            "status": "error",
            "execution_id": "exec-v2",
            "execution_evidence": {
                "schema": "hsm.executor_execution_evidence.v2",
                "outcome": {"status": "unknown"},
                "cleanup": "confirmed",
                "phase": "finished"
            },
            "tool_results": [{
                "tool": "company_update_task",
                "source": "company_os",
                "outcome": {"status": "succeeded"},
                "cleanup": "unspecified",
                "success": true
            }]
        }))
        .unwrap();
        assert!(vendor_mcp_evidence_requires_reconciliation(&record));
        assert_eq!(record.tool_results[0].cleanup, CleanupStatus::Unspecified);

        let unsupported = serde_json::from_value::<VendorMcpEvidence>(json!({
            "schema": "hsm.vendor_mcp_evidence.v2",
            "company_id": Uuid::new_v4(),
            "task_id": Uuid::new_v4(),
            "run_id": Uuid::new_v4(),
            "attempt_id": Uuid::new_v4(),
            "mcp_tool": "execute",
            "status": "success",
            "execution_id": "exec-v1",
            "execution_evidence": {
                "schema": "hsm.executor_execution_evidence.v1",
                "outcome": {"status": "succeeded"},
                "cleanup": "confirmed",
                "phase": "finished"
            },
            "tool_results": []
        }));
        assert!(unsupported.is_err());
    }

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
        let error = resolve_worker_command(
            getter(&[("HSM_CODING_WORKER_CMD", "/bin/echo")]),
            HARDENED_VARS,
        )
        .unwrap_err();
        assert!(error.contains("ALLOWLIST"), "{error}");
    }

    #[test]
    fn worker_command_refuses_executables_outside_the_allowlist() {
        let error = resolve_worker_command(
            getter(&[
                ("HSM_CODING_WORKER_CMD", "/bin/echo"),
                ("HSM_CODING_WORKER_EXEC_ALLOWLIST", "/bin/cat"),
            ]),
            HARDENED_VARS,
        )
        .unwrap_err();
        assert!(error.contains("not in"), "{error}");
    }

    #[test]
    fn worker_command_accepts_an_allowlisted_executable_and_splits_args() {
        let (cmd, args) = resolve_worker_command(
            getter(&[
                ("HSM_CODING_WORKER_CMD", "/bin/echo"),
                ("HSM_CODING_WORKER_EXEC_ALLOWLIST", "/bin/cat:/bin/echo"),
                ("HSM_CODING_WORKER_ARGS", "--ndjson --strict"),
            ]),
            HARDENED_VARS,
        )
        .expect("allowlisted");
        assert_eq!(cmd, std::fs::canonicalize("/bin/echo").unwrap());
        assert_eq!(args, vec!["--ndjson".to_string(), "--strict".to_string()]);
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn vendor_cli_preflight_refuses_missing_executor_before_connectivity() {
        use std::os::unix::fs::PermissionsExt;

        let _env_lock =
            crate::company_os::tool_cycle_journal::credential_env_lock_for_tests().await;
        let keys = [
            "HSM_VENDOR_CLI_SHIM_CMD",
            "HSM_VENDOR_CLI_EXEC_ALLOWLIST",
            "HSM_VENDOR_CLI_ARGS",
            "HSM_VENDOR_CLI_CODEX_BIN",
            "HSM_VENDOR_CLI_CODEX_AUTH_FILE",
            "HSM_EXECUTOR_MCP_COMMAND",
            "HSM_EXECUTOR_MCP_SCRIPT",
            "HSM_EXECUTOR_URL",
            "HSM_EXECUTOR_CONTROL_TOKEN",
        ];
        let _restore = EnvRestore::capture(&keys);
        for key in keys {
            std::env::remove_var(key);
        }
        let fixture = tempfile::tempdir().expect("preflight fixture");
        let auth = fixture.path().join("auth.json");
        let shim_program = fixture.path().join("vendor-cli-shim.js");
        std::fs::write(&shim_program, "// fixture shim\n").expect("write shim fixture");
        std::fs::write(
            &auth,
            r#"{"tokens":{"access_token":"fixture-subscription-token"}}"#,
        )
        .expect("write auth fixture");
        std::fs::set_permissions(&auth, std::fs::Permissions::from_mode(0o600))
            .expect("secure auth fixture");
        std::env::set_var("HSM_VENDOR_CLI_SHIM_CMD", "/bin/sh");
        std::env::set_var("HSM_VENDOR_CLI_EXEC_ALLOWLIST", "/bin/sh");
        std::env::set_var("HSM_VENDOR_CLI_ARGS", &shim_program);
        std::env::set_var("HSM_VENDOR_CLI_CODEX_BIN", "/bin/sh");
        std::env::set_var("HSM_VENDOR_CLI_CODEX_AUTH_FILE", &auth);
        let binding = super::super::host_model_binding::HostModelBinding::host_selected(
            super::super::host_model_binding::SOURCE_CODEX_HOST,
            "codex",
            "gpt-5.6-sol",
            "sha256:fixture-host-session",
        )
        .expect("host binding");

        let error = preflight_vendor_cli_host("codex", &binding)
            .await
            .expect_err("missing executor must refuse preflight");

        assert!(error.contains("HSM_EXECUTOR_MCP_COMMAND"), "{error}");
    }

    #[test]
    fn child_env_passes_baseline_and_allowlisted_but_never_credential_shaped_names() {
        let env = worker_child_env(
            getter(&[
                ("PATH", "/usr/bin"),
                ("HOME", "/home/w"),
                ("MY_API_TOKEN", "sekret"),
                ("WORKER_MODE", "fast"),
                (
                    "HSM_CODING_WORKER_ENV",
                    "WORKER_MODE, MY_API_TOKEN, MISSING_VAR",
                ),
            ]),
            HARDENED_VARS,
        );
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

        let mut command =
            sandboxed_worker_command(&probe, &args, &workspace, Containment::CodingWorker).unwrap();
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

    /// Extracts the Seatbelt profile `sandboxed_worker_command` will actually
    /// hand to `/usr/bin/sandbox-exec` (`-p <profile>`).
    #[cfg(target_os = "macos")]
    fn profile_of(command: &tokio::process::Command) -> String {
        let args: Vec<String> = command
            .as_std()
            .get_args()
            .map(|arg| arg.to_string_lossy().into_owned())
            .collect();
        let flag = args
            .iter()
            .position(|arg| arg == "-p")
            .expect("sandbox-exec is invoked with -p");
        args[flag + 1].clone()
    }

    /// The hardened tier is the security baseline for an arbitrary worker
    /// binary. Splitting containment into tiers must not have loosened it.
    #[cfg(target_os = "macos")]
    #[test]
    fn coding_worker_tier_still_denies_network_writes_and_extra_exec() {
        let fixture = tempfile::tempdir().expect("profile fixture");
        let root = fixture.path().canonicalize().unwrap();
        let workspace = root.join("workspace");
        std::fs::create_dir(&workspace).unwrap();
        let executable = root.join("worker");
        std::fs::write(&executable, "#!/bin/sh\n").unwrap();

        let command =
            sandboxed_worker_command(&executable, &[], &workspace, Containment::CodingWorker)
                .expect("hardened profile builds");
        let profile = profile_of(&command);

        assert!(profile.contains("(deny default)"));
        assert!(profile.contains("(deny network*)"));
        assert!(!profile.contains("(allow network*)"));
        // The only writable path is /dev/null.
        assert!(profile.contains("(allow file-write* (literal \"/dev/null\"))"));
        assert_eq!(profile.matches("file-write*").count(), 1);
        // process-exec names exactly one literal: the worker itself.
        let exec_clause = profile
            .split("(allow process-exec ")
            .nth(1)
            .expect("process-exec clause");
        assert_eq!(exec_clause.matches("(literal ").count(), 1);
    }

    /// Builds an attended-tier fixture. Returns the profile plus the paths it
    /// was built from, so a caller can assert on both.
    #[cfg(target_os = "macos")]
    fn attended_fixture(
        root: &std::path::Path,
        tty: &std::path::Path,
    ) -> Result<(String, std::path::PathBuf, std::path::PathBuf), String> {
        let workspace = root.join("workspace");
        let clone_root = root.join("clone");
        let scratch_root = root.join("scratch");
        for dir in [&workspace, &clone_root, &scratch_root] {
            let _ = std::fs::create_dir(dir);
        }
        let shim = root.join("shim");
        let _ = std::fs::write(&shim, "#!/bin/sh\n");
        let command = sandboxed_worker_command(
            &shim,
            &[],
            &workspace,
            Containment::AttendedPty {
                clone_root: &clone_root,
                scratch_root: &scratch_root,
                exec_paths: &[],
                read_paths: &[],
                tty_slave: tty,
            },
        )?;
        Ok((profile_of(&command), clone_root, workspace))
    }

    /// The attended tier's whole claim, stated as an assertion: the clone is
    /// writable (it must be — the operator drives the CLI's own editor) and
    /// **the governed workspace is not**. If the workspace ever became writable
    /// here, an attended session would mutate reviewed code directly and the
    /// diff boundary would be decorative.
    #[cfg(target_os = "macos")]
    #[test]
    fn attended_tier_writes_the_clone_but_never_the_governed_workspace() {
        let fixture = tempfile::tempdir().expect("profile fixture");
        let root = fixture.path().canonicalize().unwrap();
        let (profile, clone_root, workspace) =
            attended_fixture(&root, std::path::Path::new("/dev/null"))
                .expect("attended profile builds");

        let clone_display = clone_root.to_string_lossy();
        assert!(profile.contains(&format!(
            "(allow file-read* file-write* (subpath \"{clone_display}\"))"
        )));
        let workspace_display = workspace.to_string_lossy();
        assert!(
            !profile.contains(&format!("file-write* (subpath \"{workspace_display}\")")),
            "the governed workspace must never be writable from an attended session"
        );
        assert!(profile.contains("(deny default)"));
    }

    /// A tty grant must name one device. Allowing the `/dev` subpath would let
    /// one attended session write another's terminal.
    #[cfg(target_os = "macos")]
    #[test]
    fn attended_tier_grants_exactly_one_tty_device_and_never_all_of_dev() {
        let fixture = tempfile::tempdir().expect("profile fixture");
        let root = fixture.path().canonicalize().unwrap();
        let (profile, _, _) = attended_fixture(&root, std::path::Path::new("/dev/null"))
            .expect("attended profile builds");

        assert!(
            !profile.contains("(allow file-write* (subpath \"/dev\"))"),
            "/dev must never be writable as a subpath"
        );
        // /dev stays readable, as it is for every tier.
        assert!(profile.contains("(subpath \"/dev\")"));
        assert_eq!(
            profile.matches("(allow file-write* (literal ").count(),
            2,
            "exactly two writable literals: /dev/null and the session's own tty"
        );
    }

    /// A tty path outside /dev would turn the single-device write grant into an
    /// arbitrary-file write grant.
    #[cfg(target_os = "macos")]
    #[test]
    fn attended_tier_refuses_a_tty_that_is_not_a_device() {
        let fixture = tempfile::tempdir().expect("profile fixture");
        let root = fixture.path().canonicalize().unwrap();
        let impostor = root.join("not-a-tty");
        std::fs::write(&impostor, "").unwrap();
        let error = attended_fixture(&root, &impostor).expect_err("a non-device tty is refused");
        assert!(error.contains("must be a /dev device"), "{error}");
    }

    /// A clone nested inside the workspace would be covered by the workspace's
    /// own rules, collapsing the two into one writable tree.
    #[cfg(target_os = "macos")]
    #[test]
    fn attended_tier_refuses_a_clone_inside_the_governed_workspace() {
        let fixture = tempfile::tempdir().expect("profile fixture");
        let root = fixture.path().canonicalize().unwrap();
        let workspace = root.join("workspace");
        let nested_clone = workspace.join("clone");
        let scratch_root = root.join("scratch");
        for dir in [&workspace, &nested_clone, &scratch_root] {
            std::fs::create_dir_all(dir).unwrap();
        }
        let shim = root.join("shim");
        std::fs::write(&shim, "#!/bin/sh\n").unwrap();

        let error = sandboxed_worker_command(
            &shim,
            &[],
            &workspace,
            Containment::AttendedPty {
                clone_root: &nested_clone,
                scratch_root: &scratch_root,
                exec_paths: &[],
                read_paths: &[],
                tty_slave: std::path::Path::new("/dev/null"),
            },
        )
        .expect_err("a clone inside the workspace is refused");
        assert!(
            error.contains("must not sit inside the governed workspace"),
            "{error}"
        );
    }

    /// The tiers must not be confusable. Only the attended tier reports that it
    /// has no per-tool governance, and a caller recording a run's guarantees
    /// reads this rather than the tier name.
    #[test]
    fn only_the_attended_tier_disclaims_tool_call_governance() {
        assert!(Containment::CodingWorker.governs_tool_calls());
        assert!(!Containment::AttendedPty {
            clone_root: std::path::Path::new("/tmp"),
            scratch_root: std::path::Path::new("/tmp"),
            exec_paths: &[],
            read_paths: &[],
            tty_slave: std::path::Path::new("/dev/null"),
        }
        .governs_tool_calls());
    }

    /// The immutable host-model binding every hardened lane must carry.
    ///
    /// `execute_coding_worker_in_workspace` reconstructs and validates this
    /// snapshot before it resolves or spawns the child, so a lane built with
    /// the bare `LaneConfig::hardened()` is refused with "host model binding
    /// is missing" before any worker behaviour under test can run.
    fn test_host_model_binding() -> Value {
        json!({
            "schema": super::super::host_model_binding::HOST_MODEL_BINDING_SCHEMA_V1,
            "provider": "codex",
            "model": "codex-test-model",
            "effective_model": "codex-test-model",
            "source": super::super::host_model_binding::SOURCE_CODEX_HOST,
            "attestation": {"authority":"codex","reference":"sha256:codex"},
            "fallback_policy": "deny"
        })
    }

    #[test]
    fn hardened_worker_manifest_carries_the_immutable_host_model_binding() {
        let binding = json!({
            "schema": super::super::host_model_binding::HOST_MODEL_BINDING_SCHEMA_V1,
            "provider": "codex",
            "model": "codex-test-model",
            "effective_model": "codex-test-model",
            "source": super::super::host_model_binding::SOURCE_CODEX_HOST,
            "attestation": {"authority":"codex","reference":"sha256:codex"},
            "fallback_policy": "deny"
        });
        let lane = LaneConfig::hardened().with_host_model_binding(Some(binding.clone()));
        let mut manifest = json!({"protocol_major": 1});
        lane.attach_manifest_metadata(&mut manifest)
            .expect("valid model-specific manifest metadata");
        assert_eq!(manifest["host_model_binding"], binding);
        assert_eq!(manifest["edit_format_selection"]["format"], "apply_patch");
        assert_eq!(
            manifest["edit_format_selection"]["publication_backend"],
            super::super::edit_format_selection::GOVERNED_HASHLINE_BACKEND
        );
    }

    #[test]
    fn provider_model_observation_must_match_the_admitted_binding() {
        let binding = super::super::host_model_binding::HostModelBinding::host_selected(
            super::super::host_model_binding::SOURCE_CLAUDE_HOST,
            "claude",
            "claude-opus-5",
            "sha256:worker-observation",
        )
        .expect("valid host binding");
        assert!(validate_provider_model_observation(
            &binding,
            &WorkerFrame::ModelObserved {
                model: "claude-opus-5".into(),
            }
        )
        .is_ok());
        let error = validate_provider_model_observation(
            &binding,
            &WorkerFrame::ModelObserved {
                model: "claude-sonnet-5".into(),
            },
        )
        .expect_err("provider substitution must fail closed");
        assert!(error.contains("contradicting bound effective_model"));
    }

    /// The load-bearing containment claim for this tier: the CLI can READ the
    /// clone but cannot WRITE it. That is what makes governance independent of
    /// whether a vendor CLI honours its own tool-deny flags — a native
    /// `Write`/`apply_patch`/shell redirect fails at the OS, so every mutation
    /// must travel the governed path through the out-of-process executor.
    #[cfg(target_os = "macos")]
    #[test]
    fn vendor_cli_tier_makes_the_clone_readable_but_never_writable() {
        let fixture = tempfile::tempdir().expect("profile fixture");
        let root = fixture.path().canonicalize().unwrap();
        let workspace = root.join("workspace");
        let clone_root = root.join("clone");
        let scratch_root = root.join("scratch");
        for dir in [&workspace, &clone_root, &scratch_root] {
            std::fs::create_dir(dir).unwrap();
        }
        let shim = root.join("shim");
        std::fs::write(&shim, "#!/bin/sh\n").unwrap();

        let command = sandboxed_worker_command(
            &shim,
            &[],
            &workspace,
            Containment::VendorCli {
                clone_root: &clone_root,
                scratch_root: &scratch_root,
                exec_paths: &[],
                read_paths: &[],
            },
        )
        .expect("vendor profile builds");
        let profile = profile_of(&command);

        let clone_display = clone_root.to_string_lossy();
        assert!(profile.contains(&format!("(allow file-read* (subpath \"{clone_display}\"))")));
        assert!(
            !profile.contains(&format!("file-write* (subpath \"{clone_display}\")")),
            "the clone must never be writable by the CLI itself"
        );

        // Exactly one writable tree, and it is outside the clone.
        let scratch_display = scratch_root.to_string_lossy();
        assert!(profile.contains(&format!(
            "(allow file-read* file-write* (subpath \"{scratch_display}\"))"
        )));
        assert!(!scratch_root.starts_with(&clone_root));
    }

    /// A scratch tree inside the clone would be a writable foothold in the code
    /// under review, so it is refused rather than quietly accepted.
    #[cfg(target_os = "macos")]
    #[test]
    fn vendor_cli_tier_refuses_a_scratch_root_inside_the_clone() {
        let fixture = tempfile::tempdir().expect("profile fixture");
        let root = fixture.path().canonicalize().unwrap();
        let workspace = root.join("workspace");
        let clone_root = root.join("clone");
        let inside = clone_root.join("scratch");
        for dir in [&workspace, &clone_root, &inside] {
            std::fs::create_dir(dir).unwrap();
        }
        let shim = root.join("shim");
        std::fs::write(&shim, "#!/bin/sh\n").unwrap();

        let error = sandboxed_worker_command(
            &shim,
            &[],
            &workspace,
            Containment::VendorCli {
                clone_root: &clone_root,
                scratch_root: &inside,
                exec_paths: &[],
                read_paths: &[],
            },
        )
        .expect_err("scratch inside the clone is refused");
        assert!(error.contains("outside the clone"), "{error}");
    }

    /// Network and exec grants stay exactly as narrow as declared.
    #[cfg(target_os = "macos")]
    #[test]
    fn vendor_cli_tier_grants_network_and_named_execs_only() {
        let fixture = tempfile::tempdir().expect("profile fixture");
        let root = fixture.path().canonicalize().unwrap();
        let workspace = root.join("workspace");
        let clone_root = root.join("clone");
        let scratch_root = root.join("scratch");
        for dir in [&workspace, &clone_root, &scratch_root] {
            std::fs::create_dir(dir).unwrap();
        }
        let shim = root.join("shim");
        let vendor = root.join("vendor-cli");
        std::fs::write(&shim, "#!/bin/sh\n").unwrap();
        std::fs::write(&vendor, "#!/bin/sh\n").unwrap();
        let exec_paths = vec![vendor.clone()];

        let command = sandboxed_worker_command(
            &shim,
            &[],
            &workspace,
            Containment::VendorCli {
                clone_root: &clone_root,
                scratch_root: &scratch_root,
                exec_paths: &exec_paths,
                read_paths: &[],
            },
        )
        .expect("vendor profile builds");
        let profile = profile_of(&command);

        assert!(profile.contains("(deny default)"));
        assert!(profile.contains("(allow network*)"));
        assert!(!profile.contains("(deny network*)"));

        // Neither the clone nor the published workspace is writable; scratch is
        // the single writable tree.
        for readonly in [&clone_root, &workspace] {
            let display = readonly.to_string_lossy();
            assert!(
                !profile.contains(&format!("file-write* (subpath \"{display}\")")),
                "{display} must stay read-only to the CLI"
            );
        }
        assert!(profile.contains(&format!(
            "(allow file-read* file-write* (subpath \"{}\"))",
            scratch_root.to_string_lossy()
        )));

        // process-exec names the shim and the vendor binary — and only those.
        let exec_clause = profile
            .split("(allow process-exec ")
            .nth(1)
            .expect("process-exec clause");
        assert_eq!(exec_clause.matches("(literal ").count(), 2);
        assert!(exec_clause.contains(&*shim.to_string_lossy()));
        assert!(exec_clause.contains(&*vendor.to_string_lossy()));
    }

    /// Read confinement is the main thing this tier buys now that tool calls go
    /// straight to the executor: the CLI may read the workspace, its clone, and
    /// the executor's source — and nothing else, so `~/.ssh` and unrelated
    /// repositories stay unreadable.
    #[cfg(target_os = "macos")]
    #[test]
    fn vendor_cli_tier_grants_read_only_access_to_named_paths_and_nothing_wider() {
        let fixture = tempfile::tempdir().expect("profile fixture");
        let root = fixture.path().canonicalize().unwrap();
        let workspace = root.join("workspace");
        let clone_root = root.join("clone");
        let executor_src = root.join("executor-src");
        let secrets = root.join("secrets");
        let scratch_root = root.join("scratch");
        for dir in [
            &workspace,
            &clone_root,
            &executor_src,
            &secrets,
            &scratch_root,
        ] {
            std::fs::create_dir(dir).unwrap();
        }
        let shim = root.join("shim");
        std::fs::write(&shim, "#!/bin/sh\n").unwrap();
        let read_paths = vec![executor_src.clone()];

        let command = sandboxed_worker_command(
            &shim,
            &[],
            &workspace,
            Containment::VendorCli {
                clone_root: &clone_root,
                scratch_root: &scratch_root,
                exec_paths: &[],
                read_paths: &read_paths,
            },
        )
        .expect("vendor profile builds");
        let profile = profile_of(&command);

        // The executor source is readable but NOT writable.
        let executor_display = executor_src.to_string_lossy();
        assert!(profile.contains(&format!(
            "(allow file-read* (subpath \"{executor_display}\"))"
        )));
        assert!(!profile.contains(&format!("file-write* (subpath \"{executor_display}\")")));

        // An unnamed sibling directory appears nowhere, so `deny default` holds.
        assert!(
            !profile.contains(&*secrets.to_string_lossy()),
            "an unnamed path must not appear in the profile at all"
        );
    }

    /// A vendor run whose clone root does not exist must refuse rather than
    /// silently fall back to a profile with no writable path.
    #[cfg(target_os = "macos")]
    #[test]
    fn vendor_cli_tier_refuses_a_missing_clone_root() {
        let fixture = tempfile::tempdir().expect("profile fixture");
        let root = fixture.path().canonicalize().unwrap();
        let workspace = root.join("workspace");
        std::fs::create_dir(&workspace).unwrap();
        let shim = root.join("shim");
        std::fs::write(&shim, "#!/bin/sh\n").unwrap();

        let error = sandboxed_worker_command(
            &shim,
            &[],
            &workspace,
            Containment::VendorCli {
                clone_root: &root.join("does-not-exist"),
                scratch_root: &root,
                exec_paths: &[],
                read_paths: &[],
            },
        )
        .expect_err("missing clone root refuses");
        assert!(
            error.contains("vendor-cli"),
            "refusal names the tier: {error}"
        );
    }

    #[cfg(target_os = "macos")]
    #[tokio::test(flavor = "current_thread")]
    async fn runtime_cancellation_kills_noncooperative_worker_and_forked_descendant() {
        let _env_lock =
            crate::company_os::tool_cycle_journal::credential_env_lock_for_tests().await;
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
        let observed_events = Arc::new(Mutex::new(Vec::new()));
        let observed_for_runtime = Arc::clone(&observed_events);
        let (cancel_tx, cancel_rx) = tokio::sync::oneshot::channel();
        let run = tokio::spawn(async move {
            run_execute_worker_coding_in_workspace_with_runtime(
                &pool,
                Uuid::from_u128(0x31),
                Uuid::from_u128(0x32),
                Uuid::from_u128(0x33),
                Uuid::from_u128(0x34),
                "cancellation-fixture-agent",
                None,
                "wait until cancelled",
                workspace_root,
                WorkerLane::Lite,
                LaneConfig::hardened().with_host_model_binding(Some(test_host_model_binding())),
                move |event| {
                    observed_for_runtime
                        .lock()
                        .unwrap_or_else(std::sync::PoisonError::into_inner)
                        .push(event.kind);
                    Ok(())
                },
                async move {
                    let _ = cancel_rx.await;
                },
                cfg!(feature = "asupersync-runtime"),
                false,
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

        cancel_tx.send(()).expect("request runtime cancellation");
        let cancelled = run.await.expect("runtime cancellation task");
        assert_eq!(cancelled.run_status, "error");
        assert!(
            cancelled
                .log_append
                .contains("runtime cancellation requested"),
            "{}",
            cancelled.log_append
        );
        #[cfg(feature = "asupersync-runtime")]
        assert!(
            cancelled.log_append.contains("asupersync_region="),
            "feature-gated cancellation did not drain through the asupersync region: {}",
            cancelled.log_append
        );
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
        let events = observed_events
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone();
        assert_eq!(
            events,
            vec![
                AgentEventKind::RunStarted,
                AgentEventKind::RunError,
                AgentEventKind::RunFailed,
            ]
        );
    }

    #[test]
    fn lane_capabilities_restrict_mutation_off_the_full_lane() {
        let full = lane_capabilities(WorkerLane::Full);
        assert!(full.iter().any(|c| c == "edit"));
        assert!(full.iter().any(|c| c == "write"));
        assert!(full.iter().any(|c| c == "agent_channel"));
        let lite = lane_capabilities(WorkerLane::Lite);
        for tool in &lite {
            assert!(
                super::super::worker_lane::lite_lane_tool_allowed(tool),
                "lite lane leaked {tool}"
            );
        }
        assert!(lite.len() < full.len());
        assert!(!lite.iter().any(|c| c == "agent_channel"));
    }

    #[test]
    fn ttl_is_clamped_into_the_safe_band() {
        assert_eq!(resolve_ttl_ms(getter(&[]), HARDENED_VARS), DEFAULT_TTL_MS);
        assert_eq!(
            resolve_ttl_ms(getter(&[("HSM_CODING_WORKER_TTL_MS", "1")]), HARDENED_VARS),
            MIN_TTL_MS
        );
        assert_eq!(
            resolve_ttl_ms(
                getter(&[("HSM_CODING_WORKER_TTL_MS", "999999999")]),
                HARDENED_VARS
            ),
            MAX_TTL_MS
        );
        assert_eq!(
            resolve_ttl_ms(
                getter(&[("HSM_CODING_WORKER_TTL_MS", "60000")]),
                HARDENED_VARS
            ),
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

    struct EchoReentry;

    #[async_trait::async_trait]
    impl ToolReentry for EchoReentry {
        async fn reenter(
            &self,
            _identity: &FrameIdentity,
            tool_call_id: &str,
            tool_name: &str,
            _arguments: &Value,
        ) -> ToolReentryOutcome {
            ToolReentryOutcome {
                status: "ok".to_string(),
                output: json!({ "call_id": tool_call_id, "tool": tool_name }),
            }
        }
    }

    #[tokio::test]
    async fn governed_reentry_emits_one_ordered_tool_pair_across_exact_retransmit() {
        let identity = FrameIdentity {
            company_id: Uuid::from_u128(0x41),
            task_id: Some(Uuid::from_u128(0x42)),
            run_id: Uuid::from_u128(0x43),
            attempt_id: Uuid::from_u128(0x44),
        };
        let authority = super::super::coding_worker_adapter::RunAuthority::mint(
            identity.clone(),
            "runtime-fixture",
            ["read".to_string()],
            "runtime-token",
            1,
            10_000,
        );
        let (events, mut stream) = EventSink::channel("external-worker-fixture".to_string());
        let event_failed = Arc::new(Mutex::new(None));
        let mut session = AdapterSession::new(
            authority,
            RuntimeObservedReentry {
                inner: EchoReentry,
                events,
                event_failed: Arc::clone(&event_failed),
                completed_tool_calls: Arc::new(AtomicI32::new(0)),
            },
            StreamBounds::default(),
        );
        let request = SequencedFrame {
            identity,
            sequence: 0,
            frame: WorkerFrame::ToolRequest {
                tool_call_id: "call-1".to_string(),
                tool_name: "read".to_string(),
                arguments: json!({ "path": "README.md" }),
            },
        };

        let first = session.ingest(2, request.clone()).await.unwrap();
        let replay = session.ingest(2, request).await.unwrap();
        assert_eq!(first, replay);
        assert_eq!(session.executed_tool_calls(), 1);
        let call = stream.recv().await.unwrap();
        let result = stream.recv().await.unwrap();
        assert_eq!(call.kind, AgentEventKind::ToolCall);
        assert_eq!(result.kind, AgentEventKind::ToolResult);
        assert_eq!(call.decode_payload::<Value>().unwrap()["call_id"], "call-1");
        assert_eq!(result.decode_payload::<Value>().unwrap()["status"], "ok");
        assert!(
            tokio::time::timeout(std::time::Duration::from_millis(10), stream.recv())
                .await
                .is_err()
        );
        assert!(event_failed
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .is_none());
    }

    #[tokio::test]
    async fn runtime_message_requires_accepted_worker_provenance() {
        let outcome = RlmWorkerRun {
            run_status: "success".to_string(),
            tool_calls: 1,
            log_append: String::new(),
            agent_reply: Some("Coding worker completed.".to_string()),
        };
        let (events, mut stream) = EventSink::channel("fallback-message".to_string());
        let result =
            runtime_result_from_worker_outcome(&outcome, "Coding worker completed.", None, &events)
                .unwrap();
        assert_eq!(result, "Coding worker completed.");
        assert!(
            tokio::time::timeout(std::time::Duration::from_millis(10), stream.recv())
                .await
                .is_err()
        );

        let accepted_outcome = RlmWorkerRun {
            agent_reply: Some("worker-authored detail".to_string()),
            ..outcome
        };
        let (events, mut stream) = EventSink::channel("accepted-message".to_string());
        let result = runtime_result_from_worker_outcome(
            &accepted_outcome,
            "worker-authored detail",
            Some("worker-authored detail"),
            &events,
        )
        .unwrap();
        assert_eq!(result, "worker-authored detail");
        assert_eq!(
            stream.recv().await.unwrap().kind,
            AgentEventKind::AssistantMessage
        );
    }

    #[test]
    fn cancellation_preserves_completed_tool_count_for_settlement() {
        let outcome = cancelled_runtime_outcome(&AgentError::Cancelled, 3);
        assert_eq!(outcome.run_status, "error");
        assert_eq!(outcome.tool_calls, 3);
        assert!(outcome.log_append.contains("turn was cancelled"));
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
    fn write_protocol_fixture_worker(workspace_root: &Path) -> PathBuf {
        use std::os::unix::fs::PermissionsExt;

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
if [ "$WORKER_FIXTURE_MODE" = "bad_handshake" ]; then token=wrong-token; fi
printf '{"type":"handshake","run_token":"%s"}\n' "$token"
case "$WORKER_FIXTURE_MODE" in
  terminal)
    printf '{"identity":{"company_id":"%s","task_id":"%s","run_id":"%s","attempt_id":"%s"},"sequence":0,"frame":{"type":"text_delta","text":"fixture delta"}}\n' "$company_id" "$task_id" "$run_id" "$attempt_id"
    printf '{"identity":{"company_id":"%s","task_id":"%s","run_id":"%s","attempt_id":"%s"},"sequence":1,"frame":{"type":"terminal","outcome":"failed","detail":"fixture terminal"}}\n' "$company_id" "$task_id" "$run_id" "$attempt_id"
    ;;
  eof) exit 0 ;;
  malformed) printf 'not-json\n' ;;
  gap)
    printf '{"identity":{"company_id":"%s","task_id":"%s","run_id":"%s","attempt_id":"%s"},"sequence":1,"frame":{"type":"terminal","outcome":"succeeded","detail":"must not pass"}}\n' "$company_id" "$task_id" "$run_id" "$attempt_id"
    ;;
  success_without_tool)
    printf '{"identity":{"company_id":"%s","task_id":"%s","run_id":"%s","attempt_id":"%s"},"sequence":0,"frame":{"type":"terminal","outcome":"succeeded","detail":"unsupported success"}}\n' "$company_id" "$task_id" "$run_id" "$attempt_id"
    ;;
  success_read)
    printf '{"identity":{"company_id":"%s","task_id":"%s","run_id":"%s","attempt_id":"%s"},"sequence":0,"frame":{"type":"tool_request","tool_call_id":"fixture-read","tool_name":"read","arguments":{"path":"payload.txt"}}}\n' "$company_id" "$task_id" "$run_id" "$attempt_id"
    IFS= read -r tool_result
    case "$tool_result" in
      *'"type":"tool_result"'*'"tool_call_id":"fixture-read"'*'"status":"ok"'*) ;;
      *) exit 74 ;;
    esac
    printf '{"identity":{"company_id":"%s","task_id":"%s","run_id":"%s","attempt_id":"%s"},"sequence":1,"frame":{"type":"terminal","outcome":"succeeded","detail":"fixture success"}}\n' "$company_id" "$task_id" "$run_id" "$attempt_id"
    ;;
  success_channel)
    printf '{"identity":{"company_id":"%s","task_id":"%s","run_id":"%s","attempt_id":"%s"},"sequence":0,"frame":{"type":"tool_request","tool_call_id":"fixture-channel","tool_name":"agent_channel","arguments":{"action":"send","kind":"task_thread","bead_id":"hsm-coding-worker-channel-test","body":"external lane handoff","idempotency_key":"coding-worker-channel-fixture"}}}\n' "$company_id" "$task_id" "$run_id" "$attempt_id"
    IFS= read -r tool_result
    case "$tool_result" in
      *'"type":"tool_result"'*'"tool_call_id":"fixture-channel"'*'"status":"ok"'*) ;;
      *) printf 'unexpected channel tool result: %s\n' "$tool_result" >&2; exit 75 ;;
    esac
    printf '{"identity":{"company_id":"%s","task_id":"%s","run_id":"%s","attempt_id":"%s"},"sequence":1,"frame":{"type":"terminal","outcome":"succeeded","detail":"fixture success"}}\n' "$company_id" "$task_id" "$run_id" "$attempt_id"
    ;;
  *) exit 73 ;;
esac
"#,
        )
        .expect("write fake worker");
        let mut permissions = std::fs::metadata(&worker).unwrap().permissions();
        permissions.set_mode(0o700);
        std::fs::set_permissions(&worker, permissions).unwrap();
        worker
    }

    #[cfg(target_os = "macos")]
    #[tokio::test]
    async fn fake_ndjson_worker_runs_through_handshake_identity_and_terminal_reconciliation() {
        let _env_lock =
            crate::company_os::tool_cycle_journal::credential_env_lock_for_tests().await;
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
            "WORKER_FIXTURE_MODE",
            "SENTINEL_API_TOKEN",
            "HSM_HARNESS_CHECKPOINT_DIR",
            "HSM_HARNESS_TOOL_CHECKPOINT_DIR",
        ];
        let _restore = EnvRestore::capture(KEYS);

        let workspace = tempfile::tempdir().expect("isolated fixture workspace");
        let workspace_root = workspace.path().canonicalize().unwrap();
        let worker = write_protocol_fixture_worker(&workspace_root);

        // macOS `/bin/sh` dispatches to a shell variant with another exec.
        // Configure the interpreter itself as the single allowlisted worker so
        // the sandbox can authorize the exact executable without granting the
        // script arbitrary child-exec authority.
        std::env::set_var("HSM_CODING_WORKER_CMD", "/bin/bash");
        std::env::set_var("HSM_CODING_WORKER_EXEC_ALLOWLIST", "/bin/bash");
        std::env::set_var("HSM_CODING_WORKER_ARGS", &worker);
        std::env::set_var(
            "HSM_CODING_WORKER_ENV",
            "EXPECTED_WORKSPACE,WORKER_FIXTURE_MODE,SENTINEL_API_TOKEN",
        );
        std::env::set_var("HSM_CODING_WORKER_TTL_MS", "10000");
        std::env::remove_var("HSM_CODING_WORKER_VERSION");
        for key in &KEYS[6..11] {
            std::env::remove_var(key);
        }
        std::env::set_var("EXPECTED_WORKSPACE", &workspace_root);
        std::env::set_var("WORKER_FIXTURE_MODE", "terminal");
        std::env::set_var("SENTINEL_API_TOKEN", "must-not-cross-worker-boundary");

        let pool = sqlx::postgres::PgPoolOptions::new()
            .connect_lazy("postgres://hsm:hsm@127.0.0.1:1/not-used")
            .expect("lazy pool");
        let task_id = Uuid::from_u128(0x14);
        let company_id = Uuid::from_u128(0x15);
        let run_id = Uuid::from_u128(0x16);
        let attempt_id = Uuid::from_u128(0x17);
        let observed_events = Arc::new(Mutex::new(Vec::new()));
        let observed_for_runtime = Arc::clone(&observed_events);
        // This transport-only fixture deliberately has no database. Its
        // cancellation bound still lets the runtime own and join cleanup if a
        // regression tries to cross a durable-storage boundary.
        let result = run_execute_worker_coding_in_workspace_with_runtime(
            &pool,
            task_id,
            company_id,
            run_id,
            attempt_id,
            "fixture-agent",
            None,
            "fixture prompt",
            workspace_root.to_string_lossy().into_owned(),
            WorkerLane::Lite,
            LaneConfig::hardened().with_host_model_binding(Some(test_host_model_binding())),
            move |event| {
                observed_for_runtime
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner)
                    .push(event.kind);
                Ok(())
            },
            tokio::time::sleep(std::time::Duration::from_secs(5)),
            false,
            false,
        )
        .await;

        assert_eq!(result.run_status, "error");
        assert_eq!(result.tool_calls, 0);
        assert_eq!(result.agent_reply.as_deref(), Some("fixture terminal"));
        assert!(result.log_append.contains("terminal=Failed"));
        assert_eq!(
            *observed_events
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner),
            vec![
                AgentEventKind::RunStarted,
                AgentEventKind::AssistantDelta,
                AgentEventKind::RunError,
                AgentEventKind::RunFailed,
            ]
        );

        for (mode, expected_log) in [
            ("eof", "eof before terminal"),
            ("malformed", "malformed frame"),
            ("gap", "SequenceGap"),
            (
                "success_without_tool",
                "terminal without successful tool evidence rejected",
            ),
        ] {
            std::env::set_var("WORKER_FIXTURE_MODE", mode);
            let result = run_execute_worker_coding_in_workspace_with_runtime(
                &pool,
                task_id,
                company_id,
                Uuid::new_v4(),
                Uuid::new_v4(),
                "fixture-agent",
                None,
                "fixture prompt",
                workspace_root.to_string_lossy().into_owned(),
                WorkerLane::Lite,
                LaneConfig::hardened().with_host_model_binding(Some(test_host_model_binding())),
                |_| Ok(()),
                tokio::time::sleep(std::time::Duration::from_secs(5)),
                false,
                false,
            )
            .await;
            assert_eq!(result.run_status, "error", "mode={mode}");
            assert!(
                result.log_append.contains(expected_log),
                "mode={mode} log={}",
                result.log_append
            );
        }
    }

    #[cfg(target_os = "macos")]
    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn full_process_governed_tool_success_matches_runtime_and_receipt(pool: PgPool) {
        let _env_lock =
            crate::company_os::tool_cycle_journal::credential_env_lock_for_tests().await;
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
            "WORKER_FIXTURE_MODE",
            "SENTINEL_API_TOKEN",
            "HSM_HARNESS_CHECKPOINT_DIR",
            "HSM_HARNESS_TOOL_CHECKPOINT_DIR",
        ];
        let _restore = EnvRestore::capture(KEYS);
        let workspace = tempfile::tempdir().expect("successful fixture workspace");
        let workspace_root = workspace.path().canonicalize().unwrap();
        std::fs::write(
            workspace_root.join("payload.txt"),
            "governed read payload\n",
        )
        .unwrap();
        let worker = write_protocol_fixture_worker(&workspace_root);
        std::env::set_var("HSM_CODING_WORKER_CMD", "/bin/bash");
        std::env::set_var("HSM_CODING_WORKER_EXEC_ALLOWLIST", "/bin/bash");
        std::env::set_var("HSM_CODING_WORKER_ARGS", &worker);
        std::env::set_var(
            "HSM_CODING_WORKER_ENV",
            "EXPECTED_WORKSPACE,WORKER_FIXTURE_MODE,SENTINEL_API_TOKEN",
        );
        std::env::set_var("HSM_CODING_WORKER_TTL_MS", "10000");
        std::env::remove_var("HSM_CODING_WORKER_VERSION");
        for key in &KEYS[6..11] {
            std::env::remove_var(key);
        }
        std::env::set_var("EXPECTED_WORKSPACE", &workspace_root);
        std::env::set_var("WORKER_FIXTURE_MODE", "success_channel");
        std::env::set_var("SENTINEL_API_TOKEN", "must-not-cross-worker-boundary");
        let mutation_evidence = workspace_root.join("mutation-evidence");
        std::fs::create_dir_all(&mutation_evidence).unwrap();
        std::env::set_var("HSM_HARNESS_CHECKPOINT_DIR", &mutation_evidence);
        std::env::set_var("HSM_HARNESS_TOOL_CHECKPOINT_DIR", &mutation_evidence);

        let company_id: Uuid = sqlx::query_scalar(
            "INSERT INTO companies(slug,display_name) VALUES('coding-worker-runtime-success','Coding worker runtime success') RETURNING id",
        )
        .fetch_one(&pool)
        .await
        .unwrap();
        // An overseen company: agent auto-suspension denies every tool call
        // inside the gateway while the company has no active human owner.
        sqlx::query(
            "INSERT INTO company_agents(company_id,name,role,status) VALUES($1,'owner','owner','active')",
        )
        .bind(company_id)
        .execute(&pool)
        .await
        .unwrap();
        let task_id: Uuid = sqlx::query_scalar(
            "INSERT INTO tasks(company_id,title,display_number,state) VALUES($1,'Coding worker success',1,'in_progress') RETURNING id",
        )
        .bind(company_id)
        .fetch_one(&pool)
        .await
        .unwrap();
        let run_id = Uuid::new_v4();
        let generation = Uuid::new_v4();
        sqlx::query(
            r#"INSERT INTO agent_runs(
                   id,company_id,task_id,external_system,status,meta,
                   native_session_id,worker_lease_generation,
                   worker_lease_expires_at,worker_lease_heartbeat_at
               ) VALUES(
                   $1,$2,$3,'hsm','running',jsonb_build_object('dispatch_generation',$4::text),
                   'coding-worker-runtime-success',$4,NOW()+interval '5 minutes',NOW()
               )"#,
        )
        .bind(run_id)
        .bind(company_id)
        .bind(task_id)
        .bind(generation)
        .execute(&pool)
        .await
        .unwrap();

        let observed = Arc::new(Mutex::new(Vec::new()));
        let observed_for_runtime = Arc::clone(&observed);
        let channel_principal =
            AttestedAgentPrincipal::from_active_assignment("fixture-agent".to_string())
                .expect("attested fixture principal");
        let policy = json!({"guardrails":{"tool_policy":{"agent_channel":"allow"}}});
        let contract = super::super::effective_guardrails::resolve_admission_contract(
            super::super::effective_guardrails::AdmissionGuardrailEvidence {
                runtime_composition_digest: "sha256:worker-runtime-fixture",
                configured_providers: vec!["openrouter".into()],
                active_runtime_policy: Some(("worker-fixture", &policy)),
                task_id: Some(task_id),
                task_policy: None,
                requested_provider: None,
            },
        )
        .unwrap();
        let mut tx = pool.begin().await.unwrap();
        company_os_core::guardrail_contract::seal_effective_guardrails_tx(
            &mut tx, company_id, run_id, &contract,
        )
        .await
        .unwrap();
        tx.commit().await.unwrap();
        let gateway = super::super::model_gateway::ActiveLlmGateway::for_tool_test(
            &pool, company_id, task_id, run_id, contract,
        );
        let execution = run_execute_worker_coding_in_workspace_with_runtime(
            &pool,
            task_id,
            company_id,
            run_id,
            generation,
            "fixture-agent",
            Some(channel_principal),
            "send the governed channel fixture",
            workspace_root.to_string_lossy().into_owned(),
            WorkerLane::Full,
            LaneConfig::hardened().with_host_model_binding(Some(test_host_model_binding())),
            move |event| {
                observed_for_runtime
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner)
                    .push(event.kind);
                Ok(())
            },
            std::future::pending(),
            false,
            true,
        );
        let outcome = super::super::model_gateway::with_company_llm_scope(gateway, execution).await;

        assert_eq!(outcome.run_status, "success", "{}", outcome.log_append);
        assert_eq!(outcome.tool_calls, 1);
        assert_eq!(outcome.agent_reply.as_deref(), Some("fixture success"));
        assert_eq!(
            *observed
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner),
            vec![
                AgentEventKind::RunStarted,
                AgentEventKind::ToolCall,
                AgentEventKind::ToolResult,
                AgentEventKind::AssistantMessage,
                AgentEventKind::RunCompleted,
            ]
        );
        let receipts: Vec<Value> = sqlx::query_scalar(
            "SELECT payload FROM task_events WHERE task_id=$1 AND event_type='coding_worker_tool' ORDER BY seq",
        )
        .bind(task_id)
        .fetch_all(&pool)
        .await
        .unwrap();
        assert_eq!(receipts.len(), 1);
        assert_eq!(receipts[0]["run_id"], run_id.to_string());
        assert_eq!(receipts[0]["dispatch_generation"], generation.to_string());
        assert_eq!(receipts[0]["tool_call_id"], "fixture-channel");
        assert_eq!(receipts[0]["tool"], "agent_channel");
        let delivery: Value = sqlx::query_scalar(
            "SELECT payload FROM task_events WHERE task_id=$1 AND event_type='coding_worker_prompt_supplied'",
        ).bind(task_id).fetch_one(&pool).await.unwrap();
        let expected = WorkerPromptDeliveryReceipt::after_verified_handshake(
            FrameIdentity {
                company_id,
                task_id: Some(task_id),
                run_id,
                attempt_id: generation,
            },
            "send the governed channel fixture",
        );
        assert_eq!(
            delivery["delivery"],
            serde_json::to_value(expected).unwrap()
        );
        let kinds: Vec<String> = sqlx::query_scalar(
            "SELECT event_type FROM task_events WHERE task_id=$1 AND event_type IN ('coding_worker_prompt_supplied','coding_worker_tool') ORDER BY seq",
        ).bind(task_id).fetch_all(&pool).await.unwrap();
        assert_eq!(
            kinds,
            vec!["coding_worker_prompt_supplied", "coding_worker_tool"]
        );
        let stored_sender: String = sqlx::query_scalar(
            "SELECT sender FROM agent_channel_messages WHERE company_id=$1 AND idempotency_key='coding-worker-channel-fixture'",
        )
        .bind(company_id)
        .fetch_one(&pool)
        .await
        .expect("external coding-worker channel message");
        assert_eq!(stored_sender, "fixture-agent");
        assert_eq!(receipts[0]["status"], "ok");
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
        let _env_lock =
            crate::company_os::tool_cycle_journal::credential_env_lock_for_tests().await;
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
    #[sqlx::test(migrator = "crate::SQLX_TEST_MIGRATOR")]
    async fn production_workspace_resolution_requires_exact_completed_broker_evidence(
        pool: PgPool,
    ) {
        use std::os::unix::fs::{MetadataExt, PermissionsExt};

        let _env_lock =
            crate::company_os::tool_cycle_journal::credential_env_lock_for_tests().await;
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
