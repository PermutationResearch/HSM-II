use crate::{built_in_adapters, executable_on_path, read_policy, DevicePaths};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::{
    collections::HashMap,
    env,
    fs::{self, File, OpenOptions},
    io::{BufRead, BufReader, Write},
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
    sync::{
        atomic::{AtomicBool, AtomicU64, Ordering},
        Arc, Mutex,
    },
    thread,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};
use uuid::Uuid;

#[cfg(unix)]
use crate::pty::Pty;

/// Default terminal geometry for an interactive session; a launch may pass
/// `rows`/`cols` to override it.
const DEFAULT_ROWS: u16 = 40;
const DEFAULT_COLS: u16 = 120;
/// How long a partial line may wait before it is emitted as an event, so a
/// prompt that ends without a newline still reaches the operator.
const PARTIAL_LINE_FLUSH: Duration = Duration::from_millis(100);

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct HarnessSession {
    pub session_id: String,
    pub adapter_id: String,
    pub workspace: PathBuf,
    pub pid: u32,
    pub status: String,
    pub started_at: u64,
    /// `pty` when the child has a terminal, `pipe` otherwise. Absent in
    /// records written by earlier builds.
    #[serde(default)]
    pub transport: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct HarnessEvent {
    pub seq: u64,
    pub occurred_at_ms: u128,
    pub kind: String,
    pub stream: Option<String>,
    pub message: String,
    /// Output events preserve whether the child emitted a line ending so a
    /// terminal client can render the PTY stream without guessing.
    #[serde(default)]
    pub newline: bool,
    /// PTY output is kept as bytes so split UTF-8 sequences, carriage returns,
    /// and terminal control sequences survive the JSONL event log exactly.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub output_base64: Option<String>,
}

struct ManagedSession {
    record: HarnessSession,
    child: Child,
    events: Arc<Mutex<File>>,
    sequence: Arc<AtomicU64>,
    /// Set once `try_wait` reports the child gone; the terminal reader drains
    /// what is left and stops, since a held slave means the master never
    /// reports end-of-file on its own.
    exited: Arc<AtomicBool>,
    #[cfg(unix)]
    pty: Option<Arc<Pty>>,
}

pub(crate) struct SessionManager {
    paths: DevicePaths,
    sessions: HashMap<String, ManagedSession>,
}

impl SessionManager {
    pub fn new(paths: &DevicePaths) -> Result<Self, String> {
        fs::create_dir_all(paths.data.join("sessions"))
            .map_err(|error| format!("create sessions directory: {error}"))?;
        Ok(Self {
            paths: paths.clone(),
            sessions: HashMap::new(),
        })
    }

    pub fn dispatch(&mut self, method: &str, params: &Value) -> Result<Value, String> {
        self.refresh();
        match method {
            "harness.launch" => self.launch(params),
            "harness.attach" => self.attach(required_session_id(params)?),
            "harness.events" => {
                let after_seq = optional_u64(params, "after_seq")?.unwrap_or(0);
                self.events(required_session_id(params)?, after_seq)
            }
            "harness.input" => {
                let bytes = input_bytes(params)?;
                self.input(required_session_id(params)?, &bytes)
            }
            "harness.interrupt" => self.interrupt(required_session_id(params)?),
            "harness.resize" => self.resize(
                required_session_id(params)?,
                u16_param(params, "rows").ok_or("rows must be a positive integer")?,
                u16_param(params, "cols").ok_or("cols must be a positive integer")?,
            ),
            "harness.pause" => self.control(required_session_id(params)?, "paused"),
            "harness.resume" => self.control(required_session_id(params)?, "running"),
            "harness.stop" => self.control(required_session_id(params)?, "stopped"),
            _ => Err("unknown daemon method".into()),
        }
    }

    pub fn stop_all(&mut self) {
        let ids: Vec<String> = self.sessions.keys().cloned().collect();
        for id in ids {
            let _ = self.control(&id, "stopped");
        }
    }

    fn launch(&mut self, params: &Value) -> Result<Value, String> {
        let adapter_id = required_str(params, "adapter_id")?;
        let workspace = PathBuf::from(required_str(params, "workspace")?);
        let workspace = workspace
            .canonicalize()
            .map_err(|error| format!("workspace is unavailable: {error}"))?;
        let policy = read_policy(&self.paths)?;
        if !policy.allows_harness(adapter_id) {
            return Err(format!("harness `{adapter_id}` is blocked by policy"));
        }
        if !policy.workspace.root_allowlist.is_empty()
            && !policy
                .workspace
                .root_allowlist
                .iter()
                .any(|root| workspace.starts_with(root))
        {
            return Err("workspace is outside policy root_allowlist".into());
        }
        if !matches!(adapter_id, "claude-code" | "codex") {
            return Err(format!(
                "harness `{adapter_id}` is catalogued but not executable in this release"
            ));
        }
        let adapter = built_in_adapters()
            .iter()
            .find(|adapter| adapter.id == adapter_id)
            .ok_or("adapter missing from catalog")?;
        let binary = adapter.binary.ok_or("adapter has no local binary")?;
        if !executable_on_path(binary, env::var_os("PATH").as_deref()) {
            return Err(format!("{binary} is not installed"));
        }
        let args: Vec<String> = params
            .get("args")
            .and_then(Value::as_array)
            .map(|args| {
                args.iter()
                    .filter_map(Value::as_str)
                    .map(str::to_owned)
                    .collect()
            })
            .unwrap_or_default();

        let session_id = Uuid::new_v4().to_string();
        let directory = self.session_dir(&session_id);
        fs::create_dir_all(&directory)
            .map_err(|error| format!("create session directory: {error}"))?;
        let events_path = directory.join("events.jsonl");
        let event_file = OpenOptions::new()
            .create(true)
            .append(true)
            .open(&events_path)
            .map_err(|error| format!("create event stream: {error}"))?;
        let events = Arc::new(Mutex::new(event_file));
        let sequence = Arc::new(AtomicU64::new(1));

        let mut command = Command::new(binary);
        command.args(args).current_dir(&workspace);
        apply_model_provider_policy(&mut command, adapter_id, &policy)?;
        #[cfg(unix)]
        {
            use std::os::unix::process::CommandExt;
            command.process_group(0);
        }

        // Interactive adapters get a terminal: without one Claude Code and
        // Codex refuse to start an interactive session. Deliberately no
        // controlling-terminal setup between fork and exec (see `pty.rs`).
        #[cfg(unix)]
        let pty = if adapter.attach_protocol == "pty" {
            let rows = u16_param(params, "rows").unwrap_or(DEFAULT_ROWS);
            let cols = u16_param(params, "cols").unwrap_or(DEFAULT_COLS);
            match Pty::open(rows, cols) {
                Ok(pty) => Some(Arc::new(pty)),
                Err(error) => {
                    append_event(
                        &events,
                        &sequence,
                        "status",
                        None,
                        &format!("pty unavailable ({error}); using pipes"),
                    );
                    None
                }
            }
        } else {
            None
        };
        #[cfg(unix)]
        let transport = if let Some(pty) = &pty {
            command
                .stdin(Stdio::from(pty.open_slave()?))
                .stdout(Stdio::from(pty.open_slave()?))
                .stderr(Stdio::from(pty.open_slave()?));
            if env::var_os("TERM").is_none() {
                command.env("TERM", "xterm-256color");
            }
            "pty"
        } else {
            command
                .stdin(Stdio::piped())
                .stdout(Stdio::piped())
                .stderr(Stdio::piped());
            "pipe"
        };
        #[cfg(not(unix))]
        let transport = {
            command
                .stdin(Stdio::piped())
                .stdout(Stdio::piped())
                .stderr(Stdio::piped());
            "pipe"
        };

        let mut child = command
            .spawn()
            .map_err(|error| format!("launch {adapter_id}: {error}"))?;
        let pid = child.id();
        let exited = Arc::new(AtomicBool::new(false));
        #[cfg(unix)]
        if let Some(pty) = &pty {
            spawn_pty_reader(
                pty.clone(),
                exited.clone(),
                events.clone(),
                sequence.clone(),
            );
        }
        if let Some(stdout) = child.stdout.take() {
            spawn_reader(stdout, "stdout", events.clone(), sequence.clone());
        }
        if let Some(stderr) = child.stderr.take() {
            spawn_reader(stderr, "stderr", events.clone(), sequence.clone());
        }
        let record = HarnessSession {
            session_id: session_id.clone(),
            adapter_id: adapter_id.into(),
            workspace,
            pid,
            status: "running".into(),
            started_at: unix_seconds(),
            transport: Some(transport.into()),
        };
        write_session(&directory, &record)?;
        append_event(&events, &sequence, "status", None, "running");
        self.sessions.insert(
            session_id.clone(),
            ManagedSession {
                record: record.clone(),
                child,
                events,
                sequence,
                exited,
                #[cfg(unix)]
                pty,
            },
        );
        serde_json::to_value(record).map_err(|error| error.to_string())
    }

    fn attach(&self, session_id: &str) -> Result<Value, String> {
        let record = read_session(&self.session_dir(session_id))?;
        Ok(json!({"session": record, "events": read_events(&self.session_dir(session_id))?}))
    }

    fn events(&self, session_id: &str, after_seq: u64) -> Result<Value, String> {
        let directory = self.session_dir(session_id);
        let record = read_session(&directory)?;
        let events = read_events(&directory)?
            .into_iter()
            .filter(|event| event.seq > after_seq)
            .collect::<Vec<_>>();
        Ok(json!({"session_id": session_id, "status": record.status, "events": events}))
    }

    /// Delivers operator input to a terminal-backed session. Only the byte
    /// count enters the local event stream: keystrokes may carry secrets.
    fn input(&mut self, session_id: &str, bytes: &[u8]) -> Result<Value, String> {
        let session = self
            .sessions
            .get(session_id)
            .ok_or("session is not running in this daemon")?;
        if session.record.status != "running" {
            return Err(format!("session is {}", session.record.status));
        }
        #[cfg(unix)]
        {
            let pty = session
                .pty
                .as_ref()
                .ok_or("session has no terminal; it was launched with pipes")?;
            pty.write_all(bytes)?;
            append_event(
                &session.events,
                &session.sequence,
                "input",
                Some("pty"),
                &format!("{} bytes", bytes.len()),
            );
            Ok(json!({"session_id": session_id, "bytes": bytes.len()}))
        }
        #[cfg(not(unix))]
        {
            let _ = bytes;
            Err(
                "operator input requires a terminal, which this platform build does not allocate"
                    .into(),
            )
        }
    }

    fn interrupt(&mut self, session_id: &str) -> Result<Value, String> {
        let session = self
            .sessions
            .get(session_id)
            .ok_or("session is not running in this daemon")?;
        if session.record.status != "running" {
            return Err(format!("session is {}", session.record.status));
        }
        #[cfg(unix)]
        {
            if session.pty.is_none() {
                return Err("session has no terminal; it was launched with pipes".into());
            }
            let pid = session.record.pid as i32;
            // Each managed harness owns a process group. The PTY has no
            // controlling-terminal setup, so a literal Ctrl+C byte cannot
            // reliably produce the terminal's usual foreground-group signal.
            // SAFETY: kill takes plain integers and has no memory-safety preconditions.
            if unsafe { libc::kill(-pid, libc::SIGINT) } == -1 {
                return Err(format!(
                    "interrupt harness: {}",
                    std::io::Error::last_os_error()
                ));
            }
            append_event(
                &session.events,
                &session.sequence,
                "control",
                Some("pty"),
                "interrupt",
            );
            Ok(json!({"session_id": session_id, "signal": "SIGINT"}))
        }
        #[cfg(not(unix))]
        {
            Err("terminal interrupt is unavailable on this platform".into())
        }
    }

    fn resize(&mut self, session_id: &str, rows: u16, cols: u16) -> Result<Value, String> {
        let session = self
            .sessions
            .get_mut(session_id)
            .ok_or("session is not running in this daemon")?;
        if session.record.status != "running" {
            return Err(format!("session is {}", session.record.status));
        }
        #[cfg(unix)]
        {
            let pty = session
                .pty
                .as_ref()
                .ok_or("session has no terminal; it was launched with pipes")?;
            pty.resize(rows, cols)?;
            // This PTY has no controlling-terminal setup, so the kernel will
            // not deliver SIGWINCH to the child process group automatically.
            // SAFETY: kill takes plain integers and has no memory-safety preconditions.
            let _ = unsafe { libc::kill(-(session.record.pid as i32), libc::SIGWINCH) };
            Ok(json!({"session_id": session_id, "rows": rows, "cols": cols}))
        }
        #[cfg(not(unix))]
        {
            let _ = (rows, cols);
            Err("terminal resize is unavailable on this platform".into())
        }
    }

    fn control(&mut self, session_id: &str, target: &str) -> Result<Value, String> {
        let directory = self.session_dir(session_id);
        let managed = self.sessions.get_mut(session_id);
        let mut record = match managed.as_ref() {
            Some(session) => session.record.clone(),
            None => read_session(&directory)?,
        };
        if matches!(record.status.as_str(), "exited" | "stopped") {
            if target == "stopped" {
                return serde_json::to_value(record).map_err(|error| error.to_string());
            }
            return Err(format!("session is already {}", record.status));
        }
        signal_process(record.pid, target, managed)?;
        record.status = target.into();
        write_session(&directory, &record)?;
        if let Some(session) = self.sessions.get_mut(session_id) {
            session.record.status = target.into();
            append_event(&session.events, &session.sequence, "status", None, target);
        }
        serde_json::to_value(record).map_err(|error| error.to_string())
    }

    /// Records exits. Called on every daemon tick as well as before each
    /// request, so a finished session is reported and its reader released
    /// without waiting for the next command.
    pub(crate) fn refresh(&mut self) {
        let mut exited = Vec::new();
        for (id, session) in &mut self.sessions {
            if let Ok(Some(status)) = session.child.try_wait() {
                session.record.status = "exited".into();
                session.exited.store(true, Ordering::SeqCst);
                let _ = write_session(&self.paths.data.join("sessions").join(id), &session.record);
                append_event(
                    &session.events,
                    &session.sequence,
                    "status",
                    None,
                    &format!("exited:{}", status.code().unwrap_or(-1)),
                );
                exited.push(id.clone());
            }
        }
        for id in exited {
            self.sessions.remove(&id);
        }
    }

    fn session_dir(&self, session_id: &str) -> PathBuf {
        self.paths.data.join("sessions").join(session_id)
    }
}

impl Drop for SessionManager {
    fn drop(&mut self) {
        self.stop_all();
    }
}

/// Enforces `allowed_model_providers` and `require_company_gateway` at the
/// only point the device plane touches a model provider: the environment of
/// the child it launches.
///
/// - A non-empty `allowed_model_providers` must name the adapter's vendor
///   (`anthropic` for Claude Code, `openai` for Codex), unless the policy
///   requires the company gateway and lists `company-gateway`.
/// - `require_company_gateway` points the harness at the policy's
///   `company_gateway_url` (`ANTHROPIC_BASE_URL` / `OPENAI_BASE_URL`) and
///   strips vendor keys from the child's environment; nothing from the
///   keychain or the daemon's own environment can route around it.
fn apply_model_provider_policy(
    command: &mut Command,
    adapter_id: &str,
    policy: &crate::DevicePolicy,
) -> Result<(), String> {
    let (provider, base_url_var, key_var) = match adapter_id {
        "claude-code" => ("anthropic", "ANTHROPIC_BASE_URL", "ANTHROPIC_API_KEY"),
        "codex" => ("openai", "OPENAI_BASE_URL", "OPENAI_API_KEY"),
        _ => return Ok(()),
    };
    let providers = &policy.allowed_model_providers;
    let gateway_listed = providers.iter().any(|entry| entry == "company-gateway");
    if !providers.is_empty()
        && !providers.iter().any(|entry| entry == provider)
        && !(policy.require_company_gateway && gateway_listed)
    {
        return Err(format!(
            "model provider `{provider}` for `{adapter_id}` is not in policy allowed_model_providers"
        ));
    }
    if policy.require_company_gateway {
        let url = policy
            .company_gateway_url
            .as_deref()
            .ok_or("policy requires the company gateway but names no company_gateway_url")?;
        command.env(base_url_var, url).env_remove(key_var);
        return Ok(());
    }
    if let Some((name, secret)) = keychain_provider_secret(adapter_id) {
        command.env(name, secret);
    }
    Ok(())
}

fn required_str<'a>(params: &'a Value, key: &str) -> Result<&'a str, String> {
    params
        .get(key)
        .and_then(Value::as_str)
        .filter(|value| !value.trim().is_empty())
        .ok_or_else(|| format!("{key} is required"))
}

fn required_session_id(params: &Value) -> Result<&str, String> {
    let session_id = required_str(params, "session_id")?;
    Uuid::parse_str(session_id).map_err(|_| "session_id must be a UUID".to_string())?;
    Ok(session_id)
}

fn u16_param(params: &Value, key: &str) -> Option<u16> {
    params
        .get(key)
        .and_then(Value::as_u64)
        .and_then(|value| u16::try_from(value).ok())
        .filter(|value| *value > 0)
}

fn optional_u64(params: &Value, key: &str) -> Result<Option<u64>, String> {
    match params.get(key) {
        None => Ok(None),
        Some(value) => value
            .as_u64()
            .map(Some)
            .ok_or_else(|| format!("{key} must be a non-negative integer")),
    }
}

fn input_bytes(params: &Value) -> Result<Vec<u8>, String> {
    if let Some(bytes) = params.get("bytes") {
        let values = bytes
            .as_array()
            .ok_or("bytes must be an array of byte values")?;
        return values
            .iter()
            .map(|value| {
                value
                    .as_u64()
                    .and_then(|byte| u8::try_from(byte).ok())
                    .ok_or_else(|| "bytes must contain only integers from 0 to 255".into())
            })
            .collect();
    }
    params
        .get("text")
        .and_then(Value::as_str)
        .map(|text| text.as_bytes().to_vec())
        .ok_or_else(|| "text or bytes is required".into())
}

fn spawn_reader(
    reader: impl std::io::Read + Send + 'static,
    stream: &'static str,
    events: Arc<Mutex<File>>,
    sequence: Arc<AtomicU64>,
) {
    thread::spawn(move || {
        for line in BufReader::new(reader).lines() {
            match line {
                Ok(line) => append_output_event(&events, &sequence, stream, &line, true),
                Err(error) => {
                    append_event(
                        &events,
                        &sequence,
                        "error",
                        Some(stream),
                        &error.to_string(),
                    );
                    break;
                }
            }
        }
    });
}

/// Streams terminal output as events: complete lines as they arrive, and a
/// partial line once it has waited `PARTIAL_LINE_FLUSH`. Stops after the
/// child has exited and the master has been drained.
#[cfg(unix)]
fn spawn_pty_reader(
    pty: Arc<Pty>,
    exited: Arc<AtomicBool>,
    events: Arc<Mutex<File>>,
    sequence: Arc<AtomicU64>,
) {
    thread::spawn(move || {
        let mut buf = [0u8; 4096];
        let mut pending: Vec<u8> = Vec::new();
        let mut last_data = Instant::now();
        loop {
            let ready = match pty.wait_readable(Duration::from_millis(50)) {
                Ok(ready) => ready,
                Err(error) => {
                    append_event(&events, &sequence, "error", Some("pty"), &error);
                    break;
                }
            };
            let mut closed = false;
            if ready {
                match pty.read(&mut buf) {
                    Ok(Some(0)) => closed = true,
                    Ok(Some(n)) => {
                        pending.extend_from_slice(&buf[..n]);
                        last_data = Instant::now();
                    }
                    Ok(None) => {}
                    Err(error) => {
                        append_event(&events, &sequence, "error", Some("pty"), &error);
                        break;
                    }
                }
            }
            while let Some(end) = pending.iter().position(|byte| *byte == b'\n') {
                let line: Vec<u8> = pending.drain(..=end).collect();
                emit_terminal_line(&events, &sequence, &line, true);
            }
            if !pending.is_empty() && last_data.elapsed() >= PARTIAL_LINE_FLUSH {
                emit_terminal_line(&events, &sequence, &pending, false);
                pending.clear();
            }
            if closed || (exited.load(Ordering::SeqCst) && !ready) {
                if !pending.is_empty() {
                    emit_terminal_line(&events, &sequence, &pending, false);
                }
                break;
            }
        }
    });
}

#[cfg(unix)]
fn emit_terminal_line(
    events: &Arc<Mutex<File>>,
    sequence: &Arc<AtomicU64>,
    bytes: &[u8],
    newline: bool,
) {
    let display_bytes = if newline {
        let without_line_feed = bytes.strip_suffix(b"\n").unwrap_or(bytes);
        without_line_feed
            .strip_suffix(b"\r")
            .unwrap_or(without_line_feed)
    } else {
        bytes
    };
    let message = String::from_utf8_lossy(display_bytes);
    append_event_with_newline(
        events,
        sequence,
        "output",
        Some("pty"),
        &message,
        newline,
        Some(encode_base64(bytes)),
    );
}

fn append_output_event(
    events: &Arc<Mutex<File>>,
    sequence: &Arc<AtomicU64>,
    stream: &str,
    message: &str,
    newline: bool,
) {
    append_event_with_newline(
        events,
        sequence,
        "output",
        Some(stream),
        message,
        newline,
        None,
    );
}

fn append_event(
    events: &Arc<Mutex<File>>,
    sequence: &Arc<AtomicU64>,
    kind: &str,
    stream: Option<&str>,
    message: &str,
) {
    append_event_with_newline(events, sequence, kind, stream, message, false, None);
}

fn append_event_with_newline(
    events: &Arc<Mutex<File>>,
    sequence: &Arc<AtomicU64>,
    kind: &str,
    stream: Option<&str>,
    message: &str,
    newline: bool,
    output_base64: Option<String>,
) {
    let event = HarnessEvent {
        seq: sequence.fetch_add(1, Ordering::SeqCst),
        occurred_at_ms: unix_millis(),
        kind: kind.into(),
        stream: stream.map(str::to_owned),
        message: message.into(),
        newline,
        output_base64,
    };
    if let Ok(mut file) = events.lock() {
        let _ = serde_json::to_writer(&mut *file, &event);
        let _ = file.write_all(b"\n");
        let _ = file.flush();
    }
}

fn encode_base64(bytes: &[u8]) -> String {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut encoded = Vec::with_capacity(bytes.len().div_ceil(3) * 4);
    for chunk in bytes.chunks(3) {
        let first = chunk[0];
        let second = chunk.get(1).copied();
        let third = chunk.get(2).copied();
        encoded.push(TABLE[(first >> 2) as usize]);
        encoded.push(TABLE[(((first & 0x03) << 4) | second.unwrap_or(0) >> 4) as usize]);
        encoded.push(match second {
            Some(second) => TABLE[(((second & 0x0f) << 2) | third.unwrap_or(0) >> 6) as usize],
            None => b'=',
        });
        encoded.push(match third {
            Some(third) => TABLE[(third & 0x3f) as usize],
            None => b'=',
        });
    }
    String::from_utf8(encoded).expect("base64 output is ASCII")
}

fn write_session(directory: &Path, record: &HarnessSession) -> Result<(), String> {
    fs::write(
        directory.join("session.json"),
        serde_json::to_vec_pretty(record).map_err(|error| error.to_string())?,
    )
    .map_err(|error| format!("write session state: {error}"))
}

fn read_session(directory: &Path) -> Result<HarnessSession, String> {
    let contents = fs::read_to_string(directory.join("session.json"))
        .map_err(|error| format!("read session: {error}"))?;
    serde_json::from_str(&contents).map_err(|error| format!("parse session: {error}"))
}

fn read_events(directory: &Path) -> Result<Vec<HarnessEvent>, String> {
    let contents = fs::read_to_string(directory.join("events.jsonl")).unwrap_or_default();
    Ok(contents
        .lines()
        .filter_map(|line| serde_json::from_str(line).ok())
        .collect())
}

#[cfg(unix)]
fn signal_process(
    pid: u32,
    target: &str,
    managed: Option<&mut ManagedSession>,
) -> Result<(), String> {
    let signal = match target {
        "paused" => libc::SIGSTOP,
        "running" => libc::SIGCONT,
        "stopped" => libc::SIGTERM,
        _ => return Err("invalid session state".into()),
    };
    // SAFETY: kill takes plain integers and has no memory-safety preconditions.
    let result = unsafe { libc::kill(-(pid as i32), signal) };
    if result == 0 {
        Ok(())
    } else if target == "stopped" {
        if let Some(session) = managed {
            session.child.kill().map_err(|error| error.to_string())
        } else {
            Err(std::io::Error::last_os_error().to_string())
        }
    } else {
        Err(std::io::Error::last_os_error().to_string())
    }
}

#[cfg(windows)]
fn signal_process(
    _: u32,
    target: &str,
    managed: Option<&mut ManagedSession>,
) -> Result<(), String> {
    if target == "stopped" {
        managed
            .ok_or("session process is not owned by this daemon")?
            .child
            .kill()
            .map_err(|error| error.to_string())
    } else {
        Err("pause/resume is not yet implemented on Windows".into())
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

#[cfg(target_os = "macos")]
fn keychain_provider_secret(adapter_id: &str) -> Option<(&'static str, String)> {
    let (account, variable) = match adapter_id {
        "claude-code" => ("anthropic-api-key", "ANTHROPIC_API_KEY"),
        "codex" => ("openai-api-key", "OPENAI_API_KEY"),
        _ => return None,
    };
    let output = Command::new("security")
        .args([
            "find-generic-password",
            "-w",
            "-s",
            "com.companyos.desktop",
            "-a",
            account,
        ])
        .output()
        .ok()?;
    if !output.status.success() {
        return None;
    }
    let secret = String::from_utf8(output.stdout).ok()?.trim().to_owned();
    (!secret.is_empty()).then_some((variable, secret))
}

#[cfg(not(target_os = "macos"))]
fn keychain_provider_secret(_: &str) -> Option<(&'static str, String)> {
    None
}
