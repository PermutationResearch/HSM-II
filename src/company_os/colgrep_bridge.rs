//! Optional local workspace search integration.
//!
//! The Company OS `workspace_colgrep` surface preserves its historical name while
//! selecting between zvec-grep (`zg`), ColGREP and code-index at runtime. All execute on the
//! console host against the tenant's `hsmii_home`; the Company OS route remains the
//! tenant and authorization boundary.
//!
//! `HSM_WORKSPACE_SEARCH_BACKEND=auto` (the default) prefers zvec-grep when `zg` is
//! available, falls back to ColGREP when `HSM_COLGREP_ENABLED=1` is set, and then
//! to this repository's own `code-index` (`crates/company-os-code-index`).

use regex::Regex;
use serde::Deserialize;
use serde_json::{json, Value};
use std::collections::HashMap;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::{Arc, Mutex, OnceLock, Weak};
use std::time::{Duration, Instant};

use super::env_flags;

const WORKSPACE_SEARCH_BACKEND_ENV: &str = "HSM_WORKSPACE_SEARCH_BACKEND";
const NO_BACKEND: &str =
    "no workspace search backend is available; install zg or code-index, or enable and install ColGREP";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WorkspaceSearchBackend {
    Auto,
    Colgrep,
    ZvecGrep,
    CodeIndex,
}

impl WorkspaceSearchBackend {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Auto => "auto",
            Self::Colgrep => "colgrep",
            Self::ZvecGrep => "zvec-grep",
            Self::CodeIndex => "code-index",
        }
    }
}

fn parse_workspace_search_backend(raw: Option<&str>) -> Result<WorkspaceSearchBackend, String> {
    match raw.unwrap_or("auto").trim().to_ascii_lowercase().as_str() {
        "" | "auto" => Ok(WorkspaceSearchBackend::Auto),
        "colgrep" => Ok(WorkspaceSearchBackend::Colgrep),
        "zg" | "zvec" | "zvec-grep" => Ok(WorkspaceSearchBackend::ZvecGrep),
        "code-index" => Ok(WorkspaceSearchBackend::CodeIndex),
        other => Err(format!(
            "{WORKSPACE_SEARCH_BACKEND_ENV} must be auto, zg, colgrep, or code-index (got `{other}`)"
        )),
    }
}

pub fn configured_workspace_search_backend() -> Result<WorkspaceSearchBackend, String> {
    parse_workspace_search_backend(std::env::var(WORKSPACE_SEARCH_BACKEND_ENV).ok().as_deref())
}

/// Compatibility projection retained for external callers. Keep this public
/// API until its consumers and deprecation policy have an owner decision.
pub fn configured_workspace_search_backend_name() -> &'static str {
    configured_workspace_search_backend()
        .map(WorkspaceSearchBackend::as_str)
        .unwrap_or("invalid")
}

/// zvec-grep is enabled by default because its presence on PATH is itself the
/// operator's explicit installation choice. Set `HSM_ZVEC_GREP_ENABLED=0` to
/// keep `auto` on the legacy backend even when `zg` is installed.
pub fn zvec_grep_enabled() -> bool {
    env_flags::env_truthy("HSM_ZVEC_GREP_ENABLED", true)
}

pub fn zvec_grep_bin() -> String {
    std::env::var("HSM_ZVEC_GREP_BIN")
        .ok()
        .filter(|s| !s.trim().is_empty())
        .map(|s| s.trim().to_string())
        .unwrap_or_else(|| "zg".to_string())
}

pub fn zvec_grep_on_path() -> bool {
    binary_responds_to_version(&zvec_grep_bin())
}

/// Bound on the `--version` availability probe shared by both backends. Some
/// callers of this probe run it directly on an async handler without
/// `spawn_blocking`, so a hung binary must not be able to stall that worker
/// thread indefinitely — a `Command::status()` call has no built-in timeout.
const AVAILABILITY_PROBE_TIMEOUT: Duration = Duration::from_secs(3);

/// Runs `bin --version` and reports whether it succeeded, bounded by
/// [`AVAILABILITY_PROBE_TIMEOUT`] instead of blocking on the child forever.
fn binary_responds_to_version(bin: &str) -> bool {
    let mut child = match std::process::Command::new(bin)
        .arg("--version")
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
    {
        Ok(child) => child,
        Err(_) => return false,
    };
    let deadline = Instant::now() + AVAILABILITY_PROBE_TIMEOUT;
    loop {
        match child.try_wait() {
            Ok(Some(status)) => return status.success(),
            Ok(None) if Instant::now() >= deadline => {
                let _ = child.kill();
                let _ = child.wait();
                return false;
            }
            Ok(None) => std::thread::sleep(Duration::from_millis(20)),
            Err(_) => return false,
        }
    }
}

pub fn zvec_grep_available() -> bool {
    zvec_grep_enabled() && zvec_grep_on_path()
}

/// Resolve `auto` to a concrete backend without allowing an unavailable zvec
/// installation to hide an explicitly enabled ColGREP fallback.
pub fn selected_workspace_search_backend() -> Result<WorkspaceSearchBackend, String> {
    let configured = configured_workspace_search_backend()?;
    match configured {
        WorkspaceSearchBackend::Auto => {
            if zvec_grep_available() {
                Ok(WorkspaceSearchBackend::ZvecGrep)
            } else if colgrep_available() {
                Ok(WorkspaceSearchBackend::Colgrep)
            } else if code_index_on_path() {
                Ok(WorkspaceSearchBackend::CodeIndex)
            } else {
                Err(NO_BACKEND.to_string())
            }
        }
        concrete => Ok(concrete),
    }
}

pub fn workspace_search_backend_name() -> &'static str {
    selected_workspace_search_backend()
        .map(WorkspaceSearchBackend::as_str)
        .unwrap_or("none")
}

pub fn workspace_search_available() -> bool {
    match selected_workspace_search_backend() {
        Ok(WorkspaceSearchBackend::Colgrep) => colgrep_available(),
        Ok(WorkspaceSearchBackend::ZvecGrep) => zvec_grep_available(),
        Ok(WorkspaceSearchBackend::CodeIndex) => code_index_on_path(),
        Ok(WorkspaceSearchBackend::Auto) | Err(_) => false,
    }
}

/// Whether the configured backend is enabled by its operator flag.
/// Retained as public API pending an owner decision about dead-code removal.
pub fn workspace_search_enabled() -> bool {
    match configured_workspace_search_backend() {
        Ok(WorkspaceSearchBackend::Auto | WorkspaceSearchBackend::CodeIndex) => true,
        Ok(WorkspaceSearchBackend::Colgrep) => colgrep_enabled(),
        Ok(WorkspaceSearchBackend::ZvecGrep) => zvec_grep_enabled(),
        Err(_) => false,
    }
}

/// Binary selected by the configured backend. Retained as public API pending
/// an owner decision about dead-code removal.
pub fn workspace_search_bin() -> String {
    match selected_workspace_search_backend() {
        Ok(WorkspaceSearchBackend::ZvecGrep) => zvec_grep_bin(),
        Ok(WorkspaceSearchBackend::CodeIndex) => code_index_bin(),
        Ok(WorkspaceSearchBackend::Colgrep) | Ok(WorkspaceSearchBackend::Auto) | Err(_) => {
            colgrep_bin()
        }
    }
}

/// Stable status projection for the HTTP GET surface. It keeps the historical
/// fields while making automatic selection and per-backend availability
/// explicit to operators.
pub fn workspace_search_status() -> Value {
    let zvec_enabled = zvec_grep_enabled();
    let zvec_available = zvec_enabled && zvec_grep_on_path();
    let colgrep_is_enabled = colgrep_enabled();
    let colgrep_is_available = colgrep_is_enabled && colgrep_on_path();
    let code_index_available = code_index_on_path();
    let configured = configured_workspace_search_backend();
    let (configured_name, selected, selection_error) = match configured {
        Ok(configured) => {
            let selected = match configured {
                WorkspaceSearchBackend::Auto if zvec_available => {
                    Some(WorkspaceSearchBackend::ZvecGrep)
                }
                WorkspaceSearchBackend::Auto if colgrep_is_available => {
                    Some(WorkspaceSearchBackend::Colgrep)
                }
                WorkspaceSearchBackend::Auto if code_index_available => {
                    Some(WorkspaceSearchBackend::CodeIndex)
                }
                WorkspaceSearchBackend::Auto => None,
                concrete => Some(concrete),
            };
            let selection_error = match selected {
                None => Some(NO_BACKEND.to_string()),
                Some(WorkspaceSearchBackend::ZvecGrep) if !zvec_enabled => Some(
                    workspace_backend_disabled_message(WorkspaceSearchBackend::ZvecGrep),
                ),
                Some(WorkspaceSearchBackend::ZvecGrep) if !zvec_available => Some(
                    workspace_backend_missing_message(WorkspaceSearchBackend::ZvecGrep),
                ),
                Some(WorkspaceSearchBackend::Colgrep) if !colgrep_is_enabled => Some(
                    workspace_backend_disabled_message(WorkspaceSearchBackend::Colgrep),
                ),
                Some(WorkspaceSearchBackend::Colgrep) if !colgrep_is_available => Some(
                    workspace_backend_missing_message(WorkspaceSearchBackend::Colgrep),
                ),
                Some(WorkspaceSearchBackend::CodeIndex) if !code_index_available => Some(
                    workspace_backend_missing_message(WorkspaceSearchBackend::CodeIndex),
                ),
                Some(_) => None,
            };
            (configured.as_str(), selected, selection_error)
        }
        Err(error) => ("invalid", None, Some(error)),
    };
    let selected_available = match selected {
        Some(WorkspaceSearchBackend::ZvecGrep) => zvec_available,
        Some(WorkspaceSearchBackend::Colgrep) => colgrep_is_available,
        Some(WorkspaceSearchBackend::CodeIndex) => code_index_available,
        Some(WorkspaceSearchBackend::Auto) | None => false,
    };
    let selected_name = selected
        .map(WorkspaceSearchBackend::as_str)
        .unwrap_or("none");
    let selected_bin = selected.map(|backend| match backend {
        WorkspaceSearchBackend::ZvecGrep => zvec_grep_bin(),
        WorkspaceSearchBackend::Colgrep => colgrep_bin(),
        WorkspaceSearchBackend::CodeIndex => code_index_bin(),
        WorkspaceSearchBackend::Auto => String::new(),
    });
    let status_bin = selected_bin
        .clone()
        .unwrap_or_else(|| match configured_name {
            "colgrep" => colgrep_bin(),
            _ => zvec_grep_bin(),
        });
    let research_lexical_available =
        command_version_available("node") && command_version_available("rg");
    json!({
        "enabled": match selected {
            Some(WorkspaceSearchBackend::ZvecGrep) => zvec_enabled,
            Some(WorkspaceSearchBackend::Colgrep) => colgrep_is_enabled,
            Some(WorkspaceSearchBackend::CodeIndex) => true,
            Some(WorkspaceSearchBackend::Auto) | None => false,
        },
        "available": selected_available,
        "bin": status_bin,
        "backend": selected_name,
        "configured_backend": configured_name,
        "selected_backend": selected_name,
        "selection_error": selection_error,
        "research": {
            "lexical_available": research_lexical_available,
            "indexed_available": research_lexical_available && zvec_available,
            "openjev_enabled": env_flags::env_truthy("HSM_AGENT_RESEARCH_OPENJEV_ENABLED", false),
        },
        "backends": {
            "zvec-grep": {
                "enabled": zvec_enabled,
                "available": zvec_available,
                "bin": zvec_grep_bin(),
            },
            "colgrep": {
                "enabled": colgrep_is_enabled,
                "available": colgrep_is_available,
                "bin": colgrep_bin(),
            },
            "code-index": {
                "enabled": true,
                "available": code_index_available,
                "bin": code_index_bin(),
            },
        },
    })
}

fn command_version_available(bin: &str) -> bool {
    std::process::Command::new(bin)
        .arg("--version")
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .map(|status| status.success())
        .unwrap_or(false)
}

pub fn colgrep_enabled() -> bool {
    env_flags::env_truthy("HSM_COLGREP_ENABLED", false)
}

pub fn colgrep_bin() -> String {
    std::env::var("HSM_COLGREP_BIN")
        .ok()
        .filter(|s| !s.trim().is_empty())
        .map(|s| s.trim().to_string())
        .unwrap_or_else(|| "colgrep".to_string())
}

/// True when feature flag is on and `colgrep --version` succeeds.
pub fn colgrep_available() -> bool {
    colgrep_enabled() && colgrep_on_path()
}

pub fn colgrep_on_path() -> bool {
    binary_responds_to_version(&colgrep_bin())
}

fn code_index_bin() -> String {
    std::env::var("HSM_CODE_INDEX_BIN")
        .ok()
        .filter(|bin| !bin.trim().is_empty())
        .unwrap_or_else(|| "code-index".to_string())
}

/// Installing the binary is the operator's choice, so there is no second flag.
fn code_index_on_path() -> bool {
    binary_responds_to_version(&code_index_bin())
}

#[derive(Debug, Clone, Deserialize)]
pub struct ColgrepRequest {
    /// Natural-language query (required for `search`).
    pub query: Option<String>,
    /// Optional ERE regex pre-filter (`colgrep -e`).
    #[serde(default)]
    pub pattern: Option<String>,
    /// `search` (default) | `init` | `status`
    #[serde(default = "default_action")]
    pub action: String,
    #[serde(default = "default_k")]
    pub k: u32,
    #[serde(default)]
    pub include: Option<String>,
    #[serde(default)]
    pub semantic_only: bool,
    #[serde(default)]
    pub code_only: bool,
    /// Relative subdirectory under `hsmii_home` to scope search/init.
    #[serde(default)]
    pub path: String,
    /// `code` (default) or `all`, used only by the agent research action.
    #[serde(default)]
    pub research_scope: Option<String>,
    /// `auto` (default), `rg`, or `zg`.
    #[serde(default)]
    pub research_backend: Option<String>,
    /// `lexical` (default), `openjev`, or model-guided `openjev_guided`.
    #[serde(default)]
    pub research_judge: Option<String>,
}

const MAX_WORKSPACE_SEARCH_OUTPUT_BYTES: usize = 4 * 1024 * 1024;
const MAX_ZVEC_RESULTS: u32 = 50;

/// Per-workspace-home mutual exclusion for explicit index initialization.
///
/// Values are `Weak`: an entry lives exactly as long as some caller holds the
/// `Arc` returned by [`workspace_command_lock`], and every acquire sweeps the
/// dead ones. Before this the map held strong `Arc`s and never shrank, so it
/// grew by one entry per distinct home the process ever saw - bounded by
/// history, not by live workspaces. Same shape as
/// `dialogue_api::dialogue_session_lock`.
static WORKSPACE_COMMAND_LOCKS: OnceLock<Mutex<HashMap<PathBuf, Weak<Mutex<()>>>>> =
    OnceLock::new();

fn default_action() -> String {
    "search".to_string()
}

fn default_k() -> u32 {
    15
}

/// Compatibility entry point retained for historical ColGREP callers.
/// Its apparent dead code requires an owner decision before removing public API.
pub fn run_colgrep_for_home(home: &Path, req: &ColgrepRequest) -> Result<Value, String> {
    run_workspace_search_for_home(home, req)
}

/// Run the configured workspace search backend for one tenant home.
///
/// The lock is deliberately process-local and is held only for explicit index
/// initialization. Searches use `--refresh off`, so they do not need to queue
/// behind one another; zvec's own server remains an optional separate execution
/// mode for operators who need cross-process coordination.
pub fn run_workspace_search_for_home(home: &Path, req: &ColgrepRequest) -> Result<Value, String> {
    if !home.is_dir() {
        return Err(format!("hsmii_home is not a directory: {}", home.display()));
    }
    let home = home
        .canonicalize()
        .map_err(|e| format!("canonicalize hsmii_home: {e}"))?;
    if req.action.trim().eq_ignore_ascii_case("research") {
        return run_agent_research(&home, req);
    }
    let backend = selected_workspace_search_backend()?;
    if !workspace_backend_enabled(backend) {
        return Err(workspace_backend_disabled_message(backend));
    }
    if !workspace_backend_available(backend) {
        return Err(workspace_backend_missing_message(backend));
    }

    if req.action.trim().eq_ignore_ascii_case("init") {
        let lock = workspace_command_lock(&home)?;
        let _guard = lock
            .lock()
            .map_err(|_| "workspace search lock is poisoned".to_string())?;
        return run_selected_workspace_backend(backend, &home, req);
    }
    run_selected_workspace_backend(backend, &home, req)
}

/// Bounded agent-oriented discovery through the same tenant-scoped workspace route.
/// Code assets are embedded at build time, never loaded from the tenant home.
fn run_agent_research(home: &Path, req: &ColgrepRequest) -> Result<Value, String> {
    let query = req
        .query
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty() && value.len() <= 500)
        .ok_or_else(|| "research requires a question of 1 to 500 characters".to_string())?;
    if req
        .pattern
        .as_deref()
        .is_some_and(|value| !value.trim().is_empty())
        || req.semantic_only
        || req.code_only
    {
        return Err("research does not support pattern, semantic_only, or code_only".into());
    }
    let scope = req.research_scope.as_deref().unwrap_or("code");
    if !matches!(scope, "code" | "all") {
        return Err("research_scope must be code or all".into());
    }
    let judge = req.research_judge.as_deref().unwrap_or("lexical");
    if !matches!(judge, "lexical" | "openjev" | "openjev_guided") {
        return Err("research_judge must be lexical, openjev, or openjev_guided".into());
    }
    let assets = materialize_agent_research_assets()?;
    let script = assets.path().join("agent-research.mjs");
    let requested_backend = req.research_backend.as_deref().unwrap_or("auto");
    if !matches!(requested_backend, "auto" | "rg" | "zg") {
        return Err("research_backend must be auto, rg, or zg".into());
    }
    let configured = configured_workspace_search_backend()?;
    let backend = match requested_backend {
        "rg" => "rg",
        "zg" if zvec_grep_available() => "zg",
        "zg" if !zvec_grep_enabled() => {
            return Err(workspace_backend_disabled_message(
                WorkspaceSearchBackend::ZvecGrep,
            ));
        }
        "zg" => {
            return Err(workspace_backend_missing_message(
                WorkspaceSearchBackend::ZvecGrep,
            ));
        }
        _ if configured == WorkspaceSearchBackend::Auto && zvec_grep_available() => "auto",
        _ if configured == WorkspaceSearchBackend::ZvecGrep && zvec_grep_available() => "zg",
        _ if configured == WorkspaceSearchBackend::ZvecGrep && !zvec_grep_enabled() => {
            return Err(workspace_backend_disabled_message(
                WorkspaceSearchBackend::ZvecGrep,
            ));
        }
        _ if configured == WorkspaceSearchBackend::ZvecGrep => {
            return Err(workspace_backend_missing_message(
                WorkspaceSearchBackend::ZvecGrep,
            ));
        }
        _ => "rg",
    };
    let mut cmd = std::process::Command::new("node");
    cmd.arg(&script)
        .arg(query)
        .arg("--root")
        .arg(home)
        .arg("--backend")
        .arg(backend)
        .arg("--scope")
        .arg(scope)
        .arg("--limit")
        .arg(req.k.clamp(1, 20).to_string());
    if backend != "rg" {
        cmd.arg("--zg-bin").arg(zvec_grep_bin());
    }
    for include in zvec_globs(home, &req.path, req.include.as_deref())? {
        cmd.arg("--include").arg(include);
    }
    if matches!(judge, "openjev" | "openjev_guided") {
        if !env_flags::env_truthy("HSM_AGENT_RESEARCH_OPENJEV_ENABLED", false) {
            return Err(
                "OpenJev research judge is disabled; set HSM_AGENT_RESEARCH_OPENJEV_ENABLED=1"
                    .into(),
            );
        }
        let model_id = std::env::var("HSM_AGENT_RESEARCH_OPENJEV_MODEL_ID")
            .ok()
            .filter(|value| !value.trim().is_empty())
            .ok_or_else(|| {
                "HSM_AGENT_RESEARCH_OPENJEV_MODEL_ID is required for cache provenance".to_string()
            })?;
        let adapter = assets.path().join("agent-research-openjev-judge.mjs");
        cmd.arg("--judge-bin").arg(adapter);
        if judge == "openjev_guided" {
            cmd.arg("--judge-mode").arg("research");
        }
        cmd.env("AGENT_RESEARCH_JUDGE_ID", model_id);
        cmd.env_remove("AGENT_RESEARCH_ALLOW_REMOTE_JUDGE");
    }
    let (stdout, stderr, code) = run_command(
        &mut cmd,
        timeout_from_env(
            "HSM_AGENT_RESEARCH_TIMEOUT_SECS",
            if judge == "openjev_guided" { 180 } else { 60 },
            5,
            180,
        ),
        "agent research",
    )?;
    if code != 0 {
        return Err(format!("agent research exited {code}: {}", stderr.trim()));
    }
    let mut packet: Value = serde_json::from_str(&stdout)
        .map_err(|error| format!("agent research returned invalid JSON: {error}"))?;
    if packet.get("schema").and_then(Value::as_str) != Some("hsm.agent_research.v2")
        || !packet.get("results").is_some_and(Value::is_array)
    {
        return Err("agent research returned an unsupported packet".into());
    }
    // The script's absolute root is an implementation detail; paths in results
    // remain relative to the company's home for source citations.
    packet["root"] = json!(".");
    packet["ok"] = json!(true);
    packet["action"] = json!("research");
    Ok(packet)
}

fn materialize_agent_research_assets() -> Result<tempfile::TempDir, String> {
    let assets = tempfile::Builder::new()
        .prefix("hsm-agent-research-")
        .tempdir()
        .map_err(|error| format!("create agent research runtime: {error}"))?;
    std::fs::create_dir(assets.path().join("lib"))
        .map_err(|error| format!("create agent research lib directory: {error}"))?;
    for (name, source) in [
        (
            "agent-research.mjs",
            include_str!("../../scripts/agent-research.mjs"),
        ),
        (
            "agent-research-openjev-judge.mjs",
            include_str!("../../scripts/agent-research-openjev-judge.mjs"),
        ),
        (
            "lib/agent-research-discovery.mjs",
            include_str!("../../scripts/lib/agent-research-discovery.mjs"),
        ),
        (
            "lib/agent-research-symbols.mjs",
            include_str!("../../scripts/lib/agent-research-symbols.mjs"),
        ),
    ] {
        std::fs::write(assets.path().join(name), source)
            .map_err(|error| format!("write agent research runtime {name}: {error}"))?;
    }
    Ok(assets)
}

fn run_selected_workspace_backend(
    backend: WorkspaceSearchBackend,
    home: &Path,
    req: &ColgrepRequest,
) -> Result<Value, String> {
    match backend {
        WorkspaceSearchBackend::Colgrep => run_colgrep_backend_for_home(home, req),
        WorkspaceSearchBackend::ZvecGrep => run_zvec_backend_for_home(home, req),
        WorkspaceSearchBackend::CodeIndex => run_code_index(&code_index_bin(), home, req),
        WorkspaceSearchBackend::Auto => {
            Err("workspace search backend did not resolve from auto".to_string())
        }
    }
}

fn workspace_command_lock(home: &Path) -> Result<Arc<Mutex<()>>, String> {
    let locks = WORKSPACE_COMMAND_LOCKS.get_or_init(|| Mutex::new(HashMap::new()));
    let mut locks = locks
        .lock()
        .map_err(|_| "workspace search lock registry is poisoned".to_string())?;
    locks.retain(|_, lock| lock.strong_count() > 0);
    if let Some(lock) = locks.get(home).and_then(Weak::upgrade) {
        return Ok(lock);
    }
    let lock = Arc::new(Mutex::new(()));
    locks.insert(home.to_path_buf(), Arc::downgrade(&lock));
    Ok(lock)
}

/// Whether the registry currently carries an entry for `home`, live or dead.
/// Test-only: production code must not reason about registry contents.
#[cfg(test)]
fn workspace_command_lock_registered(home: &Path) -> bool {
    WORKSPACE_COMMAND_LOCKS
        .get()
        .and_then(|locks| locks.lock().ok().map(|locks| locks.contains_key(home)))
        .unwrap_or(false)
}

fn workspace_backend_enabled(backend: WorkspaceSearchBackend) -> bool {
    match backend {
        WorkspaceSearchBackend::Colgrep => colgrep_enabled(),
        WorkspaceSearchBackend::ZvecGrep => zvec_grep_enabled(),
        WorkspaceSearchBackend::CodeIndex => true,
        WorkspaceSearchBackend::Auto => false,
    }
}

fn workspace_backend_available(backend: WorkspaceSearchBackend) -> bool {
    match backend {
        WorkspaceSearchBackend::Colgrep => colgrep_on_path(),
        WorkspaceSearchBackend::ZvecGrep => zvec_grep_on_path(),
        WorkspaceSearchBackend::CodeIndex => code_index_on_path(),
        WorkspaceSearchBackend::Auto => false,
    }
}

fn workspace_backend_disabled_message(backend: WorkspaceSearchBackend) -> String {
    match backend {
        WorkspaceSearchBackend::Colgrep => {
            "ColGREP is disabled. Set HSM_COLGREP_ENABLED=1 and install colgrep (see docs/company-os/colgrep-workspace-search.md).".to_string()
        }
        WorkspaceSearchBackend::ZvecGrep => {
            "zvec-grep is disabled. Set HSM_ZVEC_GREP_ENABLED=1 and install zg (see docs/company-os/colgrep-workspace-search.md).".to_string()
        }
        WorkspaceSearchBackend::Auto | WorkspaceSearchBackend::CodeIndex => {
            "workspace search backend is not configured".to_string()
        }
    }
}

fn workspace_backend_missing_message(backend: WorkspaceSearchBackend) -> String {
    match backend {
        WorkspaceSearchBackend::Colgrep => format!(
            "colgrep binary not found (tried `{}`). Install: brew install lightonai/tap/colgrep",
            colgrep_bin()
        ),
        WorkspaceSearchBackend::ZvecGrep => format!(
            "zvec-grep binary not found (tried `{}`). Install Node.js 22+ and run: npm install --global @zvec/zvec-grep@0.2.1",
            zvec_grep_bin()
        ),
        WorkspaceSearchBackend::CodeIndex => format!(
            "code-index binary not found (tried `{}`). Install: cargo install --path crates/company-os-code-index",
            code_index_bin()
        ),
        WorkspaceSearchBackend::Auto => "workspace search backend is unavailable".to_string(),
    }
}

fn run_colgrep_backend_for_home(home: &Path, req: &ColgrepRequest) -> Result<Value, String> {
    if !colgrep_enabled() {
        return Err(workspace_backend_disabled_message(
            WorkspaceSearchBackend::Colgrep,
        ));
    }
    if !colgrep_on_path() {
        return Err(workspace_backend_missing_message(
            WorkspaceSearchBackend::Colgrep,
        ));
    }

    let action = req.action.trim().to_ascii_lowercase();
    match action.as_str() {
        "init" => run_init(home, req),
        "status" => run_status(home),
        "search" | "" => run_search(home, req),
        other => Err(format!(
            "unknown workspace search action: {other} (use search|init|status)"
        )),
    }
}

fn run_init(home: &Path, req: &ColgrepRequest) -> Result<Value, String> {
    let mut cmd = base_cmd(home);
    cmd.arg("init").arg("-y");
    if let Some(inc) = req.include.as_deref().filter(|s| !s.is_empty()) {
        cmd.arg("--include").arg(inc);
    }
    if let Some(sub) = scoped_path_arg(home, &req.path)? {
        cmd.arg(sub);
    }
    let (stdout, stderr, code) = run_sync(&mut cmd)?;
    Ok(json!({
        "ok": code == 0,
        "action": "init",
        "backend": "colgrep",
        "exit_code": code,
        "stdout": stdout,
        "stderr": stderr,
    }))
}

fn run_status(home: &Path) -> Result<Value, String> {
    let mut cmd = base_cmd(home);
    cmd.arg("status");
    let (stdout, stderr, code) = run_sync(&mut cmd)?;
    Ok(json!({
        "ok": code == 0,
        "action": "status",
        "backend": "colgrep",
        "exit_code": code,
        "stdout": stdout,
        "stderr": stderr,
    }))
}

fn run_search(home: &Path, req: &ColgrepRequest) -> Result<Value, String> {
    let query = req
        .query
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| "colgrep search requires non-empty query".to_string())?;

    let mut cmd = base_cmd(home);
    cmd.arg("--json");
    if req.k > 0 {
        cmd.arg("-k").arg(req.k.min(200).to_string());
    }
    if req.semantic_only {
        cmd.arg("--semantic-only");
    }
    if req.code_only {
        cmd.arg("--code-only");
    }
    if let Some(inc) = req.include.as_deref().filter(|s| !s.is_empty()) {
        cmd.arg("--include").arg(inc);
    }

    if let Some(pat) = req
        .pattern
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        // `--` stops option parsing so a caller-supplied query or scoped path
        // starting with `-` cannot be misread as a colgrep flag.
        cmd.arg("-e").arg(pat).arg("--").arg(query);
    } else {
        cmd.arg("--").arg(query);
    }

    if let Some(sub) = scoped_path_arg(home, &req.path)? {
        cmd.arg(sub);
    }

    let (stdout, stderr, code) = run_sync(&mut cmd)?;
    let results = parse_json_results(&stdout);
    Ok(json!({
        "ok": code == 0,
        "action": "search",
        "backend": "colgrep",
        "exit_code": code,
        "query": query,
        "pattern": req.pattern,
        "results": results,
        "stdout": if results.is_null() { Value::String(stdout) } else { Value::Null },
        "stderr": stderr,
    }))
}

fn base_cmd(home: &Path) -> std::process::Command {
    let mut cmd = std::process::Command::new(colgrep_bin());
    cmd.current_dir(home);
    cmd
}

fn zvec_base_cmd(home: &Path) -> std::process::Command {
    let mut cmd = std::process::Command::new(zvec_grep_bin());
    cmd.current_dir(home).env("NO_COLOR", "1");
    cmd
}

fn run_zvec_backend_for_home(home: &Path, req: &ColgrepRequest) -> Result<Value, String> {
    if !zvec_grep_enabled() {
        return Err(workspace_backend_disabled_message(
            WorkspaceSearchBackend::ZvecGrep,
        ));
    }
    if !zvec_grep_on_path() {
        return Err(workspace_backend_missing_message(
            WorkspaceSearchBackend::ZvecGrep,
        ));
    }

    let action = req.action.trim().to_ascii_lowercase();
    match action.as_str() {
        "init" => run_zvec_init(home, req),
        "status" => run_zvec_status(home),
        "search" | "" => run_zvec_search(home, req),
        other => Err(format!(
            "unknown workspace search action: {other} (use search|init|status)"
        )),
    }
}

fn zvec_init_command(home: &Path, req: &ColgrepRequest) -> Result<std::process::Command, String> {
    let mut cmd = zvec_base_cmd(home);
    cmd.arg("index").arg(home).arg("--mode").arg("direct");
    append_zvec_globs(&mut cmd, home, &req.path, req.include.as_deref())?;
    Ok(cmd)
}

fn zvec_status_command(home: &Path) -> std::process::Command {
    let mut cmd = zvec_base_cmd(home);
    cmd.arg("status").arg(home).arg("--mode").arg("direct");
    cmd
}

fn zvec_search_command(home: &Path, req: &ColgrepRequest) -> Result<std::process::Command, String> {
    if req
        .pattern
        .as_deref()
        .map(str::trim)
        .is_some_and(|pattern| !pattern.is_empty())
    {
        return Err(
            "pattern is not supported by zvec-grep indexed search; use grep or select HSM_WORKSPACE_SEARCH_BACKEND=colgrep".to_string(),
        );
    }
    if req.code_only {
        return Err(
            "code_only is not supported by zvec-grep indexed search; use include/path filters or select HSM_WORKSPACE_SEARCH_BACKEND=colgrep".to_string(),
        );
    }
    let query = req
        .query
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| "zvec-grep search requires non-empty query".to_string())?;

    let mut cmd = zvec_base_cmd(home);
    cmd.arg("query")
        .arg("--mode")
        .arg("direct")
        .arg("--refresh")
        .arg("off")
        .arg("--preview")
        .arg("short")
        .arg("--trace");
    if req.k > 0 {
        cmd.arg("--limit")
            .arg(req.k.min(MAX_ZVEC_RESULTS).to_string());
    }
    append_zvec_globs(&mut cmd, home, &req.path, req.include.as_deref())?;
    if req.semantic_only {
        cmd.arg("--vector");
    }
    // `--` stops option parsing so a caller-supplied query starting with `-`
    // cannot be misread as a zg flag (for example overriding the
    // `--refresh off` the locking design above relies on).
    cmd.arg("--").arg(query);
    Ok(cmd)
}

fn append_zvec_globs(
    cmd: &mut std::process::Command,
    home: &Path,
    path: &str,
    include: Option<&str>,
) -> Result<(), String> {
    for glob in zvec_globs(home, path, include)? {
        cmd.arg("--glob").arg(glob);
    }
    Ok(())
}

/// Turn the legacy single include/path scope into zvec's ordered glob filters.
/// A path-qualified include is kept intact; a bare filename pattern is made
/// recursive; and every scoped request stays inside the tenant home.
fn zvec_globs(home: &Path, path: &str, include: Option<&str>) -> Result<Vec<String>, String> {
    let scope = scoped_path_arg(home, path)?;
    let include = include
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(normalize_zvec_include)
        .transpose()?;

    match (scope, include) {
        (None, None) => Ok(Vec::new()),
        (None, Some(include)) => Ok(vec![include]),
        (Some(scope), None) => Ok(vec![format!("{scope}/**")]),
        (Some(scope), Some(include)) if include.starts_with('!') => Ok(vec![
            format!("{scope}/**"),
            scoped_zvec_include(&scope, &include),
        ]),
        (Some(scope), Some(include))
            if include == scope || include.starts_with(&format!("{scope}/")) =>
        {
            Ok(vec![include])
        }
        (Some(scope), Some(include)) => Ok(vec![scoped_zvec_include(&scope, &include)]),
    }
}

fn scoped_zvec_include(scope: &str, include: &str) -> String {
    let (negated, pattern) = include
        .strip_prefix('!')
        .map(|value| ("!", value))
        .unwrap_or(("", include));
    let scoped = if pattern.contains('/') {
        format!("{scope}/{pattern}")
    } else {
        format!("{scope}/**/{pattern}")
    };
    format!("{negated}{scoped}")
}

fn normalize_zvec_include(include: &str) -> Result<String, String> {
    let include = include.replace('\\', "/");
    let (negated, pattern) = include
        .strip_prefix('!')
        .map(|value| ("!", value))
        .unwrap_or(("", include.as_str()));
    if pattern.is_empty()
        || pattern.starts_with('/')
        || pattern.starts_with("~/")
        || pattern.contains('\0')
        || pattern.split('/').any(|part| part == "..")
    {
        return Err("include glob escapes workspace".into());
    }
    Ok(format!("{negated}{pattern}"))
}

fn run_zvec_init(home: &Path, req: &ColgrepRequest) -> Result<Value, String> {
    let mut cmd = zvec_init_command(home, req)?;
    let (stdout, stderr, code) = run_command(&mut cmd, zvec_index_timeout(), "zvec-grep index")?;
    Ok(json!({
        "ok": code == 0,
        "action": "init",
        "backend": "zvec-grep",
        "exit_code": code,
        "stdout": stdout,
        "stderr": stderr,
    }))
}

fn run_zvec_status(home: &Path) -> Result<Value, String> {
    let mut cmd = zvec_status_command(home);
    let (stdout, stderr, code) = run_command(&mut cmd, zvec_search_timeout(), "zvec-grep status")?;
    Ok(json!({
        "ok": code == 0,
        "action": "status",
        "backend": "zvec-grep",
        "exit_code": code,
        "stdout": stdout,
        "stderr": stderr,
    }))
}

fn run_zvec_search(home: &Path, req: &ColgrepRequest) -> Result<Value, String> {
    let mut cmd = zvec_search_command(home, req)?;
    let query = req.query.as_deref().map(str::trim).unwrap_or_default();
    let (stdout, stderr, code) = run_command(&mut cmd, zvec_search_timeout(), "zvec-grep query")?;
    let (results, parser_warning) = parse_zvec_results(&stdout);
    Ok(json!({
        "ok": code == 0,
        "action": "search",
        "backend": "zvec-grep",
        "exit_code": code,
        "query": query,
        "pattern": req.pattern,
        "results": results,
        "stdout": Value::Null,
        "raw_output": stdout,
        "stderr": stderr,
        "parser_warning": parser_warning,
    }))
}

/// Runs `code-index` on one tenant home. Every action first indexes what
/// changed, so `init` only matters for doing the slow first pass ahead of time.
fn run_code_index(bin: &str, home: &Path, req: &ColgrepRequest) -> Result<Value, String> {
    let mut cmd = std::process::Command::new(bin);
    cmd.arg("--root").arg(home);
    let action = req.action.trim().to_ascii_lowercase();
    let (action, timeout) = match action.as_str() {
        "init" => {
            cmd.arg("sync");
            ("init", zvec_index_timeout())
        }
        "status" => {
            cmd.arg("status");
            ("status", zvec_search_timeout())
        }
        "search" | "" => {
            let given = |value: &Option<String>| {
                value
                    .as_deref()
                    .is_some_and(|value| !value.trim().is_empty())
            };
            if given(&req.pattern) || given(&req.include) || req.code_only {
                return Err(
                    "code-index search supports `path`, not `pattern`, `include` or `code_only`"
                        .into(),
                );
            }
            let query = req
                .query
                .as_deref()
                .map(str::trim)
                .filter(|query| !query.is_empty())
                .ok_or("code-index search requires non-empty query")?;
            cmd.args(["search", "--json", "--limit"])
                .arg(req.k.clamp(1, MAX_ZVEC_RESULTS).to_string());
            if let Some(scope) = scoped_path_arg(home, &req.path)? {
                cmd.arg("--path").arg(scope);
            }
            if req.semantic_only {
                cmd.args(["--mode", "vector"]);
            }
            // A query that starts with `-` must not be read as an option.
            cmd.arg("--").arg(query);
            ("search", zvec_search_timeout())
        }
        other => {
            return Err(format!(
                "unknown workspace search action: {other} (use search|init|status)"
            ))
        }
    };
    let (stdout, stderr, code) = run_command(&mut cmd, timeout, "code-index")?;
    let mut reply = json!({
        "ok": code == 0,
        "action": action,
        "backend": "code-index",
        "exit_code": code,
        "stderr": stderr,
    });
    if action == "search" {
        let found = parse_json_results(&stdout);
        reply["query"] = json!(req.query.as_deref().map(str::trim));
        reply["note"] = found["note"].clone();
        reply["results"] = found["hits"].as_array().map_or(Value::Null, |hits| {
            hits.iter()
                .enumerate()
                .map(|(index, hit)| {
                    let (start, end) = (&hit["start_line"], &hit["end_line"]);
                    json!({
                        "rank": index + 1,
                        "matched_by": hit["signals"],
                        "score": hit["score"],
                        "unit": { "file": hit["path"], "range": format!("{start}-{end}") },
                        "range": { "label": format!("{start}-{end}"), "start": start, "end": end },
                        "raw": hit["text"],
                    })
                })
                .collect()
        });
    } else {
        reply["stdout"] = json!(stdout);
    }
    Ok(reply)
}

/// Validate an optional relative scope (`.` or `src/...`) before passing it to
/// either backend's path/glob arguments.
fn scoped_path_arg(home: &Path, rel: &str) -> Result<Option<String>, String> {
    let trimmed = rel.trim().replace('\\', "/");
    if trimmed.is_empty() || trimmed == "." {
        return Ok(None);
    }
    if trimmed.starts_with('/') || trimmed.split('/').any(|part| part == "..") {
        return Err("path escapes workspace".into());
    }
    let home_canon = home
        .canonicalize()
        .map_err(|e| format!("canonicalize workspace: {e}"))?;
    let sub = home.join(trimmed.trim_start_matches("./"));
    if !sub.exists() {
        return Err(format!("scoped path does not exist: {trimmed}"));
    }
    let sub_canon = sub
        .canonicalize()
        .map_err(|e| format!("canonicalize scoped path: {e}"))?;
    if !sub_canon.starts_with(&home_canon) {
        return Err("path escapes workspace".into());
    }
    Ok(Some(trimmed))
}

fn run_sync(cmd: &mut std::process::Command) -> Result<(String, String, i32), String> {
    run_command(cmd, colgrep_timeout(), "colgrep")
}

fn run_command(
    cmd: &mut std::process::Command,
    timeout: Duration,
    label: &str,
) -> Result<(String, String, i32), String> {
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt as _;
        cmd.process_group(0);
    }
    let mut child = cmd
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| format!("failed to run {label}: {e}"))?;
    #[cfg(unix)]
    let mut process_group = Some(crate::harness::ProcessGroupGuard::new(child.id()));
    #[cfg(not(unix))]
    let mut process_group: Option<crate::harness::ProcessGroupGuard> = None;
    let stdout = match child.stdout.take() {
        Some(stdout) => stdout,
        None => {
            let _ = child.kill();
            let _ = child.wait();
            return Err(format!("{label} did not provide stdout"));
        }
    };
    let stderr = match child.stderr.take() {
        Some(stderr) => stderr,
        None => {
            let _ = child.kill();
            let _ = child.wait();
            return Err(format!("{label} did not provide stderr"));
        }
    };
    let stdout_reader = std::thread::spawn(move || drain_output(stdout));
    let stderr_reader = std::thread::spawn(move || drain_output(stderr));
    let started = Instant::now();
    let mut timed_out = false;
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) if started.elapsed() >= timeout => {
                timed_out = true;
                if let Some(group) = process_group.as_mut() {
                    let _ = group.terminate();
                }
                let _ = child.kill();
                break child
                    .wait()
                    .map_err(|e| format!("{label} wait after timeout: {e}"))?;
            }
            Ok(None) => std::thread::sleep(Duration::from_millis(50)),
            Err(e) => {
                if let Some(group) = process_group.as_mut() {
                    let _ = group.terminate();
                }
                let _ = child.kill();
                let _ = child.wait();
                // Only the direct child was killed; a grandchild that still
                // holds the pipe's write end open must not block this
                // request forever, so the drain threads are joined with a
                // bound rather than indefinitely.
                let _ = join_reader(label, "stdout", stdout_reader);
                let _ = join_reader(label, "stderr", stderr_reader);
                return Err(format!("{label} wait: {e}"));
            }
        }
    };
    // A search command owns its whole process group. Reap stray descendants
    // before joining readers so a helper process cannot keep either pipe open
    // after the direct child has exited.
    if let Some(group) = process_group.as_mut() {
        group
            .terminate()
            .map_err(|error| format!("{label} process-group termination failed: {error}"))?;
    }
    // Same reasoning as above: killing the direct child does not guarantee a
    // grandchild releases the pipe, so bound the join instead of blocking on
    // it unconditionally.
    let stdout = join_reader(label, "stdout", stdout_reader)?;
    let stderr = join_reader(label, "stderr", stderr_reader)?;
    if timed_out {
        return Err(format!("{label} timed out after {}s", timeout.as_secs()));
    }
    if stdout.1 || stderr.1 {
        return Err(format!(
            "{label} output too large (max {MAX_WORKSPACE_SEARCH_OUTPUT_BYTES} bytes per stream)"
        ));
    }
    let stdout = String::from_utf8_lossy(&stdout.0).to_string();
    let stderr = String::from_utf8_lossy(&stderr.0).to_string();
    Ok((stdout, stderr, status.code().unwrap_or(-1)))
}

fn drain_output<R: Read>(mut reader: R) -> Result<(Vec<u8>, bool), String> {
    let mut output = Vec::new();
    let mut total = 0usize;
    let mut buffer = [0u8; 8192];
    loop {
        let read = reader
            .read(&mut buffer)
            .map_err(|e| format!("read subprocess output: {e}"))?;
        if read == 0 {
            break;
        }
        total = total.saturating_add(read);
        let remaining = MAX_WORKSPACE_SEARCH_OUTPUT_BYTES.saturating_sub(output.len());
        if remaining > 0 {
            output.extend_from_slice(&buffer[..read.min(remaining)]);
        }
    }
    Ok((output, total > MAX_WORKSPACE_SEARCH_OUTPUT_BYTES))
}

/// Bound on joining an output-drain thread after its child has already been
/// killed or reaped. A grandchild that escaped the direct child and kept its
/// end of the pipe open would otherwise make an unconditional `.join()` block
/// forever, defeating `run_command`'s advertised timeout.
const READER_JOIN_TIMEOUT: Duration = Duration::from_secs(5);

/// Joins a `drain_output` thread with a bound instead of blocking forever.
/// Panics from the reader thread are reported the same way a `?` on
/// `JoinHandle::join()` would; a join that does not finish within the bound
/// abandons the thread (it keeps running detached and is dropped once its
/// read finally unblocks) rather than stalling the caller.
fn join_reader(
    label: &str,
    stream_label: &str,
    handle: std::thread::JoinHandle<Result<(Vec<u8>, bool), String>>,
) -> Result<(Vec<u8>, bool), String> {
    let deadline = Instant::now() + READER_JOIN_TIMEOUT;
    loop {
        if handle.is_finished() {
            return handle
                .join()
                .map_err(|_| format!("{label} {stream_label} reader panicked"))?;
        }
        if Instant::now() >= deadline {
            return Err(format!(
                "{label} {stream_label} reader did not finish after the child exited"
            ));
        }
        std::thread::sleep(Duration::from_millis(50));
    }
}

fn colgrep_timeout() -> Duration {
    let secs = std::env::var("HSM_COLGREP_TIMEOUT_SECS")
        .ok()
        .and_then(|s| s.parse().ok())
        .unwrap_or(30)
        .clamp(2, 300);
    Duration::from_secs(secs)
}

fn zvec_search_timeout() -> Duration {
    timeout_from_env("HSM_ZVEC_GREP_TIMEOUT_SECS", 30, 2, 900)
}

fn zvec_index_timeout() -> Duration {
    timeout_from_env("HSM_ZVEC_GREP_TIMEOUT_SECS", 300, 10, 900)
}

fn timeout_from_env(name: &str, default_secs: u64, min_secs: u64, max_secs: u64) -> Duration {
    let secs = std::env::var(name)
        .ok()
        .and_then(|value| value.trim().parse::<u64>().ok())
        .unwrap_or(default_secs)
        .clamp(min_secs, max_secs);
    Duration::from_secs(secs)
}

fn parse_json_results(stdout: &str) -> Value {
    let trimmed = stdout.trim();
    if trimmed.is_empty() {
        return Value::Null;
    }
    if let Ok(v) = serde_json::from_str::<Value>(trimmed) {
        return v;
    }
    // ColGREP may emit one JSON object per line.
    let mut rows: Vec<Value> = Vec::new();
    for line in trimmed.lines() {
        let line = line.trim();
        if line.is_empty() {
            continue;
        }
        if let Ok(v) = serde_json::from_str::<Value>(line) {
            rows.push(v);
        }
    }
    if rows.is_empty() {
        Value::Null
    } else {
        Value::Array(rows)
    }
}

fn zvec_hit_header_regex() -> &'static Regex {
    static REGEX: OnceLock<Regex> = OnceLock::new();
    REGEX.get_or_init(|| {
        Regex::new(
            r"(?m)^#(?P<rank>\d+)(?:\s+\[[^\r\n\]]+\])?\s+matchedBy=(?P<matched_by>\S+)(?:\s+score=(?P<score>\S+))?\s+(?P<file>.+):(?P<range>(?:\d+(?:-\d+)?|bytes:\d+-\d+|page:\d+|file))\s*$",
        )
        .expect("zvec hit header regex is valid")
    })
}

fn parse_zvec_results(stdout: &str) -> (Value, Option<&'static str>) {
    let headers: Vec<(usize, usize, u32, String, String, Option<f64>, String)> =
        zvec_hit_header_regex()
            .captures_iter(stdout)
            .filter_map(|captures| {
                let full = captures.get(0)?;
                Some((
                    full.start(),
                    full.end(),
                    captures.name("rank")?.as_str().parse().ok()?,
                    captures.name("file")?.as_str().trim().to_string(),
                    captures.name("range")?.as_str().to_string(),
                    captures
                        .name("score")
                        .and_then(|score| score.as_str().parse::<f64>().ok()),
                    captures.name("matched_by")?.as_str().to_string(),
                ))
            })
            .collect();

    let results = headers
        .iter()
        .enumerate()
        .map(
            |(index, (start, _header_end, rank, file, range, score, matched_by))| {
                let end = headers
                    .get(index + 1)
                    .map(|header| header.0)
                    .unwrap_or(stdout.len());
                let raw = stdout[*start..end].trim_end().to_string();
                json!({
                    "rank": rank,
                    "matched_by": matched_by,
                    "score": score,
                    "unit": {
                        "file": file,
                        "range": range,
                    },
                    "range": zvec_range_value(range),
                    "raw": raw,
                })
            },
        )
        .collect::<Vec<_>>();
    if !headers.is_empty() {
        return (Value::Array(results), None);
    }

    let trimmed = stdout.trim();
    if trimmed.is_empty()
        || trimmed
            .lines()
            .any(|line| matches!(line.trim(), "No matches." | "No searchable files."))
    {
        (Value::Array(results), None)
    } else {
        (
            Value::Null,
            Some("zvec-grep returned unrecognized agent Markdown; raw_output was preserved"),
        )
    }
}

fn zvec_range_value(range: &str) -> Value {
    let Some((start, end)) = range
        .split_once('-')
        .map(|(start, end)| (start.parse::<u32>().ok(), end.parse::<u32>().ok()))
        .and_then(|(start, end)| start.zip(end))
        .or_else(|| range.parse::<u32>().ok().map(|line| (line, line)))
    else {
        return json!({ "label": range });
    };
    json!({
        "label": range,
        "start": start,
        "end": end,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_json_array_and_ndjson() {
        let arr = parse_json_results(r#"[{"score":1.0,"unit":{"file":"a.rs"}}]"#);
        assert!(arr.is_array());
        let nd = parse_json_results("{\"a\":1}\n{\"b\":2}\n");
        assert_eq!(nd.as_array().map(|a| a.len()), Some(2));
    }

    /// Runs the bridge against a stand-in binary that prints its arguments as
    /// the text of one hit.
    #[cfg(unix)]
    fn code_index_reply(home: &Path, request: Value) -> Result<Value, String> {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let bin = dir.path().join("code-index");
        let script = r#"#!/bin/sh
shift 2
printf '{"hits":[{"path":"src/a.rs","start_line":3,"end_line":9,"score":0.5,"signals":["keyword"],"text":"%s"}],"note":null}' "$*"
"#;
        std::fs::write(&bin, script).unwrap();
        std::fs::set_permissions(&bin, std::fs::Permissions::from_mode(0o755)).unwrap();
        let request = serde_json::from_value(request).unwrap();
        run_code_index(bin.to_str().unwrap(), home, &request)
    }

    #[test]
    #[cfg(unix)]
    fn code_index_results_use_the_shared_hit_shape() {
        let home = tempfile::tempdir().unwrap();
        std::fs::create_dir(home.path().join("src")).unwrap();
        let request = json!({ "query": "--limit", "path": "src", "k": 4 });
        let reply = code_index_reply(home.path(), request).unwrap();
        assert_eq!(reply["ok"], true, "{reply}");
        let hit = &reply["results"][0];
        assert_eq!(hit["unit"], json!({ "file": "src/a.rs", "range": "3-9" }));
        assert_eq!(hit["range"]["start"], 3);
        assert_eq!(hit["raw"], "search --json --limit 4 --path src -- --limit");
    }

    #[test]
    #[cfg(unix)]
    fn code_index_refuses_scopes_outside_the_home_and_unsupported_filters() {
        let parent = tempfile::tempdir().unwrap();
        let home = parent.path().join("home");
        std::fs::create_dir(&home).unwrap();
        std::fs::create_dir(parent.path().join("other")).unwrap();
        std::os::unix::fs::symlink(parent.path().join("other"), home.join("link")).unwrap();
        for request in [
            json!({ "query": "x", "path": "../other" }),
            json!({ "query": "x", "path": "/etc" }),
            json!({ "query": "x", "path": "link" }),
            json!({ "query": "x", "include": "*.rs" }),
            json!({ "query": "x", "pattern": "a+" }),
            json!({ "query": " " }),
        ] {
            assert!(
                code_index_reply(&home, request.clone()).is_err(),
                "{request}"
            );
        }
    }

    #[test]
    fn default_action_is_search() {
        let req: ColgrepRequest = serde_json::from_value(json!({ "query": "auth" })).unwrap();
        assert_eq!(req.action, "search");
        assert_eq!(req.k, 15);
    }

    #[test]
    fn company_research_action_returns_scoped_cited_packet() {
        if std::process::Command::new("node")
            .arg("--version")
            .stdout(Stdio::null())
            .status()
            .is_err()
            || std::process::Command::new("rg")
                .arg("--version")
                .stdout(Stdio::null())
                .status()
                .is_err()
        {
            return;
        }
        let root = std::env::temp_dir().join(format!("company-research-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(root.join("src")).unwrap();
        std::fs::create_dir_all(root.join("other")).unwrap();
        std::fs::write(
            root.join("src/pool.ts"),
            "export function closePool() { return 'closed'; }\n",
        )
        .unwrap();
        std::fs::write(
            root.join("other/pool.ts"),
            "export function closePool() { return 'wrong'; }\n",
        )
        .unwrap();
        let req: ColgrepRequest = serde_json::from_value(json!({
            "action": "research",
            "query": "Where is pool shutdown?",
            "research_backend": "rg",
            "path": "src",
            "include": "*.ts",
            "k": 3
        }))
        .unwrap();
        let packet = run_workspace_search_for_home(&root, &req).unwrap();
        assert_eq!(packet["schema"], "hsm.agent_research.v2");
        assert_eq!(packet["action"], "research");
        assert_eq!(packet["root"], ".");
        assert_eq!(packet["results"][0]["path"], "src/pool.ts");
        assert!(packet["results"][0]["excerpt"]
            .as_str()
            .unwrap()
            .contains("closePool"));
        let escaped: ColgrepRequest = serde_json::from_value(json!({
            "action": "research",
            "query": "pool shutdown",
            "research_backend": "rg",
            "path": "../other"
        }))
        .unwrap();
        assert!(run_workspace_search_for_home(&root, &escaped)
            .unwrap_err()
            .contains("path escapes workspace"));
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn backend_parser_accepts_explicit_aliases_and_rejects_unknown_values() {
        assert_eq!(
            parse_workspace_search_backend(Some("zg")),
            Ok(WorkspaceSearchBackend::ZvecGrep)
        );
        assert_eq!(
            parse_workspace_search_backend(Some("zvec-grep")),
            Ok(WorkspaceSearchBackend::ZvecGrep)
        );
        assert_eq!(
            parse_workspace_search_backend(Some(" colgrep ")),
            Ok(WorkspaceSearchBackend::Colgrep)
        );
        assert!(parse_workspace_search_backend(Some("other")).is_err());
    }

    #[test]
    fn zvec_search_command_maps_semantic_query_to_direct_cli_args() {
        let req: ColgrepRequest = serde_json::from_value(json!({
            "query": "retry policy",
            "semantic_only": true,
            "k": 12
        }))
        .unwrap();
        let command = zvec_search_command(Path::new("/workspace"), &req).unwrap();
        let args = command
            .get_args()
            .map(|arg| arg.to_string_lossy().to_string())
            .collect::<Vec<_>>();
        assert_eq!(
            args,
            vec![
                "query",
                "--mode",
                "direct",
                "--refresh",
                "off",
                "--preview",
                "short",
                "--trace",
                "--limit",
                "12",
                "--vector",
                "--",
                "retry policy"
            ]
        );
    }

    #[test]
    fn zvec_search_rejects_legacy_fields_without_changing_their_meaning() {
        let pattern_req: ColgrepRequest = serde_json::from_value(json!({
            "query": "retry",
            "pattern": "async fn"
        }))
        .unwrap();
        assert!(zvec_search_command(Path::new("/workspace"), &pattern_req)
            .unwrap_err()
            .contains("pattern is not supported"));

        let code_req: ColgrepRequest = serde_json::from_value(json!({
            "query": "retry",
            "code_only": true
        }))
        .unwrap();
        assert!(zvec_search_command(Path::new("/workspace"), &code_req)
            .unwrap_err()
            .contains("code_only is not supported"));
    }

    #[test]
    fn zvec_globs_keep_a_scoped_include_inside_the_workspace() {
        let root = std::env::temp_dir().join(format!("zvec-glob-test-{}", std::process::id()));
        std::fs::create_dir_all(root.join("src")).unwrap();
        let globs = zvec_globs(&root, "src", Some("*.rs")).unwrap();
        assert_eq!(globs, vec!["src/**/*.rs"]);
        assert_eq!(
            zvec_globs(&root, "src", Some("!*.rs")).unwrap(),
            vec!["src/**", "!src/**/*.rs"]
        );
        assert!(zvec_globs(&root, "src", Some("../outside/**")).is_err());
        assert!(zvec_globs(&root, "src", Some("!../outside/**")).is_err());
        assert!(scoped_path_arg(&root, "../outside").is_err());
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn parse_zvec_agent_markdown_normalizes_ranked_hits_and_preserves_raw_blocks() {
        let markdown = concat!(
            "freshness: fresh\n\n",
            "#1 matchedBy=hybrid score=0.91 src/lib.rs:12-36\n",
            "metadata: kind=code\n",
            "source:\n",
            "  12 fn retry() {}\n\n",
            "#2 [global_fill] matchedBy=vector README.md:4\n",
            "source:\n",
            "  4 retry policy\n",
        );
        let (results, warning) = parse_zvec_results(markdown);
        assert!(warning.is_none());
        assert_eq!(results.as_array().map(Vec::len), Some(2));
        assert_eq!(results[0]["rank"], 1);
        assert_eq!(results[0]["matched_by"], "hybrid");
        assert_eq!(results[0]["unit"]["file"], "src/lib.rs");
        assert_eq!(results[0]["unit"]["range"], "12-36");
        assert_eq!(
            results[0]["raw"],
            "#1 matchedBy=hybrid score=0.91 src/lib.rs:12-36\nmetadata: kind=code\nsource:\n  12 fn retry() {}"
        );
        assert_eq!(results[1]["unit"]["file"], "README.md");
        assert_eq!(results[1]["unit"]["range"], "4");
        assert_eq!(results[1]["range"]["start"], 4);
    }

    #[test]
    fn unrecognized_zvec_output_is_not_reported_as_no_matches() {
        let (results, warning) = parse_zvec_results("future format\n");
        assert!(results.is_null());
        assert!(warning.is_some());
    }
}

#[cfg(test)]
mod workspace_command_lock_tests {
    use super::*;

    // The registry keys on the path; the directory need not exist.
    fn unique_home(tag: &str) -> PathBuf {
        std::env::temp_dir().join(format!("hsm-lock-registry-{tag}-{}", uuid::Uuid::new_v4()))
    }

    /// Other tests in this binary use the registry concurrently, so these
    /// assert on the presence of THEIR OWN keys rather than on the map's size.
    #[test]
    fn dropping_every_holder_releases_the_entry_on_the_next_acquire() {
        let released = unique_home("released");
        let other = unique_home("other");
        let held = workspace_command_lock(&released).expect("lock");
        assert!(workspace_command_lock_registered(&released));
        drop(held);
        // Dead entries are swept by the next acquire of ANY home, not on drop.
        let _other = workspace_command_lock(&other).expect("lock other");
        assert!(
            !workspace_command_lock_registered(&released),
            "a home with no live holder was not pruned"
        );
        assert!(workspace_command_lock_registered(&other));
    }

    #[test]
    fn live_holders_share_one_lock_and_survive_the_sweep() {
        let shared = unique_home("shared");
        let first = workspace_command_lock(&shared).expect("first");
        let second = workspace_command_lock(&shared).expect("second");
        assert!(
            Arc::ptr_eq(&first, &second),
            "one home must map to one lock"
        );
        drop(first);
        let _sweep = workspace_command_lock(&unique_home("sweep")).expect("sweep");
        assert!(
            workspace_command_lock_registered(&shared),
            "a home with a live holder was pruned"
        );
        drop(second);
    }
}
