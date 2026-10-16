//! `E2bProvider` against a fake E2B: one loopback listener plays the control
//! plane, envd, and the per-port edge, routed by `Host` as E2B and SPACE ECW
//! route them. Its envd really runs the processes it is asked to start, so
//! the real exec server boots and every call crosses the edge.

#![cfg(unix)]

mod common;

use base64::{engine::general_purpose::STANDARD, Engine as _};
use common::{Run, HOST_SIGNING_KEY, SHAPE};
use company_os_command_runner::ProcessExecutor;
use company_os_remote_exec::e2b::{ENVD_PORT, TRAFFIC_TOKEN_HEADER};
use company_os_remote_exec::http::{self, Request, Response};
use company_os_remote_exec::{
    E2bConfig, E2bProvider, ExecRequest, RemoteExecutor, SandboxClient, SandboxProvider,
    SandboxShape,
};
use serde_json::{json, Value};
use std::collections::HashMap;
use std::fs;
use std::io::{BufReader, Read, Write};
use std::net::{IpAddr, Ipv4Addr, SocketAddr, TcpListener, TcpStream};
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc, Arc, Mutex};
use std::thread::JoinHandle;

const API_KEY: &str = "e2b_test_api_key_never_in_sandbox";
const ENVD_TOKEN: &str = "envd-access-token-test";
const TRAFFIC_TOKEN: &str = "traffic-access-token-test";
const SANDBOX_ID: &str = "sbx-test";
const MAX_BODY: usize = 64 * 1024 * 1024;

#[derive(Clone, Debug)]
struct Recorded {
    host: String,
    method: String,
    path: String,
    headers: Vec<(String, String)>,
    body: Vec<u8>,
}

impl Recorded {
    fn header(&self, name: &str) -> Option<&str> {
        self.headers
            .iter()
            .find(|(key, _)| key.eq_ignore_ascii_case(name))
            .map(|(_, value)| value.as_str())
    }
}

#[derive(Default)]
struct State {
    requests: Vec<Recorded>,
    /// Processes started through envd: the sandbox's contents.
    processes: HashMap<u32, Child>,
}

struct FakeE2b {
    address: SocketAddr,
    execd_port: u16,
    state: Arc<Mutex<State>>,
    stop: Arc<AtomicBool>,
    acceptor: Option<JoinHandle<Vec<JoinHandle<()>>>>,
}

impl FakeE2b {
    fn start() -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind fake E2B");
        let address = listener.local_addr().expect("fake address");
        let execd_port = free_port();
        let state = Arc::new(Mutex::new(State::default()));
        let stop = Arc::new(AtomicBool::new(false));
        let acceptor = {
            let state = Arc::clone(&state);
            let stop = Arc::clone(&stop);
            std::thread::spawn(move || {
                let mut connections = Vec::new();
                for stream in listener.incoming() {
                    if stop.load(Ordering::SeqCst) {
                        break;
                    }
                    let Ok(stream) = stream else { continue };
                    let state = Arc::clone(&state);
                    connections.push(std::thread::spawn(move || {
                        let _ = handle(stream, &state, address.port(), execd_port);
                    }));
                }
                connections
            })
        };
        Self {
            address,
            execd_port,
            state,
            stop,
            acceptor: Some(acceptor),
        }
    }

    fn api_url(&self) -> String {
        format!("http://{}", self.address)
    }

    fn sandbox_host(&self, port: u16) -> String {
        format!("{port}-{SANDBOX_ID}.e2b.test")
    }

    /// A plaintext client that resolves the fake's sandbox hosts to it.
    fn client(&self) -> reqwest::blocking::Client {
        reqwest::blocking::Client::builder()
            .no_proxy()
            .resolve(&self.sandbox_host(ENVD_PORT), self.address)
            .resolve(&self.sandbox_host(self.execd_port), self.address)
            .build()
            .expect("test client")
    }

    fn config(&self, sandbox_root: &Path) -> E2bConfig {
        let mut config = E2bConfig::new(self.api_url(), API_KEY, "companyos-execd", SHAPE);
        config.execd_path = env!("CARGO_BIN_EXE_company-os-remote-execd").into();
        config.sandbox_root = sandbox_root.display().to_string();
        config.execd_port = self.execd_port;
        config.execd_listen_ip = IpAddr::V4(Ipv4Addr::LOCALHOST);
        config
    }

    fn requests(&self) -> Vec<Recorded> {
        self.state.lock().expect("state").requests.clone()
    }

    fn running_processes(&self) -> usize {
        let mut state = self.state.lock().expect("state");
        state
            .processes
            .values_mut()
            .map(|child| child.try_wait())
            .filter(|status| matches!(status, Ok(None)))
            .count()
    }
}

impl Drop for FakeE2b {
    fn drop(&mut self) {
        kill_all(&self.state);
        self.stop.store(true, Ordering::SeqCst);
        let _ = TcpStream::connect(self.address);
        if let Some(acceptor) = self.acceptor.take() {
            for connection in acceptor.join().expect("acceptor thread") {
                let _ = connection.join();
            }
        }
    }
}

fn free_port() -> u16 {
    TcpListener::bind("127.0.0.1:0")
        .and_then(|listener| listener.local_addr())
        .expect("free port")
        .port()
}

fn kill_all(state: &Mutex<State>) {
    let mut state = state.lock().expect("state");
    for child in state.processes.values_mut() {
        let _ = child.kill();
        let _ = child.wait();
    }
}

fn handle(
    stream: TcpStream,
    state: &Arc<Mutex<State>>,
    fake_port: u16,
    execd_port: u16,
) -> anyhow::Result<()> {
    let mut reader = BufReader::new(stream.try_clone()?);
    let mut request = http::read_request_head(&mut reader)?;
    http::read_request_body(&mut reader, &mut request, MAX_BODY)?;
    let host = request
        .header("host")
        .unwrap_or_default()
        .split(':')
        .next()
        .unwrap_or_default()
        .to_owned();
    state.lock().expect("state").requests.push(Recorded {
        host: host.clone(),
        method: request.method.clone(),
        path: request.path.clone(),
        headers: request.headers.clone(),
        body: request.body.clone(),
    });
    let envd_host = format!("{ENVD_PORT}-{SANDBOX_ID}.e2b.test");
    let execd_host = format!("{execd_port}-{SANDBOX_ID}.e2b.test");
    if host == "127.0.0.1" {
        let response = control_plane(&request, state, fake_port);
        http::write_response(&stream, &response)
    } else if host == envd_host {
        if request.header("x-access-token") != Some(ENVD_TOKEN) {
            return http::write_response(&stream, &Response::error(401, "bad envd token"));
        }
        match (request.method.as_str(), request.path.split('?').next()) {
            ("POST", Some("/files")) => http::write_response(&stream, &upload(&request)?),
            ("POST", Some("/process.Process/Start")) => start_process(stream, &request, state),
            _ => http::write_response(&stream, &Response::error(404, "no envd route")),
        }
    } else if host == execd_host {
        if request.header(TRAFFIC_TOKEN_HEADER) != Some(TRAFFIC_TOKEN) {
            return http::write_response(
                &stream,
                &Response::error(403, "Sandbox is secured with traffic access token"),
            );
        }
        http::write_response(&stream, &forward(&request, execd_port))
    } else {
        http::write_response(&stream, &Response::error(404, "unknown host"))
    }
}

fn control_plane(request: &Request, state: &Arc<Mutex<State>>, fake_port: u16) -> Response {
    if request.header("x-api-key") != Some(API_KEY) {
        return Response::error(401, "bad API key");
    }
    match (request.method.as_str(), request.path.as_str()) {
        ("POST", "/v2/sandboxes") => Response::json(
            201,
            &json!({
                "sandboxID": SANDBOX_ID,
                "templateID": "companyos-execd",
                "clientID": SANDBOX_ID,
                "envdVersion": "0.5.7",
                "envdAccessToken": ENVD_TOKEN,
                "trafficAccessToken": TRAFFIC_TOKEN,
                "domain": format!("e2b.test:{fake_port}"),
            }),
        ),
        ("DELETE", path) if path == format!("/sandboxes/{SANDBOX_ID}") => {
            // Deleting the sandbox ends everything running in it.
            kill_all(state);
            Response {
                status: 204,
                headers: Vec::new(),
                body: Vec::new(),
            }
        }
        _ => Response::error(404, "no control-plane route"),
    }
}

fn upload(request: &Request) -> anyhow::Result<Response> {
    let url = reqwest::Url::parse(&format!("http://envd{}", request.path))?;
    let path = url
        .query_pairs()
        .find(|(key, _)| key == "path")
        .map(|(_, value)| value.into_owned())
        .ok_or_else(|| anyhow::anyhow!("upload without path"))?;
    let boundary = request
        .header("content-type")
        .and_then(|value| value.split("boundary=").nth(1))
        .ok_or_else(|| anyhow::anyhow!("upload without multipart boundary"))?;
    let body = &request.body;
    let start = find(body, b"\r\n\r\n").ok_or_else(|| anyhow::anyhow!("no part headers"))? + 4;
    let end = find(body, format!("\r\n--{boundary}--").as_bytes())
        .ok_or_else(|| anyhow::anyhow!("no closing boundary"))?;
    fs::write(&path, &body[start..end])?;
    Ok(Response::json(
        200,
        &json!([{ "path": path, "name": "upload", "type": "file" }]),
    ))
}

fn find(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    haystack
        .windows(needle.len())
        .position(|window| window == needle)
}

fn envelope(flags: u8, message: &Value) -> Vec<u8> {
    let bytes = serde_json::to_vec(message).expect("envelope json");
    let mut framed = vec![flags];
    framed.extend_from_slice(&(bytes.len() as u32).to_be_bytes());
    framed.extend_from_slice(&bytes);
    framed
}

/// envd `process.Process/Start`: run the process for real and stream its
/// events until it exits, as a Connect server stream.
fn start_process(
    mut stream: TcpStream,
    request: &Request,
    state: &Arc<Mutex<State>>,
) -> anyhow::Result<()> {
    let body = &request.body;
    let length = u32::from_be_bytes([body[1], body[2], body[3], body[4]]) as usize;
    let message: Value = serde_json::from_slice(&body[5..5 + length])?;
    let process = &message["process"];
    let args: Vec<String> = serde_json::from_value(process["args"].clone())?;
    let mut child = Command::new(process["cmd"].as_str().unwrap_or_default())
        .args(&args)
        .env_clear()
        .env("PATH", "/usr/bin:/bin")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()?;
    let pid = child.id();
    let (sender, receiver) = mpsc::channel::<(&'static str, Vec<u8>)>();
    let pumps: Vec<JoinHandle<()>> = [
        (
            "stdout",
            Box::new(child.stdout.take().expect("stdout")) as Box<dyn Read + Send>,
        ),
        (
            "stderr",
            Box::new(child.stderr.take().expect("stderr")) as Box<dyn Read + Send>,
        ),
    ]
    .into_iter()
    .map(|(name, mut pipe)| {
        let sender = sender.clone();
        std::thread::spawn(move || {
            let mut chunk = [0u8; 4096];
            while let Ok(read @ 1..) = pipe.read(&mut chunk) {
                let _ = sender.send((name, chunk[..read].to_vec()));
            }
        })
    })
    .collect();
    drop(sender);
    state.lock().expect("state").processes.insert(pid, child);

    stream.write_all(
        b"HTTP/1.1 200 OK\r\ncontent-type: application/connect+json\r\nconnection: close\r\n\r\n",
    )?;
    stream.write_all(&envelope(
        0,
        &json!({ "event": { "start": { "pid": pid } } }),
    ))?;
    for (name, bytes) in receiver {
        let mut data = serde_json::Map::new();
        data.insert(name.to_owned(), Value::String(STANDARD.encode(bytes)));
        let event = json!({ "event": { "data": data } });
        stream.write_all(&envelope(0, &event))?;
    }
    for pump in pumps {
        let _ = pump.join();
    }
    let status = {
        let mut state = state.lock().expect("state");
        state
            .processes
            .get_mut(&pid)
            .and_then(|child| child.wait().ok())
    };
    let code = status.and_then(|status| status.code()).unwrap_or(-1);
    // Protobuf JSON omits a zero exit code, as envd does.
    let end = if code == 0 {
        json!({ "event": { "end": { "exited": true, "status": "exit status 0" } } })
    } else {
        json!({ "event": { "end": { "exitCode": code, "exited": true } } })
    };
    stream.write_all(&envelope(0, &end))?;
    stream.write_all(&envelope(0x02, &json!({})))?;
    Ok(())
}

/// The per-port edge: strip the edge token and forward to the sandbox port.
fn forward(request: &Request, execd_port: u16) -> Response {
    let Ok(upstream) = TcpStream::connect(("127.0.0.1", execd_port)) else {
        return Response::error(502, "port is not open");
    };
    let headers: Vec<(&str, &str)> = request
        .headers
        .iter()
        .filter(|(name, _)| {
            !["host", "content-length", "connection", TRAFFIC_TOKEN_HEADER]
                .iter()
                .any(|skip| name.eq_ignore_ascii_case(skip))
        })
        .map(|(name, value)| (name.as_str(), value.as_str()))
        .collect();
    let host = format!("127.0.0.1:{execd_port}");
    let result = http::write_request(
        &upstream,
        &request.method,
        &host,
        &request.path,
        &headers,
        &request.body,
    )
    .and_then(|()| http::read_response(&upstream, MAX_BODY));
    match result {
        Ok(response) => response,
        Err(error) => Response::error(502, &format!("{error:#}")),
    }
}

fn mode(path: &Path) -> u32 {
    fs::metadata(path).expect("metadata").permissions().mode() & 0o777
}

/// The memory directory is read-only by design; make it removable again.
fn release(root: &Path) {
    let memory = root.join("memory");
    if memory.exists() {
        fs::set_permissions(&memory, fs::Permissions::from_mode(0o700)).expect("chmod memory");
    }
}

fn sandbox_root(dir: &tempfile::TempDir) -> PathBuf {
    dir.path().canonicalize().expect("tempdir").join("sandbox")
}

#[test]
fn sandbox_boots_runs_and_is_deleted_through_the_e2b_protocol() {
    let fake = FakeE2b::start();
    let dir = tempfile::tempdir().expect("tempdir");
    let root = sandbox_root(&dir);
    let provider =
        E2bProvider::with_client(fake.config(&root), fake.client()).expect("provider config");
    let run = Run::new();

    let sandbox = provider
        .provision(&run.spec())
        .expect("sandbox should boot");
    assert_eq!(sandbox.id(), SANDBOX_ID);
    assert_eq!(sandbox.workspace_root(), root.join("workspace"));
    assert_eq!(mode(&root.join("memory/projection.json")), 0o444);
    assert_eq!(mode(&root.join("memory")), 0o555);

    let grant = run.grant(
        &HOST_SIGNING_KEY,
        run.run_id,
        &sandbox.workspace_root().display().to_string(),
    );
    let client = SandboxClient::new(sandbox.endpoint(), &grant);
    let script = client
        .upload_artifact(b"#!/bin/sh\necho \"in-sandbox $*\"\n")
        .expect("upload through the edge");
    let response = client
        .exec(&ExecRequest {
            artifact: script,
            args: vec!["hello".into()],
            timeout_ms: 10_000,
        })
        .expect("exec through the edge");
    let stdout = STANDARD.decode(&response.stdout_b64).expect("stdout");
    assert_eq!(String::from_utf8_lossy(&stdout), "in-sandbox hello\n");

    let executor = RemoteExecutor::connect(
        ProcessExecutor::new(dir.path()),
        sandbox,
        &grant,
        &run.memory.digest().expect("projection digest"),
    )
    .expect("the sandbox serves exactly the host's projection");
    let report = executor.finish().expect("teardown");
    assert_eq!(report.sandbox_id, SANDBOX_ID);
    assert_eq!(report.exec.exec_count, 1);
    assert_eq!(fake.running_processes(), 0, "nothing outlives the sandbox");

    let requests = fake.requests();
    let create = requests
        .iter()
        .find(|request| request.path == "/v2/sandboxes")
        .expect("create request");
    let body: Value = serde_json::from_slice(&create.body).expect("create body");
    assert_eq!(body["templateID"], "companyos-execd");
    assert_eq!(body["timeout"], 300);
    assert_eq!(body["allow_internet_access"], false);
    assert_eq!(body["network"], json!({ "allowPublicTraffic": false }));
    assert_eq!(body["metadata"]["companyos_run_id"], run.run_id.to_string());
    assert!(
        requests.iter().any(|request| request.method == "DELETE"
            && request.path == format!("/sandboxes/{SANDBOX_ID}")),
        "sandbox deleted on teardown"
    );
    for request in requests
        .iter()
        .filter(|request| request.host != "127.0.0.1")
    {
        let headers = format!("{:?}", request.headers);
        let body = String::from_utf8_lossy(&request.body);
        assert!(
            !headers.contains(API_KEY) && !body.contains(API_KEY),
            "API key left the control plane: {} {}",
            request.host,
            request.path
        );
        for token in [ENVD_TOKEN, TRAFFIC_TOKEN] {
            assert!(
                !body.contains(token),
                "a provider token was sent into the sandbox: {} {}",
                request.host,
                request.path
            );
        }
        assert_eq!(request.header("x-api-key"), None);
    }
    release(&root);
}

#[test]
fn egress_allowlist_reaches_the_create_request_over_default_deny() {
    let fake = FakeE2b::start();
    let dir = tempfile::tempdir().expect("tempdir");
    let root = sandbox_root(&dir);
    let provider =
        E2bProvider::with_client(fake.config(&root), fake.client()).expect("provider config");
    let run = Run::new();
    let mut spec = run.spec();
    spec.egress_allow = vec!["localhost".into(), "api.github.com".into()];

    let sandbox = provider.provision(&spec).expect("sandbox should boot");
    sandbox.destroy().expect("destroy");

    let requests = fake.requests();
    let create = requests
        .iter()
        .find(|request| request.path == "/v2/sandboxes")
        .expect("create request");
    let body: Value = serde_json::from_slice(&create.body).expect("create body");
    assert_eq!(
        body["network"],
        json!({
            "allowPublicTraffic": false,
            "allowOut": ["api.github.com"],
            "denyOut": ["0.0.0.0/0"],
        })
    );
    assert!(body.get("allow_internet_access").is_none(), "{body}");
    release(&root);
}

#[test]
fn a_sandbox_that_fails_to_boot_is_deleted() {
    let fake = FakeE2b::start();
    let dir = tempfile::tempdir().expect("tempdir");
    let root = sandbox_root(&dir);
    let mut config = fake.config(&root);
    config.execd_path = "/nonexistent/company-os-remote-execd".into();
    let provider = E2bProvider::with_client(config, fake.client()).expect("provider config");

    let error = provider
        .provision(&Run::new().spec())
        .err()
        .expect("boot must fail without an exec server");
    assert!(format!("{error:#}").contains("not executable"), "{error:#}");
    assert!(
        fake.requests()
            .iter()
            .any(|request| request.method == "DELETE"
                && request.path == format!("/sandboxes/{SANDBOX_ID}")),
        "the half-booted sandbox was deleted"
    );
}

#[test]
fn a_shape_the_template_cannot_provide_is_refused_before_any_sandbox_exists() {
    let fake = FakeE2b::start();
    let dir = tempfile::tempdir().expect("tempdir");
    let mut config = fake.config(&sandbox_root(&dir));
    config.template_shape = SandboxShape {
        vcpus: 8,
        memory_mib: 8192,
    };
    let provider = E2bProvider::with_client(config, fake.client()).expect("provider config");

    let error = provider
        .provision(&Run::new().spec())
        .err()
        .expect("mismatched shape must be refused");
    assert!(
        format!("{error:#}").contains("another template"),
        "{error:#}"
    );
    assert!(fake.requests().is_empty(), "no E2B call was made");
}

#[test]
fn the_default_provider_refuses_plaintext() {
    let fake = FakeE2b::start();
    let dir = tempfile::tempdir().expect("tempdir");
    let provider = E2bProvider::new(fake.config(&sandbox_root(&dir))).expect("provider config");

    let error = provider
        .provision(&Run::new().spec())
        .err()
        .expect("plaintext control plane must be refused");
    assert!(fake.requests().is_empty(), "{error:#}");
}
