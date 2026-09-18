use crate::{DevicePaths, POLICY_SCHEMA, harness_runtime::SessionManager, read_policy};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::{
    fs::{self, OpenOptions},
    io::Write,
    path::Path,
    thread,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};
use uuid::Uuid;

const HEARTBEAT_INTERVAL: Duration = Duration::from_millis(200);
const HEALTHY_FOR: u128 = 2_000;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct DaemonState {
    pub pid: u32,
    pub started_at: String,
    pub version: String,
    pub policy_schema: String,
    pub heartbeat_ms: u128,
    ipc_token: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct DaemonHealth {
    pub healthy: bool,
    pub pid: Option<u32>,
    pub started_at: Option<String>,
    pub version: Option<String>,
    pub policy_schema: Option<String>,
}

impl DaemonHealth {
    pub fn stopped() -> Self {
        Self {
            healthy: false,
            pid: None,
            started_at: None,
            version: None,
            policy_schema: None,
        }
    }
}

#[derive(Debug, Serialize, Deserialize)]
struct IpcRequest {
    token: String,
    method: String,
    nonce: String,
    #[serde(default)]
    params: Value,
}

#[derive(Debug, Serialize, Deserialize)]
struct IpcResponse {
    ok: bool,
    #[serde(default)]
    result: Value,
    error: Option<String>,
}

struct StateGuard<'a> {
    state_path: &'a Path,
    pid: u32,
}

impl Drop for StateGuard<'_> {
    fn drop(&mut self) {
        let belongs_to_us =
            read_state_path(self.state_path).is_some_and(|state| state.pid == self.pid);
        if belongs_to_us {
            let _ = fs::remove_file(self.state_path);
        }
    }
}

pub fn run_daemon(paths: &DevicePaths, version: &str, once: bool) -> Result<(), String> {
    paths
        .ensure_private()
        .map_err(|error| format!("prepare local directories: {error}"))?;
    let policy = read_policy(paths)?;
    let ipc_root = paths.data.join("ipc");
    let requests = ipc_root.join("requests");
    let responses = ipc_root.join("responses");
    for directory in [&ipc_root, &requests, &responses] {
        fs::create_dir_all(directory).map_err(|error| format!("create IPC directory: {error}"))?;
        restrict_directory(directory).map_err(|error| format!("protect IPC directory: {error}"))?;
    }
    clear_stale_messages(&requests);
    clear_stale_messages(&responses);

    let mut state = DaemonState {
        pid: std::process::id(),
        started_at: unix_seconds().to_string(),
        version: version.into(),
        policy_schema: POLICY_SCHEMA.into(),
        heartbeat_ms: unix_millis(),
        ipc_token: Uuid::new_v4().to_string(),
    };
    write_state_atomic(paths, &state)?;
    let _guard = StateGuard {
        state_path: &paths.daemon_state_path(),
        pid: state.pid,
    };
    append_log(
        paths,
        &format!(
            "daemon_started pid={} telemetry={:?}",
            state.pid, policy.telemetry.level
        ),
    );
    if once {
        return Ok(());
    }
    let mut sessions = SessionManager::new(paths)?;

    loop {
        state.heartbeat_ms = unix_millis();
        write_state_atomic(paths, &state)?;
        sessions.refresh();
        if process_requests(&requests, &responses, &state, &mut sessions)? {
            sessions.stop_all();
            append_log(paths, "daemon_stopped reason=ipc_shutdown");
            return Ok(());
        }
        thread::sleep(HEARTBEAT_INTERVAL);
    }
}

pub fn probe_daemon(paths: &DevicePaths, _timeout: Duration) -> DaemonHealth {
    let Some(state) = read_state_path(&paths.daemon_state_path()) else {
        return DaemonHealth::stopped();
    };
    if unix_millis().saturating_sub(state.heartbeat_ms) > HEALTHY_FOR {
        return DaemonHealth::stopped();
    }
    DaemonHealth {
        healthy: true,
        pid: Some(state.pid),
        started_at: Some(state.started_at),
        version: Some(state.version),
        policy_schema: Some(state.policy_schema),
    }
}

pub(crate) fn shutdown_daemon(paths: &DevicePaths, timeout: Duration) -> Result<(), String> {
    call_daemon(paths, "shutdown", Value::Null, timeout).map(|_| ())
}

pub fn call_daemon(
    paths: &DevicePaths,
    method: &str,
    params: Value,
    timeout: Duration,
) -> Result<Value, String> {
    let state = read_state_path(&paths.daemon_state_path()).ok_or("daemon is not running")?;
    let nonce = Uuid::new_v4().to_string();
    let request = IpcRequest {
        token: state.ipc_token,
        method: method.into(),
        nonce: nonce.clone(),
        params,
    };
    let requests = paths.data.join("ipc/requests");
    let responses = paths.data.join("ipc/responses");
    fs::create_dir_all(&requests)
        .map_err(|error| format!("create IPC request directory: {error}"))?;
    write_json_atomic(&requests.join(format!("{nonce}.json")), &request)?;

    let response_path = responses.join(format!("{nonce}.json"));
    let deadline = Instant::now() + timeout;
    loop {
        if let Ok(contents) = fs::read_to_string(&response_path) {
            let _ = fs::remove_file(&response_path);
            let response: IpcResponse = serde_json::from_str(&contents)
                .map_err(|error| format!("parse IPC response: {error}"))?;
            return if response.ok {
                Ok(response.result)
            } else {
                Err(response
                    .error
                    .unwrap_or_else(|| "daemon request rejected".into()))
            };
        }
        if Instant::now() >= deadline {
            return Err("daemon IPC response timed out".into());
        }
        thread::sleep(Duration::from_millis(25));
    }
}

fn process_requests(
    requests: &Path,
    responses: &Path,
    state: &DaemonState,
    sessions: &mut SessionManager,
) -> Result<bool, String> {
    let entries = fs::read_dir(requests).map_err(|error| format!("read IPC requests: {error}"))?;
    for entry in entries {
        let entry = entry.map_err(|error| format!("read IPC request entry: {error}"))?;
        if entry
            .path()
            .extension()
            .and_then(|extension| extension.to_str())
            != Some("json")
        {
            continue;
        }
        let contents = match fs::read_to_string(entry.path()) {
            Ok(contents) => contents,
            Err(_) => continue,
        };
        let request: IpcRequest = match serde_json::from_str(&contents) {
            Ok(request) => request,
            Err(_) => {
                let _ = fs::remove_file(entry.path());
                continue;
            }
        };
        let authenticated = request.token == state.ipc_token;
        let shutdown = authenticated && request.method == "shutdown";
        let outcome = if !authenticated {
            Err("unauthorized".into())
        } else if shutdown {
            Ok(Value::Null)
        } else {
            sessions.dispatch(&request.method, &request.params)
        };
        let response = match outcome {
            Ok(result) => IpcResponse {
                ok: true,
                result,
                error: None,
            },
            Err(error) => IpcResponse {
                ok: false,
                result: Value::Null,
                error: Some(error),
            },
        };
        write_json_atomic(
            &responses.join(format!("{}.json", request.nonce)),
            &response,
        )?;
        fs::remove_file(entry.path()).map_err(|error| format!("remove IPC request: {error}"))?;
        if shutdown {
            return Ok(true);
        }
    }
    Ok(false)
}

fn read_state_path(path: &Path) -> Option<DaemonState> {
    fs::read_to_string(path)
        .ok()
        .and_then(|contents| serde_json::from_str(&contents).ok())
}

fn write_state_atomic(paths: &DevicePaths, state: &DaemonState) -> Result<(), String> {
    write_json_atomic(&paths.daemon_state_path(), state)
}

fn write_json_atomic<T: Serialize>(destination: &Path, value: &T) -> Result<(), String> {
    let parent = destination.parent().ok_or("IPC path has no parent")?;
    fs::create_dir_all(parent).map_err(|error| format!("create state directory: {error}"))?;
    let temporary = parent.join(format!(".companyos-{}.tmp", Uuid::new_v4()));
    fs::write(
        &temporary,
        serde_json::to_vec_pretty(value).map_err(|error| error.to_string())?,
    )
    .map_err(|error| format!("write state: {error}"))?;
    restrict_file(&temporary).map_err(|error| format!("protect state: {error}"))?;
    fs::rename(&temporary, destination).map_err(|error| format!("publish state: {error}"))
}

fn clear_stale_messages(directory: &Path) {
    if let Ok(entries) = fs::read_dir(directory) {
        for entry in entries.flatten() {
            if entry.path().is_file() {
                let _ = fs::remove_file(entry.path());
            }
        }
    }
}

fn append_log(paths: &DevicePaths, message: &str) {
    if let Ok(mut file) = OpenOptions::new()
        .create(true)
        .append(true)
        .open(paths.log_path())
    {
        let _ = writeln!(file, "{} {}", unix_seconds(), message);
        let _ = restrict_file(&paths.log_path());
    }
}

fn unix_seconds() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}
fn unix_millis() -> u128 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis()
}

#[cfg(unix)]
fn restrict_file(path: &Path) -> std::io::Result<()> {
    use std::os::unix::fs::PermissionsExt;
    fs::set_permissions(path, fs::Permissions::from_mode(0o600))
}
#[cfg(not(unix))]
fn restrict_file(_: &Path) -> std::io::Result<()> {
    Ok(())
}

#[cfg(unix)]
fn restrict_directory(path: &Path) -> std::io::Result<()> {
    use std::os::unix::fs::PermissionsExt;
    fs::set_permissions(path, fs::Permissions::from_mode(0o700))
}
#[cfg(not(unix))]
fn restrict_directory(_: &Path) -> std::io::Result<()> {
    Ok(())
}
