use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::HashMap;
use std::fs::{self, Metadata, OpenOptions};
use std::io::{BufRead, BufReader, Read, Write};
use std::os::unix::fs::{FileTypeExt, MetadataExt, OpenOptionsExt, PermissionsExt};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};
use uuid::Uuid;

const MAX_FRAME: u64 = 1024 * 1024;
const MAX_CLIENTS: usize = 32;
const IO_TIMEOUT: Duration = Duration::from_secs(5);

#[derive(Clone)]
pub struct BrokerConfig {
    pub socket_path: PathBuf,
    pub allowed_root: PathBuf,
    pub lease_ttl: Duration,
    pub open_timeout: Duration,
}

impl BrokerConfig {
    fn validate(&mut self) -> Result<(), String> {
        if !self.socket_path.is_absolute() || !self.allowed_root.is_absolute() {
            return Err("socket and root must be absolute paths".into());
        }
        if self.lease_ttl.is_zero() || self.open_timeout.is_zero() {
            return Err("timeouts must be positive".into());
        }
        let root_meta =
            fs::symlink_metadata(&self.allowed_root).map_err(|e| format!("root: {e}"))?;
        if !root_meta.is_dir()
            || root_meta.file_type().is_symlink()
            || root_meta.mode() & 0o002 != 0
        {
            return Err("allowed root must be a real, non-world-writable directory".into());
        }
        self.allowed_root = self
            .allowed_root
            .canonicalize()
            .map_err(|e| format!("root: {e}"))?;
        let parent = self
            .socket_path
            .parent()
            .ok_or("socket parent is unavailable")?;
        let parent_meta =
            fs::symlink_metadata(parent).map_err(|e| format!("socket parent: {e}"))?;
        if !parent_meta.is_dir()
            || parent_meta.file_type().is_symlink()
            || parent_meta.uid() != effective_uid()
            || parent_meta.mode() & 0o7777 != 0o700
        {
            return Err(
                "socket parent must be a real mode-0700 directory owned by this user".into(),
            );
        }
        if fs::symlink_metadata(&self.socket_path).is_ok() {
            return Err("socket path already exists; refusing to replace it".into());
        }
        Ok(())
    }
}

#[derive(Debug, Deserialize)]
struct RpcRequest {
    v: u8,
    id: String,
    method: String,
    #[serde(default)]
    params: Value,
}

#[derive(Debug, Serialize, Deserialize)]
struct RpcResponse {
    v: u8,
    id: String,
    ok: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    result: Option<Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    error: Option<String>,
}

fn read_frame(stream: &UnixStream) -> Result<Vec<u8>, String> {
    let mut frame = Vec::new();
    let mut reader = BufReader::new(stream.take(MAX_FRAME + 1));
    reader
        .read_until(b'\n', &mut frame)
        .map_err(|e| format!("read frame: {e}"))?;
    if frame.is_empty() || frame.len() as u64 > MAX_FRAME || !frame.ends_with(b"\n") {
        return Err("invalid or oversized NDJSON frame".into());
    }
    Ok(frame)
}

fn write_frame(stream: &mut UnixStream, value: &impl Serialize) -> Result<(), String> {
    let mut bytes = serde_json::to_vec(value).map_err(|e| format!("encode frame: {e}"))?;
    if bytes.len() as u64 >= MAX_FRAME {
        return Err("response frame exceeds limit".into());
    }
    bytes.push(b'\n');
    stream
        .write_all(&bytes)
        .map_err(|e| format!("write frame: {e}"))
}

fn effective_uid() -> u32 {
    // SAFETY: geteuid takes no arguments and cannot fail.
    unsafe { libc::geteuid() }
}

#[cfg(target_os = "macos")]
fn peer_uid(stream: &UnixStream) -> Result<u32, String> {
    use std::os::fd::AsRawFd;
    let mut uid = 0;
    let mut gid = 0;
    // SAFETY: the fd is owned by the borrowed stream and both out-pointers are
    // writable locals of the uid_t/gid_t types getpeereid expects.
    let result = unsafe { libc::getpeereid(stream.as_raw_fd(), &mut uid, &mut gid) };
    if result == 0 {
        Ok(uid)
    } else {
        Err("peer credentials unavailable".into())
    }
}

#[cfg(target_os = "linux")]
fn peer_uid(stream: &UnixStream) -> Result<u32, String> {
    use std::os::fd::AsRawFd;
    let mut cred = std::mem::MaybeUninit::<libc::ucred>::uninit();
    let mut len = std::mem::size_of::<libc::ucred>() as libc::socklen_t;
    // SAFETY: the fd is owned by the borrowed stream; cred is writable for len bytes,
    // and len is a writable local holding exactly that size.
    let result = unsafe {
        libc::getsockopt(
            stream.as_raw_fd(),
            libc::SOL_SOCKET,
            libc::SO_PEERCRED,
            cred.as_mut_ptr().cast(),
            &mut len,
        )
    };
    if result == 0 && len as usize == std::mem::size_of::<libc::ucred>() {
        // SAFETY: getsockopt succeeded and wrote a full ucred (len was checked above).
        Ok(unsafe { cred.assume_init() }.uid)
    } else {
        Err("peer credentials unavailable".into())
    }
}

#[cfg(not(any(target_os = "macos", target_os = "linux")))]
fn peer_uid(_stream: &UnixStream) -> Result<u32, String> {
    Err("peer credential verification is unsupported on this Unix platform".into())
}

pub fn request(socket: &Path, method: &str, params: Value) -> Result<Value, String> {
    let metadata = fs::symlink_metadata(socket).map_err(|e| format!("broker socket: {e}"))?;
    if !metadata.file_type().is_socket()
        || metadata.file_type().is_symlink()
        || metadata.uid() != effective_uid()
        || metadata.mode() & 0o7777 != 0o600
    {
        return Err("broker socket identity or permissions are invalid".into());
    }
    let mut stream = UnixStream::connect(socket).map_err(|e| format!("connect broker: {e}"))?;
    if peer_uid(&stream)? != effective_uid() {
        return Err("broker peer identity mismatch".into());
    }
    stream
        .set_read_timeout(Some(Duration::from_secs(120)))
        .map_err(|e| e.to_string())?;
    stream
        .set_write_timeout(Some(IO_TIMEOUT))
        .map_err(|e| e.to_string())?;
    let id = Uuid::new_v4().to_string();
    write_frame(
        &mut stream,
        &json!({"v":1,"id":id,"method":method,"params":params}),
    )?;
    let reply: RpcResponse = serde_json::from_slice(&read_frame(&stream)?)
        .map_err(|e| format!("decode response: {e}"))?;
    if reply.v != 1 || reply.id != id {
        return Err("broker response identity mismatch".into());
    }
    if reply.ok {
        Ok(reply.result.unwrap_or(Value::Null))
    } else {
        Err(reply
            .error
            .unwrap_or_else(|| "broker request rejected".into()))
    }
}

pub trait HostControl: Send {
    fn info(&mut self) -> Result<Value, String>;
    fn alive(&mut self) -> bool;
    fn stop(&mut self);
}

pub trait Launcher: Send + Sync + 'static {
    fn launch(
        &self,
        database: &Path,
        runtime_dir: &Path,
        timeout: Duration,
    ) -> Result<Box<dyn HostControl>, String>;
}

#[derive(Clone)]
pub struct IdaLauncher {
    executable: PathBuf,
}

impl IdaLauncher {
    pub fn new(executable: &Path) -> Result<Self, String> {
        let path = executable
            .canonicalize()
            .map_err(|e| format!("IDA executable: {e}"))?;
        let meta = fs::metadata(&path).map_err(|e| format!("IDA executable: {e}"))?;
        if !meta.is_file() || meta.mode() & 0o111 == 0 {
            return Err("IDA executable must be an executable file".into());
        }
        Ok(Self { executable: path })
    }
}

struct IdaHost {
    child: Child,
    socket: PathBuf,
    script: PathBuf,
    closed: bool,
}

impl IdaHost {
    fn bridge_call(&self, method: &str) -> Result<Value, String> {
        let mut stream =
            UnixStream::connect(&self.socket).map_err(|e| format!("IDA bridge: {e}"))?;
        stream
            .set_read_timeout(Some(IO_TIMEOUT))
            .map_err(|e| e.to_string())?;
        stream
            .set_write_timeout(Some(IO_TIMEOUT))
            .map_err(|e| e.to_string())?;
        let id = Uuid::new_v4().to_string();
        write_frame(&mut stream, &json!({"v":1,"id":id,"method":method}))?;
        let reply: RpcResponse = serde_json::from_slice(&read_frame(&stream)?)
            .map_err(|e| format!("IDA bridge response: {e}"))?;
        if reply.v != 1 || reply.id != id {
            return Err("IDA bridge response identity mismatch".into());
        }
        if reply.ok {
            Ok(reply.result.unwrap_or(Value::Null))
        } else {
            Err(reply
                .error
                .unwrap_or_else(|| "IDA bridge rejected request".into()))
        }
    }

    fn shutdown(&mut self) {
        if self.closed {
            return;
        }
        self.closed = true;
        let _ = self.bridge_call("quit");
        for _ in 0..30 {
            if self.child.try_wait().ok().flatten().is_some() {
                break;
            }
            thread::sleep(Duration::from_millis(100));
        }
        if self.child.try_wait().ok().flatten().is_none() {
            let _ = self.child.kill();
            let _ = self.child.wait();
        }
        let _ = fs::remove_file(&self.socket);
        let _ = fs::remove_file(&self.script);
    }
}

impl Drop for IdaHost {
    fn drop(&mut self) {
        self.shutdown();
    }
}
impl HostControl for IdaHost {
    fn info(&mut self) -> Result<Value, String> {
        self.bridge_call("info")
    }
    fn alive(&mut self) -> bool {
        self.child.try_wait().ok().flatten().is_none()
    }
    fn stop(&mut self) {
        self.shutdown();
    }
}

impl Launcher for IdaLauncher {
    fn launch(
        &self,
        database: &Path,
        runtime_dir: &Path,
        timeout: Duration,
    ) -> Result<Box<dyn HostControl>, String> {
        let key = Uuid::new_v4();
        let socket = runtime_dir.join(format!("ida-{key}.sock"));
        let script = runtime_dir.join(format!("ida-{key}.py"));
        let mut file = OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&script)
            .map_err(|e| format!("create IDA bridge: {e}"))?;
        if let Err(error) = file.write_all(include_str!("ida_bridge.py").as_bytes()) {
            let _ = fs::remove_file(&script);
            return Err(format!("write IDA bridge: {error}"));
        }
        drop(file);
        let child = Command::new(&self.executable)
            .arg("-A")
            .arg(format!("-S{}", script.display()))
            .arg(database)
            .env("COMPANYOS_IDA_BRIDGE_SOCKET", &socket)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn();
        let child = match child {
            Ok(child) => child,
            Err(error) => {
                let _ = fs::remove_file(&script);
                return Err(format!("launch IDA: {error}"));
            }
        };
        let mut host = IdaHost {
            child,
            socket,
            script,
            closed: false,
        };
        let deadline = Instant::now() + timeout;
        while Instant::now() < deadline {
            if !host.alive() {
                return Err("IDA exited before bridge became ready".into());
            }
            if host.socket.exists() {
                if let Ok(info) = host.bridge_call("info") {
                    let reported = info
                        .get("database_path")
                        .and_then(Value::as_str)
                        .unwrap_or("");
                    if Path::new(reported).canonicalize().ok().as_deref() == Some(database) {
                        return Ok(Box::new(host));
                    }
                    return Err("IDA opened a different database path".into());
                }
            }
            thread::sleep(Duration::from_millis(100));
        }
        Err("IDA bridge did not become ready before deadline".into())
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
struct FileId {
    device: u64,
    inode: u64,
}
impl FileId {
    fn of(meta: &Metadata) -> Self {
        Self {
            device: meta.dev(),
            inode: meta.ino(),
        }
    }
}

fn checked_database(root: &Path, requested: &str) -> Result<(PathBuf, FileId), String> {
    let path = Path::new(requested);
    if !path.is_absolute() {
        return Err("database path must be absolute".into());
    }
    let original = fs::symlink_metadata(path).map_err(|e| format!("database path: {e}"))?;
    if original.file_type().is_symlink() || !original.is_file() {
        return Err("database must be a regular non-symlink file".into());
    }
    let canonical = path
        .canonicalize()
        .map_err(|e| format!("database path: {e}"))?;
    if !canonical.starts_with(root) {
        return Err("database is outside allowed root".into());
    }
    let ext = canonical.extension().and_then(|s| s.to_str()).unwrap_or("");
    if !ext.eq_ignore_ascii_case("idb") && !ext.eq_ignore_ascii_case("i64") {
        return Err("database must be an existing .idb or .i64 file".into());
    }
    let meta = fs::metadata(&canonical).map_err(|e| format!("database path: {e}"))?;
    Ok((canonical, FileId::of(&meta)))
}

struct HostEntry {
    id: String,
    file_id: FileId,
    leases: HashMap<String, Instant>,
    host: Box<dyn HostControl>,
}

impl Drop for HostEntry {
    fn drop(&mut self) {
        self.host.stop();
    }
}

struct BrokerState {
    hosts: Mutex<HashMap<PathBuf, HostEntry>>,
    stop: AtomicBool,
    config: BrokerConfig,
    launcher: Arc<dyn Launcher>,
}

impl BrokerState {
    fn reap(&self) {
        if let Ok(mut hosts) = self.hosts.lock() {
            let now = Instant::now();
            hosts.retain(|_, entry| {
                entry.leases.retain(|_, expiry| *expiry > now);
                if !entry.leases.is_empty() && entry.host.alive() {
                    return true;
                }
                false
            });
        }
    }

    fn dispatch(&self, method: &str, params: &Value) -> Result<Value, String> {
        match method {
            "broker.ping" => Ok(json!({"status":"ready","protocol":1})),
            "broker.shutdown" => {
                self.stop.store(true, Ordering::SeqCst);
                Ok(json!({"stopping":true}))
            }
            "host.open" => {
                let path = param(params, "path")?;
                let (path, file_id) = checked_database(&self.config.allowed_root, path)?;
                let mut hosts = self.hosts.lock().map_err(|_| "broker state poisoned")?;
                if let Some(entry) = hosts.get_mut(&path) {
                    if entry.file_id != file_id {
                        return Err("database_replaced_while_host_active".into());
                    }
                    if entry.host.alive() && entry.host.info().is_ok() {
                        let lease_id = Uuid::new_v4().to_string();
                        entry
                            .leases
                            .insert(lease_id.clone(), Instant::now() + self.config.lease_ttl);
                        return Ok(
                            json!({"host_id":entry.id,"lease_id":lease_id,"reused":true,"path":path}),
                        );
                    }
                }
                hosts.remove(&path);
                let host = self.launcher.launch(
                    &path,
                    self.config
                        .socket_path
                        .parent()
                        .ok_or("socket parent missing")?,
                    self.config.open_timeout,
                )?;
                let observed =
                    FileId::of(&fs::metadata(&path).map_err(|e| format!("database changed: {e}"))?);
                if observed != file_id {
                    return Err("database_replaced_during_open".into());
                }
                let host_id = Uuid::new_v4().to_string();
                let lease_id = Uuid::new_v4().to_string();
                hosts.insert(
                    path.clone(),
                    HostEntry {
                        id: host_id.clone(),
                        file_id,
                        leases: HashMap::from([(
                            lease_id.clone(),
                            Instant::now() + self.config.lease_ttl,
                        )]),
                        host,
                    },
                );
                Ok(json!({"host_id":host_id,"lease_id":lease_id,"reused":false,"path":path}))
            }
            "host.info" | "host.renew" | "host.release" => {
                let host_id = param(params, "host_id")?;
                let lease_id = param(params, "lease_id")?;
                let mut hosts = self.hosts.lock().map_err(|_| "broker state poisoned")?;
                let path = hosts
                    .iter()
                    .find(|(_, entry)| entry.id == host_id)
                    .map(|(path, _)| path.clone())
                    .ok_or("unknown_host")?;
                let entry = hosts.get_mut(&path).ok_or("unknown_host")?;
                let expiry = entry.leases.get(lease_id).ok_or("unknown_lease")?;
                if *expiry <= Instant::now() {
                    return Err("lease_expired".into());
                }
                if method == "host.release" {
                    entry.leases.remove(lease_id);
                    let remaining = entry.leases.len();
                    if remaining == 0 {
                        hosts.remove(&path);
                    }
                    return Ok(json!({"released":true,"remaining_leases":remaining}));
                }
                if !entry.host.alive() {
                    return Err("host_exited".into());
                }
                let info = entry.host.info()?;
                entry
                    .leases
                    .insert(lease_id.to_string(), Instant::now() + self.config.lease_ttl);
                if method == "host.renew" {
                    return Ok(
                        json!({"renewed":true,"ttl_seconds":self.config.lease_ttl.as_secs()}),
                    );
                }
                Ok(json!({"host_id":host_id,"path":path,"info":info}))
            }
            "host.list" => {
                let hosts = self.hosts.lock().map_err(|_| "broker state poisoned")?;
                Ok(
                    json!({"hosts":hosts.iter().map(|(path, entry)| json!({"host_id":entry.id,"path":path,"leases":entry.leases.len()})).collect::<Vec<_>>() }),
                )
            }
            _ => Err("unknown_method".into()),
        }
    }
}

fn param<'a>(params: &'a Value, key: &str) -> Result<&'a str, String> {
    params
        .get(key)
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| format!("missing_{key}"))
}

fn serve_client(mut stream: UnixStream, state: Arc<BrokerState>) {
    let _ = stream.set_read_timeout(Some(IO_TIMEOUT));
    let _ = stream.set_write_timeout(Some(IO_TIMEOUT));
    if peer_uid(&stream).ok() != Some(effective_uid()) {
        return;
    }
    let frame = match read_frame(&stream) {
        Ok(frame) => frame,
        Err(_) => return,
    };
    let parsed: RpcRequest = match serde_json::from_slice(&frame) {
        Ok(value) => value,
        Err(_) => return,
    };
    let result = if parsed.v != 1 || parsed.id.is_empty() || parsed.id.len() > 128 {
        Err("unsupported_protocol_or_id".into())
    } else {
        state.dispatch(&parsed.method, &parsed.params)
    };
    let response = match result {
        Ok(value) => RpcResponse {
            v: 1,
            id: parsed.id,
            ok: true,
            result: Some(value),
            error: None,
        },
        Err(error) => RpcResponse {
            v: 1,
            id: parsed.id,
            ok: false,
            result: None,
            error: Some(error),
        },
    };
    let _ = write_frame(&mut stream, &response);
}

struct SocketGuard(PathBuf);
impl Drop for SocketGuard {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.0);
    }
}

pub fn run(mut config: BrokerConfig, launcher: Arc<dyn Launcher>) -> Result<(), String> {
    config.validate()?;
    let listener =
        UnixListener::bind(&config.socket_path).map_err(|e| format!("bind broker: {e}"))?;
    let _guard = SocketGuard(config.socket_path.clone());
    fs::set_permissions(&config.socket_path, fs::Permissions::from_mode(0o600))
        .map_err(|e| format!("protect broker socket: {e}"))?;
    listener
        .set_nonblocking(true)
        .map_err(|e| format!("configure broker: {e}"))?;
    let state = Arc::new(BrokerState {
        hosts: Mutex::new(HashMap::new()),
        stop: AtomicBool::new(false),
        config,
        launcher,
    });
    let active = Arc::new(AtomicUsize::new(0));
    while !state.stop.load(Ordering::SeqCst) {
        state.reap();
        match listener.accept() {
            Ok((stream, _)) => {
                if active.fetch_add(1, Ordering::SeqCst) >= MAX_CLIENTS {
                    active.fetch_sub(1, Ordering::SeqCst);
                    continue;
                }
                let state = state.clone();
                let active = active.clone();
                thread::spawn(move || {
                    serve_client(stream, state);
                    active.fetch_sub(1, Ordering::SeqCst);
                });
            }
            Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                thread::sleep(Duration::from_millis(50))
            }
            Err(error) => return Err(format!("accept broker connection: {error}")),
        }
    }
    while active.load(Ordering::SeqCst) > 0 {
        thread::sleep(Duration::from_millis(20));
    }
    if let Ok(mut hosts) = state.hosts.lock() {
        hosts.clear();
    }
    Ok(())
}
