//! Blocking client for the sandbox exec server.

use crate::http;
use crate::protocol::{
    sha256_hex, ExecRequest, ExecResponse, HealthResponse, ProposalsResponse, ShutdownResponse,
};
use anyhow::{anyhow, bail, Context, Result};
use company_os_run_capability::SignedGrant;
use serde::de::DeserializeOwned;
use std::fmt;
#[cfg(feature = "host")]
use std::io::Read;
use std::net::{SocketAddr, TcpStream};
use std::time::Duration;

const MAX_RESPONSE_BYTES: usize = 64 * 1024 * 1024;
const CONTROL_TIMEOUT: Duration = Duration::from_secs(30);
/// Slack on top of the command timeout for transfer and kill latency.
const EXEC_TIMEOUT_SLACK: Duration = Duration::from_secs(10);

/// Where a sandbox's exec server answers.
#[derive(Clone)]
pub enum SandboxEndpoint {
    /// Plaintext HTTP straight to a socket. Only loopback stand-ins such as
    /// [`crate::LocalProcessProvider`] use this.
    Socket(SocketAddr),
    /// A provider edge in front of the sandbox port, for example E2B's
    /// per-port host. `headers` carry provider routing or traffic tokens and
    /// are sent with every request; they never enter the sandbox.
    #[cfg(feature = "host")]
    Url {
        base_url: String,
        headers: Vec<(String, String)>,
        client: reqwest::blocking::Client,
    },
}

impl fmt::Debug for SandboxEndpoint {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Socket(address) => formatter.debug_tuple("Socket").field(address).finish(),
            #[cfg(feature = "host")]
            Self::Url {
                base_url, headers, ..
            } => {
                let names: Vec<&str> = headers.iter().map(|(name, _)| name.as_str()).collect();
                formatter
                    .debug_struct("Url")
                    .field("base_url", base_url)
                    .field("header_names", &names)
                    .finish_non_exhaustive()
            }
        }
    }
}

pub struct SandboxClient {
    endpoint: SandboxEndpoint,
    bearer: String,
}

impl SandboxClient {
    pub fn new(endpoint: SandboxEndpoint, grant: &SignedGrant) -> Self {
        Self {
            endpoint,
            bearer: format!("Bearer {}.{}", grant.payload, grant.signature),
        }
    }

    pub fn health(&self) -> Result<HealthResponse> {
        self.call("GET", "/v1/health", &[], CONTROL_TIMEOUT)
    }

    /// Upload an executable and return its `sha256:<hex>` digest. Idempotent.
    pub fn upload_artifact(&self, bytes: &[u8]) -> Result<String> {
        let digest = format!("sha256:{}", sha256_hex(bytes));
        let _: serde_json::Value = self.call(
            "PUT",
            &format!("/v1/artifacts/{digest}"),
            bytes,
            CONTROL_TIMEOUT,
        )?;
        Ok(digest)
    }

    pub fn exec(&self, request: &ExecRequest) -> Result<ExecResponse> {
        let body = serde_json::to_vec(request)?;
        let timeout = Duration::from_millis(request.timeout_ms) + EXEC_TIMEOUT_SLACK;
        self.call("POST", "/v1/exec", &body, timeout)
    }

    pub fn proposals(&self) -> Result<ProposalsResponse> {
        self.call("GET", "/v1/proposals", &[], CONTROL_TIMEOUT)
    }

    pub fn shutdown(&self) -> Result<ShutdownResponse> {
        self.call("POST", "/v1/shutdown", &[], CONTROL_TIMEOUT)
    }

    /// Send a request and return the status and raw body, without treating a
    /// non-2xx status as an error. Used where the caller asserts on refusals.
    pub fn raw(&self, method: &str, path: &str, body: &[u8]) -> Result<(u16, Vec<u8>)> {
        let response = self.round_trip(method, path, body, CONTROL_TIMEOUT)?;
        Ok((response.status, response.body))
    }

    fn call<T: DeserializeOwned>(
        &self,
        method: &str,
        path: &str,
        body: &[u8],
        timeout: Duration,
    ) -> Result<T> {
        let response = self.round_trip(method, path, body, timeout)?;
        if !(200..300).contains(&response.status) {
            let message = serde_json::from_slice::<serde_json::Value>(&response.body)
                .ok()
                .and_then(|value| value.get("error")?.as_str().map(str::to_owned))
                .unwrap_or_else(|| String::from_utf8_lossy(&response.body).into_owned());
            bail!(
                "sandbox {method} {path} returned {}: {message}",
                response.status
            );
        }
        serde_json::from_slice(&response.body)
            .with_context(|| format!("decode sandbox {method} {path} response"))
    }

    fn round_trip(
        &self,
        method: &str,
        path: &str,
        body: &[u8],
        timeout: Duration,
    ) -> Result<http::Response> {
        let headers = vec![
            ("authorization", self.bearer.as_str()),
            ("content-type", "application/json"),
        ];
        match &self.endpoint {
            SandboxEndpoint::Socket(address) => {
                let stream = TcpStream::connect_timeout(address, CONTROL_TIMEOUT)
                    .with_context(|| format!("connect to sandbox at {address}"))?;
                stream.set_read_timeout(Some(timeout))?;
                stream.set_write_timeout(Some(CONTROL_TIMEOUT))?;
                let host = address.to_string();
                http::write_request(&stream, method, &host, path, &headers, body)?;
                http::read_response(&stream, MAX_RESPONSE_BYTES)
                    .map_err(|error| anyhow!("sandbox {method} {path}: {error:#}"))
            }
            #[cfg(feature = "host")]
            SandboxEndpoint::Url {
                base_url,
                headers: edge_headers,
                client,
            } => {
                let mut headers = headers;
                headers.extend(
                    edge_headers
                        .iter()
                        .map(|(name, value)| (name.as_str(), value.as_str())),
                );
                let url = format!("{}{path}", base_url.trim_end_matches('/'));
                send(
                    client,
                    method,
                    &url,
                    &headers,
                    body,
                    timeout,
                    MAX_RESPONSE_BYTES,
                )
                .map_err(|error| anyhow!("sandbox {method} {path}: {error:#}"))
            }
        }
    }
}

/// One request through a reqwest client, with the body capped at `max_body`
/// bytes so a misbehaving edge cannot exhaust host memory.
#[cfg(feature = "host")]
pub(crate) fn send(
    client: &reqwest::blocking::Client,
    method: &str,
    url: &str,
    headers: &[(&str, &str)],
    body: &[u8],
    timeout: Duration,
    max_body: usize,
) -> Result<http::Response> {
    let method = reqwest::Method::from_bytes(method.as_bytes())
        .with_context(|| format!("invalid HTTP method {method}"))?;
    let mut request = client.request(method, url).timeout(timeout);
    for (name, value) in headers {
        request = request.header(*name, *value);
    }
    let response = request
        .body(body.to_vec())
        .send()
        .with_context(|| format!("request {url}"))?;
    let status = response.status().as_u16();
    let response_headers = response
        .headers()
        .iter()
        .filter_map(|(name, value)| Some((name.to_string(), value.to_str().ok()?.to_owned())))
        .collect();
    let mut bytes = Vec::new();
    response
        .take(max_body as u64 + 1)
        .read_to_end(&mut bytes)
        .with_context(|| format!("read response from {url}"))?;
    if bytes.len() > max_body {
        bail!("response from {url} exceeds the {max_body}-byte limit");
    }
    Ok(http::Response {
        status,
        headers: response_headers,
        body: bytes,
    })
}
