//! Blocking client for the sandbox exec server.

use crate::http;
use crate::protocol::{
    sha256_hex, ExecRequest, ExecResponse, HealthResponse, ProposalsResponse, ShutdownResponse,
};
use anyhow::{anyhow, bail, Context, Result};
use company_os_run_capability::SignedGrant;
use serde::de::DeserializeOwned;
use std::net::{SocketAddr, TcpStream};
use std::time::Duration;

const MAX_RESPONSE_BYTES: usize = 64 * 1024 * 1024;
const CONTROL_TIMEOUT: Duration = Duration::from_secs(30);
/// Slack on top of the command timeout for transfer and kill latency.
const EXEC_TIMEOUT_SLACK: Duration = Duration::from_secs(10);

pub struct SandboxClient {
    address: SocketAddr,
    bearer: String,
}

impl SandboxClient {
    pub fn new(address: SocketAddr, grant: &SignedGrant) -> Self {
        Self {
            address,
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
        let stream = TcpStream::connect_timeout(&self.address, CONTROL_TIMEOUT)
            .with_context(|| format!("connect to sandbox at {}", self.address))?;
        stream.set_read_timeout(Some(timeout))?;
        stream.set_write_timeout(Some(CONTROL_TIMEOUT))?;
        let host = self.address.to_string();
        http::write_request(
            &stream,
            method,
            &host,
            path,
            &[
                ("authorization", self.bearer.as_str()),
                ("content-type", "application/json"),
            ],
            body,
        )?;
        http::read_response(&stream, MAX_RESPONSE_BYTES)
            .map_err(|error| anyhow!("sandbox {method} {path}: {error:#}"))
    }
}
