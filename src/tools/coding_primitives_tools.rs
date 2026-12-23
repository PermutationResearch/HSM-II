use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::collections::HashMap;
use std::fs::OpenOptions;
use std::io;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;
use tokio::process::Child;

use super::{Tool, ToolOutput};

fn string_param<'a>(params: &'a Value, key: &str) -> Option<&'a str> {
    params
        .get(key)
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
}

fn string_array_param(params: &Value, key: &str) -> Vec<String> {
    params
        .get(key)
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .collect()
}

fn sha256_hex(bytes: &[u8]) -> String {
    let digest = Sha256::digest(bytes);
    digest.iter().map(|b| format!("{b:02x}")).collect()
}

fn with_edit_path_lock<T>(
    path: &Path,
    apply: impl FnOnce() -> Result<T, String>,
) -> Result<T, String> {
    #[cfg(unix)]
    {
        use std::os::fd::AsRawFd;
        use std::os::unix::ffi::OsStrExt;
        use std::os::unix::fs::OpenOptionsExt;

        let parent = path
            .parent()
            .ok_or_else(|| "edit path has no parent directory".to_string())?;
        let path_key = sha256_hex(path.as_os_str().as_bytes());
        let lock_path = parent.join(format!(".hsm-edit-{path_key}.lock"));
        let lock_file = OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .mode(0o600)
            .custom_flags(libc::O_CLOEXEC | libc::O_NOFOLLOW)
            .open(&lock_path)
            .map_err(|error| format!("failed to open edit lock: {error}"))?;
        // Fail fast instead of blocking a runtime worker indefinitely. flock is
        // advisory; cooperating edit_resolve_apply processes serialize here.
        let lock_result =
            unsafe { libc::flock(lock_file.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) };
        if lock_result != 0 {
            let error = io::Error::last_os_error();
            return Err(if error.kind() == io::ErrorKind::WouldBlock {
                "another hash-anchored edit is applying to this path".to_string()
            } else {
                format!("failed to acquire edit lock: {error}")
            });
        }
        let result = apply();
        unsafe {
            libc::flock(lock_file.as_raw_fd(), libc::LOCK_UN);
        }
        result
    }

    #[cfg(not(unix))]
    {
        static EDIT_LOCK: OnceLock<Mutex<()>> = OnceLock::new();
        let lock = EDIT_LOCK.get_or_init(|| Mutex::new(()));
        let _guard = lock
            .lock()
            .map_err(|_| "edit lock is poisoned".to_string())?;
        apply()
    }
}

fn apply_hash_anchored_edit(
    path: &Path,
    expected_sha256: &str,
    old_text: &str,
    new_text: &str,
) -> Result<(String, String), String> {
    with_edit_path_lock(path, || {
        let content = std::fs::read_to_string(path)
            .map_err(|err| format!("failed to read {}: {err}", path.display()))?;
        let current_sha256 = sha256_hex(content.as_bytes());
        if current_sha256 != expected_sha256 {
            return Err(format!(
                "stale edit anchor: expected {expected_sha256}, current {current_sha256}"
            ));
        }
        if !content.contains(old_text) {
            return Err("old_text anchor was not found; refusing write".to_string());
        }
        let next = content.replacen(old_text, new_text, 1);
        let next_sha256 = sha256_hex(next.as_bytes());

        // Recheck while holding the cooperative per-path lock. External writers
        // that bypass this lock contract can still race; this avoids clobbering
        // concurrent callers of this hash-anchored edit operation.
        let latest = std::fs::read_to_string(path)
            .map_err(|err| format!("failed to re-read {} before write: {err}", path.display()))?;
        if sha256_hex(latest.as_bytes()) != current_sha256 {
            return Err(format!(
                "stale edit anchor: {} changed concurrently while applying this edit",
                path.display()
            ));
        }
        std::fs::write(path, next)
            .map_err(|err| format!("failed to write {}: {err}", path.display()))?;
        Ok((current_sha256, next_sha256))
    })
}

fn safe_workspace_path(raw: &str) -> Result<PathBuf, String> {
    let path = Path::new(raw);
    if path.is_absolute() {
        return Err("path must be relative to the current workspace".to_string());
    }
    if path
        .components()
        .any(|component| matches!(component, std::path::Component::ParentDir))
    {
        return Err("path must not contain parent directory components".to_string());
    }
    // The textual checks above only reject a literal ".." component; they do not stop a
    // symlink planted inside the workspace (a directory or the final component itself)
    // from resolving outside it. Resolve through the same workspace-confinement helper the
    // rest of the tool surface uses (e.g. resolve_bridge_workspace below, file_tools.rs,
    // shell_tools.rs), which canonicalizes the path and fails closed if it escapes the
    // active workspace root.
    crate::harness::resolve_tool_fs_path(raw)
}

fn process_table() -> &'static Mutex<HashMap<String, Child>> {
    static TABLE: OnceLock<Mutex<HashMap<String, Child>>> = OnceLock::new();
    TABLE.get_or_init(|| Mutex::new(HashMap::new()))
}

type SharedLspSession = Arc<tokio::sync::Mutex<hsm_lsp_bridge::LspSession>>;

/// JSON-RPC clients for running language servers, keyed like the process
/// table. The session owns the server's stdin/stdout; the `Child` stays in
/// the process table for status/stop.
fn lsp_session_table() -> &'static Mutex<HashMap<String, SharedLspSession>> {
    static TABLE: OnceLock<Mutex<HashMap<String, SharedLspSession>>> = OnceLock::new();
    TABLE.get_or_init(|| Mutex::new(HashMap::new()))
}

fn lsp_session(id: &str) -> Option<SharedLspSession> {
    lsp_session_table()
        .lock()
        .ok()
        .and_then(|table| table.get(id).cloned())
}

fn forget_lsp_session(id: &str) {
    if let Ok(mut table) = lsp_session_table().lock() {
        table.remove(id);
    }
}

/// What a managed process's stdout is wired to.
#[derive(Clone, Copy, PartialEq, Eq)]
enum ManagedStdio {
    Discard,
    LspJsonRpc,
}

fn env_bridge_command(prefix: &str, name: &str) -> Option<(String, Vec<String>)> {
    let key = format!(
        "HSM_{}_{}_COMMAND",
        prefix,
        name.chars()
            .map(|ch| {
                if ch.is_ascii_alphanumeric() {
                    ch.to_ascii_uppercase()
                } else {
                    '_'
                }
            })
            .collect::<String>()
    );
    let raw = std::env::var(key).ok()?;
    let parts = raw
        .split_whitespace()
        .map(str::trim)
        .filter(|part| !part.is_empty())
        .map(str::to_string)
        .collect::<Vec<_>>();
    let (program, args) = parts.split_first()?;
    Some((program.clone(), args.to_vec()))
}

fn known_lsp_command(language: &str) -> Option<(String, Vec<String>)> {
    if let Some(command) = env_bridge_command("LSP", language) {
        return Some(command);
    }
    match language.trim().to_ascii_lowercase().as_str() {
        "rust" | "rs" => Some(("rust-analyzer".to_string(), vec![])),
        "typescript" | "ts" | "javascript" | "js" => Some((
            "typescript-language-server".to_string(),
            vec!["--stdio".to_string()],
        )),
        "python" | "py" => Some((
            "pyright-langserver".to_string(),
            vec!["--stdio".to_string()],
        )),
        "go" | "golang" => Some(("gopls".to_string(), vec![])),
        _ => None,
    }
}

fn known_dap_command(adapter: &str) -> Option<(String, Vec<String>)> {
    if let Some(command) = env_bridge_command("DAP", adapter) {
        return Some(command);
    }
    match adapter.trim().to_ascii_lowercase().as_str() {
        "lldb" | "codelldb" => Some(("lldb-dap".to_string(), vec![])),
        "node" | "javascript" | "js" | "typescript" | "ts" => {
            Some(("js-debug-adapter".to_string(), vec![]))
        }
        "python" | "debugpy" => Some((
            "python3".to_string(),
            vec!["-m".to_string(), "debugpy.adapter".to_string()],
        )),
        _ => None,
    }
}

fn resolve_bridge_workspace(workspace: &str) -> Result<PathBuf, String> {
    crate::harness::resolve_tool_fs_path(workspace)
}

fn resolve_process_program(program: &str, workspace: &Path) -> PathBuf {
    if let Ok(path) = which::which(program) {
        return path;
    }
    for candidate in [
        workspace.join("node_modules/.bin").join(program),
        workspace
            .join("web/company-console/node_modules/.bin")
            .join(program),
    ] {
        if candidate.exists() {
            return candidate;
        }
    }
    PathBuf::from(program)
}

async fn start_managed_process(
    id: String,
    program: &str,
    args: &[String],
    workspace: &Path,
    kind: &str,
    stdio: ManagedStdio,
) -> ToolOutput {
    if process_table()
        .lock()
        .map(|table| table.contains_key(&id))
        .unwrap_or(false)
    {
        return ToolOutput::success(format!("{kind} process already running: {id}"))
            .with_metadata(json!({"processId": id, "status": "running"}));
    }
    let resolved_program = resolve_process_program(program, workspace);
    let mut cmd = tokio::process::Command::new(&resolved_program);
    crate::tools::subprocess_env::apply_minimal_env_tokio(&mut cmd);
    let stdout = match stdio {
        ManagedStdio::Discard => Stdio::null(),
        ManagedStdio::LspJsonRpc => Stdio::piped(),
    };
    cmd.args(args)
        .current_dir(workspace)
        .stdin(Stdio::piped())
        .stdout(stdout)
        .stderr(Stdio::null())
        .kill_on_drop(true);
    let mut child = match cmd.spawn() {
        Ok(child) => child,
        Err(err) => {
            return ToolOutput::error(format!(
                "failed to start {kind} process `{}`: {err}",
                resolved_program.display()
            ));
        }
    };
    if stdio == ManagedStdio::LspJsonRpc {
        let (Some(stdin), Some(stdout)) = (child.stdin.take(), child.stdout.take()) else {
            return ToolOutput::error(format!("{kind} process `{id}` has no stdio pipes"));
        };
        let session = match hsm_lsp_bridge::LspSession::new(stdin, stdout, workspace) {
            Ok(session) => session,
            Err(err) => return ToolOutput::error(format!("failed to attach LSP client: {err}")),
        };
        if let Ok(mut table) = lsp_session_table().lock() {
            table.insert(id.clone(), Arc::new(tokio::sync::Mutex::new(session)));
        }
    }
    if let Ok(mut table) = process_table().lock() {
        table.insert(id.clone(), child);
    }
    ToolOutput::success(format!("{kind} process started: {id}")).with_metadata(json!({
        "processId": id,
        "kind": kind,
        "program": program,
        "resolvedProgram": resolved_program.display().to_string(),
        "args": args,
        "workspace": workspace.display().to_string(),
        "status": "running",
        "manager": "company_os.live_process_manager.v1"
    }))
}

fn status_managed_process(id: &str, kind: &str) -> ToolOutput {
    let mut table = match process_table().lock() {
        Ok(table) => table,
        Err(_) => return ToolOutput::error("process table lock poisoned"),
    };
    let Some(child) = table.get_mut(id) else {
        return ToolOutput::success(format!("{kind} process not running: {id}"))
            .with_metadata(json!({"processId": id, "status": "not_running"}));
    };
    match child.try_wait() {
        Ok(Some(status)) => {
            let code = status.code();
            table.remove(id);
            forget_lsp_session(id);
            ToolOutput::success(format!("{kind} process exited: {id}")).with_metadata(json!({
                "processId": id,
                "status": "exited",
                "exitCode": code
            }))
        }
        Ok(None) => ToolOutput::success(format!("{kind} process running: {id}"))
            .with_metadata(json!({"processId": id, "status": "running"})),
        Err(err) => ToolOutput::error(format!("failed to inspect {kind} process `{id}`: {err}")),
    }
}

async fn stop_managed_process(id: &str, kind: &str) -> ToolOutput {
    forget_lsp_session(id);
    let child = match process_table().lock() {
        Ok(mut table) => table.remove(id),
        Err(_) => return ToolOutput::error("process table lock poisoned"),
    };
    let Some(mut child) = child else {
        return ToolOutput::success(format!("{kind} process not running: {id}"))
            .with_metadata(json!({"processId": id, "status": "not_running"}));
    };
    match child.kill().await {
        Ok(()) => ToolOutput::success(format!("{kind} process stopped: {id}"))
            .with_metadata(json!({"processId": id, "status": "stopped"})),
        Err(err) => ToolOutput::error(format!("failed to stop {kind} process `{id}`: {err}")),
    }
}

const DEFAULT_LSP_TIMEOUT_MS: u64 = 30_000;
const MIN_LSP_TIMEOUT_MS: u64 = 50;
const MAX_LSP_TIMEOUT_MS: u64 = 120_000;

fn lsp_failure(action: &str, kind: &str, message: String, session_stopped: bool) -> ToolOutput {
    ToolOutput::error(message).with_metadata(json!({
        "schema": crate::company_os::coding_primitives::LSP_BRIDGE_ERROR_SCHEMA,
        "action": action,
        "errorKind": kind,
        "sessionStopped": session_stopped,
    }))
}

fn u32_param(params: &Value, key: &str) -> Option<u32> {
    params
        .get(key)
        .and_then(Value::as_u64)
        .and_then(|value| u32::try_from(value).ok())
}

/// Runs references, definition or rename_preview against the language server
/// that `start` attached to `process_id`. Read-only: rename_preview returns
/// the server's WorkspaceEdit and never applies it. A failure that leaves the
/// JSON-RPC stream untrustworthy stops the server.
async fn run_lsp_symbol_action(
    params: &Value,
    process_id: &str,
    workspace: &str,
    language: &str,
    action: &str,
    request: Value,
) -> ToolOutput {
    let Some(file) = string_param(params, "file") else {
        return lsp_failure(
            action,
            "invalid_request",
            "missing required file".into(),
            false,
        );
    };
    let (Some(line), Some(character)) = (u32_param(params, "line"), u32_param(params, "character"))
    else {
        return lsp_failure(
            action,
            "invalid_request",
            "line and character are required 0-based integers".into(),
            false,
        );
    };
    let new_name = string_param(params, "new_name");
    if action == "rename_preview" && new_name.is_none() {
        return lsp_failure(
            action,
            "invalid_request",
            "missing required new_name".into(),
            false,
        );
    }
    let include_declaration = params
        .get("include_declaration")
        .and_then(Value::as_bool)
        .unwrap_or(true);
    let timeout = Duration::from_millis(
        params
            .get("timeout_ms")
            .and_then(Value::as_u64)
            .unwrap_or(DEFAULT_LSP_TIMEOUT_MS)
            .clamp(MIN_LSP_TIMEOUT_MS, MAX_LSP_TIMEOUT_MS),
    );

    let workspace_root = match resolve_bridge_workspace(workspace).and_then(|path| {
        path.canonicalize()
            .map_err(|err| format!("workspace {}: {err}", path.display()))
    }) {
        Ok(path) => path,
        Err(err) => return lsp_failure(action, "path_refused", err, false),
    };
    let Some(session) = lsp_session(process_id) else {
        return lsp_failure(
            action,
            "not_running",
            format!("no language server is running for `{language}` in `{workspace}`; call action=start first"),
            false,
        );
    };
    let mut session = session.lock().await;
    // The process table is keyed by the raw workspace string, so a later run
    // with a different active workspace must not reuse a server rooted elsewhere.
    if session.workspace_root() != workspace_root.as_path() {
        return lsp_failure(
            action,
            "workspace_mismatch",
            format!(
                "the running `{language}` server is rooted at {}, not {}; stop and start it again",
                session.workspace_root().display(),
                workspace_root.display()
            ),
            false,
        );
    }
    // Apply the tool-wide path policy (active thread workspace, sensitive-path
    // denylist) before the session's own workspace-root confinement.
    let file_path = Path::new(file);
    let candidate = if file_path.is_absolute() {
        file_path.to_path_buf()
    } else {
        session.workspace_root().join(file_path)
    };
    if let Err(err) = crate::harness::resolve_tool_fs_path(&candidate.to_string_lossy()) {
        return lsp_failure(action, "path_refused", err, false);
    }

    let query = hsm_lsp_bridge::SymbolQuery {
        file: file_path,
        line,
        character,
    };
    let outcome = match action {
        "references" => session
            .references(&query, include_declaration, timeout)
            .await
            .map(|set| {
                let summary = format!(
                    "{} reference(s) in the workspace; {} outside the workspace root omitted",
                    set.locations.len(),
                    set.filtered_outside_workspace
                );
                (summary, serde_json::to_value(set))
            }),
        "definition" => session.definition(&query, timeout).await.map(|set| {
            let summary = format!("{} definition location(s)", set.locations.len());
            (summary, serde_json::to_value(set))
        }),
        _ => session
            .rename_preview(&query, new_name.unwrap_or_default(), timeout)
            .await
            .map(|preview| {
                let summary = format!(
                    "rename preview: {} edit(s) in {} file(s); not applied",
                    preview.edit_count,
                    preview.files.len()
                );
                (summary, serde_json::to_value(preview))
            }),
    };
    let session_closed = session.is_closed();
    let root_display = session.workspace_root().display().to_string();
    drop(session);

    match outcome {
        Ok((summary, Ok(result))) => ToolOutput::success(summary).with_metadata(json!({
            "schema": crate::company_os::coding_primitives::LSP_BRIDGE_RESULT_SCHEMA,
            "action": action,
            "language": language,
            "workspaceRoot": root_display,
            "file": file,
            "position": {"line": line, "character": character},
            "positionEncoding": "utf-16",
            "result": result,
            "request": request,
        })),
        Ok((_, Err(err))) => lsp_failure(
            action,
            "serialization",
            format!("failed to encode LSP evidence: {err}"),
            false,
        ),
        Err(err) => {
            if session_closed {
                stop_managed_process(process_id, "lsp").await;
            }
            lsp_failure(action, err.kind(), err.to_string(), session_closed)
        }
    }
}

pub struct CompanyUriResolveTool;

impl Default for CompanyUriResolveTool {
    fn default() -> Self {
        Self::new()
    }
}

impl CompanyUriResolveTool {
    pub fn new() -> Self {
        Self
    }
}

#[async_trait::async_trait]
impl Tool for CompanyUriResolveTool {
    fn name(&self) -> &str {
        "company_uri_resolve"
    }

    fn description(&self) -> &str {
        "Resolve task://, run://, trace://, evidence://, skill://, customer://, or conflict:// links into Company OS UI routes and evidence references."
    }

    fn parameters_schema(&self) -> Value {
        json!({
            "type": "object",
            "properties": {
                "uri": {"type": "string", "description": "Company OS URI, for example trace://abc or evidence://pack-1."}
            },
            "required": ["uri"]
        })
    }

    async fn execute(&self, params: Value) -> ToolOutput {
        let Some(uri) = string_param(&params, "uri") else {
            return ToolOutput::error("missing required uri");
        };
        match crate::company_os::coding_primitives::resolve_company_uri(uri) {
            Ok(resolved) => {
                ToolOutput::success(resolved.route.clone()).with_metadata(json!(resolved))
            }
            Err(err) => ToolOutput::error(err),
        }
    }
}

pub struct LspBridgeRequestTool;

impl Default for LspBridgeRequestTool {
    fn default() -> Self {
        Self::new()
    }
}

impl LspBridgeRequestTool {
    pub fn new() -> Self {
        Self
    }
}

#[async_trait::async_trait]
impl Tool for LspBridgeRequestTool {
    fn name(&self) -> &str {
        "lsp_bridge_request"
    }

    fn description(&self) -> &str {
        "Manage a live language server (start/status/stop), then ask it read-only symbol questions over LSP JSON-RPC: references, definition, and rename_preview (returns the proposed edits, never applies them). Positions are 0-based line/character; results are confined to the workspace root."
    }

    fn parameters_schema(&self) -> Value {
        json!({
            "type": "object",
            "properties": {
                "workspace": {"type": "string", "description": "Workspace root or logical workspace id."},
                "language": {"type": "string", "description": "Language server family, such as rust, typescript, python."},
                "action": {"type": "string", "description": "start, status, stop, references, definition, or rename_preview. diagnostics, hover, and code_action are planned and not implemented."},
                "file": {"type": "string", "description": "File for references/definition/rename_preview, relative to the workspace root."},
                "line": {"type": "integer", "minimum": 0, "description": "0-based line of the symbol."},
                "character": {"type": "integer", "minimum": 0, "description": "0-based character of the symbol, in UTF-16 code units."},
                "new_name": {"type": "string", "description": "Replacement name for rename_preview."},
                "include_declaration": {"type": "boolean", "description": "references only; defaults to true."},
                "timeout_ms": {"type": "integer", "minimum": 50, "maximum": 120000, "description": "Bound for the whole request; defaults to 30000."}
            },
            "required": ["workspace", "language", "action"]
        })
    }

    async fn execute(&self, params: Value) -> ToolOutput {
        let workspace = string_param(&params, "workspace").unwrap_or(".");
        let language = string_param(&params, "language").unwrap_or("workspace");
        let action = string_param(&params, "action").unwrap_or("diagnostics");
        let file = string_param(&params, "file");
        let request = crate::company_os::coding_primitives::lsp_bridge_request(
            workspace, language, action, file,
        );
        let process_id = format!("lsp:{}:{}", language, workspace);
        match action {
            "start" => {
                let workspace_path = match resolve_bridge_workspace(workspace) {
                    Ok(path) => path,
                    Err(err) => return ToolOutput::error(err),
                };
                let Some((program, args)) = known_lsp_command(language) else {
                    return ToolOutput::error(format!(
                        "no known LSP command for language `{language}`"
                    ));
                };
                return start_managed_process(
                    process_id,
                    &program,
                    &args,
                    &workspace_path,
                    "lsp",
                    ManagedStdio::LspJsonRpc,
                )
                .await;
            }
            "status" => return status_managed_process(&process_id, "lsp"),
            "stop" => return stop_managed_process(&process_id, "lsp").await,
            "references" | "definition" | "rename_preview" => {
                return run_lsp_symbol_action(
                    &params,
                    &process_id,
                    workspace,
                    language,
                    action,
                    request,
                )
                .await;
            }
            _ => {}
        }
        ToolOutput::success(format!("LSP {action} request prepared for {language}"))
            .with_metadata(request)
    }
}

pub struct DapBridgeRequestTool;

impl Default for DapBridgeRequestTool {
    fn default() -> Self {
        Self::new()
    }
}

impl DapBridgeRequestTool {
    pub fn new() -> Self {
        Self
    }
}

#[async_trait::async_trait]
impl Tool for DapBridgeRequestTool {
    fn name(&self) -> &str {
        "dap_bridge_request"
    }

    fn description(&self) -> &str {
        "Create a typed DAP/debug bridge request and manage live debug-adapter processes with start/status/stop before debugger protocol actions."
    }

    fn parameters_schema(&self) -> Value {
        json!({
            "type": "object",
            "properties": {
                "workspace": {"type": "string"},
                "adapter": {"type": "string", "description": "Debug adapter family, such as lldb, node, python, chrome."},
                "action": {"type": "string", "description": "start, status, stop, launch, attach, set_breakpoint, stack_trace, variables, continue, step_over, or evaluate."}
            },
            "required": ["workspace", "adapter", "action"]
        })
    }

    async fn execute(&self, params: Value) -> ToolOutput {
        let workspace = string_param(&params, "workspace").unwrap_or(".");
        let adapter = string_param(&params, "adapter").unwrap_or("debug");
        let action = string_param(&params, "action").unwrap_or("stack_trace");
        let request =
            crate::company_os::coding_primitives::dap_bridge_request(workspace, adapter, action);
        let process_id = format!("dap:{}:{}", adapter, workspace);
        match action {
            "start" => {
                let workspace_path = match resolve_bridge_workspace(workspace) {
                    Ok(path) => path,
                    Err(err) => return ToolOutput::error(err),
                };
                let Some((program, args)) = known_dap_command(adapter) else {
                    return ToolOutput::error(format!(
                        "no known DAP command for adapter `{adapter}`"
                    ));
                };
                return start_managed_process(
                    process_id,
                    &program,
                    &args,
                    &workspace_path,
                    "dap",
                    ManagedStdio::Discard,
                )
                .await;
            }
            "status" => return status_managed_process(&process_id, "dap"),
            "stop" => return stop_managed_process(&process_id, "dap").await,
            _ => {}
        }
        ToolOutput::success(format!("DAP {action} request prepared for {adapter}"))
            .with_metadata(request)
    }
}

pub struct WorktreeSwarmPlanTool;

impl Default for WorktreeSwarmPlanTool {
    fn default() -> Self {
        Self::new()
    }
}

impl WorktreeSwarmPlanTool {
    pub fn new() -> Self {
        Self
    }
}

#[async_trait::async_trait]
impl Tool for WorktreeSwarmPlanTool {
    fn name(&self) -> &str {
        "worktree_swarm_plan"
    }

    fn description(&self) -> &str {
        "Plan isolated execution worktrees for subagents after a flat bead/task has already been routed."
    }

    fn parameters_schema(&self) -> Value {
        json!({
            "type": "object",
            "properties": {
                "task_id": {"type": "string"},
                "workers": {"type": "array", "items": {"type": "string"}},
                "base_branch": {"type": "string"}
            },
            "required": ["task_id", "workers"]
        })
    }

    async fn execute(&self, params: Value) -> ToolOutput {
        let Some(task_id) = string_param(&params, "task_id") else {
            return ToolOutput::error("missing required task_id");
        };
        let workers = string_array_param(&params, "workers");
        if workers.is_empty() {
            return ToolOutput::error("workers must include at least one worker name");
        }
        let base_branch = string_param(&params, "base_branch").unwrap_or("main");
        let plan = crate::company_os::coding_primitives::worktree_swarm_plan(
            task_id,
            &workers,
            base_branch,
        );
        ToolOutput::success(format!(
            "planned {} isolated worktree worker(s)",
            workers.len()
        ))
        .with_metadata(plan)
    }
}

pub struct EditPreviewCreateTool;

impl Default for EditPreviewCreateTool {
    fn default() -> Self {
        Self::new()
    }
}

impl EditPreviewCreateTool {
    pub fn new() -> Self {
        Self
    }
}

#[async_trait::async_trait]
impl Tool for EditPreviewCreateTool {
    fn name(&self) -> &str {
        "edit_preview_create"
    }

    fn description(&self) -> &str {
        "Create a hash-anchored preview for a file edit. Does not write; use edit_resolve_apply with the returned hash to apply."
    }

    fn parameters_schema(&self) -> Value {
        json!({
            "type": "object",
            "properties": {
                "path": {"type": "string", "description": "Workspace-relative file path."},
                "old_text": {"type": "string"},
                "new_text": {"type": "string"},
                "reason": {"type": "string"}
            },
            "required": ["path", "old_text", "new_text"]
        })
    }

    async fn execute(&self, params: Value) -> ToolOutput {
        let Some(path_raw) = string_param(&params, "path") else {
            return ToolOutput::error("missing required path");
        };
        let Ok(path) = safe_workspace_path(path_raw) else {
            return ToolOutput::error("unsafe path; use a workspace-relative path without ..");
        };
        let old_text = params.get("old_text").and_then(Value::as_str).unwrap_or("");
        let new_text = params.get("new_text").and_then(Value::as_str).unwrap_or("");
        let reason = string_param(&params, "reason").unwrap_or("agent proposed edit");
        let content = match tokio::fs::read_to_string(&path).await {
            Ok(content) => content,
            Err(err) => {
                return ToolOutput::error(format!("failed to read {}: {err}", path.display()));
            }
        };
        if !content.contains(old_text) {
            return ToolOutput::error("old_text anchor was not found; refusing preview");
        }
        let current_sha256 = sha256_hex(content.as_bytes());
        let preview = content.replacen(old_text, new_text, 1);
        let preview_sha256 = sha256_hex(preview.as_bytes());
        ToolOutput::success("hash-anchored edit preview created").with_metadata(json!({
            "schema": crate::company_os::coding_primitives::EDIT_PREVIEW_SCHEMA,
            "path": path_raw,
            "currentSha256": current_sha256,
            "previewSha256": preview_sha256,
            "oldTextSha256": sha256_hex(old_text.as_bytes()),
            "newTextSha256": sha256_hex(new_text.as_bytes()),
            "reason": reason,
            "writePolicy": "preview_only_until_edit_resolve_apply_receives_matching_expected_sha256",
            "humanReviewRecommended": true,
        }))
    }
}

pub struct EditResolveApplyTool;

impl Default for EditResolveApplyTool {
    fn default() -> Self {
        Self::new()
    }
}

impl EditResolveApplyTool {
    pub fn new() -> Self {
        Self
    }
}

#[async_trait::async_trait]
impl Tool for EditResolveApplyTool {
    fn name(&self) -> &str {
        "edit_resolve_apply"
    }

    fn description(&self) -> &str {
        "Apply a previously previewed hash-anchored edit only when expected_sha256 still matches; rejects stale edit anchor drift and enforces preview_only_until_edit_resolve_apply_receives_matching_expected_sha256."
    }

    fn parameters_schema(&self) -> Value {
        json!({
            "type": "object",
            "properties": {
                "path": {"type": "string", "description": "Workspace-relative file path."},
                "expected_sha256": {"type": "string", "description": "currentSha256 returned by edit_preview_create."},
                "old_text": {"type": "string"},
                "new_text": {"type": "string"}
            },
            "required": ["path", "expected_sha256", "old_text", "new_text"]
        })
    }

    async fn execute(&self, params: Value) -> ToolOutput {
        let Some(path_raw) = string_param(&params, "path") else {
            return ToolOutput::error("missing required path");
        };
        let Ok(path) = safe_workspace_path(path_raw) else {
            return ToolOutput::error("unsafe path; use a workspace-relative path without ..");
        };
        let Some(expected_sha256) = string_param(&params, "expected_sha256") else {
            return ToolOutput::error("missing required expected_sha256");
        };
        let old_text = params.get("old_text").and_then(Value::as_str).unwrap_or("");
        let new_text = params.get("new_text").and_then(Value::as_str).unwrap_or("");
        let path_for_write = path.clone();
        let expected_for_write = expected_sha256.to_string();
        let old_for_write = old_text.to_string();
        let new_for_write = new_text.to_string();
        let (current_sha256, next_sha256) = match tokio::task::spawn_blocking(move || {
            apply_hash_anchored_edit(
                &path_for_write,
                &expected_for_write,
                &old_for_write,
                &new_for_write,
            )
        })
        .await
        {
            Ok(Ok(hashes)) => hashes,
            Ok(Err(err)) => return ToolOutput::error(err),
            Err(err) => return ToolOutput::error(format!("edit worker failed: {err}")),
        };
        ToolOutput::success("hash-anchored edit applied").with_metadata(json!({
            "schema": "company_os.hash_anchored_edit_applied.v1",
            "path": path_raw,
            "previousSha256": current_sha256,
            "nextSha256": next_sha256,
        }))
    }
}

pub struct MemoryCheckpointActionTool;

impl Default for MemoryCheckpointActionTool {
    fn default() -> Self {
        Self::new()
    }
}

impl MemoryCheckpointActionTool {
    pub fn new() -> Self {
        Self
    }
}

#[async_trait::async_trait]
impl Tool for MemoryCheckpointActionTool {
    fn name(&self) -> &str {
        "memory_checkpoint_action"
    }

    fn description(&self) -> &str {
        "Expose checkpoint, rewind, retain, and recall as typed AgentChat memory actions."
    }

    fn parameters_schema(&self) -> Value {
        json!({
            "type": "object",
            "properties": {
                "action": {"type": "string", "description": "checkpoint, rewind, retain, or recall."},
                "subject": {"type": "string"},
                "note": {"type": "string"}
            },
            "required": ["action", "subject"]
        })
    }

    async fn execute(&self, params: Value) -> ToolOutput {
        let action = string_param(&params, "action").unwrap_or("checkpoint");
        let subject = string_param(&params, "subject").unwrap_or("agentchat");
        let note = string_param(&params, "note").unwrap_or("");
        let artifact =
            crate::company_os::coding_primitives::memory_checkpoint_action(action, subject, note);
        ToolOutput::success(format!("memory {action} action prepared")).with_metadata(artifact)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tools::Tool;

    #[tokio::test]
    async fn edit_preview_rejects_missing_anchor() {
        let tmp = tempfile::tempdir().unwrap();
        let old_dir = std::env::current_dir().unwrap();
        std::env::set_current_dir(tmp.path()).unwrap();
        tokio::fs::write("sample.txt", "hello").await.unwrap();

        let tool = EditPreviewCreateTool::new();
        let out = tool
            .execute(json!({"path": "sample.txt", "old_text": "missing", "new_text": "world"}))
            .await;

        std::env::set_current_dir(old_dir).unwrap();
        assert!(!out.success);
        assert!(out.error.unwrap().contains("old_text anchor"));
    }

    #[tokio::test]
    async fn uri_tool_returns_route_metadata() {
        let tool = CompanyUriResolveTool::new();
        let out = tool.execute(json!({"uri": "task://abc"})).await;
        assert!(out.success, "{:?}", out.error);
        assert_eq!(out.result, "/workspace/issues?focus=abc");
    }

    #[tokio::test]
    async fn lsp_status_reports_not_running_without_spawning() {
        let tool = LspBridgeRequestTool::new();
        let out = tool
            .execute(json!({"workspace": ".", "language": "rust", "action": "status"}))
            .await;

        assert!(out.success, "{:?}", out.error);
        assert_eq!(
            out.metadata
                .as_ref()
                .and_then(|meta| meta.get("status"))
                .and_then(Value::as_str),
            Some("not_running")
        );
    }

    #[tokio::test]
    async fn lsp_override_process_can_start_report_status_and_stop() {
        std::env::set_var("HSM_LSP_TEST_COMMAND", "sleep 30");
        let tool = LspBridgeRequestTool::new();
        let start = tool
            .execute(json!({"workspace": ".", "language": "test", "action": "start"}))
            .await;
        assert!(start.success, "{:?}", start.error);
        assert_eq!(
            start
                .metadata
                .as_ref()
                .and_then(|meta| meta.get("manager"))
                .and_then(Value::as_str),
            Some("company_os.live_process_manager.v1")
        );

        let status = tool
            .execute(json!({"workspace": ".", "language": "test", "action": "status"}))
            .await;
        assert!(status.success, "{:?}", status.error);
        assert_eq!(
            status
                .metadata
                .as_ref()
                .and_then(|meta| meta.get("status"))
                .and_then(Value::as_str),
            Some("running")
        );

        let stop = tool
            .execute(json!({"workspace": ".", "language": "test", "action": "stop"}))
            .await;
        std::env::remove_var("HSM_LSP_TEST_COMMAND");
        assert!(stop.success, "{:?}", stop.error);
        assert_eq!(
            stop.metadata
                .as_ref()
                .and_then(|meta| meta.get("status"))
                .and_then(Value::as_str),
            Some("stopped")
        );
    }

    fn fake_lsp_command(mode: &str) -> String {
        format!(
            "python3 {}/crates/hsm-lsp-bridge/tests/fixtures/fake_lsp_server.py {mode}",
            env!("CARGO_MANIFEST_DIR")
        )
    }

    fn lsp_fixture_workspace() -> tempfile::TempDir {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(dir.path().join("src")).unwrap();
        std::fs::write(
            dir.path().join("src/lib.rs"),
            "pub struct Widget;\npub fn build_widget() -> Widget {\n    Widget\n}\n",
        )
        .unwrap();
        dir
    }

    fn metadata_of(out: &ToolOutput) -> Value {
        out.metadata.clone().unwrap_or(Value::Null)
    }

    #[tokio::test]
    async fn lsp_symbol_actions_answer_over_json_rpc_within_the_workspace() {
        std::env::set_var("HSM_LSP_FAKE_TOOL_COMMAND", fake_lsp_command("normal"));
        let dir = lsp_fixture_workspace();
        let workspace = dir.path().to_str().unwrap();
        let tool = LspBridgeRequestTool::new();
        let call = |extra: Value| {
            let mut params = json!({"workspace": workspace, "language": "fake-tool"});
            params
                .as_object_mut()
                .unwrap()
                .extend(extra.as_object().unwrap().clone());
            params
        };

        let start = tool.execute(call(json!({"action": "start"}))).await;
        assert!(start.success, "{:?}", start.error);

        let refs = tool
            .execute(call(json!({
                "action": "references", "file": "src/lib.rs", "line": 1, "character": 7
            })))
            .await;
        let refs_meta = metadata_of(&refs);
        assert!(refs.success, "{:?} {refs_meta}", refs.error);
        assert_eq!(refs_meta["schema"], "company_os.lsp_bridge_result.v1");
        let first = &refs_meta["result"]["locations"][0];
        assert_eq!(first["path"], "src/lib.rs", "{refs_meta}");
        assert_eq!(first["range"]["start"], json!({"line": 1, "character": 7}));
        assert_eq!(first["excerpt"], "pub fn build_widget() -> Widget {");
        assert_eq!(refs_meta["result"]["filteredOutsideWorkspace"], 2);

        let definition = tool
            .execute(call(json!({
                "action": "definition", "file": "src/lib.rs", "line": 1, "character": 7
            })))
            .await;
        let definition_meta = metadata_of(&definition);
        assert!(
            definition.success,
            "{:?} {definition_meta}",
            definition.error
        );
        assert_eq!(
            definition_meta["result"]["locations"][0]["range"]["start"],
            json!({"line": 1, "character": 7})
        );

        let before = std::fs::read_to_string(dir.path().join("src/lib.rs")).unwrap();
        let rename = tool
            .execute(call(json!({
                "action": "rename_preview", "file": "src/lib.rs", "line": 1, "character": 7,
                "new_name": "make_widget"
            })))
            .await;
        let rename_meta = metadata_of(&rename);
        assert!(rename.success, "{:?} {rename_meta}", rename.error);
        assert_eq!(rename_meta["result"]["applied"], false);
        assert_eq!(rename_meta["result"]["files"][0]["path"], "src/lib.rs");
        assert_eq!(
            rename_meta["result"]["files"][0]["edits"][0]["newText"],
            "make_widget"
        );
        assert_eq!(
            std::fs::read_to_string(dir.path().join("src/lib.rs")).unwrap(),
            before,
            "rename_preview must never write"
        );

        let stop = tool.execute(call(json!({"action": "stop"}))).await;
        std::env::remove_var("HSM_LSP_FAKE_TOOL_COMMAND");
        assert!(stop.success, "{:?}", stop.error);
    }

    #[tokio::test]
    async fn lsp_symbol_action_without_a_started_server_fails_closed() {
        let dir = lsp_fixture_workspace();
        let tool = LspBridgeRequestTool::new();
        let out = tool
            .execute(json!({
                "workspace": dir.path().to_str().unwrap(), "language": "never-started",
                "action": "references", "file": "src/lib.rs", "line": 1, "character": 7
            }))
            .await;

        assert!(!out.success, "{:?}", out.metadata);
        assert_eq!(metadata_of(&out)["errorKind"], "not_running");
    }

    #[tokio::test]
    async fn lsp_protocol_failure_stops_the_managed_server() {
        std::env::set_var("HSM_LSP_FAKE_GARBAGE_COMMAND", fake_lsp_command("garbage"));
        let dir = lsp_fixture_workspace();
        let workspace = dir.path().to_str().unwrap();
        let tool = LspBridgeRequestTool::new();
        let start = tool
            .execute(json!({"workspace": workspace, "language": "fake-garbage", "action": "start"}))
            .await;
        std::env::remove_var("HSM_LSP_FAKE_GARBAGE_COMMAND");
        assert!(start.success, "{:?}", start.error);

        let out = tool
            .execute(json!({
                "workspace": workspace, "language": "fake-garbage",
                "action": "definition", "file": "src/lib.rs", "line": 1, "character": 7
            }))
            .await;
        let meta = metadata_of(&out);
        assert!(!out.success, "{meta}");
        assert_eq!(meta["errorKind"], "protocol");
        assert_eq!(meta["sessionStopped"], true);

        let status = tool
            .execute(
                json!({"workspace": workspace, "language": "fake-garbage", "action": "status"}),
            )
            .await;
        assert_eq!(metadata_of(&status)["status"], "not_running");
    }

    #[tokio::test]
    async fn dap_start_rejects_unknown_adapter_before_spawning() {
        let tool = DapBridgeRequestTool::new();
        let out = tool
            .execute(json!({"workspace": ".", "adapter": "not-a-real-adapter", "action": "start"}))
            .await;

        assert!(!out.success);
        assert!(out
            .error
            .as_deref()
            .unwrap_or_default()
            .contains("no known DAP command"));
    }

    #[tokio::test]
    async fn dap_override_process_can_start_report_status_and_stop() {
        std::env::set_var("HSM_DAP_TEST_COMMAND", "sleep 30");
        let tool = DapBridgeRequestTool::new();
        let start = tool
            .execute(json!({"workspace": ".", "adapter": "test", "action": "start"}))
            .await;
        assert!(start.success, "{:?}", start.error);
        assert_eq!(
            start
                .metadata
                .as_ref()
                .and_then(|meta| meta.get("manager"))
                .and_then(Value::as_str),
            Some("company_os.live_process_manager.v1")
        );

        let status = tool
            .execute(json!({"workspace": ".", "adapter": "test", "action": "status"}))
            .await;
        assert!(status.success, "{:?}", status.error);
        assert_eq!(
            status
                .metadata
                .as_ref()
                .and_then(|meta| meta.get("status"))
                .and_then(Value::as_str),
            Some("running")
        );

        let stop = tool
            .execute(json!({"workspace": ".", "adapter": "test", "action": "stop"}))
            .await;
        std::env::remove_var("HSM_DAP_TEST_COMMAND");
        assert!(stop.success, "{:?}", stop.error);
        assert_eq!(
            stop.metadata
                .as_ref()
                .and_then(|meta| meta.get("status"))
                .and_then(Value::as_str),
            Some("stopped")
        );
    }

    #[test]
    fn python_dap_uses_python3_debugpy_adapter() {
        let (program, args) = known_dap_command("debugpy").unwrap();
        assert_eq!(program, "python3");
        assert_eq!(args, vec!["-m".to_string(), "debugpy.adapter".to_string()]);
    }
}
