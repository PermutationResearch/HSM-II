//! The exec server that runs *inside* a sandbox (`company-os-remote-execd`).
//!
//! It is the only process the control plane talks to. It holds the run's
//! verifying key, the read-only memory projection, and the artifacts the host
//! uploaded. It never holds a signing key or any provider credential, so a
//! compromised sandbox can run its own uploaded programs until the grant
//! expires, and nothing more.
//!
//! Directory layout under `root` (created by the provider before boot):
//!
//! ```text
//! workspace/   cwd and HOME of every command
//! memory/      read-only projection (projection.json)
//! proposals/   commands drop MemoryProposal JSON files here
//! artifacts/   digest-named, uploaded executables
//! tmp/         TMPDIR
//! ```

use crate::http::{self, Request, Response};
use crate::protocol::{
    sha256_hex, CollectedProposal, ExecRequest, ExecResponse, HealthResponse, MemoryProposal,
    ProposalsResponse, RejectedProposal, ShutdownResponse, MAX_PROPOSALS, MAX_PROPOSAL_BYTES,
    MEMORY_PROPOSAL_SCHEMA, PROJECTION_FILE,
};
use anyhow::{anyhow, Context, Result};
use base64::{engine::general_purpose::STANDARD, Engine as _};
use company_os_run_capability::{verify_encoded, VerificationTime};
use std::fs::{self, OpenOptions};
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
use std::os::unix::process::{CommandExt, ExitStatusExt};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
use uuid::Uuid;

/// One uploaded executable. Larger artifacts belong in the sandbox image.
pub const MAX_ARTIFACT_BYTES: usize = 256 * 1024 * 1024;
const MAX_JSON_BODY_BYTES: usize = 1024 * 1024;
/// Per-stream capture cap. Output past it is drained and dropped.
pub const MAX_OUTPUT_BYTES: usize = 8 * 1024 * 1024;
const IO_TIMEOUT: Duration = Duration::from_secs(30);
const MAX_EXEC_TIMEOUT_MS: u64 = 3_600_000;

#[derive(Clone, Debug)]
pub struct ServerConfig {
    pub root: PathBuf,
    pub run_id: Uuid,
    pub company_id: Uuid,
    pub verifying_key: [u8; 32],
    /// Run commands as this uid and gid instead of the server's own. A guest
    /// server is root, so ownership keeps commands off the memory projection,
    /// the artifacts, and the server.
    pub command_uid: Option<u32>,
    /// Require a private Linux network namespace for every uploaded executable.
    pub offline: bool,
}

impl ServerConfig {
    fn workspace(&self) -> PathBuf {
        self.root.join("workspace")
    }
    fn memory(&self) -> PathBuf {
        self.root.join("memory")
    }
    fn proposals(&self) -> PathBuf {
        self.root.join("proposals")
    }
    fn artifacts(&self) -> PathBuf {
        self.root.join("artifacts")
    }
}

#[derive(Default)]
struct Totals {
    exec_count: u64,
    exec_wall_ms: u64,
    exec_cpu_ms: u64,
}

struct State {
    config: ServerConfig,
    memory_projection_digest: String,
    /// Serializes executions so the RUSAGE_CHILDREN delta belongs to one
    /// command. A run's commands are sequential in the typed lane anyway.
    exec: Mutex<Totals>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum After {
    Continue,
    Exit,
}

/// One run's exec server, independent of how requests reach it.
pub struct Server(State);

impl Server {
    pub fn load(config: ServerConfig) -> Result<Self> {
        let projection = fs::read(config.memory().join(PROJECTION_FILE))
            .context("memory projection is missing; the provider writes it before boot")?;
        Ok(Self(State {
            memory_projection_digest: format!("sha256:{}", sha256_hex(&projection)),
            config,
            exec: Mutex::new(Totals::default()),
        }))
    }

    /// Read one request, authorize it, and act on it.
    pub fn answer<R: BufRead>(&self, reader: &mut R) -> (Response, After) {
        match read_authorized(&self.0, reader) {
            Ok(request) => route(&self.0, &request),
            Err(response) => (response, After::Continue),
        }
    }
}

/// Serve until a `POST /v1/shutdown`. The caller owns lifetime limits.
pub fn serve(listener: TcpListener, server: Server) -> Result<()> {
    let server = Arc::new(server);
    for stream in listener.incoming() {
        let Ok(stream) = stream else { continue };
        let server = Arc::clone(&server);
        thread::spawn(move || {
            if let Ok(After::Exit) = handle_connection(&server, stream) {
                std::process::exit(0);
            }
        });
    }
    Ok(())
}

fn handle_connection(server: &Server, stream: TcpStream) -> Result<After> {
    stream.set_read_timeout(Some(IO_TIMEOUT))?;
    stream.set_write_timeout(Some(IO_TIMEOUT))?;
    let (response, after) = server.answer(&mut BufReader::new(&stream));
    http::write_response(&stream, &response)?;
    Ok(after)
}

/// Authorize on headers alone, then read a body sized for the route. An
/// unauthenticated caller cannot make the server buffer an artifact-sized body.
fn read_authorized<R: BufRead>(
    state: &State,
    reader: &mut R,
) -> std::result::Result<Request, Response> {
    let mut request = http::read_request_head(reader)
        .map_err(|error| Response::error(400, &format!("{error:#}")))?;
    authorize(&state.config, &request)?;
    let max_body = if request.path.starts_with("/v1/artifacts/") {
        MAX_ARTIFACT_BYTES
    } else {
        MAX_JSON_BODY_BYTES
    };
    http::read_request_body(reader, &mut request, max_body)
        .map_err(|error| Response::error(400, &format!("{error:#}")))?;
    Ok(request)
}

fn route(state: &State, request: &Request) -> (Response, After) {
    let method = request.method.as_str();
    let path = request.path.as_str();
    let result = match (method, path) {
        ("GET", "/v1/health") => Ok(Response::json(
            200,
            &HealthResponse {
                run_id: state.config.run_id,
                company_id: state.config.company_id,
                workspace_root: state.config.workspace().display().to_string(),
                memory_projection_digest: state.memory_projection_digest.clone(),
            },
        )),
        ("PUT", _) if path.starts_with("/v1/artifacts/") => upload_artifact(
            &state.config,
            &path["/v1/artifacts/".len()..],
            &request.body,
        ),
        ("POST", "/v1/exec") => exec(state, &request.body),
        ("GET", "/v1/proposals") => Ok(Response::json(200, &collect_proposals(&state.config))),
        ("POST", "/v1/shutdown") => {
            let totals = state
                .exec
                .lock()
                .map_err(|_| anyhow!("exec state poisoned"));
            return match totals {
                Ok(totals) => (
                    Response::json(
                        200,
                        &ShutdownResponse {
                            exec_count: totals.exec_count,
                            exec_wall_ms: totals.exec_wall_ms,
                            exec_cpu_ms: totals.exec_cpu_ms,
                        },
                    ),
                    After::Exit,
                ),
                Err(error) => (Response::error(500, &error.to_string()), After::Exit),
            };
        }
        _ => Ok(Response::error(404, "no such route")),
    };
    let response = result.unwrap_or_else(|error| match error.downcast::<Refusal>() {
        Ok(refusal) => Response::error(refusal.status, &refusal.message),
        Err(error) => Response::error(500, &format!("{error:#}")),
    });
    (response, After::Continue)
}

#[derive(Debug)]
struct Refusal {
    status: u16,
    message: String,
}

impl std::fmt::Display for Refusal {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(&self.message)
    }
}

impl std::error::Error for Refusal {}

fn refuse(status: u16, message: impl Into<String>) -> anyhow::Error {
    anyhow!(Refusal {
        status,
        message: message.into(),
    })
}

/// Every route requires the run's capability grant, bound to this sandbox's
/// run, company, and workspace. The grant format is
/// `Authorization: Bearer <payload>.<signature>` (both base64url, unpadded).
fn authorize(config: &ServerConfig, request: &Request) -> std::result::Result<(), Response> {
    let token = request
        .header("authorization")
        .and_then(|value| value.strip_prefix("Bearer "))
        .ok_or_else(|| Response::error(401, "missing capability grant"))?;
    let (payload, signature) = token
        .split_once('.')
        .ok_or_else(|| Response::error(401, "malformed capability grant"))?;
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|elapsed| elapsed.as_secs() as i64)
        .unwrap_or(0);
    let claims = verify_encoded(
        &config.verifying_key,
        payload,
        signature,
        VerificationTime::ActiveAt(now),
    )
    .map_err(|error| Response::error(401, &error))?;
    if claims.run_id != config.run_id || claims.company_id != config.company_id {
        return Err(Response::error(
            403,
            "capability grant is bound to another run or company",
        ));
    }
    let workspace = config.workspace();
    if !claims
        .workspace_roots
        .iter()
        .any(|root| workspace.starts_with(Path::new(root)))
    {
        return Err(Response::error(
            403,
            "capability grant does not cover this sandbox workspace",
        ));
    }
    Ok(())
}

fn parse_digest(value: &str) -> Result<String> {
    let hex = value
        .strip_prefix("sha256:")
        .ok_or_else(|| refuse(400, "artifact digest must be sha256:<hex>"))?;
    if hex.len() != 64
        || !hex
            .chars()
            .all(|character| matches!(character, '0'..='9' | 'a'..='f'))
    {
        return Err(refuse(
            400,
            "artifact digest must be 64 lowercase hex digits",
        ));
    }
    Ok(hex.to_owned())
}

fn upload_artifact(config: &ServerConfig, digest: &str, body: &[u8]) -> Result<Response> {
    let hex = parse_digest(digest)?;
    if sha256_hex(body) != hex {
        return Err(refuse(400, "artifact body does not match its digest"));
    }
    let destination = config.artifacts().join(&hex);
    if destination.is_file() {
        return Ok(Response::json(
            200,
            &serde_json::json!({ "artifact": digest }),
        ));
    }
    let staging = config
        .artifacts()
        .join(format!(".upload-{}", Uuid::new_v4()));
    let mut file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o700)
        .open(&staging)
        .context("create artifact staging file")?;
    file.write_all(body)?;
    file.sync_all()?;
    drop(file);
    fs::set_permissions(&staging, fs::Permissions::from_mode(0o555))?;
    fs::rename(&staging, &destination).context("publish artifact")?;
    Ok(Response::json(
        201,
        &serde_json::json!({ "artifact": digest }),
    ))
}

fn exec(state: &State, body: &[u8]) -> Result<Response> {
    let request: ExecRequest = serde_json::from_slice(body)
        .map_err(|error| refuse(400, format!("malformed exec request: {error}")))?;
    if request.timeout_ms == 0 || request.timeout_ms > MAX_EXEC_TIMEOUT_MS {
        return Err(refuse(400, "timeout_ms must be between 1 and 3600000"));
    }
    let hex = parse_digest(&request.artifact)?;
    let program = state.config.artifacts().join(&hex);
    if !program.is_file() {
        return Err(refuse(404, "artifact was not uploaded to this sandbox"));
    }

    let mut totals = state
        .exec
        .lock()
        .map_err(|_| anyhow!("exec state poisoned"))?;
    let config = &state.config;
    // Keep the control socket reachable, but isolate the artifact and its descendants.
    let mut command = if config.offline {
        let mut isolated = Command::new("/usr/bin/unshare");
        isolated
            .args([
                "--user",
                "--map-current-user",
                "--net",
                "--keep-caps",
                "--",
                "/bin/sh",
                "-ec",
            ])
            .arg(r#"ip link set lo up && exec "$@""#)
            .arg("offline")
            .arg(&program);
        isolated
    } else {
        Command::new(&program)
    };
    command
        .args(&request.args)
        .current_dir(config.workspace())
        .env_clear()
        .env("PATH", "/usr/bin:/bin")
        .env("HOME", config.workspace())
        .env("TMPDIR", config.root.join("tmp"))
        .env("COMPANYOS_RUN_ID", config.run_id.to_string())
        .env("COMPANYOS_MEMORY_DIR", config.memory())
        .env("COMPANYOS_PROPOSALS_DIR", config.proposals())
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        // Own process group so a timeout kills every descendant.
        .process_group(0);

    if config.offline {
        command
            .env("BLOOD_CALLS", "off")
            .env("BLOOD_OFFLINE", "1")
            .env("BLOOD_TOOLCHAIN_AUTO", "0")
            .env("CARGO_NET_OFFLINE", "true")
            .env("OTEL_SDK_DISABLED", "true")
            .env("PATH", "/usr/bin:/bin:/usr/sbin:/sbin");
    }
    if let Some(uid) = config.command_uid {
        command.uid(uid).gid(uid);
    }

    let cpu_before = children_cpu_ms();
    let started = Instant::now();
    let mut child = command.spawn().context("spawn artifact")?;
    let stdout = capped_reader(child.stdout.take());
    let stderr = capped_reader(child.stderr.take());
    let timeout = Duration::from_millis(request.timeout_ms);
    let (status, timed_out) = loop {
        if let Some(status) = child.try_wait()? {
            break (status, false);
        }
        if started.elapsed() >= timeout {
            let pid = child.id() as libc::pid_t;
            // SAFETY: signalling the process group created above.
            unsafe {
                libc::kill(-pid, libc::SIGKILL);
            }
            let status = child.wait()?;
            break (status, true);
        }
        thread::sleep(Duration::from_millis(10));
    };
    let wall_ms = started.elapsed().as_millis() as u64;
    let cpu_ms = children_cpu_ms().saturating_sub(cpu_before);
    let (stdout, stdout_truncated) = stdout
        .join()
        .map_err(|_| anyhow!("stdout reader panicked"))?;
    let (stderr, stderr_truncated) = stderr
        .join()
        .map_err(|_| anyhow!("stderr reader panicked"))?;
    totals.exec_count += 1;
    totals.exec_wall_ms += wall_ms;
    totals.exec_cpu_ms += cpu_ms;

    Ok(Response::json(
        200,
        &ExecResponse {
            exit_status: status.code(),
            signal: status.signal(),
            timed_out,
            stdout_b64: STANDARD.encode(stdout),
            stderr_b64: STANDARD.encode(stderr),
            stdout_truncated,
            stderr_truncated,
            wall_ms,
            cpu_ms,
        },
    ))
}

/// Keep the first [`MAX_OUTPUT_BYTES`] and keep draining so the child never
/// blocks on a full pipe.
fn capped_reader<R: Read + Send + 'static>(
    reader: Option<R>,
) -> thread::JoinHandle<(Vec<u8>, bool)> {
    thread::spawn(move || {
        let mut kept = Vec::new();
        let mut truncated = false;
        let Some(mut reader) = reader else {
            return (kept, truncated);
        };
        let mut buffer = [0u8; 16 * 1024];
        loop {
            match reader.read(&mut buffer) {
                Ok(0) | Err(_) => break,
                Ok(read) => {
                    let room = MAX_OUTPUT_BYTES.saturating_sub(kept.len());
                    if read > room {
                        truncated = true;
                    }
                    kept.extend_from_slice(&buffer[..read.min(room)]);
                }
            }
        }
        (kept, truncated)
    })
}

/// User + system CPU of terminated, waited-for children of this server.
fn children_cpu_ms() -> u64 {
    // SAFETY: getrusage only writes the provided struct.
    let mut usage: libc::rusage = unsafe { std::mem::zeroed() };
    if unsafe { libc::getrusage(libc::RUSAGE_CHILDREN, &mut usage) } != 0 {
        return 0;
    }
    let millis = |time: libc::timeval| time.tv_sec as u64 * 1000 + time.tv_usec as u64 / 1000;
    millis(usage.ru_utime) + millis(usage.ru_stime)
}

/// Read proposal files without following symlinks: a command could otherwise
/// point a proposal at any file the server can read.
fn collect_proposals(config: &ServerConfig) -> ProposalsResponse {
    let mut response = ProposalsResponse {
        schema: MEMORY_PROPOSAL_SCHEMA.into(),
        ..ProposalsResponse::default()
    };
    let Ok(entries) = fs::read_dir(config.proposals()) else {
        return response;
    };
    let mut names: Vec<String> = entries
        .filter_map(|entry| entry.ok())
        .map(|entry| entry.file_name().to_string_lossy().into_owned())
        .collect();
    names.sort();
    for name in names {
        if response.proposals.len() + response.rejected.len() >= MAX_PROPOSALS {
            response.rejected.push(RejectedProposal {
                file: name,
                reason: format!("more than {MAX_PROPOSALS} proposal files"),
            });
            continue;
        }
        match read_proposal(&config.proposals().join(&name)) {
            Ok((digest, proposal)) => response.proposals.push(CollectedProposal {
                file: name,
                digest,
                proposal,
            }),
            Err(error) => response.rejected.push(RejectedProposal {
                file: name,
                reason: format!("{error:#}"),
            }),
        }
    }
    response
}

fn read_proposal(path: &Path) -> Result<(String, MemoryProposal)> {
    let file = OpenOptions::new()
        .read(true)
        // Non-blocking so a FIFO left here cannot hang the server.
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(path)
        .context("open proposal (symlinks are refused)")?;
    if !file.metadata()?.is_file() {
        return Err(anyhow!("proposal is not a regular file"));
    }
    let mut bytes = Vec::new();
    file.take(MAX_PROPOSAL_BYTES + 1).read_to_end(&mut bytes)?;
    if bytes.len() as u64 > MAX_PROPOSAL_BYTES {
        return Err(anyhow!("proposal exceeds {MAX_PROPOSAL_BYTES} bytes"));
    }
    let proposal: MemoryProposal =
        serde_json::from_slice(&bytes).context("proposal is not a MemoryProposal")?;
    if proposal.kind.trim().is_empty() || proposal.content.trim().is_empty() {
        return Err(anyhow!("proposal kind and content must be non-empty"));
    }
    Ok((format!("sha256:{}", sha256_hex(&bytes)), proposal))
}

#[cfg(all(test, target_os = "linux"))]
#[test]
#[ignore = "requires an E2B Linux guest with unprivileged user namespaces and iproute2"]
fn offline_artifact_has_only_loopback() -> Result<()> {
    let root = tempfile::tempdir()?;
    let config = ServerConfig {
        root: root.path().to_owned(),
        run_id: Uuid::new_v4(),
        company_id: Uuid::new_v4(),
        verifying_key: [0; 32],
        command_uid: None,
        offline: true,
    };
    for directory in [config.memory(), config.workspace(), config.artifacts()] {
        fs::create_dir(directory)?;
    }
    fs::write(config.memory().join(PROJECTION_FILE), b"{}")?;
    let probe = br#"#!/bin/sh
set -eu
test "$BLOOD_CALLS/$CARGO_NET_OFFLINE/$OTEL_SDK_DISABLED" = off/true/true
test "$1" = 'one argument'
ip -o link show
test "$(ip -o link show | wc -l)" -eq 1
ip link show lo | grep -q UP
if ip route get 192.0.2.1; then exit 1; fi
"#;
    let artifact = format!("sha256:{}", sha256_hex(probe));
    upload_artifact(&config, &artifact, probe)?;
    let server = Server::load(config)?;
    let request = ExecRequest {
        artifact,
        args: vec!["one argument".into()],
        timeout_ms: 5000,
    };
    let response = exec(&server.0, &serde_json::to_vec(&request)?)?;
    let result: ExecResponse = serde_json::from_slice(&response.body)?;
    let output = STANDARD.decode(result.stdout_b64)?;
    let errors = STANDARD.decode(result.stderr_b64)?;
    println!("{}", String::from_utf8_lossy(&output));
    assert_eq!(
        result.exit_status,
        Some(0),
        "{}",
        String::from_utf8_lossy(&errors)
    );
    Ok(())
}
