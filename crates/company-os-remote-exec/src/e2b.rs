//! E2B-protocol sandbox provider: hosted E2B, or a self-hosted SPACE cluster
//! through its E2B Compatibility Wrapper (ECW).
//!
//! Provisioning one run:
//!
//! 1. `POST /v2/sandboxes` on the control plane, with public traffic off and
//!    egress built from [`SandboxSpec::egress_allow`].
//! 2. Through envd (port 49983): create the directory layout, upload the
//!    memory projection, then make it read-only.
//! 3. Start the exec server with envd `process.Process/Start` and keep that
//!    stream open, as the E2B SDK's background mode does, until the server
//!    prints its listening banner and answers through the port host.
//! 4. `DELETE /sandboxes/{id}` on destroy or drop.
//!
//! The API key goes only to the control plane. The envd access token and the
//! traffic access token stay on the host; nothing secret is written into the
//! sandbox or passed to the exec server.
//!
//! Wire facts were read 2026-10-15 from e2b-dev/E2B at 62a17dfc3
//! (`spec/openapi.yml`, `spec/envd/envd.yaml`, `spec/envd/process/process.proto`)
//! and perplexityai/SPACE at c2ceec352 (`docs/ecw.md`). ECW rejects
//! `allowPublicTraffic: true`, so this provider never asks for it.

use crate::client::{send, SandboxEndpoint};
use crate::http;
use crate::protocol::{LISTENING_BANNER, PROJECTION_FILE};
use crate::provider::{RateCard, Sandbox, SandboxProvider, SandboxShape, SandboxSpec};
use anyhow::{anyhow, bail, Context, Result};
use base64::{engine::general_purpose::STANDARD, Engine as _};
use company_os_run_capability::encode_base64_key_material;
use serde::Deserialize;
use serde_json::{json, Value};
use std::fmt;
use std::io::Read;
use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::path::{Path, PathBuf};
use std::sync::mpsc;
use std::thread::JoinHandle;
use std::time::{Duration, Instant};
use uuid::Uuid;

/// envd's port inside every E2B sandbox.
pub const ENVD_PORT: u16 = 49983;
/// Required on user-port requests when public traffic is off.
pub const TRAFFIC_TOKEN_HEADER: &str = "e2b-traffic-access-token";

const CONTROL_TIMEOUT: Duration = Duration::from_secs(30);
const SHELL_TIMEOUT: Duration = Duration::from_secs(60);
const BOOT_TIMEOUT: Duration = Duration::from_secs(30);
const BOOT_POLL: Duration = Duration::from_millis(200);
const STREAM_CLOSE_WAIT: Duration = Duration::from_secs(5);
const MAX_CONTROL_BYTES: usize = 1024 * 1024;
const MAX_ENVELOPE_BYTES: usize = 16 * 1024 * 1024;
/// Kept from the exec server's output for boot-failure messages.
const MAX_DIAGNOSTIC_BYTES: usize = 4 * 1024;

#[derive(Clone)]
pub struct E2bConfig {
    /// Control-plane base URL: `https://api.e2b.app`, or `https://<apiHost>`
    /// for a SPACE ECW deployment. Its scheme is also used for sandbox hosts.
    pub api_url: String,
    /// Sent only to the control plane, as `X-API-Key`.
    pub api_key: String,
    /// A template whose image holds a Linux build of the exec server at
    /// `execd_path`.
    pub template_id: String,
    /// The template's vCPUs and memory. E2B fixes shape per template, so a
    /// spec asking for another shape is refused rather than mispriced.
    pub template_shape: SandboxShape,
    pub execd_path: String,
    /// Absolute directory inside the sandbox that holds the run's layout.
    pub sandbox_root: String,
    pub execd_port: u16,
    /// Where the exec server binds inside the sandbox. `0.0.0.0` lets the
    /// E2B edge reach it; SPACE also reaches loopback-bound services.
    pub execd_listen_ip: IpAddr,
    /// Sandbox user that owns the layout and runs the exec server.
    pub username: String,
    /// Used when the create response leaves `domain` null.
    pub default_domain: String,
    pub rate_card: RateCard,
}

impl E2bConfig {
    pub fn new(
        api_url: impl Into<String>,
        api_key: impl Into<String>,
        template_id: impl Into<String>,
        template_shape: SandboxShape,
    ) -> Self {
        Self {
            api_url: api_url.into(),
            api_key: api_key.into(),
            template_id: template_id.into(),
            template_shape,
            execd_path: "/usr/local/bin/company-os-remote-execd".into(),
            sandbox_root: "/home/user/companyos".into(),
            execd_port: 8080,
            execd_listen_ip: IpAddr::V4(Ipv4Addr::UNSPECIFIED),
            username: "user".into(),
            default_domain: "e2b.app".into(),
            rate_card: RateCard::E2B_2026_09,
        }
    }

    fn validate(&self) -> Result<()> {
        if self.api_key.trim().is_empty() {
            bail!("E2B API key is empty");
        }
        if self.template_id.trim().is_empty() {
            bail!("E2B template id is empty");
        }
        for (label, path) in [
            ("execd_path", &self.execd_path),
            ("sandbox_root", &self.sandbox_root),
        ] {
            if !path.starts_with('/') || path.contains('\0') {
                bail!("{label} must be an absolute sandbox path");
            }
        }
        if self.execd_port == 0 || self.execd_port == ENVD_PORT {
            bail!("execd_port must be a free port other than envd's {ENVD_PORT}");
        }
        if self.username.is_empty() || self.username.contains([':', '\0']) {
            bail!("username must be non-empty and contain no ':'");
        }
        Ok(())
    }
}

impl fmt::Debug for E2bConfig {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("E2bConfig")
            .field("api_url", &self.api_url)
            .field("api_key", &"<redacted>")
            .field("template_id", &self.template_id)
            .field("template_shape", &self.template_shape)
            .field("execd_path", &self.execd_path)
            .field("sandbox_root", &self.sandbox_root)
            .field("execd_port", &self.execd_port)
            .field("execd_listen_ip", &self.execd_listen_ip)
            .field("username", &self.username)
            .field("default_domain", &self.default_domain)
            .field("rate_card", &self.rate_card.name)
            .finish()
    }
}

pub struct E2bProvider {
    config: E2bConfig,
    client: reqwest::blocking::Client,
    scheme: &'static str,
}

impl E2bProvider {
    /// A provider that refuses plaintext: every request must be HTTPS.
    pub fn new(config: E2bConfig) -> Result<Self> {
        let client = reqwest::blocking::Client::builder()
            .https_only(true)
            .build()
            .context("build HTTPS client")?;
        Self::with_client(config, client)
    }

    /// Use a caller-built client, for custom roots, a resolver for a private
    /// SPACE cluster, or plaintext on loopback. The client decides TLS policy.
    pub fn with_client(config: E2bConfig, client: reqwest::blocking::Client) -> Result<Self> {
        config.validate()?;
        let scheme = if config.api_url.starts_with("https://") {
            "https"
        } else if config.api_url.starts_with("http://") {
            "http"
        } else {
            bail!("E2B api_url must start with https:// or http://");
        };
        Ok(Self {
            config,
            client,
            scheme,
        })
    }

    fn control(&self) -> ControlPlane {
        ControlPlane {
            client: self.client.clone(),
            api_url: self.config.api_url.trim_end_matches('/').to_owned(),
            api_key: self.config.api_key.clone(),
        }
    }
}

impl SandboxProvider for E2bProvider {
    fn provision(&self, spec: &SandboxSpec) -> Result<Box<dyn Sandbox>> {
        spec.validate()?;
        if spec.shape != self.config.template_shape {
            bail!(
                "E2B template {} is {:?}; a sandbox of {:?} needs another template",
                self.config.template_id,
                self.config.template_shape,
                spec.shape
            );
        }
        let egress = egress_policy(&spec.egress_allow)?;
        let mut body = json!({
            "templateID": self.config.template_id,
            "timeout": spec.max_lifetime.as_secs().max(1),
            "autoPause": false,
            "metadata": {
                "companyos_company_id": spec.company_id.to_string(),
                "companyos_run_id": spec.run_id.to_string(),
            },
            "network": egress.network,
        });
        if let Some(allowed) = egress.allow_internet_access {
            body["allow_internet_access"] = Value::Bool(allowed);
        }
        let control = self.control();
        let response = control.request("POST", "/v2/sandboxes", Some(&body))?;
        if !matches!(response.status, 200 | 201) {
            bail!(
                "E2B create sandbox returned {}: {}",
                response.status,
                diagnostic(&response.body)
            );
        }
        let created: CreateResponse =
            serde_json::from_slice(&response.body).context("decode E2B create response")?;
        let domain = created
            .domain
            .filter(|domain| !domain.trim().is_empty())
            .unwrap_or_else(|| self.config.default_domain.clone());
        let root = self.config.sandbox_root.trim_end_matches('/').to_owned();
        // The sandbox exists from here on; owning it before any fallible boot
        // step means a failed boot deletes it in Drop.
        let mut sandbox = E2bSandbox {
            id: created.sandbox_id.clone(),
            control,
            client: self.client.clone(),
            envd_url: format!(
                "{}://{ENVD_PORT}-{}.{domain}",
                self.scheme, created.sandbox_id
            ),
            execd_url: format!(
                "{}://{}-{}.{domain}",
                self.scheme, self.config.execd_port, created.sandbox_id
            ),
            envd_access_token: created.envd_access_token,
            traffic_access_token: created.traffic_access_token.unwrap_or_default(),
            username: self.config.username.clone(),
            workspace: PathBuf::from(format!("{root}/workspace")),
            shape: spec.shape,
            rate_card: self.config.rate_card.clone(),
            started_at: Instant::now(),
            stream_thread: None,
            destroyed: false,
        };
        if sandbox.traffic_access_token.is_empty() {
            bail!("E2B returned no traffic access token for a sandbox with public traffic off");
        }
        sandbox.boot(&self.config, spec, &root)?;
        Ok(Box::new(sandbox))
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct CreateResponse {
    #[serde(rename = "sandboxID")]
    sandbox_id: String,
    #[serde(default)]
    envd_access_token: Option<String>,
    #[serde(default)]
    traffic_access_token: Option<String>,
    #[serde(default)]
    domain: Option<String>,
}

struct EgressPolicy {
    allow_internet_access: Option<bool>,
    network: Value,
}

/// Map an allowlist onto E2B's create fields. No entries means no internet.
/// Entries become `allowOut` with a default-deny `denyOut`, which both E2B
/// and ECW require before they honour domain entries.
fn egress_policy(entries: &[String]) -> Result<EgressPolicy> {
    let mut allow: Vec<String> = Vec::new();
    for raw in entries {
        let entry = raw.trim().to_ascii_lowercase();
        if matches!(entry.as_str(), "localhost" | "127.0.0.1" | "::1") {
            continue;
        }
        if matches!(entry.as_str(), "*" | "0.0.0.0/0" | "::/0") {
            bail!("egress entry {entry} would allow every destination; list destinations");
        }
        let host = entry.strip_prefix("*.").unwrap_or(&entry);
        let well_formed = !host.is_empty()
            && host
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | ':' | '/'));
        if !well_formed {
            bail!("egress entry {raw:?} is not a domain, wildcard domain, IP, or CIDR");
        }
        if !allow.contains(&entry) {
            allow.push(entry);
        }
    }
    Ok(if allow.is_empty() {
        EgressPolicy {
            allow_internet_access: Some(false),
            network: json!({ "allowPublicTraffic": false }),
        }
    } else {
        EgressPolicy {
            allow_internet_access: None,
            network: json!({
                "allowPublicTraffic": false,
                "allowOut": allow,
                "denyOut": ["0.0.0.0/0"],
            }),
        }
    })
}

#[derive(Clone)]
struct ControlPlane {
    client: reqwest::blocking::Client,
    api_url: String,
    api_key: String,
}

impl ControlPlane {
    fn request(&self, method: &str, path: &str, body: Option<&Value>) -> Result<http::Response> {
        let body = match body {
            Some(value) => serde_json::to_vec(value)?,
            None => Vec::new(),
        };
        send(
            &self.client,
            method,
            &format!("{}{path}", self.api_url),
            &[
                ("x-api-key", self.api_key.as_str()),
                ("content-type", "application/json"),
            ],
            &body,
            CONTROL_TIMEOUT,
            MAX_CONTROL_BYTES,
        )
        .with_context(|| format!("E2B {method} {path}"))
    }

    fn delete_sandbox(&self, id: &str) -> Result<()> {
        let response = self.request("DELETE", &format!("/sandboxes/{id}"), None)?;
        // 202 is ECW's queued delete; 404 means the sandbox already ended.
        if !matches!(response.status, 200 | 202 | 204 | 404) {
            bail!(
                "E2B delete sandbox {id} returned {}: {}",
                response.status,
                diagnostic(&response.body)
            );
        }
        Ok(())
    }
}

struct E2bSandbox {
    id: String,
    control: ControlPlane,
    client: reqwest::blocking::Client,
    envd_url: String,
    execd_url: String,
    envd_access_token: Option<String>,
    traffic_access_token: String,
    username: String,
    workspace: PathBuf,
    shape: SandboxShape,
    rate_card: RateCard,
    started_at: Instant,
    /// Drains the exec server's process stream; finishes when it ends.
    stream_thread: Option<JoinHandle<()>>,
    destroyed: bool,
}

impl E2bSandbox {
    fn boot(&mut self, config: &E2bConfig, spec: &SandboxSpec, root: &str) -> Result<()> {
        // Every path below is absolute (checked in `E2bConfig::validate`), so
        // none can be read as an option; BSD chmod rejects `--`.
        let execd = sh_quote(&config.execd_path);
        let directories = ["workspace", "memory", "proposals", "artifacts", "tmp"]
            .map(|name| sh_quote(&format!("{root}/{name}")))
            .join(" ");
        self.run_shell(&format!(
            "set -eu\n\
             test -x {execd} || {{ echo \"exec server is not executable at \"{execd} >&2; exit 127; }}\n\
             mkdir -p {directories}\n\
             chmod 700 {directories}\n"
        ))
        .context("lay out the sandbox")?;

        let projection = format!("{root}/memory/{PROJECTION_FILE}");
        self.upload(&projection, &spec.memory.to_bytes()?)
            .context("upload the memory projection")?;
        self.run_shell(&format!(
            "set -eu\nchmod 444 {}\nchmod 555 {}\n",
            sh_quote(&projection),
            sh_quote(&format!("{root}/memory"))
        ))
        .context("make the memory projection read-only")?;

        let listen = SocketAddr::new(config.execd_listen_ip, config.execd_port).to_string();
        let lifetime = spec.max_lifetime.as_secs().max(1).to_string();
        let args = vec![
            "--root".to_owned(),
            root.to_owned(),
            "--run-id".to_owned(),
            spec.run_id.to_string(),
            "--company-id".to_owned(),
            spec.company_id.to_string(),
            "--verifying-key".to_owned(),
            encode_base64_key_material(&spec.verifying_key),
            "--max-lifetime-secs".to_owned(),
            lifetime,
            "--listen".to_owned(),
            listen,
        ];
        self.start_exec_server(&config.execd_path, args, spec.max_lifetime)
            .context("start the exec server")?;
        self.await_edge().context("reach the exec server")
    }

    fn envd_headers(&self) -> Vec<(&'static str, String)> {
        let mut headers = vec![(
            "authorization",
            format!("Basic {}", STANDARD.encode(format!("{}:", self.username))),
        )];
        if let Some(token) = &self.envd_access_token {
            headers.push(("x-access-token", token.clone()));
        }
        headers
    }

    fn upload(&self, path: &str, bytes: &[u8]) -> Result<()> {
        let url = reqwest::Url::parse_with_params(
            &format!("{}/files", self.envd_url),
            &[("path", path), ("username", self.username.as_str())],
        )?;
        let boundary = format!("companyos-{}", Uuid::new_v4().simple());
        let mut body = format!(
            "--{boundary}\r\ncontent-disposition: form-data; name=\"file\"; filename=\"upload\"\r\n\
             content-type: application/octet-stream\r\n\r\n"
        )
        .into_bytes();
        body.extend_from_slice(bytes);
        body.extend_from_slice(format!("\r\n--{boundary}--\r\n").as_bytes());
        let content_type = format!("multipart/form-data; boundary={boundary}");
        let mut headers = self.envd_headers();
        headers.push(("content-type", content_type));
        let borrowed: Vec<(&str, &str)> = headers
            .iter()
            .map(|(name, value)| (*name, value.as_str()))
            .collect();
        let response = send(
            &self.client,
            "POST",
            url.as_str(),
            &borrowed,
            &body,
            CONTROL_TIMEOUT,
            MAX_CONTROL_BYTES,
        )?;
        if response.status != 200 {
            bail!(
                "envd upload returned {}: {}",
                response.status,
                diagnostic(&response.body)
            );
        }
        Ok(())
    }

    fn start_request(
        &self,
        cmd: &str,
        args: Vec<String>,
        timeout: Duration,
    ) -> Result<reqwest::blocking::Response> {
        let message = serde_json::to_vec(&json!({
            "process": { "cmd": cmd, "args": args, "envs": {} },
        }))?;
        let mut body = Vec::with_capacity(message.len() + 5);
        body.push(0);
        body.extend_from_slice(&u32::try_from(message.len())?.to_be_bytes());
        body.extend_from_slice(&message);
        let mut request = self
            .client
            .post(format!("{}/process.Process/Start", self.envd_url))
            .timeout(timeout)
            .header("content-type", "application/connect+json")
            // Asks envd for keepalive events so idle edges keep the stream.
            .header("keepalive-ping-interval", "50");
        for (name, value) in self.envd_headers() {
            request = request.header(name, value);
        }
        let response = request.body(body).send().context("envd process start")?;
        if !response.status().is_success() {
            let status = response.status().as_u16();
            let mut text = Vec::new();
            let _ = response
                .take(MAX_DIAGNOSTIC_BYTES as u64)
                .read_to_end(&mut text);
            bail!(
                "envd process start returned {status}: {}",
                diagnostic(&text)
            );
        }
        Ok(response)
    }

    /// Run a short shell script to completion and require exit status 0.
    fn run_shell(&self, script: &str) -> Result<()> {
        let response =
            self.start_request("/bin/sh", vec!["-c".into(), script.into()], SHELL_TIMEOUT)?;
        let mut stream = ProcessStream::default();
        let mut stderr = Vec::new();
        let mut end = None;
        for event in stream.drain(response)? {
            match event? {
                ProcessEvent::Stderr(bytes) => keep_tail(&mut stderr, &bytes),
                ProcessEvent::End(outcome) => end = Some(outcome),
                ProcessEvent::Stdout(_) | ProcessEvent::Other => {}
            }
        }
        let outcome = end.ok_or_else(|| anyhow!("process stream ended without an end event"))?;
        if outcome.exit_code != 0 || outcome.error.is_some() {
            bail!(
                "sandbox command exited {}{}: {}",
                outcome.exit_code,
                outcome
                    .error
                    .map(|error| format!(" ({error})"))
                    .unwrap_or_default(),
                String::from_utf8_lossy(&stderr).trim()
            );
        }
        Ok(())
    }

    /// Start the exec server and hold its process stream open on a thread
    /// for the sandbox's lifetime. Returns once the server reports that it is
    /// listening.
    fn start_exec_server(
        &mut self,
        cmd: &str,
        args: Vec<String>,
        lifetime: Duration,
    ) -> Result<()> {
        // The stream lives as long as the server; the slack covers teardown.
        let response = self.start_request(cmd, args, lifetime + Duration::from_secs(60))?;
        let (boot_sender, boot_receiver) = mpsc::channel::<Result<(), String>>();
        let thread = std::thread::spawn(move || {
            let mut boot = Some(boot_sender);
            let mut stdout = Vec::new();
            let mut stderr = Vec::new();
            let report = |boot: &mut Option<mpsc::Sender<Result<(), String>>>, result| {
                if let Some(sender) = boot.take() {
                    let _ = sender.send(result);
                }
            };
            let mut stream = ProcessStream::default();
            match stream.drain(response) {
                Err(error) => report(&mut boot, Err(format!("{error:#}"))),
                Ok(events) => {
                    for event in events {
                        match event {
                            Ok(ProcessEvent::Stdout(bytes)) if boot.is_some() => {
                                stdout.extend_from_slice(&bytes);
                                if String::from_utf8_lossy(&stdout)
                                    .lines()
                                    .any(|line| line.starts_with(LISTENING_BANNER))
                                {
                                    report(&mut boot, Ok(()));
                                }
                                if stdout.len() > MAX_DIAGNOSTIC_BYTES {
                                    report(&mut boot, Err("exec server printed no banner".into()));
                                }
                            }
                            Ok(ProcessEvent::Stderr(bytes)) => keep_tail(&mut stderr, &bytes),
                            Ok(ProcessEvent::End(outcome)) => report(
                                &mut boot,
                                Err(format!(
                                    "exec server exited {} before listening: {}",
                                    outcome.exit_code,
                                    String::from_utf8_lossy(&stderr).trim()
                                )),
                            ),
                            Ok(_) => {}
                            Err(error) => {
                                report(&mut boot, Err(format!("{error:#}")));
                                break;
                            }
                        }
                    }
                }
            }
            report(
                &mut boot,
                Err("exec server stream closed before listening".into()),
            );
        });
        self.stream_thread = Some(thread);
        match boot_receiver.recv_timeout(BOOT_TIMEOUT) {
            Ok(Ok(())) => Ok(()),
            Ok(Err(message)) => Err(anyhow!(message)),
            Err(_) => bail!("exec server did not report listening within {BOOT_TIMEOUT:?}"),
        }
    }

    /// Wait until the port host forwards to the exec server. Without a grant
    /// the server answers 401, which proves the route reaches it; an edge
    /// that has no route yet answers 502 or similar.
    fn await_edge(&self) -> Result<()> {
        let deadline = Instant::now() + BOOT_TIMEOUT;
        let headers = [(TRAFFIC_TOKEN_HEADER, self.traffic_access_token.as_str())];
        let mut last = String::new();
        while Instant::now() < deadline {
            match send(
                &self.client,
                "GET",
                &format!("{}/v1/health", self.execd_url),
                &headers,
                &[],
                CONTROL_TIMEOUT,
                MAX_CONTROL_BYTES,
            ) {
                Ok(response) if response.status == 401 => return Ok(()),
                Ok(response) if response.status == 403 => bail!(
                    "sandbox edge refused the traffic access token: {}",
                    diagnostic(&response.body)
                ),
                Ok(response) => last = format!("status {}", response.status),
                Err(error) => last = format!("{error:#}"),
            }
            std::thread::sleep(BOOT_POLL);
        }
        bail!("exec server unreachable through the sandbox edge ({last})")
    }

    fn teardown(&mut self) -> Result<()> {
        if self.destroyed {
            return Ok(());
        }
        // A failed delete leaves `destroyed` false so Drop tries once more.
        self.control.delete_sandbox(&self.id)?;
        self.destroyed = true;
        // The stream ends with the sandbox; join its thread if it finishes
        // promptly, and otherwise leave it to end with its request timeout.
        if let Some(thread) = self.stream_thread.take() {
            let deadline = Instant::now() + STREAM_CLOSE_WAIT;
            while !thread.is_finished() && Instant::now() < deadline {
                std::thread::sleep(Duration::from_millis(20));
            }
            if thread.is_finished() {
                let _ = thread.join();
            }
        }
        Ok(())
    }
}

impl Sandbox for E2bSandbox {
    fn id(&self) -> &str {
        &self.id
    }
    fn endpoint(&self) -> SandboxEndpoint {
        SandboxEndpoint::Url {
            base_url: self.execd_url.clone(),
            headers: vec![(
                TRAFFIC_TOKEN_HEADER.to_owned(),
                self.traffic_access_token.clone(),
            )],
            client: self.client.clone(),
        }
    }
    fn workspace_root(&self) -> &Path {
        &self.workspace
    }
    fn shape(&self) -> SandboxShape {
        self.shape
    }
    fn rate_card(&self) -> &RateCard {
        &self.rate_card
    }
    fn started_at(&self) -> Instant {
        self.started_at
    }
    fn destroy(mut self: Box<Self>) -> Result<Duration> {
        self.teardown()?;
        Ok(self.started_at.elapsed())
    }
}

impl Drop for E2bSandbox {
    fn drop(&mut self) {
        let _ = self.teardown();
    }
}

struct ProcessOutcome {
    exit_code: i64,
    error: Option<String>,
}

enum ProcessEvent {
    Stdout(Vec<u8>),
    Stderr(Vec<u8>),
    End(ProcessOutcome),
    Other,
}

/// Decoder for a Connect server stream of `process.StartResponse` messages:
/// each envelope is one flags byte, a big-endian u32 length, then JSON.
#[derive(Default)]
struct ProcessStream {
    buffer: Vec<u8>,
    finished: bool,
}

impl ProcessStream {
    /// Read `response` to its end, yielding events as envelopes complete.
    fn drain(
        &mut self,
        mut response: reqwest::blocking::Response,
    ) -> Result<impl Iterator<Item = Result<ProcessEvent>> + '_> {
        let mut chunk = [0u8; 8192];
        Ok(std::iter::from_fn(move || loop {
            match self.next_envelope() {
                Ok(Some(event)) => return Some(Ok(event)),
                Ok(None) if self.finished => return None,
                Ok(None) => {}
                Err(error) => {
                    self.finished = true;
                    return Some(Err(error));
                }
            }
            match response.read(&mut chunk) {
                Ok(0) => {
                    self.finished = true;
                    if !self.buffer.is_empty() {
                        return Some(Err(anyhow!("process stream ended mid-envelope")));
                    }
                }
                Ok(read) => self.buffer.extend_from_slice(&chunk[..read]),
                Err(error) => {
                    self.finished = true;
                    return Some(Err(anyhow!("read process stream: {error}")));
                }
            }
        }))
    }

    fn next_envelope(&mut self) -> Result<Option<ProcessEvent>> {
        if self.buffer.len() < 5 {
            return Ok(None);
        }
        let length = u32::from_be_bytes([
            self.buffer[1],
            self.buffer[2],
            self.buffer[3],
            self.buffer[4],
        ]) as usize;
        if length > MAX_ENVELOPE_BYTES {
            bail!("process stream envelope of {length} bytes exceeds the limit");
        }
        if self.buffer.len() < 5 + length {
            return Ok(None);
        }
        let flags = self.buffer[0];
        let message: Value = serde_json::from_slice(&self.buffer[5..5 + length])
            .context("decode process stream message")?;
        self.buffer.drain(..5 + length);
        if flags & 0x01 != 0 {
            bail!("compressed process stream envelopes are not supported");
        }
        if flags & 0x02 != 0 {
            self.finished = true;
            if let Some(error) = message.get("error") {
                bail!("envd stream error: {error}");
            }
            return Ok(Some(ProcessEvent::Other));
        }
        let event = &message["event"];
        if let Some(data) = event.get("data") {
            if let Some(encoded) = data.get("stdout").and_then(Value::as_str) {
                return Ok(Some(ProcessEvent::Stdout(STANDARD.decode(encoded)?)));
            }
            if let Some(encoded) = data.get("stderr").and_then(Value::as_str) {
                return Ok(Some(ProcessEvent::Stderr(STANDARD.decode(encoded)?)));
            }
            return Ok(Some(ProcessEvent::Other));
        }
        if let Some(end) = event.get("end") {
            // Protobuf JSON omits zero values, so a missing exit code is 0.
            return Ok(Some(ProcessEvent::End(ProcessOutcome {
                exit_code: end.get("exitCode").and_then(Value::as_i64).unwrap_or(0),
                error: end
                    .get("error")
                    .and_then(Value::as_str)
                    .filter(|error| !error.is_empty())
                    .map(str::to_owned),
            })));
        }
        Ok(Some(ProcessEvent::Other))
    }
}

fn keep_tail(buffer: &mut Vec<u8>, bytes: &[u8]) {
    buffer.extend_from_slice(bytes);
    if buffer.len() > MAX_DIAGNOSTIC_BYTES {
        buffer.drain(..buffer.len() - MAX_DIAGNOSTIC_BYTES);
    }
}

fn diagnostic(body: &[u8]) -> String {
    let text = String::from_utf8_lossy(&body[..body.len().min(MAX_DIAGNOSTIC_BYTES)]);
    text.trim().to_owned()
}

/// Single-quote `value` for a POSIX shell.
fn sh_quote(value: &str) -> String {
    format!("'{}'", value.replace('\'', r"'\''"))
}

#[cfg(test)]
mod tests {
    use super::{egress_policy, sh_quote, E2bConfig};
    use crate::provider::SandboxShape;
    use serde_json::json;

    const SHAPE: SandboxShape = SandboxShape {
        vcpus: 2,
        memory_mib: 2048,
    };

    #[test]
    fn debug_output_never_shows_the_api_key() {
        let config = E2bConfig::new("https://api.e2b.app", "e2b_secret_key", "tpl", SHAPE);
        let printed = format!("{config:?}");
        assert!(!printed.contains("e2b_secret_key"), "{printed}");
    }

    #[test]
    fn no_destinations_means_no_internet() {
        let policy = egress_policy(&["localhost".into(), "127.0.0.1".into()]).expect("policy");
        assert_eq!(policy.allow_internet_access, Some(false));
        assert_eq!(policy.network, json!({ "allowPublicTraffic": false }));
    }

    #[test]
    fn destinations_become_an_allowlist_over_default_deny() {
        let policy =
            egress_policy(&["API.GitHub.com".into(), "*.pypi.org".into()]).expect("policy");
        assert_eq!(policy.allow_internet_access, None);
        assert_eq!(
            policy.network,
            json!({
                "allowPublicTraffic": false,
                "allowOut": ["api.github.com", "*.pypi.org"],
                "denyOut": ["0.0.0.0/0"],
            })
        );
    }

    #[test]
    fn allow_everything_entries_are_refused() {
        for entry in ["*", "0.0.0.0/0", "::/0", "exa mple.com"] {
            assert!(egress_policy(&[entry.into()]).is_err(), "{entry} accepted");
        }
    }

    #[test]
    fn shell_quoting_survives_embedded_quotes() {
        assert_eq!(sh_quote("it's"), r"'it'\''s'");
    }
}
